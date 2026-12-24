//! Shaders sobre la terminal entera, siempre andando (una mascota, lluvia, un CRT): el `overlay` de
//! un diseño (design.rs, docs/etherm-designs.md).
//!
//! La terminal se dibuja en una textura y cada shader (`float4 overlay(float2 px)`) la lee y escribe
//! la pantalla; la barra, settings y la paleta van encima. `update`, si esta, corre una vez por cuadro
//! antes y deja lo suyo en `State`.
//!
//! Cada pestaña tiene dos (`Which`): el del diseño del cover (`[cover] overlay`, el que dibuja su arte
//! sobre las celdas marca) y el vivo (`[live] overlay`), encima de toda la terminal todo el tiempo. El
//! del cover va primero y el vivo lee lo que dejo (`keep`); cada uno con su `State`, sus imagenes, su
//! `Time` y sus cuadros por segundo (`step`), y los dos con las mismas teclas, mouse, cursor y shell.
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
use super::people;
use super::shader_cache::Ctx;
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

/// El diseño cuyo overlay va con esta config como el del cover (`[cover] overlay`). Err: no existe.
/// El modo de render (`[cover] render`) es el del diseño del cover: otro diseño puesto como overlay
/// solo toma el que recuerda para el (`[cover.render_by_design]`), si no, su modo de fabrica.
pub fn chosen(cfg: &Config) -> std::result::Result<Option<Pick>, String> {
    let name = match &cfg.cover.overlay {
        Auto::Preset if super::fetch::chosen(cfg) == cs::Preset::Design => cfg.cover.design.trim(),
        Auto::Preset => return Ok(None),
        Auto::Set(s) => s.trim(),
    };
    if matches!(name, "" | "off" | "none") {
        return Ok(None);
    }
    if matches!(cfg.cover.overlay, Auto::Set(_)) && !with_cover(cfg) {
        legacy_note(name);
    }
    let mode = if with_cover(cfg) { design::mode_for(cfg, name) } else { design::own_mode(cfg, name) };
    match design::find(name) {
        Some(dir) => Ok(Some(Pick { dir, mode })),
        None if matches!(cfg.cover.overlay, Auto::Preset) => Ok(None),
        None => Err(format!("Overlay: no design {name:?}.")),
    }
}

/// `[cover] overlay` con otro diseño sigue andando como siempre, pero reemplaza el arte del cover:
/// al registro (events.rs) que `[live] overlay` lo pone encima sin sacarlo. Una vez por proceso por
/// diseño; no se cambia la config sola (Settings ofrece "Move to Live overlay").
fn legacy_note(name: &str) {
    static TOLD: Mutex<String> = Mutex::new(String::new());
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if *told != name {
        crate::events::note(&format!("config: [cover] overlay = {name:?} replaces the cover design's art; [live] overlay = {name:?} draws it on top and keeps the art (Settings > Cover > Move to Live overlay)"));
        *told = name.to_string();
    }
}

/// El overlay vivo (`[live] overlay`): va encima de toda la terminal todo el tiempo, con cualquier
/// cover y sin cover, en el modo de fabrica de su diseño (los modos de render son del cover). Si es
/// el mismo diseño que el overlay del cover, no va dos veces. Err: no existe.
pub fn live(cfg: &Config) -> std::result::Result<Option<Pick>, String> {
    let name = cfg.live.overlay.trim();
    if matches!(name, "" | "off" | "none") {
        return Ok(None);
    }
    let dir = design::find(name).ok_or_else(|| format!("Live overlay: no design {name:?}."))?;
    if chosen(cfg).ok().flatten().is_some_and(|p| p.dir == dir) {
        return Ok(None);
    }
    Ok(Some(Pick { dir, mode: String::new() }))
}

/// Cuantas veces cada diseño estaba puesto cuando lo que dibuja Etherm colgo la placa de video.
static HUNG: Mutex<Vec<(PathBuf, u32)>> = Mutex::new(Vec::new());
/// Con estas no se vuelve a poner hasta abrir Etherm de nuevo: cada vez congela la pantalla unos
/// segundos.
const HUNG_MAX: u32 = 2;

fn hung(dir: &std::path::Path) {
    let mut h = HUNG.lock().unwrap_or_else(|e| e.into_inner());
    match h.iter_mut().find(|x| x.0 == dir) {
        Some(x) => x.1 += 1,
        None => h.push((dir.to_path_buf(), 1)),
    }
}

/// `pick`, salvo que ya haya colgado la placa de video `HUNG_MAX` veces.
pub fn allowed(pick: Option<Pick>) -> std::result::Result<Option<Pick>, String> {
    let bad = |p: &Pick| HUNG.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|x| x.0 == p.dir && x.1 >= HUNG_MAX);
    match pick {
        Some(p) if bad(&p) => {
            let name = p.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Err(format!("The animation of {name:?} is off: it made the graphics driver restart."))
        }
        p => Ok(p),
    }
}

/// Lo que piden los dos (el del cover y el vivo), para empezar a prepararlo al arrancar (`prewarm`).
pub fn wanted(cfg: &Config) -> Vec<Pick> {
    [chosen(cfg), live(cfg)].into_iter().filter_map(|p| p.ok().flatten()).collect()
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

/// El `main` del shader de pantalla de una capa (warm.rs compila lo mismo, para la misma clave).
pub(crate) const MAIN: &str = "float4 etherm_main(float4 p : SV_Position) : SV_Target { return overlay(p.xy); }";

/// El shader de pantalla y el de `update`, a la vez (sin cache, cada uno tarda segundos).
pub fn compile(l: &OverlayLayer) -> std::result::Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let ctx = Ctx::current();
    std::thread::scope(|s| {
        let cs = l.code.has("update").then(|| s.spawn(|| ctx.clone().run(|| l.code.compile("update", "cs_5_0", ""))));
        let ps = l.code.compile("etherm_main", "ps_5_0", MAIN)?;
        let cs = match cs {
            Some(h) => Some(h.join().map_err(|_| "update: the compiler stopped".to_string())??),
            None => None,
        };
        Ok((ps, cs))
    })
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
    let ctx = Ctx::current();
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
                let ctx = ctx.clone();
                (s.spawn(move || ctx.run(|| compile(layer))), imgs)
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
    people: bool,
    active: u16,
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
                people: b.layer.people,
                active: b.layer.active,
            })
        })
        .collect()
}

/// Lo de un diseño en un dispositivo; `ready` None: un hilo lo esta armando.
struct Entry {
    dev: usize,
    key: Key,
    ready: Option<Ready>,
    /// Las pestañas que lo esperan (`Overlay::start`); None: alguien que lo quiere si o si (`prewarm`).
    /// Si ya no lo quiere ninguna (settings paso a otro diseño), shader_cache.rs no lo compila o lo
    /// compila despacio.
    wants: Option<Vec<Want>>,
}

/// Una pestaña que espera un overlay: su `Slot`, que tiene ella y el hilo que lo lee. Si queda solo el
/// del hilo, la pestaña ya pidio otro.
type Want = std::sync::Weak<SlotIn>;

fn alive(w: &Want) -> bool {
    w.strong_count() > 1
}

/// Si alguna pestaña todavia espera lo que esta armando un hilo.
fn awaited(id: usize, key: &Key) -> bool {
    let c = cache().0.lock().unwrap_or_else(|e| e.into_inner());
    match c.iter().find(|e| e.dev == id && e.key == *key && e.ready.is_none()) {
        Some(Entry { wants: Some(w), .. }) => w.iter().any(alive),
        _ => true,
    }
}

/// Cuantos quedan guardados sin que nadie los use (las imagenes de uno grande pesan cientos de MB en
/// la placa): el del cover, el vivo y uno mas. Los que usa algun panel viven igual en ese panel.
const KEEP: usize = 3;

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
/// `want`: la pestaña que lo pide (None: `prewarm`).
fn obtain(dev: &ID3D11Device, key: &Key, want: Option<Want>) -> std::result::Result<Ready, Fail> {
    let id = dev_id(dev);
    let (lock, cv) = cache();
    {
        let mut c = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut joined = false;
        loop {
            let Some(i) = c.iter().position(|e| e.dev == id && e.key == *key) else { break };
            if let Some(r) = c[i].ready.clone() {
                // El mas nuevo al final (ver la poda de abajo).
                let e = c.remove(i);
                c.push(e);
                return Ok(r);
            }
            if !std::mem::replace(&mut joined, true) {
                // Lo arma otro hilo: que sepa que esta tambien lo quiere.
                match (&mut c[i].wants, &want) {
                    (Some(v), Some(w)) => v.push(w.clone()),
                    (wants, _) => *wants = None,
                }
            }
            c = cv.wait(c).unwrap_or_else(|e| e.into_inner());
        }
        c.push(Entry { dev: id, key: key.clone(), ready: None, wants: want.map(|w| vec![w]) });
    }
    crate::trace::mark("overlay-load");
    let k = key.clone();
    let ctx = Ctx::wanted(move || awaited(id, &k));
    let r = ctx.run(|| load(key)).map_err(|msg| Fail { msg, gpu: false }).and_then(|b| {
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

/// Deja listos en otros hilos los overlays de `picks` (el del cover y el vivo) en este dispositivo,
/// antes de que los pida una pestaña: al arrancar el host de embed (o la ventana), la primera pestaña
/// los pone en su primer cuadro.
pub fn prewarm(dev: &ID3D11Device, picks: Vec<Pick>, pal: Palette) {
    // Y despues, de fondo, los demas diseños (warm.rs), para que ninguno tarde la primera vez.
    super::warm::kick(picks.clone(), pal.clone(), false);
    for pick in picks {
        let (dev, pal) = (Dev(dev.clone()), pal.clone());
        let _ = std::thread::Builder::new().name("overlay-prewarm".into()).spawn(move || {
            unsafe {
                use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let key = Key::of(pick, &pal);
            if let Err(f) = obtain(dev.get(), &key, None) {
                crate::events::note(&format!("overlay {}: prewarm failed: {}", key.name(), f.msg));
            }
        });
    }
}

type SlotIn = Mutex<Option<std::result::Result<Ready, Fail>>>;
type Slot = Arc<SlotIn>;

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
    people: bool,
    active: u16,
}

struct Target {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

/// Lo de un diseño puesto en la placa de video.
struct Gpu {
    passes: Vec<Pass>,
    consts: ID3D11Buffer,
    /// Lineal y sin repetir, para los que promedian (render.hlsl).
    sampler: Option<ID3D11SamplerState>,
    globals: Globals,
    /// Llego tarde: desde cuando aparece de a poco (`FADE`), y la mezcla que lo hace.
    fade: Option<f64>,
    blend: Option<ID3D11BlendState>,
    /// Cuando se puso (el 0 de `Time`) y en que vuelta de `shader_time` va.
    start: f64,
    lap: u64,
}

/// Cual de los dos overlays de la pestaña: el del diseño del cover (`[cover] overlay`) o el vivo
/// (`[live] overlay`), que va encima de toda la terminal todo el tiempo. Se dibujan en ese orden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Cover = 0,
    Live = 1,
}

impl Which {
    pub const ALL: [Which; 2] = [Which::Cover, Which::Live];

    /// Como se lo nombra en el registro (events.rs).
    fn tag(self) -> &'static str {
        match self {
            Which::Cover => "overlay",
            Which::Live => "live overlay",
        }
    }
}

/// Un overlay de la pestaña: que diseño, si se esta leyendo, lo puesto y su reloj. Cada uno tiene su
/// `State`, sus imagenes, sus cuadros por segundo y su `Time`; lo que pasa en la terminal (teclas,
/// mouse, cursor, shell, sonido, foco) es lo mismo para los dos (`Overlay`).
#[derive(Default)]
struct Lane {
    key: Option<Key>,
    loading: Option<Slot>,
    gpu: Option<Gpu>,
    /// El de `key` no se pudo poner: se vuelve a probar (`sync`) mientras falte.
    retry: Option<Retry>,
    /// Desde cuando se dibuja la terminal sin el overlay que se pidio (se esta leyendo, o no anda).
    plain: Option<f64>,
    /// Ya se le dijo que diseño va (aunque sea ninguno).
    synced: bool,
    /// Cuando corrio por ultima vez con su reloj andando, y cuantos cuadros lleva.
    last: f64,
    frame: u32,
    /// La grilla que ve: la del cover, corrida como el cover centrado (`Renderer::place_over`).
    grid: [f32; 4],
}

impl Lane {
    /// Cuanto falta para su proximo cuadro (negativo: ya toca) y cada cuanto le toca. None: no hay
    /// nada puesto, o esta en pausa sin el foco.
    /// `lively`: pasa algo que se mira de cerca (`Overlay::lively`): los cuadros de `active`. `rest`:
    /// los que dibujan gente se quedan quietos (`Overlay::rests`).
    fn wait(&self, now: f64, focused: bool, lively: bool, rest: bool) -> Option<(f64, f64)> {
        let g = self.gpu.as_ref()?;
        // Mientras aparece (`FADE`) sigue aunque pida pausa sin el foco: si no, quedaba quieto en el
        // primer cuadro de la mezcla, la terminal sola sin el dibujo.
        let fps = g.passes.iter().filter(|p| g.fade.is_some() || ((focused || !p.pause) && !(rest && p.people))).map(|p| if lively { p.fps.max(p.active) } else { p.fps }).max()?;
        // Mientras aparece, a 60 cuadros aunque el shader pida menos.
        let fps = if g.fade.is_some() { fps.max(60) } else { fps };
        let every = 1.0 / fps.max(1) as f64;
        Some((self.last + every - now, every))
    }
}

/// Un cuadro que no le toca a un overlay igual lo corre si le falta menos que esta parte de su
/// periodo: con dos a ritmos distintos (30 y 24) la pestaña se dibuja al ritmo del mas rapido y no a
/// la suma de los dos.
const EARLY: f64 = 0.4;

/// Como corre un overlay en un cuadro.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Con su reloj andando: `Time`, `Delta`, `update`.
    Run,
    /// Lo de abajo cambio pero a el no le toca (otro ritmo, o en pausa sin el foco): el mismo `Time`
    /// que la vez anterior, `Delta` 0 y sin `update`, sobre lo nuevo de abajo.
    Hold,
    /// Nada que hacer: lo que dejo la vez anterior (`Overlay::kept`) sigue valiendo.
    Skip,
}

/// Que hace en este cuadro uno de los overlays puestos. `fresh`: se dibujo la terminal de nuevo;
/// `due`: le toca a el; `below`: el de abajo corrio; `last`: es el de arriba (escribe la pantalla, no
/// se puede saltear); `kept`: lo que dejo la vez anterior esta.
fn step(fresh: bool, due: bool, below: bool, last: bool, kept: bool) -> Step {
    if fresh || due {
        Step::Run
    } else if below {
        Step::Hold
    } else if last || !kept {
        // Sin que nada cambie (un cuadro que llego antes de tiempo): como siempre.
        Step::Run
    } else {
        Step::Skip
    }
}

/// Lo que pasa en la terminal, en segundos del reloj de los overlays, y los dos overlays de la
/// pestaña (`Which`).
pub struct Overlay {
    lanes: [Lane; 2],
    /// La terminal (`targets[0]`), las del medio entre una capa y otra (`mids`) y, con los dos
    /// overlays puestos, la que deja el del cover para el vivo (`keep`).
    targets: Vec<Target>,
    size: (u32, u32),
    mids: usize,
    keep: Option<usize>,
    /// `targets[0]` tiene la terminal dibujada.
    fresh: bool,
    /// La terminal se dibujo de nuevo desde el ultimo `run`.
    changed: bool,
    /// `keep` tiene lo del ultimo cuadro del overlay del cover.
    kept: bool,
    born: Instant,
    /// Un reloj a mano (`--check-design`).
    pub clock: Option<f64>,
    /// Con el reloj a mano, cuanta gente inventada hay (people.rs).
    pub crowd: usize,
    cell: [f32; 2],
    scale: f32,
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
    /// Ahorro de bateria o escritorio remoto (`os::resting`).
    pub resting: bool,
    /// El overlay del cover es el del diseño del cover (`with_cover`): el que dibuja su arte sobre las
    /// celdas marca. Con otro (o ninguno) las marcas no se pintan (`draws_art`).
    pub art: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            lanes: Default::default(),
            targets: Vec::new(),
            size: (0, 0),
            mids: 0,
            keep: None,
            fresh: false,
            changed: false,
            kept: false,
            born: Instant::now(),
            clock: None,
            crowd: 1,
            cell: [0.0; 2],
            scale: 1.0,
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
            resting: false,
            art: false,
        }
    }
}

impl Overlay {
    fn now(&self) -> f64 {
        self.clock.unwrap_or_else(|| self.born.elapsed().as_secs_f64())
    }

    /// Pasa algo que se mira de cerca: el mouse se mueve encima, o alguien llego o se fue.
    fn lively(&self, now: f64) -> bool {
        now - self.mouse_at < 1.5 || people::news()
    }

    /// Con el overlay `i` no hace falta moverse: se ahorra bateria, se mira por escritorio remoto, o es
    /// el arte del cover y el cover no esta en pantalla.
    fn rests(&self, i: usize) -> bool {
        self.clock.is_none() && (self.resting || (i == Which::Cover as usize && self.cover.mine && !self.cover.place.on))
    }

    /// Corre un comando.
    pub fn busy(&self) -> bool {
        self.busy
    }

    fn lane(&mut self, w: Which) -> &mut Lane {
        &mut self.lanes[w as usize]
    }

    /// Lo que se estaba dibujando colgo la placa de video: queda anotado en los que estaban puestos.
    pub fn blame(&self) {
        for k in self.lanes.iter().filter(|l| l.gpu.is_some()).filter_map(|l| l.key.as_ref()) {
            crate::events::note(&format!("overlay {}: was on when the graphics device hung", k.name()));
            hung(&k.dir);
        }
    }

    /// Hay alguno puesto.
    pub fn active(&self) -> bool {
        self.lanes.iter().any(|l| l.gpu.is_some())
    }

    /// El overlay `w` esta puesto y dibujando.
    pub fn shows(&self, w: Which) -> bool {
        self.lanes[w as usize].gpu.is_some()
    }

    /// El arte del cover se esta dibujando: su overlay es el del diseño y esta puesto. Si no (otro
    /// overlay en su lugar, uno que fallo o que todavia se lee), las celdas marca van en blanco
    /// (view.rs): si no, quedaba a la vista una franja de colores donde iba el dibujo.
    pub fn draws_art(&self) -> bool {
        self.art && self.shows(Which::Cover)
    }

    /// Se esta leyendo alguno de los que se pidieron (ver `embed::App::embed_reveal`).
    pub fn loading(&self) -> bool {
        self.lanes.iter().any(|l| l.loading.is_some())
    }

    /// Ya sabe que overlays van y no espera nada: un panel oculto no necesita volver a mirar.
    pub fn settled(&self) -> bool {
        self.lanes.iter().all(|l| l.synced && l.loading.is_none()) && self.lanes.iter().any(|l| l.key.is_some())
    }

    /// La ventana esta oculta: lo dibujado sin el overlay no se vio (no aparece de a poco).
    pub fn unseen(&mut self) {
        for l in &mut self.lanes {
            l.plain = None;
        }
    }

    // --- Que se muestra ---

    /// Que el overlay `w` sea el de `pick` con los colores de ahora: si cambio algo lo pone ya (si otra
    /// pestaña o `prewarm` lo dejaron listo) o lo lee y compila en un hilo, que llama a `wake` al
    /// terminar (la ventana vuelve a llamar a `sync` y lo pone). Devuelve algo cuando cambio lo que se
    /// ve: Err, que no anda (queda el de antes, salvo que sea otro diseño).
    pub fn sync(&mut self, dev: &ID3D11Device, w: Which, pick: Option<Pick>, pal: &Palette, wake: impl Fn() + Send + 'static) -> Option<std::result::Result<(), String>> {
        self.lane(w).synced = true;
        let Some(pick) = pick else {
            let l = self.lane(w);
            l.loading = None;
            l.plain = None;
            l.retry = None;
            let had = l.key.take();
            let shown = l.gpu.take().is_some();
            if shown {
                self.lanes_changed();
            }
            if let (true, Some(k)) = (shown, &had) {
                // Lo que ya esta en la grilla (el cover) queda sin su dibujo: que se sepa por que.
                crate::events::note(&format!("{} {}: off, the config no longer asks for it", w.tag(), k.name()));
            }
            return (shown || had.is_some()).then_some(Ok(()));
        };
        let key = Key::of(pick, pal);
        let l = self.lane(w);
        if l.key.as_ref() != Some(&key) {
            let other = l.key.as_ref().is_some_and(|k| k.dir != key.dir || k.mode != key.mode);
            if other && l.gpu.take().is_some() {
                self.lanes_changed();
            }
            let l = self.lane(w);
            l.key = Some(key.clone());
            l.retry = None;
            if let Some(r) = peek(dev, &key) {
                l.loading = None;
                return Some(self.installed(dev, w, Ok(r), pal));
            }
            self.start(dev, w, key, wake);
            return None;
        }
        let Some(slot) = l.loading.clone() else {
            // Falta porque no anduvo: otra vez cuando toque (`Retry`).
            let now = self.now();
            let l = self.lane(w);
            if l.gpu.is_none() && l.retry.as_ref().and_then(|r| r.at).is_some_and(|at| now >= at) {
                self.start(dev, w, key, wake);
            }
            return None;
        };
        let r = slot.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        self.lane(w).loading = None;
        Some(self.installed(dev, w, r, pal))
    }

    /// Lee y compila (o saca de lo guardado) el overlay de `key` en un hilo, que llama a `wake` al
    /// terminar.
    fn start(&mut self, dev: &ID3D11Device, w: Which, key: Key, wake: impl Fn() + Send + 'static) {
        let slot = Slot::default();
        self.lane(w).loading = Some(slot.clone());
        let dev = Dev(dev.clone());
        let want = Arc::downgrade(&slot);
        let spawned = std::thread::Builder::new().name("overlay".into()).spawn(move || {
            let r = obtain(dev.get(), &key, Some(want));
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            wake();
        });
        if let Err(e) = spawned {
            // Sin hilo no llega nunca: se prueba de nuevo despues.
            self.lane(w).loading = None;
            self.failed(w, Fail { msg: format!("Overlay: {e}"), gpu: true });
        }
    }

    /// Pone lo que llego o anota que fallo (para volver a probar), y lo cuenta en events.rs.
    fn installed(&mut self, dev: &ID3D11Device, w: Which, r: std::result::Result<Ready, Fail>, pal: &Palette) -> std::result::Result<(), String> {
        match r.and_then(|b| self.install_ready(dev, w, &b, pal).map_err(|e| Fail::gpu(dev, e))) {
            Ok(()) => {
                let l = self.lane(w);
                if let (Some(p), Some(k)) = (l.retry.take(), &l.key) {
                    crate::events::note(&format!("{} {}: on after {} failed tries", w.tag(), k.name(), p.tries));
                }
                Ok(())
            }
            Err(f) => Err(self.failed(w, f)),
        }
    }

    /// Otro intento que fallo: cuando se prueba de nuevo. Devuelve el error, para el aviso.
    fn failed(&mut self, w: Which, fail: Fail) -> String {
        let now = self.now();
        let l = self.lane(w);
        let tries = l.retry.as_ref().map_or(0, |r| r.tries) + 1;
        let at = (fail.gpu || tries <= LOAD_TRIES).then(|| now + backoff(tries - 1));
        // Al registro la primera vez y cuando cambia lo que dice (no cada intento).
        if l.retry.as_ref().is_none_or(|r| r.fail != fail) || at.is_none() {
            let name = l.key.as_ref().map(Key::name).unwrap_or_default();
            let next = match at {
                Some(_) => format!("tries again in {} s", backoff(tries - 1)),
                None => "not again until its files change".into(),
            };
            crate::events::note(&format!("{} {name}: failed (try {tries}, {next}): {}", w.tag(), fail.msg));
        }
        let msg = fail.msg.clone();
        l.retry = Some(Retry { tries, at, fail });
        msg
    }

    /// Pone estos shaders como el overlay `w` (ninguno: no hay). `--check-design`, sin cache.
    pub fn install(&mut self, dev: &ID3D11Device, w: Which, built: &[Built], pal: &Palette) -> Result<()> {
        let ready = Arc::new(unsafe { upload(dev, built)? });
        self.install_ready(dev, w, &ready, pal)
    }

    fn install_ready(&mut self, dev: &ID3D11Device, w: Which, ready: &Ready, pal: &Palette) -> Result<()> {
        let had = self.lane(w).gpu.take().is_some();
        if ready.is_empty() {
            self.lane(w).plain = None;
            if had {
                self.lanes_changed();
            }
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
                people: r.people,
                active: r.active,
            });
        }
        let mut globals = Globals::new(pal);
        globals.seed = (self.born.elapsed().subsec_nanos() ^ std::process::id() ^ ((w as u32) << 16)) as f32 % 1000.0 / 1000.0;
        (globals.cell, globals.scale) = (self.cell, self.scale);
        let now = self.now();
        let l = self.lane(w);
        globals.grid = l.grid;
        // La pestaña ya se vio sin el dibujo: aparece de a poco en vez de saltar.
        let fade = l.plain.take().filter(|t| now - t > LATE).map(|_| now);
        crate::trace::mark(if fade.is_some() { "overlay-installed-late" } else { "overlay-installed" });
        let blend = if fade.is_some() { unsafe { fade_blend(dev) } } else { None };
        let sampler = unsafe { linear(dev) };
        l.gpu = Some(Gpu { passes, consts: unsafe { fx::constants(dev)? }, sampler, globals, fade, blend, start: now, lap: 0 });
        l.frame = 0;
        l.last = now;
        self.lanes_changed();
        Ok(())
    }

    /// Se puso o se saco un overlay: lo guardado del de abajo ya no vale (y cambian las texturas que
    /// hacen falta, ver `ready`), y puede cambiar si alguno escucha lo que suena.
    fn lanes_changed(&mut self) {
        self.kept = false;
        let hears = self.lanes.iter().filter_map(|l| l.gpu.as_ref()).any(|g| g.passes.iter().any(|p| p.audio));
        if !hears || self.clock.is_some() {
            self.tap = None;
        } else if self.tap.is_none() {
            self.tap = Some(audio::tap());
        }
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

    /// Donde quedo la grilla y el cursor (None: no se ve; queda donde estaba, sin tamaño). `grids`:
    /// la que ve cada overlay (`Which`); la del cover empieza donde quedo su columna 1.
    pub fn place(&mut self, grids: [[f32; 4]; 2], cell: [f32; 2], scale: f32, cursor: Option<[f32; 4]>) {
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
        (self.cell, self.scale) = (cell, scale);
        for (l, grid) in self.lanes.iter_mut().zip(grids) {
            l.grid = grid;
            if let Some(g) = &mut l.gpu {
                (g.globals.grid, g.globals.cell, g.globals.scale) = (grid, cell, scale);
            }
        }
    }

    /// Donde quedo el cover (lo calcula la pestaña una vez por cambio de la grilla, place.rs). Lo
    /// guarda aca y no en los globales: un overlay que se pone entre un cuadro entero y otro lo ve igual.
    pub fn place_cover(&mut self, s: super::place::Shown) {
        self.cover = s;
    }

    /// En cuanto toca el proximo cuadro: el primero que le toque a alguno. None: no hay overlay, o
    /// estan en pausa.
    pub fn due(&self) -> Option<Duration> {
        let now = self.now();
        let lively = self.lively(now);
        let left = self.lanes.iter().enumerate().filter_map(|(i, l)| l.wait(now, self.focused, lively, self.rests(i))).map(|w| w.0).min_by(f64::total_cmp)?;
        if self.hidden {
            return Some(Duration::from_millis(500));
        }
        Some(Duration::from_secs_f64(left.clamp(0.001, 1.0)))
    }

    // --- Dibujar ---

    /// Las texturas del medio que hacen falta, y si hace falta `keep` (los dos puestos).
    fn layout(&self) -> (usize, bool) {
        let on: Vec<&Gpu> = self.lanes.iter().filter_map(|l| l.gpu.as_ref()).collect();
        let mids = on.iter().map(|g| (g.passes.len() - 1).min(2)).max().unwrap_or(0);
        (mids, on.len() > 1)
    }

    /// Donde dibujar la terminal para que los overlays la lean. None: directo a la pantalla.
    pub unsafe fn target(&mut self, dev: &ID3D11Device, w: u32, h: u32) -> Option<ID3D11RenderTargetView> {
        let now = self.now();
        // Uno que se pidio y todavia no esta: se esta viendo sin el.
        for l in &mut self.lanes {
            if l.gpu.is_none() && l.key.is_some() && l.plain.is_none() {
                l.plain = Some(now);
            }
        }
        if !self.active() {
            return None;
        }
        let (mids, keep) = self.layout();
        let want = 1 + mids + keep as usize;
        if self.size != (w, h) || self.targets.len() != want || self.mids != mids || self.keep.is_some() != keep {
            self.targets.clear();
            self.size = (w, h);
            self.kept = false;
            for _ in 0..want {
                match target(dev, w.max(1), h.max(1)) {
                    Ok(t) => self.targets.push(t),
                    Err(e) => {
                        // Sin memoria de video (un juego abierto): la terminal sola, y se vuelve a
                        // probar en un rato (`sync`).
                        self.targets.clear();
                        for which in Which::ALL {
                            if self.lane(which).gpu.take().is_some() {
                                self.failed(which, Fail::gpu(dev, e.clone()));
                            }
                        }
                        self.lanes_changed();
                        return None;
                    }
                }
            }
            (self.mids, self.keep) = (mids, keep.then_some(1 + mids));
        }
        self.fresh = true;
        self.changed = true;
        Some(self.targets[0].rtv.clone())
    }

    /// La terminal de `target` sigue valiendo para ese tamaño y para los overlays que hay.
    pub fn ready(&self, w: u32, h: u32) -> bool {
        let (mids, keep) = self.layout();
        self.active() && self.fresh && self.size == (w, h) && self.mids == mids && self.keep.is_some() == keep && self.targets.len() == 1 + mids + keep as usize
    }

    /// Un cuadro: los overlays, de la terminal a `back` (que queda puesto como destino). El del cover
    /// primero y el vivo encima, leyendo lo que dejo el otro; cada uno a su ritmo (`step`).
    pub unsafe fn run(&mut self, ctx: &ID3D11DeviceContext, vs: &ID3D11VertexShader, back: &ID3D11RenderTargetView) {
        if !self.ready(self.size.0, self.size.1) {
            return;
        }
        let now = self.now();
        let fresh = std::mem::take(&mut self.changed);
        let hears = self.lanes.iter().filter_map(|l| l.gpu.as_ref()).any(|g| g.passes.iter().any(|p| p.audio));
        let heard = match (&self.tap, hears) {
            (_, false) => None,
            (Some(t), true) => Some(*self.ear.listen(t, now)),
            (None, true) => Some(*self.ear.pretend(now)),
        };
        let folk = self.lanes.iter().filter_map(|l| l.gpu.as_ref()).any(|g| g.passes.iter().any(|p| p.people)).then(|| match self.clock {
            Some(t) => people::pretend(self.crowd, t),
            None => people::now(self.busy),
        });
        let lively = self.lively(now);
        ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        ctx.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx.IASetInputLayout(None);
        let on: Vec<usize> = (0..self.lanes.len()).filter(|&i| self.lanes[i].gpu.is_some()).collect();
        let mut below = false;
        for (n, &i) in on.iter().enumerate() {
            let last = n + 1 == on.len();
            let due = self.lanes[i].wait(now, self.focused, lively, self.rests(i)).is_some_and(|(left, every)| left <= every * EARLY);
            let s = step(fresh, due, below, last, self.kept);
            if s == Step::Skip {
                continue;
            }
            below = true;
            let from = if n == 0 { 0 } else { self.keep.unwrap_or(0) };
            let to = if last { None } else { self.keep };
            self.lane_run(ctx, vs, i, s == Step::Run, now, (heard.as_ref(), folk.as_ref()), (from, to), back);
            if !last {
                self.kept = true;
            }
        }
    }

    /// Las capas del overlay `i`, de `targets[from]` a `targets[to]` (None: a `back`). `live`: con su
    /// reloj andando; si no, quieto como quedo (ver `Step::Hold`).
    #[allow(clippy::too_many_arguments)]
    unsafe fn lane_run(&mut self, ctx: &ID3D11DeviceContext, vs: &ID3D11VertexShader, i: usize, live: bool, now: f64, (heard, folk): (Option<&audio::Heard>, Option<&people::Folk>), (from, to): (usize, Option<usize>), back: &ID3D11RenderTargetView) {
        let cursor = [self.cursor, self.cursor_prev];
        let since = [(now - self.cursor_at) as f32, (now - self.key_at) as f32];
        let mouse = [self.mouse[0], self.mouse[1], (now - self.mouse_at) as f32, self.mouse_down as u32 as f32];
        let shell = [self.busy as u32 as f32, (now - self.busy_at) as f32, self.code as f32, self.done as f32];
        let focus = self.focused as u32 as f32;
        let size = [self.size.0 as f32, self.size.1 as f32];
        // El vivo nunca es el diseño del cover: su Grid no se corre con el cover centrado.
        let cover = super::place::Shown { mine: self.cover.mine && i == Which::Cover as usize, ..self.cover };
        let (targets, mids) = (&self.targets, self.mids);
        let l = &mut self.lanes[i];
        let Some(g) = &mut l.gpu else { return };
        let u = &mut g.globals;
        u.size = size;
        u.cover(&cover);
        if live {
            let (time, lap) = shader_time(now - g.start);
            if lap != g.lap {
                // Otra vuelta: el diseño empieza de nuevo (ver `shader_time`).
                g.lap = lap;
                l.frame = 0;
                for p in &g.passes {
                    ctx.ClearUnorderedAccessViewUint(&p.state.0, &[0; 4]);
                }
            }
            u.time = time;
            u.delta = (now - l.last).clamp(0.0, 0.1) as f32;
            u.frame = l.frame;
            [u.cursor, u.cursor_prev] = cursor;
            [u.cursor_time, u.key_time] = since;
            u.focus = focus;
            u.mouse = mouse;
            u.shell = shell;
            u.tell_time();
            if let (Some(h), true) = (heard, g.passes.iter().any(|p| p.audio)) {
                u.hear(h);
            }
            if let (Some(f), true) = (folk, g.passes.iter().any(|p| p.people)) {
                u.meet(f);
            }
            l.last = now;
            l.frame = l.frame.wrapping_add(1);
        } else {
            // Quieto: el mismo `Time` y lo demas como la vez anterior.
            u.delta = 0.0;
        }

        // Llego tarde: lo de abajo y el overlay encima, cada vez mas (0 a 1 en `FADE`).
        let fade = match (g.fade, &g.blend) {
            (Some(t0), Some(b)) if now - t0 < FADE => Some((b.clone(), ((now - t0) / FADE).max(0.0) as f32)),
            _ => None,
        };
        if fade.is_none() {
            g.fade = None;
            g.blend = None;
        }
        let out = match to {
            Some(k) => &targets[k].rtv,
            None => back,
        };
        let last = g.passes.len() - 1;
        for (j, p) in g.passes.iter().enumerate() {
            u.slides = p.sizes.len() as u32;
            for (s, (w, h)) in u.image_size.iter_mut().zip(p.sizes.iter().chain(std::iter::repeat(&(0, 0)))) {
                *s = [*w as f32, *h as f32, 0.0, 0.0];
            }
            // Lo que dejo la capa anterior: lo de abajo, o una de las del medio.
            let mid = |n: usize| 1 + n % mids.max(1);
            let src = if j == 0 { from } else { mid(j - 1) };
            let dst = if j == last { out } else { &targets[mid(j)].rtv };
            let mixing = if j == last { fade.as_ref() } else { None };
            if mixing.is_some() {
                // Lo de abajo (del mismo tamaño y formato que el destino) primero.
                ctx.OMSetRenderTargets(None, None);
                let res: Option<ID3D11Resource> = match to {
                    Some(k) => targets[k].tex.cast().ok(),
                    None => back.GetResource().ok(),
                };
                if let Some(res) = res {
                    ctx.CopyResource(&res, &targets[from].tex);
                }
            }
            // Primero el destino: la textura que se lee pudo ser el destino de antes.
            ctx.OMSetRenderTargets(Some(&[Some(dst.clone())]), None);
            if let Some((b, k)) = mixing {
                ctx.OMSetBlendState(b, Some(&[*k; 4]), 0xFFFF_FFFF);
            }
            ctx.UpdateSubresource(&g.consts, 0, None, u.bytes().as_ptr() as *const _, 0, 0);
            let inputs = [Some(p.images.clone()), Some(targets[src].srv.clone())];
            // t4: la terminal sin ningun overlay (la lee la pasada de los modos de render).
            let plain = Some(targets[0].srv.clone());
            if let (Some(cs), true) = (&p.update, live) {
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
    use crate::config::schema::Value;

    /// Un diseño que cuelga la placa de video dos veces no se vuelve a poner; los demas si.
    #[test]
    fn a_design_that_hangs_the_gpu_is_turned_off() {
        let pick = |n: &str| Some(Pick { dir: PathBuf::from(format!("C:/designs/{n}")), mode: String::new() });
        let dir = PathBuf::from("C:/designs/test-heavy");
        hung(&dir);
        assert_eq!(allowed(pick("test-heavy")), Ok(pick("test-heavy")));
        hung(&dir);
        assert!(allowed(pick("test-heavy")).unwrap_err().contains("test-heavy"));
        assert_eq!(allowed(pick("test-other")), Ok(pick("test-other")));
        assert_eq!(allowed(None), Ok(None));
    }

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
        o.place([[0.0; 4]; 2], [8.0, 16.0], 1.0, Some([8.0, 16.0, 8.0, 16.0]));
        assert_eq!(o.cursor_prev, o.cursor);
        o.clock = Some(2.0);
        o.place([[0.0; 4]; 2], [8.0, 16.0], 1.0, Some([80.0, 16.0, 8.0, 16.0]));
        assert_eq!((o.cursor_prev[0], o.cursor[0], o.cursor_at), (8.0, 80.0, 2.0));
        o.place([[0.0; 4]; 2], [8.0, 16.0], 1.0, None);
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
        shader(tag, overlay, "return term(px) * 0.5;")
    }

    /// Lo mismo con otro `overlay(px)` en `a.hlsl`.
    fn shader(tag: &str, overlay: &str, body: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-overlay-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(design::FILE), format!(r#"{{"name": "x", "overlay": {overlay}, "modes": {{"big": {{"label": "Big"}}}}}}"#)).unwrap();
        std::fs::write(d.join("a.hlsl"), format!("float4 overlay(float2 px) {{ {body} }}")).unwrap();
        d
    }

    /// Lo de leer o compilar el diseño se prueba unas pocas veces; lo de la placa de video, siempre,
    /// cada vez mas espaciado.
    #[test]
    fn how_often_it_tries_again() {
        let mut o = Overlay { clock: Some(0.0), ..Default::default() };
        let bad = Fail { msg: "a.hlsl: error".into(), gpu: false };
        let c = Which::Cover;
        for n in 1..=LOAD_TRIES {
            o.failed(c, bad.clone());
            assert_eq!(o.lanes[0].retry.as_ref().map(|r| (r.tries, r.at)), Some((n, Some(backoff(n - 1)))));
        }
        o.failed(c, bad);
        assert_eq!(o.lanes[0].retry.as_ref().unwrap().at, None);
        o.lanes[0].retry = None;
        for _ in 0..20 {
            o.failed(c, Fail { msg: "Overlay: out of memory".into(), gpu: true });
        }
        assert_eq!(o.lanes[0].retry.as_ref().unwrap().at, Some(RETRY_MAX));
        // El otro overlay no se entera.
        assert!(o.lanes[1].retry.is_none());
    }

    /// Una pestaña a la que le falto el overlay (la placa sin memoria con un juego abierto) lo vuelve
    /// a pedir cuando toca, sin que cambie nada del diseño, y al llegar se pone.
    #[test]
    fn a_missing_overlay_comes_back() {
        let dir = folder("retry", r#"{"shader": "a.hlsl"}"#);
        let (dev, pal) = (warp(), pal());
        let pick = Pick { dir: dir.clone(), mode: String::new() };
        let mut o = Overlay { clock: Some(10.0), ..Default::default() };
        let w = Which::Live;
        o.lanes[1].key = Some(Key::of(pick.clone(), &pal));
        o.lanes[1].retry = Some(Retry { tries: 1, at: Some(11.0), fail: Fail { msg: "Overlay: out of memory".into(), gpu: true } });
        // Todavia no toca.
        assert_eq!(o.sync(&dev, w, Some(pick.clone()), &pal, || {}), None);
        assert!(!o.loading() && !o.active());
        o.clock = Some(11.0);
        assert_eq!(o.sync(&dev, w, Some(pick.clone()), &pal, || {}), None);
        assert!(o.loading());
        let t0 = Instant::now();
        let r = loop {
            if let Some(r) = o.sync(&dev, w, Some(pick.clone()), &pal, || {}) {
                break r;
            }
            assert!(t0.elapsed() < Duration::from_secs(60), "the overlay never arrived");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(r, Ok(()));
        assert!(o.shows(w) && !o.shows(Which::Cover) && o.lanes[1].retry.is_none());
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
        o.lanes[0].key = Some(Key::of(Pick { dir: dir.clone(), mode: String::new() }, &pal));
        assert!(unsafe { o.target(&dev, 8, 8) }.is_none());
        o.clock = Some(1.0);
        o.install(&dev, Which::Cover, &built, &pal).unwrap();
        assert!(o.lanes[0].gpu.as_ref().unwrap().fade.is_some());
        assert!(o.due().is_some());
        // Ya aparecido, la pausa vale.
        o.lanes[0].gpu.as_mut().unwrap().fade = None;
        assert!(o.due().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un cover con gente se queda quieto con ahorro de bateria, por escritorio remoto y con el cover fuera de la
    /// pantalla; un overlay sin gente sigue como siempre. Con el mouse encima, va a `active`.
    #[test]
    fn people_rest_when_nobody_can_enjoy_it() {
        let (dev, pal) = (warp(), pal());
        for (json, people) in [(r#"{"shader": "a.hlsl", "people": true, "fps": 10, "active": 40}"#, true), (r#"{"shader": "a.hlsl", "fps": 10}"#, false)] {
            let dir = folder(if people { "people" } else { "no-people" }, json);
            let (d, _) = Design::load_mode(&dir, &pal, "").unwrap();
            let mut o = Overlay::default();
            o.install(&dev, Which::Cover, &build(&d).unwrap(), &pal).unwrap();
            o.lanes[0].gpu.as_mut().unwrap().fade = None;
            assert!(o.due().is_some());
            o.resting = true;
            assert_eq!(o.due().is_none(), people);
            o.resting = false;
            let mut seen = super::super::place::Shown { mine: true, ..Default::default() };
            o.place_cover(seen);
            assert_eq!(o.due().is_none(), people, "el cover se fue hacia arriba");
            seen.place.on = true;
            o.place_cover(seen);
            assert!(o.due().is_some());
            let every = |o: &Overlay| o.lanes[0].wait(o.now(), true, o.lively(o.now()), false).unwrap().1;
            o.mouse(1, 1, None);
            assert_eq!(every(&o), if people { 1.0 / 40.0 } else { 0.1 });
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Los modos de render son del diseño del cover: uno puesto solo como overlay (o como el vivo) no
    /// toma el `[cover] render` de todos, solo el que se le eligio a el.
    #[test]
    fn render_modes_are_the_covers() {
        let dir = folder("modes", r#"{"shader": "a.hlsl"}"#);
        let name = dir.to_string_lossy().into_owned();
        let mut c = cfg(cs::Preset::Design, "some-cover", Auto::Set(name.clone()));
        c.cover.render = "dots".into();
        assert_eq!(chosen(&c).unwrap().unwrap().mode, "");
        c.cover.render_by_design = Value::Table(vec![(name.clone(), Value::Str("Big".into()))]);
        assert_eq!(chosen(&c).unwrap().unwrap().mode, "big");
        // El del cover si: el de todos, o el suyo.
        let mut c = cfg(cs::Preset::Design, &name, Auto::Preset);
        c.cover.render = "dots".into();
        assert_eq!(chosen(&c).unwrap().unwrap().mode, "dots");
        // El vivo, nunca: ni el de todos ni el que recuerda.
        let mut c = cfg(cs::Preset::Design, "some-cover", Auto::Set("off".into()));
        c.live.overlay = name.clone();
        c.cover.render = "dots".into();
        c.cover.render_by_design = Value::Table(vec![(name.clone(), Value::Str("big".into()))]);
        assert_eq!(live(&c).unwrap().unwrap(), Pick { dir: dir.clone(), mode: String::new() });
        assert_eq!(wanted(&c).len(), 1);
        // El mismo diseño que el del cover no va dos veces; uno que no existe se dice.
        let mut c = cfg(cs::Preset::Design, &name, Auto::Preset);
        c.live.overlay = name.clone();
        assert_eq!(live(&c), Ok(None));
        c.live.overlay = "no-such-design".into();
        assert!(live(&c).is_err());
        c.live.overlay = "none".into();
        assert_eq!(live(&c), Ok(None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cada overlay a su ritmo: con la terminal nueva corren los dos; si no, el que le toca, el de
    /// arriba quieto sobre lo nuevo de abajo, y el de abajo no se vuelve a dibujar si no le toca.
    #[test]
    fn each_at_its_own_pace() {
        // (fresh, due, below, last, kept)
        assert_eq!(step(true, false, false, false, true), Step::Run);
        assert_eq!(step(false, true, false, false, true), Step::Run);
        assert_eq!(step(false, false, false, false, true), Step::Skip);
        assert_eq!(step(false, false, false, false, false), Step::Run);
        assert_eq!(step(false, false, true, true, true), Step::Hold);
        assert_eq!(step(false, false, false, true, true), Step::Run);
    }

    /// Los dos puestos: el del cover dibuja sobre la terminal y el vivo encima de lo que dejo el otro;
    /// el proximo cuadro es el del mas rapido.
    #[test]
    fn the_live_one_goes_on_top() {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::*;
        let (mut dev, mut ctx) = (None, None);
        unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)) }.unwrap();
        let (dev, ctx): (ID3D11Device, ID3D11DeviceContext) = (dev.unwrap(), ctx.unwrap());
        let pal = pal();
        // Abajo: rojo entero. Arriba: el rojo de lo de abajo y verde: amarillo si va en ese orden.
        let a = shader("lane-a", r#"{"shader": "a.hlsl", "fps": 20}"#, "return float4(1, 0, 0, 1);");
        let b = shader("lane-b", r#"{"shader": "a.hlsl", "fps": 50}"#, "float4 t = term(px); return float4(t.r, 1, 0, 1);");
        let built = |d: &PathBuf| build(&Design::load_mode(d, &pal, "").unwrap().0).unwrap();
        let mut o = Overlay { clock: Some(0.0), ..Default::default() };
        o.install(&dev, Which::Cover, &built(&a), &pal).unwrap();
        o.install(&dev, Which::Live, &built(&b), &pal).unwrap();
        assert_eq!(o.layout(), (0, true));
        // A 50 cuadros: el proximo en 20 ms, no en 50.
        assert!((o.due().unwrap().as_secs_f64() - 0.02).abs() < 0.001);
        unsafe {
            let vs = crate::render::test_vs(&dev).unwrap();
            let back = target(&dev, 8, 8).unwrap();
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: 8.0, Height: 8.0, MinDepth: 0.0, MaxDepth: 1.0 }]));
            let term = o.target(&dev, 8, 8).unwrap();
            ctx.ClearRenderTargetView(&term, &[0.0, 0.0, 0.0, 1.0]);
            assert!(o.ready(8, 8));
            o.run(&ctx, &vs, &back.rtv);
            assert_eq!(pixel(&dev, &ctx, &back.tex), 0xFFFF_FF00, "BGRA: red and green, so yellow");
            // Un cuadro que solo le toca al vivo: el de abajo no corre (su reloj queda donde estaba).
            o.clock = Some(0.02);
            o.run(&ctx, &vs, &back.rtv);
            assert_eq!((o.lanes[0].last, o.lanes[1].last), (0.0, 0.02));
            assert_eq!(pixel(&dev, &ctx, &back.tex), 0xFFFF_FF00);
            // Sacar el de abajo: hace falta otra disposicion de texturas antes de seguir.
            o.install(&dev, Which::Cover, &[], &pal).unwrap();
            assert!(!o.ready(8, 8) && o.active());
        }
        let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
    }

    /// El primer pixel de una textura.
    unsafe fn pixel(dev: &ID3D11Device, ctx: &ID3D11DeviceContext, tex: &ID3D11Texture2D) -> u32 {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut d);
        (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        let mut t = None;
        dev.CreateTexture2D(&d, None, Some(&mut t)).unwrap();
        let t = t.unwrap();
        ctx.CopyResource(&t, tex);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let px = *(m.pData as *const u32);
        ctx.Unmap(&t, 0);
        px
    }
}
