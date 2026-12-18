//! Shaders sobre la terminal entera, siempre andando (una mascota, lluvia, un CRT): el `overlay` de
//! un diseño (design.rs, docs/etherm-designs.md).
//!
//! La terminal se dibuja en una textura y cada shader (`float4 overlay(float2 px)`) la lee y escribe
//! la pantalla; la barra, settings y la paleta van encima. `update`, si esta, corre una vez por cuadro
//! antes y deja lo suyo en `State`.
//!
//! Entre una salida y otra la terminal no se vuelve a armar: se repite la textura con el cuadro nuevo
//! del shader (`Renderer::draw_over`), solo con la ventana visible. Leer y compilar el diseño va en un
//! hilo; los cambios en sus archivos se ven solos (`sync`, un cuarto de segundo).
//!
//! Que la pestaña nueva abra ya con el dibujo: el hilo que lee el diseño deja tambien hechos los
//! shaders y las texturas en la placa de video (`Res`; el dispositivo de Direct3D 11 acepta crear
//! cosas desde cualquier hilo), y eso queda para todos los paneles con el mismo dispositivo
//! (`obtain`, `peek`). El host de embed y la ventana suelta lo empiezan a preparar al arrancar
//! (`prewarm`), asi la pestaña lo pone antes de su primer cuadro. Si igual llega tarde (un shader
//! nuevo que se compila), aparece de a poco en vez de saltar (`FADE`).
//!
//! Si no se pudo poner (la placa de video sin memoria con un juego abierto, un archivo leido a medio
//! guardar), la pestaña lo vuelve a pedir cada vez mas espaciado mientras le falte (`Retry`), y cada
//! falla, lo que se recupera y lo que lo apaga queda en el registro de events.rs.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{Error, Interface, Result};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::audio::{self, Ear, Tap};
use super::design::{self, Design, OverlayLayer};
use super::fx::{self, Globals};
use super::media;
use super::style::Img;
use crate::config::schema::Auto;
use crate::config::sections::cover as cs;
use crate::config::{Config, Palette};

/// El overlay que va: la carpeta del diseño y su modo de render (`[cover] render`, design.rs).
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub dir: PathBuf,
    pub mode: String,
}

/// El diseño cuyo overlay va con esta config. Err: no existe.
pub fn chosen(cfg: &Config) -> std::result::Result<Option<Pick>, String> {
    let name = match &cfg.cover.overlay {
        Auto::Preset if super::fetch::chosen(cfg) == cs::Preset::Design => cfg.cover.design.trim(),
        Auto::Preset => return Ok(None),
        Auto::Set(s) => s.trim(),
    };
    if matches!(name, "" | "off" | "none") {
        return Ok(None);
    }
    let pick = |dir| Pick { dir, mode: design::mode_for(cfg, name) };
    match design::find(name) {
        Some(dir) => Ok(Some(pick(dir))),
        None if matches!(cfg.cover.overlay, Auto::Preset) => Ok(None),
        None => Err(format!("Overlay: no design {name:?}.")),
    }
}

/// El overlay es el del diseño del cover (el suyo, `auto`, o el mismo por nombre): ve la grilla
/// corrida como el cover centrado (`Renderer::place_over`). Otro (una mascota con cualquier cover),
/// la grilla entera.
pub fn with_cover(cfg: &Config) -> bool {
    super::fetch::chosen(cfg) == cs::Preset::Design
        && match &cfg.cover.overlay {
            Auto::Preset => true,
            Auto::Set(s) => s.trim() == cfg.cover.design.trim(),
        }
}

/// El shader de pantalla y el de `update`, a la vez (sin cache, cada uno tarda segundos).
pub fn compile(l: &OverlayLayer) -> std::result::Result<(Vec<u8>, Option<Vec<u8>>), String> {
    const MAIN: &str = "float4 etherm_main(float4 p : SV_Position) : SV_Target { return overlay(p.xy); }";
    std::thread::scope(|s| {
        let cs = l.code.has("update").then(|| s.spawn(|| l.code.compile("update", "cs_5_0", "")));
        let ps = l.code.compile("etherm_main", "ps_5_0", MAIN)?;
        let cs = match cs {
            Some(h) => Some(h.join().map_err(|_| "update: the compiler stopped".to_string())??),
            None => None,
        };
        Ok((ps, cs))
    })
}

/// Compila de a uno, en un hilo de baja prioridad, los overlays de todos los diseños que hay, para que
/// al elegirlos en settings (o al abrir una pestaña) salgan de la cache (shader_cache.rs) y no tarden
/// segundos. Uno a la vez por proceso; lo ya compilado no cuesta nada.
pub fn warm(pal: Palette) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = std::thread::Builder::new().name("overlay-warm".into()).spawn(move || {
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
        for name in design::list() {
            let Some(dir) = design::find(&name) else { continue };
            // Cada uno de sus modos (sin modos: el unico) y los genericos que no tiene (su pasada lleva
            // donde esta el dibujo de ese diseño).
            let (modes, _) = design::modes_of(&dir);
            let mut modes: Vec<String> = if modes.is_empty() { vec![String::new()] } else { modes.into_iter().map(|m| m.0).collect() };
            let more: Vec<String> = design::GENERIC.iter().map(|g| g.0.to_string()).filter(|g| g != "original" && !modes.contains(g)).collect();
            modes.extend(more);
            for m in modes {
                let Ok((d, _)) = Design::load_mode(&dir, &pal, &m) else { continue };
                for layer in design::overlays(&d).0 {
                    let _ = compile(&layer);
                }
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    if started.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Un shader compilado con sus imagenes, sin placa de video todavia.
pub struct Built {
    layer: OverlayLayer,
    ps: Vec<u8>,
    cs: Option<Vec<u8>>,
    imgs: Vec<Img>,
}

/// Lee y compila el overlay de un diseño.
pub fn build(d: &Design) -> std::result::Result<Vec<Built>, String> {
    let (layers, issues) = design::overlays(d);
    if let Some(e) = issues.iter().find(|i| i.error) {
        return Err(e.to_string());
    }
    const STOPPED: &str = "Overlay: the compiler stopped";
    type Parts = (Vec<u8>, Option<Vec<u8>>, Vec<Img>);
    // Cada capa y cada imagen en su hilo: lo que tarda es compilar (sin cache) y abrir PNG grandes
    // (uno de 4000x3500 tarda ~0,4 s; de a uno, los del paladin sumaban mas de medio segundo).
    let parts: Vec<std::result::Result<Parts, String>> = std::thread::scope(|s| {
        let hs: Vec<_> = layers
            .iter()
            .map(|layer| {
                let imgs: Vec<_> = layer
                    .files
                    .iter()
                    .map(|f| {
                        s.spawn(move || {
                            media::com();
                            media::open(f, (4096, 4096)).next().map(|i| i.0).ok_or_else(|| format!("{}: could not be read", f.display()))
                        })
                    })
                    .collect();
                (s.spawn(move || compile(layer)), imgs)
            })
            .collect();
        hs.into_iter()
            .map(|(code, imgs)| -> std::result::Result<Parts, String> {
                let (ps, cs) = code.join().map_err(|_| STOPPED.to_string())??;
                let imgs = imgs.into_iter().map(|h| -> std::result::Result<Img, String> { h.join().map_err(|_| STOPPED.to_string())? }).collect::<std::result::Result<Vec<Img>, String>>()?;
                Ok((ps, cs, imgs))
            })
            .collect()
    });
    layers.into_iter().zip(parts).map(|(layer, p)| p.map(|(ps, cs, imgs)| Built { layer, ps, cs, imgs })).collect()
}

/// Lo que se esta mostrando, para saber si hay que leerlo de nuevo.
#[derive(Clone, PartialEq)]
struct Key {
    dir: PathBuf,
    mode: String,
    stamp: u64,
    pal: Palette,
}

impl Key {
    fn of(p: Pick, pal: &Palette) -> Self {
        Key { stamp: design::stamp(&p.dir), dir: p.dir, mode: p.mode, pal: pal.clone() }
    }
}

// --- Lo de la placa de video, compartido ---

/// Una capa lista en la placa de video: los shaders y las imagenes. Lo comparten todos los paneles
/// con el mismo dispositivo (en embed, todos); lo propio de cada uno (`State`, las constantes) se
/// crea al ponerlo, que es barato.
struct Res {
    ps: ID3D11PixelShader,
    update: Option<ID3D11ComputeShader>,
    images: ID3D11ShaderResourceView,
    sizes: Vec<(u32, u32)>,
    state: u32,
    fps: u16,
    pause: bool,
    audio: bool,
}

// Direct3D 11 deja crear y usar shaders y texturas desde cualquier hilo (el dispositivo no se crea
// SINGLETHREADED); el contexto, que no, lo usa solo la ventana.
unsafe impl Send for Res {}
unsafe impl Sync for Res {}

type Ready = Arc<Vec<Res>>;

/// El dispositivo, para crear en el hilo que lee el diseño (ver `Res`).
struct Dev(ID3D11Device);

unsafe impl Send for Dev {}

impl Dev {
    fn get(&self) -> &ID3D11Device {
        &self.0
    }
}

/// Lo compilado y abierto, a la placa de video. Pesado con imagenes grandes (convertir y subir):
/// por eso va en el hilo y no en el de la ventana.
unsafe fn upload(dev: &ID3D11Device, built: &[Built]) -> Result<Vec<Res>> {
    built
        .iter()
        .map(|b| {
            let mut ps = None;
            dev.CreatePixelShader(&b.ps, None, Some(&mut ps))?;
            let mut update = None;
            if let Some(c) = &b.cs {
                dev.CreateComputeShader(c, None, Some(&mut update))?;
            }
            let imgs: Vec<&Img> = b.imgs.iter().collect();
            Ok(Res {
                ps: ps.ok_or_else(Error::empty)?,
                update,
                images: fx::images(dev, &imgs)?,
                sizes: b.imgs.iter().map(|i| (i.w, i.h)).collect(),
                state: b.layer.state,
                fps: b.layer.fps,
                pause: b.layer.pause,
                audio: b.layer.audio,
            })
        })
        .collect()
}

/// Lo de un diseño en un dispositivo; `ready` None: un hilo lo esta armando.
struct Entry {
    dev: usize,
    key: Key,
    ready: Option<Ready>,
}

/// Cuantos quedan guardados sin que nadie los use (las imagenes de uno grande pesan cientos de MB en
/// la placa). Los que usa algun panel viven igual en ese panel.
const KEEP: usize = 2;

fn cache() -> &'static (Mutex<Vec<Entry>>, Condvar) {
    static C: OnceLock<(Mutex<Vec<Entry>>, Condvar)> = OnceLock::new();
    C.get_or_init(|| (Mutex::new(Vec::new()), Condvar::new()))
}

fn dev_id(dev: &ID3D11Device) -> usize {
    dev.as_raw() as usize
}

/// Si ya esta listo (otra pestaña, `prewarm`), sin esperar.
fn peek(dev: &ID3D11Device, key: &Key) -> Option<Ready> {
    let id = dev_id(dev);
    let c = cache().0.lock().unwrap_or_else(|e| e.into_inner());
    c.iter().find(|e| e.dev == id && e.key == *key).and_then(|e| e.ready.clone())
}

/// Por que no se pudo poner un overlay. `gpu`: fallo la placa de video (sin memoria con un juego
/// abierto, el dispositivo que se perdio), que puede andar de nuevo sin que cambie nada; si no, leer
/// o compilar el diseño, que da lo mismo hasta que cambien sus archivos (otra `Key`).
#[derive(Clone, Debug, PartialEq)]
struct Fail {
    msg: String,
    gpu: bool,
}

impl Fail {
    /// Un error de Direct3D en `dev`, con el motivo si el dispositivo se perdio.
    fn gpu(dev: &ID3D11Device, e: Error) -> Self {
        let removed = unsafe { dev.GetDeviceRemovedReason() }.err().map(|r| format!(" (graphics device removed: {:#010x})", r.code().0 as u32));
        Fail { msg: format!("Overlay: {}{}", e.message().trim(), removed.unwrap_or_default()), gpu: true }
    }
}

fn load(key: &Key) -> std::result::Result<Vec<Built>, String> {
    let (d, issues) = Design::load_mode(&key.dir, &key.pal, &key.mode).map_err(|e| e.to_string())?;
    match issues.iter().find(|i| i.error) {
        Some(e) => Err(e.to_string()),
        None => build(&d),
    }
}

/// El overlay de `key` listo en `dev`: de lo guardado, esperando al hilo que ya lo esta armando, o
/// armandolo aca (leer, compilar o sacar de shader_cache.rs, abrir las imagenes, subir). Tarda: solo
/// en hilos aparte. Los errores no se guardan.
fn obtain(dev: &ID3D11Device, key: &Key) -> std::result::Result<Ready, Fail> {
    let id = dev_id(dev);
    let (lock, cv) = cache();
    {
        let mut c = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let Some(i) = c.iter().position(|e| e.dev == id && e.key == *key) else { break };
            if let Some(r) = c[i].ready.clone() {
                // El mas nuevo al final (ver la poda de abajo).
                let e = c.remove(i);
                c.push(e);
                return Ok(r);
            }
            c = cv.wait(c).unwrap_or_else(|e| e.into_inner());
        }
        c.push(Entry { dev: id, key: key.clone(), ready: None });
    }
    crate::trace::mark("overlay-load");
    let r = load(key).map_err(|msg| Fail { msg, gpu: false }).and_then(|b| {
        crate::trace::mark("overlay-read");
        unsafe { upload(dev, &b) }.map(Arc::new).map_err(|e| Fail::gpu(dev, e))
    });
    crate::trace::mark(if r.is_ok() { "overlay-uploaded" } else { "overlay-failed" });
    let mut c = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = c.iter().position(|e| e.dev == id && e.key == *key && e.ready.is_none()) {
        let mut e = c.remove(i);
        if let Ok(r) = &r {
            e.ready = Some(r.clone());
            c.push(e);
        }
    }
    while c.iter().filter(|e| e.ready.is_some()).count() > KEEP {
        let Some(i) = c.iter().position(|e| e.ready.is_some()) else { break };
        c.remove(i);
    }
    cv.notify_all();
    r
}

/// Deja listo en otro hilo el overlay de `dir` en este dispositivo, antes de que lo pida una pestaña:
/// al arrancar el host de embed (o la ventana), la primera pestaña lo pone en su primer cuadro.
pub fn prewarm(dev: &ID3D11Device, pick: Pick, pal: Palette) {
    let dev = Dev(dev.clone());
    let _ = std::thread::Builder::new().name("overlay-prewarm".into()).spawn(move || {
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
        let key = Key::of(pick, &pal);
        if let Err(f) = obtain(dev.get(), &key) {
            crate::events::note(&format!("overlay {}: prewarm failed: {}", key.name(), f.msg));
        }
    });
}

type Slot = Arc<Mutex<Option<std::result::Result<Ready, Fail>>>>;

/// Un overlay que falto: cuantas veces se probo, cuando toca otra vez (None: no se prueba mas hasta
/// que cambien los archivos del diseño) y el ultimo error.
struct Retry {
    tries: u32,
    at: Option<f64>,
    fail: Fail,
}

/// Cuantas veces se vuelve a leer un diseño que no se pudo leer o compilar sin que cambie nada (un
/// archivo leido a medio guardar). Lo de la placa de video se prueba siempre, cada vez mas espaciado.
const LOAD_TRIES: u32 = 3;
/// Lo mas que se espera entre un intento y otro, en segundos.
const RETRY_MAX: f64 = 60.0;

/// Segundos hasta el intento `n` (1, 2, 4... hasta `RETRY_MAX`).
fn backoff(n: u32) -> f64 {
    ((1u64 << n.min(10)) as f64).min(RETRY_MAX)
}

impl Key {
    /// El nombre del diseño, para el registro (events.rs).
    fn name(&self) -> String {
        let n = self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if self.mode.is_empty() {
            n
        } else {
            format!("{n} ({})", self.mode)
        }
    }
}

/// Una pestaña que ya se vio sin el dibujo mas de esto lo recibe de a poco (`FADE`); antes, de una.
const LATE: f64 = 0.1;
/// Segundos en que aparece un overlay que llego tarde.
const FADE: f64 = 0.35;
/// Cada cuanto vuelve `Time` a 0 (ver `shader_time`).
const DAY: f64 = 86_400.0;
/// Lo que todavia no paso (una tecla, el mouse): hace mucho, no recien.
const NEVER: f64 = -DAY;

/// `Time` del shader y su vuelta: segundos desde que se puso el overlay, de 0 a un dia. Un f32 no llega
/// a los milisegundos con numeros mas grandes (a las 24 h ya salta de a 8 ms). En cada vuelta el diseño
/// empieza de nuevo (`Frame` 0 y `State` en 0, como recien puesto): lo que guardo como "a tal segundo"
/// (la proxima gota, cuando exploto) si no quedaria un dia entero delante de `Time`.
fn shader_time(since: f64) -> (f32, u64) {
    let since = since.max(0.0);
    let lap = (since / DAY).floor();
    ((since - lap * DAY) as f32, lap as u64)
}

struct Pass {
    ps: ID3D11PixelShader,
    update: Option<ID3D11ComputeShader>,
    images: ID3D11ShaderResourceView,
    sizes: Vec<(u32, u32)>,
    state: (ID3D11UnorderedAccessView, ID3D11ShaderResourceView),
    fps: u16,
    pause: bool,
    audio: bool,
}

struct Target {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

struct Gpu {
    passes: Vec<Pass>,
    consts: ID3D11Buffer,
    /// Lineal y sin repetir, para los que promedian (render.hlsl).
    sampler: Option<ID3D11SamplerState>,
    globals: Globals,
    /// La terminal, y entre un shader y otro.
    targets: Vec<Target>,
    size: (u32, u32),
    /// `targets[0]` tiene la terminal dibujada.
    fresh: bool,
    /// Llego tarde: desde cuando aparece de a poco (`FADE`), y la mezcla que lo hace.
    fade: Option<f64>,
    blend: Option<ID3D11BlendState>,
    /// Cuando se puso (el 0 de `Time`) y en que vuelta de `shader_time` va.
    start: f64,
    lap: u64,
}

/// Lo que pasa en la terminal, en segundos del reloj del overlay.
pub struct Overlay {
    key: Option<Key>,
    loading: Option<Slot>,
    gpu: Option<Gpu>,
    /// El de `key` no se pudo poner: se vuelve a probar (`sync`) mientras falte.
    retry: Option<Retry>,
    /// Desde cuando se dibuja la terminal sin el overlay que se pidio (se esta leyendo, o no anda).
    plain: Option<f64>,
    born: Instant,
    /// Un reloj a mano (`--check-design`).
    pub clock: Option<f64>,
    last: f64,
    frame: u32,
    cursor: [f32; 4],
    cursor_prev: [f32; 4],
    cursor_at: f64,
    /// Donde quedo el cover de la pestaña (place.rs, `Cover*` de common.hlsl).
    cover: super::place::Shown,
    key_at: f64,
    mouse: [f32; 2],
    mouse_at: f64,
    mouse_down: bool,
    /// La shell avisa cuando espera un comando (integracion de shell): sin eso no se sabe.
    knows: bool,
    busy: bool,
    busy_at: f64,
    code: i64,
    done: u32,
    /// Lo que suena, si algun shader lo pide (None con el reloj a mano: suena una cancion inventada).
    tap: Option<Arc<Tap>>,
    ear: Ear,
    pub focused: bool,
    /// Windows dijo que la ventana no se ve (tapada entera, pantalla bloqueada).
    pub hidden: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            key: None,
            loading: None,
            gpu: None,
            retry: None,
            plain: None,
            born: Instant::now(),
            clock: None,
            last: 0.0,
            frame: 0,
            cursor: [0.0; 4],
            cursor_prev: [0.0; 4],
            cursor_at: 0.0,
            cover: Default::default(),
            key_at: NEVER,
            mouse: [-1.0; 2],
            mouse_at: NEVER,
            mouse_down: false,
            knows: false,
            busy: false,
            busy_at: 0.0,
            code: 0,
            done: 0,
            tap: None,
            ear: Ear::default(),
            focused: true,
            hidden: false,
        }
    }
}

impl Overlay {
    fn now(&self) -> f64 {
        self.clock.unwrap_or_else(|| self.born.elapsed().as_secs_f64())
    }

    pub fn active(&self) -> bool {
        self.gpu.is_some()
    }

    /// Se esta leyendo el overlay que se pidio (ver `embed::App::embed_reveal`).
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Ya sabe que overlay va y no espera nada: un panel oculto no necesita volver a mirar.
    pub fn settled(&self) -> bool {
        self.key.is_some() && self.loading.is_none()
    }

    /// La ventana esta oculta: lo dibujado sin el overlay no se vio (no aparece de a poco).
    pub fn unseen(&mut self) {
        self.plain = None;
    }

    // --- Que se muestra ---

    /// Que el overlay sea el de `dir` con los colores de ahora: si cambio algo lo pone ya (si otra
    /// pestaña o `prewarm` lo dejaron listo) o lo lee y compila en un hilo, que llama a `wake` al
    /// terminar (la ventana vuelve a llamar a `sync` y lo pone). Devuelve algo cuando cambio lo que se
    /// ve: Err, que no anda (queda el de antes, salvo que sea otro diseño).
    pub fn sync(&mut self, dev: &ID3D11Device, pick: Option<Pick>, pal: &Palette, wake: impl Fn() + Send + 'static) -> Option<std::result::Result<(), String>> {
        let Some(pick) = pick else {
            self.loading = None;
            self.tap = None;
            self.plain = None;
            self.retry = None;
            let had = self.key.take();
            let shown = self.gpu.take().is_some();
            if let (true, Some(k)) = (shown, &had) {
                // Lo que ya esta en la grilla (el cover) queda sin su dibujo: que se sepa por que.
                crate::events::note(&format!("overlay {}: off, the config no longer asks for it", k.name()));
            }
            return (shown || had.is_some()).then_some(Ok(()));
        };
        let key = Key::of(pick, pal);
        if self.key.as_ref() != Some(&key) {
            if self.key.as_ref().is_some_and(|k| k.dir != key.dir || k.mode != key.mode) {
                self.gpu = None;
                self.tap = None;
            }
            self.key = Some(key.clone());
            self.retry = None;
            if let Some(r) = peek(dev, &key) {
                self.loading = None;
                return Some(self.installed(dev, Ok(r), pal));
            }
            self.start(dev, key, wake);
            return None;
        }
        let Some(slot) = &self.loading else {
            // Falta porque no anduvo: otra vez cuando toque (`Retry`).
            if self.gpu.is_none() && self.retry.as_ref().and_then(|r| r.at).is_some_and(|at| self.now() >= at) {
                self.start(dev, key, wake);
            }
            return None;
        };
        let r = slot.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        self.loading = None;
        Some(self.installed(dev, r, pal))
    }

    /// Lee y compila (o saca de lo guardado) el overlay de `key` en un hilo, que llama a `wake` al
    /// terminar.
    fn start(&mut self, dev: &ID3D11Device, key: Key, wake: impl Fn() + Send + 'static) {
        let slot = Slot::default();
        self.loading = Some(slot.clone());
        let dev = Dev(dev.clone());
        let spawned = std::thread::Builder::new().name("overlay".into()).spawn(move || {
            let r = obtain(dev.get(), &key);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            wake();
        });
        if let Err(e) = spawned {
            // Sin hilo no llega nunca: se prueba de nuevo despues.
            self.loading = None;
            self.failed(Fail { msg: format!("Overlay: {e}"), gpu: true });
        }
    }

    /// Pone lo que llego o anota que fallo (para volver a probar), y lo cuenta en events.rs.
    fn installed(&mut self, dev: &ID3D11Device, r: std::result::Result<Ready, Fail>, pal: &Palette) -> std::result::Result<(), String> {
        match r.and_then(|b| self.install_ready(dev, &b, pal).map_err(|e| Fail::gpu(dev, e))) {
            Ok(()) => {
                if let (Some(p), Some(k)) = (self.retry.take(), &self.key) {
                    crate::events::note(&format!("overlay {}: on after {} failed tries", k.name(), p.tries));
                }
                Ok(())
            }
            Err(f) => Err(self.failed(f)),
        }
    }

    /// Otro intento que fallo: cuando se prueba de nuevo. Devuelve el error, para el aviso.
    fn failed(&mut self, fail: Fail) -> String {
        let tries = self.retry.as_ref().map_or(0, |r| r.tries) + 1;
        let at = (fail.gpu || tries <= LOAD_TRIES).then(|| self.now() + backoff(tries - 1));
        // Al registro la primera vez y cuando cambia lo que dice (no cada intento).
        if self.retry.as_ref().is_none_or(|r| r.fail != fail) || at.is_none() {
            let name = self.key.as_ref().map(Key::name).unwrap_or_default();
            let next = match at {
                Some(_) => format!("tries again in {} s", backoff(tries - 1)),
                None => "not again until its files change".into(),
            };
            crate::events::note(&format!("overlay {name}: failed (try {tries}, {next}): {}", fail.msg));
        }
        let msg = fail.msg.clone();
        self.retry = Some(Retry { tries, at, fail });
        msg
    }

    /// Pone estos shaders (ninguno: no hay overlay). `--check-design`, sin cache.
    pub fn install(&mut self, dev: &ID3D11Device, built: &[Built], pal: &Palette) -> Result<()> {
        let ready = Arc::new(unsafe { upload(dev, built)? });
        self.install_ready(dev, &ready, pal)
    }

    fn install_ready(&mut self, dev: &ID3D11Device, ready: &Ready, pal: &Palette) -> Result<()> {
        self.gpu = None;
        self.tap = None;
        if ready.is_empty() {
            self.plain = None;
            return Ok(());
        }
        let mut passes = Vec::new();
        for r in ready.iter() {
            passes.push(Pass {
                ps: r.ps.clone(),
                update: r.update.clone(),
                images: r.images.clone(),
                sizes: r.sizes.clone(),
                state: unsafe { fx::state(dev, r.state)? },
                fps: r.fps,
                pause: r.pause,
                audio: r.audio,
            });
        }
        let mut globals = Globals::new(pal);
        globals.seed = (self.born.elapsed().subsec_nanos() ^ std::process::id()) as f32 % 1000.0 / 1000.0;
        let now = self.now();
        // La pestaña ya se vio sin el dibujo: aparece de a poco en vez de saltar.
        let fade = self.plain.take().filter(|t| now - t > LATE).map(|_| now);
        crate::trace::mark(if fade.is_some() { "overlay-installed-late" } else { "overlay-installed" });
        let blend = if fade.is_some() { unsafe { fade_blend(dev) } } else { None };
        let sampler = unsafe { linear(dev) };
        self.gpu = Some(Gpu { passes, consts: unsafe { fx::constants(dev)? }, sampler, globals, targets: Vec::new(), size: (0, 0), fresh: false, fade, blend, start: now, lap: 0 });
        self.frame = 0;
        self.last = now;
        let hears = ready.iter().any(|r| r.audio);
        self.tap = (hears && self.clock.is_none()).then(audio::tap);
        Ok(())
    }

    // --- Lo que pasa en la terminal ---

    /// Una tecla.
    pub fn typed(&mut self) {
        self.key_at = self.now();
    }

    /// El mouse, en pixeles de la ventana.
    pub fn mouse(&mut self, x: i32, y: i32, down: Option<bool>) {
        self.mouse = [x as f32, y as f32];
        self.mouse_at = self.now();
        self.mouse_down = down.unwrap_or(self.mouse_down);
    }

    /// El mouse se fue de la ventana: como antes de que se moviera por primera vez (ni lugar ni hace
    /// cuanto), asi lo que lo sigue vuelve solo a su lugar.
    pub fn mouse_left(&mut self) {
        self.mouse = [-1.0; 2];
        self.mouse_at = NEVER;
    }

    /// Si la shell esta esperando un comando.
    pub fn prompt(&mut self, at: bool) {
        self.knows |= at;
        let busy = self.knows && !at;
        if busy != self.busy {
            self.busy = busy;
            self.busy_at = self.now();
        }
    }

    /// Termino un comando con ese codigo.
    pub fn finished(&mut self, code: i64) {
        self.code = code;
        self.done = self.done.wrapping_add(1);
        self.busy_at = self.now();
    }

    /// Donde quedo la grilla y el cursor (None: no se ve; queda donde estaba, sin tamaño).
    pub fn place(&mut self, grid: [f32; 4], cell: [f32; 2], scale: f32, cursor: Option<[f32; 4]>) {
        match cursor {
            Some(c) if c[..2] != self.cursor[..2] => {
                // El primero no viene de ningun lado.
                self.cursor_prev = if self.cursor == [0.0; 4] { c } else { self.cursor };
                self.cursor = c;
                self.cursor_at = self.now();
            }
            Some(c) => self.cursor = c,
            None => (self.cursor[2], self.cursor[3]) = (0.0, 0.0),
        }
        if let Some(g) = &mut self.gpu {
            (g.globals.grid, g.globals.cell, g.globals.scale) = (grid, cell, scale);
        }
    }

    /// Donde quedo el cover (lo calcula la pestaña una vez por cambio de la grilla, place.rs). Lo
    /// guarda aca y no en los globales: un overlay que se pone entre un cuadro entero y otro lo ve igual.
    pub fn place_cover(&mut self, s: super::place::Shown) {
        self.cover = s;
    }

    /// En cuanto toca el proximo cuadro. None: no hay overlay, o esta en pausa.
    pub fn due(&self) -> Option<Duration> {
        let g = self.gpu.as_ref()?;
        // Mientras aparece (`FADE`) sigue aunque pida pausa sin el foco: si no, quedaba quieto en el
        // primer cuadro de la mezcla, la terminal sola sin el dibujo.
        let fps = g.passes.iter().filter(|p| self.focused || !p.pause || g.fade.is_some()).map(|p| p.fps).max()?;
        if self.hidden {
            return Some(Duration::from_millis(500));
        }
        // Mientras aparece (`FADE`), a 60 cuadros aunque el shader pida menos.
        let fps = if g.fade.is_some() { fps.max(60) } else { fps };
        let left = self.last + 1.0 / fps.max(1) as f64 - self.now();
        Some(Duration::from_secs_f64(left.clamp(0.001, 1.0)))
    }

    // --- Dibujar ---

    /// Donde dibujar la terminal para que el overlay la lea. None: directo a la pantalla.
    pub unsafe fn target(&mut self, dev: &ID3D11Device, w: u32, h: u32) -> Option<ID3D11RenderTargetView> {
        if self.gpu.is_none() {
            // Se pidio uno y todavia no esta: se esta viendo la terminal sola.
            if self.key.is_some() && self.plain.is_none() {
                self.plain = Some(self.now());
            }
            return None;
        }
        let g = self.gpu.as_mut()?;
        let want = 1 + (g.passes.len() - 1).min(2);
        if g.size != (w, h) || g.targets.len() != want {
            g.targets.clear();
            g.size = (w, h);
            for _ in 0..want {
                match target(dev, w.max(1), h.max(1)) {
                    Ok(t) => g.targets.push(t),
                    Err(e) => {
                        // Sin memoria de video (un juego abierto): la terminal sola, y se vuelve a
                        // probar en un rato (`sync`).
                        self.gpu = None;
                        self.tap = None;
                        self.failed(Fail::gpu(dev, e));
                        return None;
                    }
                }
            }
        }
        g.fresh = true;
        Some(g.targets[0].rtv.clone())
    }

    /// La terminal de `target` sigue valiendo para ese tamaño.
    pub fn ready(&self, w: u32, h: u32) -> bool {
        self.gpu.as_ref().is_some_and(|g| g.fresh && g.size == (w, h))
    }

    /// Un cuadro: los shaders, de la terminal a `back` (que queda puesto como destino).
    pub unsafe fn run(&mut self, ctx: &ID3D11DeviceContext, vs: &ID3D11VertexShader, back: &ID3D11RenderTargetView) {
        let now = self.now();
        let Some(g) = &mut self.gpu else { return };
        let u = &mut g.globals;
        u.size = [g.size.0 as f32, g.size.1 as f32];
        let (time, lap) = shader_time(now - g.start);
        if lap != g.lap {
            // Otra vuelta: el diseño empieza de nuevo (ver `shader_time`).
            g.lap = lap;
            self.frame = 0;
            for p in &g.passes {
                ctx.ClearUnorderedAccessViewUint(&p.state.0, &[0; 4]);
            }
        }
        u.time = time;
        u.delta = (now - self.last).clamp(0.0, 0.1) as f32;
        u.frame = self.frame;
        u.cursor = self.cursor;
        u.cursor_prev = self.cursor_prev;
        u.cursor_time = (now - self.cursor_at) as f32;
        u.key_time = (now - self.key_at) as f32;
        u.focus = self.focused as u32 as f32;
        u.mouse = [self.mouse[0], self.mouse[1], (now - self.mouse_at) as f32, self.mouse_down as u32 as f32];
        u.shell = [self.busy as u32 as f32, (now - self.busy_at) as f32, self.code as f32, self.done as f32];
        u.cover(&self.cover);
        u.tell_time();
        if let Some(t) = &self.tap {
            u.hear(self.ear.listen(t, now));
        } else if g.passes.iter().any(|p| p.audio) {
            u.hear(self.ear.pretend(now));
        }
        self.last = now;
        self.frame = self.frame.wrapping_add(1);

        // Llego tarde: la terminal sola abajo y el overlay encima, cada vez mas (0 a 1 en `FADE`).
        let fade = match (g.fade, &g.blend) {
            (Some(t0), Some(b)) if now - t0 < FADE => Some((b.clone(), ((now - t0) / FADE).max(0.0) as f32)),
            _ => None,
        };
        if fade.is_none() {
            g.fade = None;
            g.blend = None;
        }

        ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        ctx.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx.IASetInputLayout(None);
        let last = g.passes.len() - 1;
        for (i, p) in g.passes.iter().enumerate() {
            u.slides = p.sizes.len() as u32;
            for (s, (w, h)) in u.image_size.iter_mut().zip(p.sizes.iter().chain(std::iter::repeat(&(0, 0)))) {
                *s = [*w as f32, *h as f32, 0.0, 0.0];
            }
            // Lo que dejo el anterior: la terminal, o uno de los dos del medio.
            let mid = |n: usize| 1 + n % (g.targets.len() - 1).max(1);
            let from = if i == 0 { 0 } else { mid(i - 1) };
            let to = if i == last { back } else { &g.targets[mid(i)].rtv };
            let mixing = if i == last { fade.as_ref() } else { None };
            if mixing.is_some() {
                // La terminal (`targets[0]`, del mismo tamaño y formato que la pantalla) abajo.
                ctx.OMSetRenderTargets(None, None);
                if let Ok(res) = back.GetResource() {
                    ctx.CopyResource(&res, &g.targets[0].tex);
                }
            }
            // Primero el destino: la textura que se lee pudo ser el destino de antes.
            ctx.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            if let Some((b, k)) = mixing {
                ctx.OMSetBlendState(b, Some(&[*k; 4]), 0xFFFF_FFFF);
            }
            ctx.UpdateSubresource(&g.consts, 0, None, u.bytes().as_ptr() as *const _, 0, 0);
            let inputs = [Some(p.images.clone()), Some(g.targets[from].srv.clone())];
            // t4: la terminal sin ningun overlay (la lee la pasada de los modos de render).
            let plain = Some(g.targets[0].srv.clone());
            if let Some(cs) = &p.update {
                ctx.CSSetShader(cs, None);
                ctx.CSSetConstantBuffers(0, Some(&[Some(g.consts.clone())]));
                ctx.CSSetShaderResources(0, Some(&[inputs[0].clone(), inputs[1].clone(), None, None, plain.clone()]));
                ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(p.state.0.clone())), None);
                ctx.Dispatch(1, 1, 1);
                ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
                ctx.CSSetShaderResources(0, Some(&[None, None, None, None, None]));
            }
            ctx.VSSetShader(vs, None);
            ctx.PSSetShader(&p.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(g.consts.clone())]));
            ctx.PSSetSamplers(0, Some(&[g.sampler.clone()]));
            ctx.PSSetShaderResources(0, Some(&[inputs[0].clone(), inputs[1].clone(), None, Some(p.state.1.clone()), plain]));
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None, None, None, None]));
            if mixing.is_some() {
                ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
            }
        }
    }
}

/// La mezcla de `FADE`: lo del overlay por el factor y lo de abajo (la terminal) por el resto.
unsafe fn fade_blend(dev: &ID3D11Device) -> Option<ID3D11BlendState> {
    let mut bd = D3D11_BLEND_DESC::default();
    bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_BLEND_FACTOR,
        DestBlend: D3D11_BLEND_INV_BLEND_FACTOR,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_BLEND_FACTOR,
        DestBlendAlpha: D3D11_BLEND_INV_BLEND_FACTOR,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut b = None;
    dev.CreateBlendState(&bd, Some(&mut b)).ok()?;
    b
}

/// Un sampler lineal que no repite en los bordes.
unsafe fn linear(dev: &ID3D11Device) -> Option<ID3D11SamplerState> {
    let d = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: f32::MAX,
        ComparisonFunc: D3D11_COMPARISON_NEVER,
        ..Default::default()
    };
    let mut s = None;
    dev.CreateSamplerState(&d, Some(&mut s)).ok()?;
    s
}

unsafe fn target(dev: &ID3D11Device, w: u32, h: u32) -> Result<Target> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
    };
    let (mut t, mut rtv, mut srv) = (None, None, None);
    dev.CreateTexture2D(&d, None, Some(&mut t))?;
    let t: ID3D11Texture2D = t.ok_or_else(Error::empty)?;
    dev.CreateRenderTargetView(&t, None, Some(&mut rtv))?;
    dev.CreateShaderResourceView(&t, None, Some(&mut srv))?;
    Ok(Target { tex: t, rtv: rtv.ok_or_else(Error::empty)?, srv: srv.ok_or_else(Error::empty)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(preset: cs::Preset, design: &str, overlay: Auto<String>) -> Config {
        let mut c = Config::default();
        (c.cover.preset, c.cover.design, c.cover.overlay) = (preset, design.into(), overlay);
        c
    }

    /// De fabrica no hay; `off` gana; uno que no existe se dice.
    #[test]
    fn nothing_unless_asked() {
        assert_eq!(chosen(&Config::default()), Ok(None));
        assert_eq!(chosen(&cfg(cs::Preset::Design, "x", Auto::Set("off".into()))), Ok(None));
        assert!(chosen(&cfg(cs::Preset::Fetch, "", Auto::Set("no-such-design".into()))).is_err());
    }

    /// `Time` va de 0 a un dia y vuelve; lo que no paso nunca es de hace mucho.
    #[test]
    fn time_laps_and_what_never_happened() {
        assert_eq!(shader_time(0.0), (0.0, 0));
        assert_eq!(shader_time(-3.0), (0.0, 0));
        assert_eq!(shader_time(30.5), (30.5, 0));
        let (t, lap) = shader_time(DAY + 12.25);
        assert_eq!((t, lap), (12.25, 1));
        let (t, lap) = shader_time(3.0 * DAY - 0.5);
        assert_eq!(lap, 2);
        assert!((t - (DAY as f32 - 0.5)).abs() < 0.01);
        let mut o = Overlay { clock: Some(2.0), ..Default::default() };
        assert!(o.now() - o.key_at > 3600.0 && o.now() - o.mouse_at > 3600.0);
        // El mouse que se va de la ventana queda como si nunca hubiera venido.
        o.mouse(40, 30, Some(true));
        assert_eq!((o.mouse, o.mouse_at), ([40.0, 30.0], 2.0));
        o.mouse_left();
        assert!(o.mouse == [-1.0; 2] && o.now() - o.mouse_at > 3600.0);
    }

    #[test]
    fn remembers_where_the_cursor_came_from() {
        let mut o = Overlay { clock: Some(1.0), ..Default::default() };
        o.place([0.0; 4], [8.0, 16.0], 1.0, Some([8.0, 16.0, 8.0, 16.0]));
        assert_eq!(o.cursor_prev, o.cursor);
        o.clock = Some(2.0);
        o.place([0.0; 4], [8.0, 16.0], 1.0, Some([80.0, 16.0, 8.0, 16.0]));
        assert_eq!((o.cursor_prev[0], o.cursor[0], o.cursor_at), (8.0, 80.0, 2.0));
        o.place([0.0; 4], [8.0, 16.0], 1.0, None);
        assert_eq!(o.cursor, [80.0, 16.0, 0.0, 0.0]);
    }

    fn pal() -> Palette {
        crate::config::resolve_with(&Default::default(), Config::default()).style.palette
    }

    /// WARP: anda en cualquier PC y no le toca la placa de video al usuario.
    fn warp() -> ID3D11Device {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::*;
        let mut d = None;
        unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut d), None, None) }.unwrap();
        d.unwrap()
    }

    /// Un diseño que es solo un overlay, en una carpeta propia.
    fn folder(tag: &str, overlay: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-overlay-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(design::FILE), format!(r#"{{"name": "x", "overlay": {overlay}}}"#)).unwrap();
        std::fs::write(d.join("a.hlsl"), "float4 overlay(float2 px) { return term(px) * 0.5; }").unwrap();
        d
    }

    /// Lo de leer o compilar el diseño se prueba unas pocas veces; lo de la placa de video, siempre,
    /// cada vez mas espaciado.
    #[test]
    fn how_often_it_tries_again() {
        let mut o = Overlay { clock: Some(0.0), ..Default::default() };
        let bad = Fail { msg: "a.hlsl: error".into(), gpu: false };
        for n in 1..=LOAD_TRIES {
            o.failed(bad.clone());
            assert_eq!(o.retry.as_ref().map(|r| (r.tries, r.at)), Some((n, Some(backoff(n - 1)))));
        }
        o.failed(bad);
        assert_eq!(o.retry.as_ref().unwrap().at, None);
        o.retry = None;
        for _ in 0..20 {
            o.failed(Fail { msg: "Overlay: out of memory".into(), gpu: true });
        }
        assert_eq!(o.retry.as_ref().unwrap().at, Some(RETRY_MAX));
    }

    /// Una pestaña a la que le falto el overlay (la placa sin memoria con un juego abierto) lo vuelve
    /// a pedir cuando toca, sin que cambie nada del diseño, y al llegar se pone.
    #[test]
    fn a_missing_overlay_comes_back() {
        let dir = folder("retry", r#"{"shader": "a.hlsl"}"#);
        let (dev, pal) = (warp(), pal());
        let pick = Pick { dir: dir.clone(), mode: String::new() };
        let mut o = Overlay { clock: Some(10.0), ..Default::default() };
        o.key = Some(Key::of(pick.clone(), &pal));
        o.retry = Some(Retry { tries: 1, at: Some(11.0), fail: Fail { msg: "Overlay: out of memory".into(), gpu: true } });
        // Todavia no toca.
        assert_eq!(o.sync(&dev, Some(pick.clone()), &pal, || {}), None);
        assert!(!o.loading() && !o.active());
        o.clock = Some(11.0);
        assert_eq!(o.sync(&dev, Some(pick.clone()), &pal, || {}), None);
        assert!(o.loading());
        let t0 = Instant::now();
        let r = loop {
            if let Some(r) = o.sync(&dev, Some(pick.clone()), &pal, || {}) {
                break r;
            }
            assert!(t0.elapsed() < Duration::from_secs(60), "the overlay never arrived");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(r, Ok(()));
        assert!(o.active() && o.retry.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Uno que pide pausa sin el foco y llego tarde sigue hasta aparecer entero: antes quedaba quieto en
    /// el primer cuadro de la mezcla (la terminal sola, sin el dibujo) hasta que algo dibujara.
    #[test]
    fn fades_in_even_when_paused() {
        let dir = folder("pause", r#"{"shader": "a.hlsl", "unfocused": "pause"}"#);
        let (dev, pal) = (warp(), pal());
        let (d, _) = Design::load_mode(&dir, &pal, "").unwrap();
        let built = build(&d).unwrap();
        let mut o = Overlay { clock: Some(0.0), focused: false, ..Default::default() };
        // Se vio sin el dibujo (`target` sin overlay) y llega un segundo despues.
        o.key = Some(Key::of(Pick { dir: dir.clone(), mode: String::new() }, &pal));
        assert!(unsafe { o.target(&dev, 8, 8) }.is_none());
        o.clock = Some(1.0);
        o.install(&dev, &built, &pal).unwrap();
        assert!(o.gpu.as_ref().unwrap().fade.is_some());
        assert!(o.due().is_some());
        // Ya aparecido, la pausa vale.
        o.gpu.as_mut().unwrap().fade = None;
        assert!(o.due().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
