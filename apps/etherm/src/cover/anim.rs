//! Las imagenes de un diseño (design.rs) que no son un archivo y nada mas: varias que se turnan con
//! una transicion, o un shader que dibuja siempre.
//!
//! - **Turnos** (`images` con mas de una): cada imagen es un solo cuadro que dura `hold`, asi que en
//!   la pausa no se gasta nada; la transicion son `move` segundos de cuadros hechos por un compute
//!   shader en la placa de video y leidos de vuelta. El dispositivo y el shader se arman recien para
//!   la primera transicion: la pestaña abre con la primera imagen, decodificada en la CPU.
//! - **Shader** (`shader`): un cuadro cada 1/`fps`, con las imagenes a mano.
//!
//! Los cuadros pasan por live.rs como los de un video: en la pestaña de atras, fuera de la pantalla
//! o con la ventana minimizada no se hacen.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{Error, Interface, Result};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::fx::{self, Code, Globals, MAX_IMAGES};
use super::media::{self, Raw};
use super::style::{self, Fit, Img, Quantizer, Style, CH, CW};
use crate::config::Palette;

/// Una pasada de un compute shader: la funcion y cuantos grupos (0: los que cubren la imagen con
/// `numthreads(8, 8, 1)`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub entry: String,
    pub groups: [u32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    /// Que imagen es (cambia si cambia algo del diseño).
    pub key: String,
    pub files: Vec<PathBuf>,
    /// La transicion, o el shader que dibuja siempre (`always`).
    pub code: Option<Code>,
    pub always: bool,
    pub passes: Vec<Pass>,
    pub state: u32,
    pub hold_ms: u32,
    pub move_ms: u32,
    pub shuffle: bool,
    pub tint: Option<u32>,
    pub fit: Fit,
    pub cols: u16,
    pub rows: u16,
    pub fps: u16,
    pub pal: Palette,
}

impl Spec {
    pub fn moves(&self) -> bool {
        self.always || self.files.len() > 1
    }

    fn size(&self) -> (u32, u32) {
        (self.cols as u32 * CW as u32, self.rows as u32 * CH as u32)
    }

    /// Una imagen al tamaño de su lugar, con su tinta.
    fn load(&self, i: usize) -> Option<Img> {
        let raw = media::open(self.files.get(i)?, self.size()).next()?.0;
        let s = Style { fit: self.fit, ..Style::default() };
        let f = style::render(&raw, self.cols as usize, self.rows as usize, &s, &Quantizer::new(&s), 0);
        let mut img = Img { w: f.w, h: f.h, px: f.px };
        if let Some(t) = self.tint {
            // Con transparencia (los grabados) la tinta toma su forma; una foto, su brillo.
            let opaque = raw.px.iter().all(|p| p >> 24 == 255);
            for p in &mut img.px {
                let a = if opaque { ((*p >> 16 & 255) * 54 + (*p >> 8 & 255) * 183 + (*p & 255) * 19) >> 8 } else { *p >> 24 };
                let c = |s: u32| ((t >> s & 255) * a + 127) / 255 << s;
                *p = a << 24 | c(16) | c(8) | c(0);
            }
        }
        Some(img)
    }

    /// Lo que compila cada pasada: las de `passes`, o `image(px)` con un `main` de Etherm.
    pub fn compile(&self) -> std::result::Result<Vec<(Vec<u8>, [u32; 3])>, String> {
        let Some(code) = &self.code else { return Err("no shader".into()) };
        if !self.passes.is_empty() {
            return self.passes.iter().map(|p| Ok((code.compile(&p.entry, "cs_5_0", "")?, p.groups))).collect();
        }
        if !code.has("image") {
            return Err(format!("{}: needs float4 image(float2 px), or \"passes\" with the names of its compute functions", code.name));
        }
        const MAIN: &str = "[numthreads(8, 8, 1)] void etherm_main(uint3 id : SV_DispatchThreadID) { if (all(id.xy < uint2(Size))) Out[id.xy] = saturate(image(id.xy + 0.5)); }";
        Ok(vec![(code.compile("etherm_main", "cs_5_0", MAIN)?, [0; 3])])
    }
}

/// El ultimo problema de un shader al dibujar, para la vista previa de settings.
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);

pub fn problem() -> Option<String> {
    PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_problem(p: Option<String>) {
    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

/// Cuanto espera la primera transicion para usar la placa de video: que la ventana termine de abrir.
const SETTLE: Duration = Duration::from_millis(1500);

pub struct Player {
    spec: Arc<Spec>,
    /// El orden en que salen y por cual va.
    order: Vec<usize>,
    at: usize,
    cur: Option<Img>,
    next: Option<Img>,
    /// Cuadro de la transicion (0: toca la pausa), o desde que empezo.
    frame: u32,
    gpu: Option<Gpu>,
    failed: bool,
    seed: u32,
    born: Instant,
    eager: bool,
}

// Todo se crea y se usa en el hilo de la imagen.
unsafe impl Send for Player {}

impl Player {
    pub fn new(spec: Arc<Spec>) -> Self {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() ^ d.as_secs() as u32).unwrap_or(1);
        Self::with_seed(spec, seed, false)
    }

    /// Sin esperar a que abra la ventana y siempre igual (`--check-design`).
    pub fn eager(spec: Arc<Spec>) -> Self {
        Self::with_seed(spec, 7, true)
    }

    fn with_seed(spec: Arc<Spec>, seed: u32, eager: bool) -> Self {
        let mut p = Self { order: (0..spec.files.len()).collect(), spec, at: 0, cur: None, next: None, frame: 0, gpu: None, failed: false, seed, born: Instant::now(), eager };
        if p.spec.shuffle {
            p.deal(None);
        }
        p
    }

    fn rand(&mut self) -> u32 {
        // xorshift32
        let mut x = self.seed | 1;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        x >> 3
    }

    /// Mezcla el orden; la vuelta nueva no empieza por la ultima que se vio.
    fn deal(&mut self, last: Option<usize>) {
        for i in (1..self.order.len()).rev() {
            let j = self.rand() as usize % (i + 1);
            self.order.swap(i, j);
        }
        if self.order.len() > 1 && self.order.first().copied() == last {
            self.order.rotate_left(1);
        }
    }

    /// Deja en `next` la que sigue (saltea las que no se pueden leer).
    fn advance(&mut self) -> bool {
        for _ in 0..self.order.len() {
            self.at += 1;
            if self.at >= self.order.len() {
                let last = self.order.last().copied();
                if self.spec.shuffle {
                    self.deal(last);
                }
                self.at = 0;
            }
            if let Some(i) = self.spec.load(self.order[self.at]) {
                self.next = Some(i);
                return true;
            }
        }
        false
    }

    /// Cuantos ms dura el cuadro `n`, para que en promedio den justo los fps.
    fn dur(&self, n: u32) -> u32 {
        let f = self.spec.fps.max(1) as u64;
        ((n as u64 + 1) * 1000 / f - n as u64 * 1000 / f) as u32
    }

    fn draw(&mut self, progress: f32, frame: u32) -> Option<Img> {
        if self.failed {
            return None;
        }
        if self.gpu.is_none() {
            let made = self.spec.compile().and_then(|code| unsafe { Gpu::new(&self.spec, &code) }.map_err(|e| e.message()));
            match made {
                Ok(mut g) => {
                    g.globals.seed = (self.rand() & 0xffff) as f32 / 65536.0;
                    set_problem(None);
                    self.gpu = Some(g);
                }
                Err(e) => return self.give_up(e),
            }
        }
        let gpu = self.gpu.as_mut()?;
        if frame == 0 {
            let r = if self.spec.always {
                let all: Vec<Img> = (0..self.spec.files.len().min(MAX_IMAGES)).filter_map(|i| self.spec.load(i)).collect();
                unsafe { gpu.set_images(&all.iter().collect::<Vec<_>>()) }
            } else {
                unsafe { gpu.set_images(&[self.cur.as_ref()?, self.next.as_ref()?]) }
            };
            if let Err(e) = r {
                return self.give_up(e.message());
            }
            gpu.globals.slide = self.at as u32;
            gpu.globals.slides = self.spec.files.len() as u32;
        }
        gpu.globals.progress = progress;
        gpu.globals.frame = frame;
        match unsafe { gpu.run() } {
            Ok(i) => Some(i),
            Err(e) => self.give_up(e.message()),
        }
    }

    /// Sin shader las imagenes se turnan igual, sin transicion.
    fn give_up(&mut self, why: String) -> Option<Img> {
        set_problem(Some(why));
        self.failed = true;
        self.gpu = None;
        None
    }
}

impl Raw for Player {
    fn next(&mut self) -> Option<(Img, u32)> {
        if self.spec.always {
            let n = self.frame;
            let img = self.draw(0.0, n)?;
            self.frame = n.wrapping_add(1).max(1);
            return Some((img, self.dur(n)));
        }
        if self.cur.is_none() {
            media::com();
            // La primera que se pueda leer.
            while self.at < self.order.len() && self.cur.is_none() {
                self.cur = self.spec.load(self.order[self.at]);
                if self.cur.is_none() {
                    self.at += 1;
                }
            }
            self.frame = 1;
            return self.cur.clone().map(|i| (i, self.spec.hold_ms.max(1)));
        }
        if self.order.len() < 2 {
            return None;
        }
        let total = (self.spec.move_ms as u64 * self.spec.fps as u64 / 1000) as u32;
        if self.frame == 1 && !self.advance() {
            return None;
        }
        if total > 1 && self.frame < total && self.spec.code.is_some() && !self.failed {
            if self.gpu.is_none() && !self.eager {
                std::thread::sleep(SETTLE.saturating_sub(self.born.elapsed()));
            }
            let n = self.frame;
            if let Some(img) = self.draw(n as f32 / total as f32, n - 1) {
                self.frame += 1;
                return Some((img, self.dur(n)));
            }
        }
        // Llego: la nueva queda quieta.
        self.cur = self.next.take();
        self.frame = 1;
        self.cur.clone().map(|i| (i, self.spec.hold_ms.max(1)))
    }

    /// Desde el principio: con varias imagenes, por la que sigue.
    fn rewind(&mut self) -> bool {
        self.frame = 0;
        if !self.spec.always && !self.order.is_empty() {
            self.at = (self.at + 1) % self.order.len();
            self.cur = None;
            self.next = None;
        }
        true
    }
}

/// El dispositivo, las pasadas y las texturas de un shader.
struct Gpu {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    passes: Vec<(ID3D11ComputeShader, [u32; 3])>,
    consts: ID3D11Buffer,
    globals: Globals,
    images: Option<ID3D11ShaderResourceView>,
    out: ID3D11Texture2D,
    out_uav: ID3D11UnorderedAccessView,
    last: ID3D11Texture2D,
    last_srv: ID3D11ShaderResourceView,
    marks_uav: ID3D11UnorderedAccessView,
    state_uav: ID3D11UnorderedAccessView,
    staging: ID3D11Texture2D,
    size: (u32, u32),
    fps: u16,
    n: u64,
}

impl Gpu {
    unsafe fn new(spec: &Spec, code: &[(Vec<u8>, [u32; 3])]) -> Result<Self> {
        let (dev, ctx) = fx::device()?;
        let size = spec.size();
        let mut passes = Vec::new();
        for (bytes, groups) in code {
            let mut cs = None;
            dev.CreateComputeShader(bytes, None, Some(&mut cs))?;
            passes.push((cs.ok_or_else(Error::empty)?, *groups));
        }
        let tex = |format: DXGI_FORMAT, usage: D3D11_USAGE, bind: i32, cpu: u32| -> Result<ID3D11Texture2D> {
            let d = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: usage,
                BindFlags: bind as u32,
                CPUAccessFlags: cpu,
                MiscFlags: 0,
            };
            let mut t = None;
            dev.CreateTexture2D(&d, None, Some(&mut t))?;
            t.ok_or_else(Error::empty)
        };
        let uav = |t: &ID3D11Texture2D| -> Result<ID3D11UnorderedAccessView> {
            let mut u = None;
            dev.CreateUnorderedAccessView(t, None, Some(&mut u))?;
            u.ok_or_else(Error::empty)
        };
        let out = tex(DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_UNORDERED_ACCESS.0, 0)?;
        let last = tex(DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE.0, 0)?;
        let marks = tex(DXGI_FORMAT_R32_UINT, D3D11_USAGE_DEFAULT, D3D11_BIND_UNORDERED_ACCESS.0, 0)?;
        let staging = tex(DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?;
        let mut last_srv = None;
        dev.CreateShaderResourceView(&last, None, Some(&mut last_srv))?;
        let mut globals = Globals::new(&spec.pal);
        globals.size = [size.0 as f32, size.1 as f32];
        Ok(Self {
            consts: fx::constants(&dev)?,
            globals,
            images: None,
            out_uav: uav(&out)?,
            marks_uav: uav(&marks)?,
            state_uav: fx::state(&dev, spec.state)?.0,
            last_srv: last_srv.ok_or_else(Error::empty)?,
            out,
            last,
            staging,
            passes,
            size,
            fps: spec.fps.max(1),
            n: 0,
            dev,
            ctx,
        })
    }

    unsafe fn set_images(&mut self, imgs: &[&Img]) -> Result<()> {
        self.images = Some(fx::images(&self.dev, imgs)?);
        for (s, i) in self.globals.image_size.iter_mut().zip(imgs) {
            *s = [i.w as f32, i.h as f32, 0.0, 0.0];
        }
        Ok(())
    }

    /// Un cuadro: todas las pasadas y la salida de vuelta a la CPU.
    unsafe fn run(&mut self) -> Result<Img> {
        let c = &self.ctx;
        self.globals.time = (self.n as f64 / self.fps as f64) as f32;
        self.globals.delta = 1.0 / self.fps as f32;
        self.globals.tell_time();
        self.n += 1;
        c.UpdateSubresource(&self.consts, 0, None, self.globals.bytes().as_ptr() as *const _, 0, 0);
        c.ClearUnorderedAccessViewFloat(&self.out_uav, &[0.0; 4]);
        c.ClearUnorderedAccessViewUint(&self.marks_uav, &[0; 4]);
        c.CSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
        c.CSSetShaderResources(0, Some(&[self.images.clone(), None, Some(self.last_srv.clone())]));
        let uavs = [Some(self.state_uav.clone()), Some(self.out_uav.clone()), Some(self.marks_uav.clone())];
        c.CSSetUnorderedAccessViews(0, 3, Some(uavs.as_ptr()), None);
        for (cs, g) in &self.passes {
            c.CSSetShader(cs, None);
            let g = if *g == [0; 3] { [self.size.0.div_ceil(8), self.size.1.div_ceil(8), 1] } else { *g };
            c.Dispatch(g[0].clamp(1, 65535), g[1].clamp(1, 65535), g[2].clamp(1, 65535));
        }
        let none = [None, None, None];
        c.CSSetUnorderedAccessViews(0, 3, Some(none.as_ptr()), None);
        c.CSSetShaderResources(0, Some(&[None, None, None]));
        c.CopyResource(&self.last, &self.out);
        c.CopyResource(&self.staging, &self.out);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        c.Map(&self.staging.cast::<ID3D11Resource>()?, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize) as *const u32, w);
            // RGBA sin premultiplicar -> ARGB premultiplicado.
            px.extend(row.iter().map(|&p| {
                let a = p >> 24;
                match a {
                    0 => 0,
                    255 => 0xFF00_0000 | (p & 255) << 16 | (p & 0xFF00) | (p >> 16 & 255),
                    _ => {
                        let k = |v: u32| (v * a + 127) / 255;
                        a << 24 | k(p & 255) << 16 | k(p >> 8 & 255) << 8 | k(p >> 16 & 255)
                    }
                }
            }));
        }
        c.Unmap(&self.staging, 0);
        Ok(Img { w: self.size.0, h: self.size.1, px })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn spec(files: Vec<PathBuf>, shader: &str) -> Spec {
        Spec {
            key: "test".into(),
            files,
            code: Some(Code::read(&std::env::temp_dir(), shader, String::new()).unwrap()),
            always: false,
            passes: if shader == "dust" { super::super::design::dust_passes() } else { Vec::new() },
            state: 1,
            hold_ms: 5000,
            move_ms: 200,
            shuffle: false,
            tint: None,
            fit: Fit::Contain,
            cols: 8,
            rows: 4,
            fps: 30,
            pal: crate::config::resolve_with(&Default::default(), Default::default()).style.palette,
        }
    }

    /// Dos imagenes lisas de otro color en archivos.
    fn files(tag: &str) -> Vec<PathBuf> {
        [("a", 0xFFFF0000u32), ("b", 0xFF0000FF)]
            .iter()
            .map(|(n, c)| {
                let p = std::env::temp_dir().join(format!("etherm-anim-{}-{tag}-{n}.png", std::process::id()));
                super::super::check::save_png(&p, &Img { w: 80, h: 80, px: vec![*c; 6400] }).unwrap();
                p
            })
            .collect()
    }

    /// Pausa, transicion y la otra quieta; la transicion empieza en una y termina en la otra.
    #[test]
    fn takes_turns_with_every_transition() {
        for shader in ["dust", "fade", "burn"] {
            let f = files(shader);
            let mut p = Player::eager(Arc::new(spec(f.clone(), shader)));
            let (a, d) = p.next().unwrap();
            assert_eq!(d, 5000);
            assert_eq!(a.px[a.px.len() / 2], 0xFFFF0000);
            let mut seen = 0;
            let b = loop {
                let (i, d) = p.next().unwrap();
                if d == 5000 {
                    break i;
                }
                assert!((33..=34).contains(&d));
                assert!(i.px.iter().any(|p| p >> 24 != 0), "{shader}: no queda vacia");
                seen += 1;
            };
            assert_eq!(problem(), None, "{shader}");
            assert_eq!(seen, 5, "{shader}");
            assert_eq!(b.px[b.px.len() / 2], 0xFF0000FF);
            f.iter().for_each(|f| drop(std::fs::remove_file(f)));
        }
    }

    #[test]
    fn a_shader_draws_forever_and_remembers() {
        let mut s = spec(Vec::new(), "fade");
        s.always = true;
        s.state = 2;
        s.code = Some(Code { name: "x".into(), text: "float4 image(float2 px) { if (all(px < 1)) Next[0].x += 1; return float4(Next[0].x / 10, 0, 0, 1); }".into(), params: String::new() });
        let mut p = Player::eager(Arc::new(s));
        let last = (0..6).map(|_| p.next().unwrap().0.px[700] >> 16 & 255).last().unwrap();
        assert!(last >= 5 * 25, "{last}");
    }
}
