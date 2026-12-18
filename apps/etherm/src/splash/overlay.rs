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

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{Error, Result};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::audio::{self, Ear, Tap};
use super::design::{self, Design, OverlayLayer};
use super::fx::{self, Globals};
use super::media;
use super::style::Img;
use crate::config::schema::Auto;
use crate::config::sections::splash as cs;
use crate::config::{Config, Palette};

/// El diseño cuyo overlay va con esta config. Err: no existe.
pub fn chosen(cfg: &Config) -> std::result::Result<Option<PathBuf>, String> {
    let name = match &cfg.splash.overlay {
        Auto::Preset if super::fetch::chosen(cfg) == cs::Preset::Design => return Ok(design::find(&cfg.splash.design)),
        Auto::Preset => return Ok(None),
        Auto::Set(s) => s.trim(),
    };
    if matches!(name, "" | "off" | "none") {
        return Ok(None);
    }
    design::find(name).map(Some).ok_or_else(|| format!("Overlay: no design {name:?}."))
}

/// El overlay es el del diseño del splash (el suyo, `auto`, o el mismo por nombre): ve la grilla
/// corrida como el splash centrado (`Renderer::place_over`). Otro (una mascota con cualquier splash),
/// la grilla entera.
pub fn with_splash(cfg: &Config) -> bool {
    super::fetch::chosen(cfg) == cs::Preset::Design
        && match &cfg.splash.overlay {
            Auto::Preset => true,
            Auto::Set(s) => s.trim() == cfg.splash.design.trim(),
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
            let Ok((d, _)) = Design::load(&dir, &pal) else { continue };
            for layer in design::overlays(&d).0 {
                let _ = compile(&layer);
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
    // Cada capa en su hilo: lo que tarda es compilar.
    std::thread::scope(|s| {
        let hs: Vec<_> = layers
            .into_iter()
            .map(|layer| {
                s.spawn(move || {
                    media::com();
                    let (ps, cs) = compile(&layer)?;
                    let imgs = layer.files.iter().map(|f| media::open(f, (4096, 4096)).next().map(|i| i.0).ok_or_else(|| format!("{}: could not be read", f.display()))).collect::<std::result::Result<_, _>>()?;
                    Ok(Built { layer, ps, cs, imgs })
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("Overlay: the compiler stopped".into()))).collect()
    })
}

/// Lo que se esta mostrando, para saber si hay que leerlo de nuevo.
#[derive(Clone, PartialEq)]
struct Key {
    dir: PathBuf,
    stamp: u64,
    pal: Palette,
}

type Slot = Arc<Mutex<Option<std::result::Result<Vec<Built>, String>>>>;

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
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

struct Gpu {
    passes: Vec<Pass>,
    consts: ID3D11Buffer,
    globals: Globals,
    /// La terminal, y entre un shader y otro.
    targets: Vec<Target>,
    size: (u32, u32),
    /// `targets[0]` tiene la terminal dibujada.
    fresh: bool,
}

/// Lo que pasa en la terminal, en segundos del reloj del overlay.
pub struct Overlay {
    key: Option<Key>,
    loading: Option<Slot>,
    gpu: Option<Gpu>,
    born: Instant,
    /// Un reloj a mano (`--check-design`).
    pub clock: Option<f64>,
    last: f64,
    frame: u32,
    cursor: [f32; 4],
    cursor_prev: [f32; 4],
    cursor_at: f64,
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
            born: Instant::now(),
            clock: None,
            last: 0.0,
            frame: 0,
            cursor: [0.0; 4],
            cursor_prev: [0.0; 4],
            cursor_at: 0.0,
            key_at: 0.0,
            mouse: [-1.0; 2],
            mouse_at: 0.0,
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

    // --- Que se muestra ---

    /// Que el overlay sea el de `dir` con los colores de ahora: si cambio algo lo lee y compila en un
    /// hilo, y cuando esta lo pone. Devuelve algo cuando cambio lo que se ve: Err, que no anda (queda
    /// el de antes, salvo que sea otro diseño).
    pub fn sync(&mut self, dev: &ID3D11Device, dir: Option<PathBuf>, pal: &Palette) -> Option<std::result::Result<(), String>> {
        let Some(dir) = dir else {
            self.loading = None;
            self.tap = None;
            let had = self.key.take().is_some();
            return (self.gpu.take().is_some() || had).then_some(Ok(()));
        };
        let key = Key { stamp: design::stamp(&dir), dir, pal: pal.clone() };
        if self.key.as_ref() != Some(&key) {
            if self.key.as_ref().is_some_and(|k| k.dir != key.dir) {
                self.gpu = None;
                self.tap = None;
            }
            let slot = Slot::default();
            self.loading = Some(slot.clone());
            self.key = Some(key.clone());
            let _ = std::thread::Builder::new().name("overlay".into()).spawn(move || {
                let r = Design::load(&key.dir, &key.pal).map_err(|e| e.to_string()).and_then(|(d, issues)| match issues.iter().find(|i| i.error) {
                    Some(e) => Err(e.to_string()),
                    None => build(&d),
                });
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
            return None;
        }
        let r = self.loading.as_ref()?.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        self.loading = None;
        Some(r.and_then(|b| self.install(dev, &b, pal).map_err(|e| e.message())))
    }

    /// Pone estos shaders (ninguno: no hay overlay).
    pub fn install(&mut self, dev: &ID3D11Device, built: &[Built], pal: &Palette) -> Result<()> {
        self.gpu = None;
        self.tap = None;
        if built.is_empty() {
            return Ok(());
        }
        let mut passes = Vec::new();
        for b in built {
            let imgs: Vec<&Img> = b.imgs.iter().collect();
            unsafe {
                let mut ps = None;
                dev.CreatePixelShader(&b.ps, None, Some(&mut ps))?;
                let mut update = None;
                if let Some(c) = &b.cs {
                    dev.CreateComputeShader(c, None, Some(&mut update))?;
                }
                passes.push(Pass {
                    ps: ps.ok_or_else(Error::empty)?,
                    update,
                    images: fx::images(dev, &imgs)?,
                    sizes: b.imgs.iter().map(|i| (i.w, i.h)).collect(),
                    state: fx::state(dev, b.layer.state)?,
                    fps: b.layer.fps,
                    pause: b.layer.pause,
                    audio: b.layer.audio,
                });
            }
        }
        let mut globals = Globals::new(pal);
        globals.seed = (self.born.elapsed().subsec_nanos() ^ std::process::id()) as f32 % 1000.0 / 1000.0;
        self.gpu = Some(Gpu { passes, consts: unsafe { fx::constants(dev)? }, globals, targets: Vec::new(), size: (0, 0), fresh: false });
        self.frame = 0;
        self.last = self.now();
        let hears = built.iter().any(|b| b.layer.audio);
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

    /// En cuanto toca el proximo cuadro. None: no hay overlay, o esta en pausa.
    pub fn due(&self) -> Option<Duration> {
        let g = self.gpu.as_ref()?;
        let fps = g.passes.iter().filter(|p| self.focused || !p.pause).map(|p| p.fps).max()?;
        if self.hidden {
            return Some(Duration::from_millis(500));
        }
        let left = self.last + 1.0 / fps.max(1) as f64 - self.now();
        Some(Duration::from_secs_f64(left.clamp(0.001, 1.0)))
    }

    // --- Dibujar ---

    /// Donde dibujar la terminal para que el overlay la lea. None: directo a la pantalla.
    pub unsafe fn target(&mut self, dev: &ID3D11Device, w: u32, h: u32) -> Option<ID3D11RenderTargetView> {
        let g = self.gpu.as_mut()?;
        let want = 1 + (g.passes.len() - 1).min(2);
        if g.size != (w, h) || g.targets.len() != want {
            g.targets.clear();
            g.size = (w, h);
            for _ in 0..want {
                match target(dev, w.max(1), h.max(1)) {
                    Ok(t) => g.targets.push(t),
                    Err(_) => {
                        // Sin memoria de video: la terminal sola.
                        self.gpu = None;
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
        // Por dia: un f32 no llega a los milisegundos con numeros mas grandes.
        u.time = (now % 86_400.0) as f32;
        u.delta = (now - self.last).clamp(0.0, 0.1) as f32;
        u.frame = self.frame;
        u.cursor = self.cursor;
        u.cursor_prev = self.cursor_prev;
        u.cursor_time = (now - self.cursor_at) as f32;
        u.key_time = (now - self.key_at) as f32;
        u.focus = self.focused as u32 as f32;
        u.mouse = [self.mouse[0], self.mouse[1], (now - self.mouse_at) as f32, self.mouse_down as u32 as f32];
        u.shell = [self.busy as u32 as f32, (now - self.busy_at) as f32, self.code as f32, self.done as f32];
        u.tell_time();
        if let Some(t) = &self.tap {
            u.hear(self.ear.listen(t, now));
        } else if g.passes.iter().any(|p| p.audio) {
            u.hear(self.ear.pretend(now));
        }
        self.last = now;
        self.frame = self.frame.wrapping_add(1);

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
            // Primero el destino: la textura que se lee pudo ser el destino de antes.
            ctx.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            ctx.UpdateSubresource(&g.consts, 0, None, u.bytes().as_ptr() as *const _, 0, 0);
            let inputs = [Some(p.images.clone()), Some(g.targets[from].srv.clone())];
            if let Some(cs) = &p.update {
                ctx.CSSetShader(cs, None);
                ctx.CSSetConstantBuffers(0, Some(&[Some(g.consts.clone())]));
                ctx.CSSetShaderResources(0, Some(&inputs));
                ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(p.state.0.clone())), None);
                ctx.Dispatch(1, 1, 1);
                ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
                ctx.CSSetShaderResources(0, Some(&[None, None]));
            }
            ctx.VSSetShader(vs, None);
            ctx.PSSetShader(&p.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(g.consts.clone())]));
            ctx.PSSetShaderResources(0, Some(&[inputs[0].clone(), inputs[1].clone(), None, Some(p.state.1.clone())]));
            ctx.Draw(3, 0);
            ctx.PSSetShaderResources(0, Some(&[None, None, None, None]));
        }
    }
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
    Ok(Target { rtv: rtv.ok_or_else(Error::empty)?, srv: srv.ok_or_else(Error::empty)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(preset: cs::Preset, design: &str, overlay: Auto<String>) -> Config {
        let mut c = Config::default();
        (c.splash.preset, c.splash.design, c.splash.overlay) = (preset, design.into(), overlay);
        c
    }

    /// De fabrica no hay; `off` gana; uno que no existe se dice.
    #[test]
    fn nothing_unless_asked() {
        assert_eq!(chosen(&Config::default()), Ok(None));
        assert_eq!(chosen(&cfg(cs::Preset::Design, "x", Auto::Set("off".into()))), Ok(None));
        assert!(chosen(&cfg(cs::Preset::Fetch, "", Auto::Set("no-such-design".into()))).is_err());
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
}
