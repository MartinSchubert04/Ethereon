//! Renderer: Direct3D 11 + DirectWrite, a la refterm.
//!
//! - Cada glifo distinto (con su estilo) se dibuja una sola vez con Direct2D en una textura atlas,
//!   en un casillero del tamano de una celda (dos si es ancho). Despues no se vuelve a tocar.
//! - Por cuadro se sube la grilla entera como un arreglo de celdas (glifo, letra, fondo, marcas: 16
//!   bytes cada una) y un solo shader de pixel pinta toda la ventana: cada pixel busca su celda, lee
//!   su pedazo del atlas y mezcla. Sin geometria por letra, sin cortes por color: el costo de un
//!   cuadro no depende de cuanto texto haya.
//! - Las imagenes (Sixel) van a otro atlas y se leen igual, con el pedazo que le toca a cada celda.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use windows::core::{Interface, Result, HRESULT, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::config::sections::appearance::{feature_tag, Italic};
use crate::config::Style;
use crate::sixel;
use crate::ui::{Quad, Ui};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct GpuCell {
    pub glyph: u32,
    pub fg: u32,
    pub bg: u32,
    pub flags: u32,
    /// Color del subrayado (SGR 58) si `flags` tiene `flag::UL_COLOR`; si no, el de la letra.
    pub ul: u32,
}

pub mod flag {
    pub const UNDERLINE: u32 = 1;
    pub const DOUBLE: u32 = 2;
    pub const CURL: u32 = 4;
    pub const DOTTED: u32 = 8;
    pub const DASHED: u32 = 16;
    pub const STRIKE: u32 = 32;
    /// Glifo a color (emoji): se usa tal cual, sin teñir con el color de letra.
    pub const COLOR: u32 = 64;
    pub const IMAGE: u32 = 128;
    pub const CURSOR_HOLLOW: u32 = 256;
    pub const CURSOR_BAR: u32 = 512;
    pub const CURSOR_UNDER: u32 = 1024;
    /// El subrayado va en el color de `GpuCell::ul`.
    pub const UL_COLOR: u32 = 2048;
}

/// Estilo del glifo dentro del atlas.
pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
/// Un icono que sigue en la celda de al lado (un espacio): ocupa las dos (ver `spills`).
pub const SPILL: u8 = 4;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Consts {
    pub cell: [u32; 2],
    pub origin: [u32; 2],
    pub grid: [u32; 2],
    pub atlas_cols: u32,
    pub bg: u32,
    pub img_cell: [u32; 2],
    pub underline: [u32; 2],
    pub cursor: u32,
    pub scroll_color: u32,
    pub flash: f32,
    /// 1: la mascara del texto lleva el gamma de Chromium (ver `ps`). Lo completa el renderer.
    pub text: u32,
    /// Barra de desplazamiento: x, y inicial, y final, opacidad.
    pub scroll: [f32; 4],
    /// Imagenes con filtro bilineal (1) y su corrimiento en pixeles. Lo completa el renderer.
    pub img_smooth: u32,
    pub img_offset: [f32; 2],
    pub _pad: u32,
    /// Opacidad del fondo (1: opaco) y cuanto se atenua la grilla sin foco (0: nada). Los completa
    /// el renderer con `Renderer::fx`.
    pub opacity: f32,
    pub dim: f32,
    /// Cuantos pixeles de la grilla entran en uno de la pantalla (hasta 1: sin achicar).
    pub zoom: f32,
    pub _pad2: u32,
}

/// Lo que view.rs decide para el cuadro ademas de las celdas (paquete B): color del cursor de
/// contorno, barra y subrayado, opacidad del fondo y atenuado sin foco.
#[derive(Clone, Copy, Debug)]
pub struct Fx {
    /// `None`: el de `Consts::cursor` (el del esquema).
    pub cursor: Option<u32>,
    pub opacity: f32,
    pub dim: f32,
}

impl Default for Fx {
    fn default() -> Self {
        Fx { cursor: None, opacity: 1.0, dim: 0.0 }
    }
}

const SHADER: &str = include_str!("shaders/cells.hlsl");

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Medidas de la fuente principal, en pixeles.
#[derive(Clone, Copy)]
pub struct Metrics {
    pub cell_w: u32,
    pub cell_h: u32,
    pub underline_pos: u32,
    pub underline_thick: u32,
}

struct Fonts {
    /// Regular, negrita, cursiva, negrita cursiva (si la familia no las tiene de verdad, la regular).
    formats: [IDWriteTextFormat; 4],
    metrics: Metrics,
    aliased: bool,
    /// Como xterm.js (`Style::xterm`): bloques y lineas de caja a mano (`glyphs.rs`, con lineas de
    /// `scale` pixeles por pixel CSS) e imagenes suavizadas.
    xterm: bool,
    scale: f32,
    /// Con xterm: parametros para dibujar la cobertura de ClearType tal cual (gamma 1, sin
    /// contraste); el gamma de Chromium lo pone el shader.
    cleartype: Option<IDWriteRenderingParams>,
    /// `font.cell_width` != 1: pixeles que se corre la letra para quedar centrada en la celda.
    pad_x: f32,
    /// `font.features`: las caracteristicas OpenType (sin ellas se dibuja como siempre).
    typography: Option<IDWriteTypography>,
}

/// Las letras de un renderer: las fuentes, el atlas y que glifo esta en cada casillero. En una
/// ventana comun es de su renderer; en modo embed (embed.rs) la comparten los paneles con la misma
/// fuente y escala (`Renderer::share`), asi un panel nuevo no arma otro atlas (16 MB) ni vuelve a
/// dibujar los glifos que ya estan. Cada cuadro vuelve a pedir los casilleros de todas sus celdas
/// (view.rs), asi que si otro panel vacia el atlas, el cuadro siguiente de este los pide de nuevo.
struct Glyphs {
    /// Donde vive el atlas: con otro dispositivo (el de antes se perdio) no sirve.
    device: ID3D11Device,
    /// La fuente y la escala con las que se armo (para encontrarlo, ver `shared_glyphs`).
    style: Style,
    dpi: u32,
    fonts: Fonts,
    atlas: Atlas,
    /// Glifo -> casillero del atlas. ASCII va en una tabla aparte, sin hash.
    ascii: Vec<u32>,
    map: HashMap<(String, u8), u32>,
    next_slot: u32,
    pending: Vec<(u32, String, u8, bool)>,
}

impl Glyphs {
    fn new(device: &ID3D11Device, style: &Style, dpi: u32, fonts: Fonts, atlas: Atlas) -> Glyphs {
        Glyphs { device: device.clone(), style: style.clone(), dpi, fonts, atlas, ascii: vec![0; 128 * 4], map: HashMap::new(), next_slot: 1, pending: Vec::new() }
    }

    fn fits(&self, style: &Style, dpi: u32) -> bool {
        self.dpi == dpi && !self.style.font_differs(style)
    }
}

thread_local! {
    /// Los atlas compartidos de los paneles (modo embed): el de cada fuente y escala en uso.
    static SHARED: RefCell<Vec<Weak<RefCell<Glyphs>>>> = const { RefCell::new(Vec::new()) };
}

/// Modo embed: las cadenas de intercambio siempre opacas (un panel hijo de otra ventana no puede
/// dejar ver lo de atras) y `Present` sin esperar el refresco (ver `draw`).
pub static EMBED: AtomicBool = AtomicBool::new(false);

fn embed() -> bool {
    EMBED.load(Ordering::Relaxed)
}

/// La composicion de DirectComposition que muestra una cadena de intercambio con alfa (fondo
/// transparente, `window.opacity` < 1): un visual con la cadena, en la ventana.
struct Comp {
    device: windows::Win32::Graphics::DirectComposition::IDCompositionDevice,
    _target: windows::Win32::Graphics::DirectComposition::IDCompositionTarget,
    visual: windows::Win32::Graphics::DirectComposition::IDCompositionVisual,
}

impl Comp {
    /// Suelta la ventana (otra composicion u otra cadena pueden tomarla despues).
    fn release(&self) {
        unsafe {
            let _ = self.visual.SetContent(None);
            let _ = self._target.SetRoot(None);
            let _ = self.device.Commit();
        }
    }
}

impl Drop for Comp {
    fn drop(&mut self) {
        self.release();
    }
}

/// La cadena de intercambio de la ventana. Opaca (lo de siempre): una cadena de la ventana, con el
/// alfa ignorado. Con fondo transparente: una de composicion con alfa premultiplicado, puesta en
/// la ventana con DirectComposition (las cadenas de una ventana no pueden tener alfa).
unsafe fn swap_chain(device: &ID3D11Device, factory: &IDXGIFactory2, hwnd: HWND, w: u32, h: u32) -> Result<(IDXGISwapChain1, Option<Comp>)> {
    use windows::Win32::Graphics::DirectComposition::*;
    if embed() || !crate::view::look().translucent() {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Width: w,
            Height: h,
            ..Default::default()
        };
        return Ok((factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?, None));
    }
    let (w, h) = if w == 0 || h == 0 {
        let mut rc = windows::Win32::Foundation::RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32)
    } else {
        (w, h)
    };
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: w,
        Height: h,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let swap = factory.CreateSwapChainForComposition(device, &desc, None)?;
    let dxgi: IDXGIDevice = device.cast()?;
    let dc: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
    let target = dc.CreateTargetForHwnd(hwnd, true)?;
    let visual = dc.CreateVisual()?;
    visual.SetContent(&swap)?;
    target.SetRoot(&visual)?;
    dc.Commit()?;
    Ok((swap, Some(Comp { device: dc, _target: target, visual })))
}

struct Atlas {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    target: ID2D1Bitmap1,
    cols: u32,
    capacity: u32,
}

struct ImageAtlas {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    size: u32,
    /// Estante actual: x, y, alto.
    shelf: (u32, u32, u32),
    placed: HashMap<u32, (u32, u32)>,
}

pub struct Renderer {
    pub(crate) device: ID3D11Device,
    pub(crate) ctx: ID3D11DeviceContext,
    /// `None` solo un momento, al pasar de WARP a la placa de video (`adopt`).
    swap: Option<IDXGISwapChain1>,
    /// Con fondo transparente, la composicion que muestra `swap` (ver `swap_chain`).
    comp: Option<Comp>,
    /// Lo que view.rs decidio para el cuadro (cursor, opacidad, atenuado).
    pub fx: Fx,
    /// Dibuja con WARP (Direct3D por software), ver `Kind`.
    pub warp: bool,
    rtv: Option<ID3D11RenderTargetView>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    consts: ID3D11Buffer,
    cells: Option<(ID3D11Buffer, ID3D11ShaderResourceView, usize)>,
    pub(crate) d2d: ID2D1DeviceContext,
    pub(crate) brush: ID2D1SolidColorBrush,
    pub(crate) dwrite: IDWriteFactory2,
    /// Las fuentes que van adentro del exe (`None` en un Windows sin DirectWrite 3).
    embedded: Option<Embedded>,
    /// Fuentes, atlas y casilleros (compartidos entre paneles en modo embed, ver `Glyphs`).
    gl: Rc<RefCell<Glyphs>>,
    /// Busca y deja su atlas en `SHARED` al cambiar de fuente (los paneles de embed.rs).
    share: bool,
    images: Option<ImageAtlas>,
    /// Imagenes vivas (cover/live.rs): el cuadro subido de cada una, las que ya se miraron en este
    /// cuadro y cuando toca el proximo.
    live_n: HashMap<u32, u64>,
    live_seen: HashMap<u32, Option<(u32, u32)>>,
    pub live_due: Option<std::time::Duration>,
    unpack: Vec<u32>,
    pub width: u32,
    pub height: u32,
    /// El atlas se lleno en este cuadro: hay que vaciarlo y armar el cuadro de nuevo.
    pub atlas_full: bool,
    /// La barra de titulo y el panel (ver ui.rs).
    pub(crate) ui: Ui,
    /// Los shaders de un diseño sobre la terminal (cover/overlay.rs), y la celda del cursor del
    /// ultimo cuadro (columna, fila, de dos celdas) que ellos miran.
    pub over: crate::cover::overlay::Overlay,
    pub cursor_cell: Option<(usize, usize, bool)>,
    /// Sin ventana (`offscreen`): donde queda lo dibujado.
    canvas: Option<ID3D11Texture2D>,
}

/// Con que dispositivo dibujar.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// La placa de video (WARP si no hay).
    Gpu,
    /// WARP, el Direct3D por software de Windows: se crea en ~12 ms contra ~160 ms del driver de
    /// NVIDIA de la PC del usuario, asi que el primer cuadro sale con este y la ventana pasa a la
    /// placa de video cuando esta lista (docs/etherm-perf.md).
    Warp,
}

/// Un renderer sin ventana todavia (ver `Renderer::prepare`).
pub struct Prepared {
    warp: bool,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    consts: ID3D11Buffer,
    d2d: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    dwrite: IDWriteFactory2,
    embedded: Option<Embedded>,
    /// Las letras armadas con el estilo de `prepare` (el primer panel de embed las toma).
    glyphs: Option<Glyphs>,
    ui: Ui,
}

// Se arma en un hilo y se usa en el de la ventana, nunca en los dos a la vez.
unsafe impl Send for Prepared {}

impl Prepared {
    /// El dispositivo de la placa de video (None con WARP, que no dibuja overlays): para dejar listo el
    /// overlay del diseño mientras se crea la ventana (`cover::overlay::prewarm`).
    pub fn gpu_device(&self) -> Option<&ID3D11Device> {
        (!self.warp).then_some(&self.device)
    }

    /// Su dispositivo se perdio: no sirve para otro panel.
    pub fn lost(&self) -> bool {
        is_lost(&self.device)
    }

    /// La cadena de intercambio de la ventana: lo unico del renderer que necesita el HWND.
    pub fn attach(self, hwnd: HWND) -> Result<Renderer> {
        unsafe {
            let (swap, comp) = swap_chain(&self.device, &self.factory, hwnd, 0, 0)?;
            let _ = self.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            crate::trace::mark("swapchain");
            self.own(Some(swap), comp)
        }
    }

    /// Sin ventana: se dibuja en una textura (`canvas`, `read_back`). Para `--check-design`.
    pub fn offscreen(self) -> Result<Renderer> {
        self.own(None, None)
    }

    fn own(self, swap: Option<IDXGISwapChain1>, comp: Option<Comp>) -> Result<Renderer> {
        {
            let Some(glyphs) = self.glyphs else { return Err(windows::core::Error::empty()) };
            let r = Renderer {
                warp: self.warp,
                device: self.device,
                ctx: self.ctx,
                swap,
                comp,
                fx: Fx::default(),
                rtv: None,
                vs: self.vs,
                ps: self.ps,
                consts: self.consts,
                cells: None,
                d2d: self.d2d,
                brush: self.brush,
                dwrite: self.dwrite,
                embedded: self.embedded,
                gl: Rc::new(RefCell::new(glyphs)),
                share: false,
                images: None,
                live_n: HashMap::new(),
                live_seen: HashMap::new(),
                live_due: None,
                unpack: Vec::new(),
                width: 0,
                height: 0,
                atlas_full: false,
                ui: self.ui,
                over: Default::default(),
                cursor_cell: None,
                canvas: None,
            };
            r.apply_aa();
            Ok(r)
        }
    }

    /// Modo embed: un renderer para la ventana de un panel con este dispositivo, sus shaders y su
    /// fabrica de DirectWrite (lo caro de crear: el dispositivo de la placa de video tarda ~160 ms),
    /// y el atlas de los paneles con la misma fuente y escala. Lo propio de cada panel: la cadena de
    /// intercambio, el atlas de la interfaz (settings, la paleta) y el de las imagenes.
    pub fn attach_shared(&mut self, hwnd: HWND, style: &Style, dpi: u32) -> Result<Renderer> {
        unsafe {
            let (swap, comp) = swap_chain(&self.device, &self.factory, hwnd, 0, 0)?;
            let consts = buffer(&self.device, std::mem::size_of::<Consts>() as u32, D3D11_BIND_CONSTANT_BUFFER, 0, 0)?;
            let ui = self.ui.sibling(&self.device, &self.d2d)?;
            // Las letras de `prepare` entran al registro la primera vez (si son de esta fuente).
            if let Some(g) = self.glyphs.take() {
                let g = Rc::new(RefCell::new(g));
                SHARED.with(|s| s.borrow_mut().push(Rc::downgrade(&g)));
                // Se sueltan cuando no las usa ningun panel: hasta entonces vive en el registro
                // gracias a este primer panel (si no es de su fuente, se descartan ya).
                if g.borrow().fits(style, dpi) {
                    let r = self.renderer(swap, comp, consts, ui, g);
                    r.apply_aa();
                    return Ok(r);
                }
            }
            let g = shared_glyphs(&self.device, &self.d2d, &self.dwrite, self.embedded.as_ref(), style, dpi)?;
            let r = self.renderer(swap, comp, consts, ui, g);
            r.apply_aa();
            Ok(r)
        }
    }

    fn renderer(&self, swap: IDXGISwapChain1, comp: Option<Comp>, consts: ID3D11Buffer, ui: Ui, gl: Rc<RefCell<Glyphs>>) -> Renderer {
        Renderer {
            warp: self.warp,
            device: self.device.clone(),
            ctx: self.ctx.clone(),
            swap: Some(swap),
            comp,
            fx: Fx::default(),
            rtv: None,
            vs: self.vs.clone(),
            ps: self.ps.clone(),
            consts,
            cells: None,
            d2d: self.d2d.clone(),
            brush: self.brush.clone(),
            dwrite: self.dwrite.clone(),
            embedded: self.embedded.clone(),
            gl,
            share: true,
            images: None,
            live_n: HashMap::new(),
            live_seen: HashMap::new(),
            live_due: None,
            unpack: Vec::new(),
            width: 0,
            height: 0,
            atlas_full: false,
            ui,
            over: Default::default(),
            cursor_cell: None,
            canvas: None,
        }
    }
}

/// Las letras compartidas de esta fuente y escala: las de otro panel o unas nuevas (que quedan en
/// el registro mientras alguien las use).
unsafe fn shared_glyphs(device: &ID3D11Device, d2d: &ID2D1DeviceContext, dw: &IDWriteFactory2, emb: Option<&Embedded>, style: &Style, dpi: u32) -> Result<Rc<RefCell<Glyphs>>> {
    let found = SHARED.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|w| w.strong_count() > 0);
        s.iter().filter_map(|w| w.upgrade()).find(|g| g.borrow().device == *device && g.borrow().fits(style, dpi))
    });
    if let Some(g) = found {
        return Ok(g);
    }
    let fonts = make_fonts(dw, emb, style, dpi)?;
    let atlas = make_atlas(device, d2d, fonts.metrics)?;
    let g = Rc::new(RefCell::new(Glyphs::new(device, style, dpi, fonts, atlas)));
    SHARED.with(|s| s.borrow_mut().push(Rc::downgrade(&g)));
    Ok(g)
}

impl Renderer {
    /// Pasa a dibujar con `p` (la placa de video, despues de arrancar con WARP) en la misma
    /// ventana. Una ventana tiene una sola cadena de intercambio: se suelta la de ahora y se crea
    /// la nueva. Los glifos y las imagenes se vuelven a dibujar en el atlas nuevo cuando se usan.
    /// Si falla, sigue con el dispositivo de ahora.
    pub fn adopt(&mut self, p: Prepared, hwnd: HWND) -> Result<()> {
        let (w, h) = (self.width, self.height);
        let fx = self.fx;
        self.rtv = None;
        unsafe {
            self.ctx.ClearState();
            self.ctx.Flush();
        }
        self.swap = None;
        self.comp = None;
        match p.attach(hwnd) {
            Ok(mut r) => {
                r.resize(w, h)?;
                r.fx = fx;
                *self = r;
                Ok(())
            }
            Err(e) => {
                // La de antes otra vez, con el dispositivo de antes.
                self.recreate_swap(hwnd, w, h)?;
                Err(e)
            }
        }
    }

    /// Cadena de intercambio nueva para la ventana, con este dispositivo (la de antes se suelta).
    fn recreate_swap(&mut self, hwnd: HWND, w: u32, h: u32) -> Result<()> {
        self.rtv = None;
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.ClearState();
            self.ctx.Flush();
            self.swap = None;
            self.comp = None;
            let dxgi: IDXGIDevice1 = self.device.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let (swap, comp) = swap_chain(&self.device, &factory, hwnd, w.max(1), h.max(1))?;
            self.swap = Some(swap);
            self.comp = comp;
        }
        Ok(())
    }

    /// Modo embed: la ventana del panel se destruyo (se cerro la ventana de Ethereon donde estaba).
    /// Se suelta su cadena de intercambio; el resto (atlas, sesion) espera a `attach`.
    pub fn detach(&mut self) {
        self.rtv = None;
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.ClearState();
            self.ctx.Flush();
        }
        self.swap = None;
        self.comp = None;
    }

    /// La placa de video se perdio (un TDR, un driver nuevo): nada de lo de este renderer sirve mas.
    pub fn lost(&self) -> bool {
        is_lost(&self.device)
    }

    /// Modo embed: el mismo panel con el dispositivo de `base` (el de este se perdio). La ventana tiene
    /// una sola cadena de intercambio: la de antes se suelta primero.
    pub fn renew(&mut self, base: &mut Prepared, hwnd: HWND, style: &Style, dpi: u32) -> Result<()> {
        let (w, h, fx) = (self.width, self.height, self.fx);
        self.detach();
        let mut r = base.attach_shared(hwnd, style, dpi)?;
        r.resize(w, h)?;
        r.fx = fx;
        *self = r;
        Ok(())
    }

    /// Modo embed: la cadena de intercambio en la ventana nueva del panel.
    pub fn attach(&mut self, hwnd: HWND) -> Result<()> {
        let (w, h) = (self.width, self.height);
        self.recreate_swap(hwnd, w, h)
    }

    /// `window.opacity` paso de opaca a transparente o al reves: otra clase de cadena de
    /// intercambio (ver `swap_chain`). Sin cambio, nada.
    pub fn set_translucent(&mut self, hwnd: HWND) -> Result<()> {
        if crate::view::look().translucent() == self.comp.is_some() {
            return Ok(());
        }
        let (w, h) = (self.width, self.height);
        self.recreate_swap(hwnd, w, h)
    }

    /// Todo lo que no necesita la ventana (dispositivo, shaders, fuentes, atlas): se arma en otro
    /// hilo mientras se crea la ventana (ver `run` en main.rs).
    pub fn prepare(style: &Style, dpi: u32, kind: Kind) -> Result<Prepared> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
            // ETHERM_WARP=1: siempre WARP (para medir: crear el dispositivo de la placa de video
            // cuesta ~160 ms con el driver de NVIDIA de la PC del usuario y WARP ~12 ms; ver
            // docs/etherm-perf.md).
            let warp = kind == Kind::Warp || std::env::var_os("ETHERM_WARP").is_some_and(|v| v == "1");
            let hw = if warp { Err(windows::core::Error::empty()) } else { D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)) };
            let warp = hw.is_err();
            if warp {
                // Sin GPU usable (escritorio remoto viejo, VM): WARP, por software.
                D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx))?;
            }
            crate::trace::mark(if warp { "warp-device" } else { "d3d-device" });
            let device: ID3D11Device = device.unwrap();
            let ctx: ID3D11DeviceContext = ctx.unwrap();
            // Uno nuevo puede quedar en la misma direccion que el perdido.
            for old in [&TOLD, &FAKE_LOST] {
                let _ = old.compare_exchange(device.as_raw() as usize, 0, Ordering::AcqRel, Ordering::Acquire);
            }
            let dxgi_device: IDXGIDevice1 = device.cast()?;
            // Un cuadro en cola como mucho: menos latencia entre la tecla y la pantalla.
            dxgi_device.SetMaximumFrameLatency(1)?;
            let adapter = dxgi_device.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let (vs, ps) = shaders(&device)?;
            let consts = buffer(&device, std::mem::size_of::<Consts>() as u32, D3D11_BIND_CONSTANT_BUFFER, 0, 0)?;
            crate::trace::mark("shaders");

            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d.SetDpi(96.0, 96.0);
            let brush = d2d.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            let dwrite: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            crate::trace::mark("d2d");
            let embedded = embedded(&dwrite);
            crate::trace::mark("embedded-fonts");
            let fonts = make_fonts(&dwrite, embedded.as_ref(), style, dpi)?;
            crate::trace::mark("fonts");
            let atlas = make_atlas(&device, &d2d, fonts.metrics)?;
            crate::trace::mark("atlas");
            let ui = Ui::new(&device, &d2d, embedded.as_ref().map(|e| e.main.clone()))?;
            crate::trace::mark("ui-atlas");
            let glyphs = Some(Glyphs::new(&device, style, dpi, fonts, atlas));
            Ok(Prepared { warp, device, ctx, factory, vs, ps, consts, d2d, brush, dwrite, embedded, glyphs, ui })
        }
    }

    pub fn metrics(&self) -> Metrics {
        self.gl.borrow().fonts.metrics
    }

    pub(crate) fn apply_aa(&self) {
        let aliased = self.gl.borrow().fonts.aliased;
        unsafe {
            self.d2d.SetTextAntialiasMode(if aliased { D2D1_TEXT_ANTIALIAS_MODE_ALIASED } else { D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE });
        }
    }

    /// Fuente o escala nuevas: medidas nuevas y el atlas desde cero (en modo embed, el de los
    /// paneles con esa fuente si ya hay uno).
    pub fn set_font(&mut self, style: &Style, dpi: u32) -> Result<()> {
        unsafe {
            if self.share {
                if !self.gl.borrow().fits(style, dpi) {
                    self.gl = shared_glyphs(&self.device, &self.d2d, &self.dwrite, self.embedded.as_ref(), style, dpi)?;
                }
                self.apply_aa();
                self.atlas_full = false;
                return Ok(());
            }
            let fonts = make_fonts(&self.dwrite, self.embedded.as_ref(), style, dpi)?;
            let atlas = make_atlas(&self.device, &self.d2d, fonts.metrics)?;
            self.gl = Rc::new(RefCell::new(Glyphs::new(&self.device, style, dpi, fonts, atlas)));
        }
        self.apply_aa();
        self.clear_glyphs();
        Ok(())
    }

    pub fn clear_glyphs(&mut self) {
        let mut g = self.gl.borrow_mut();
        g.ascii.iter_mut().for_each(|s| *s = 0);
        g.map.clear();
        g.pending.clear();
        g.next_slot = 1;
        self.atlas_full = false;
    }

    pub fn glyph_count(&self) -> u32 {
        self.gl.borrow().next_slot - 1
    }

    /// Casillero del atlas para este texto (un caracter mas sus marcas combinadas). Si es nuevo, queda
    /// pendiente de dibujar antes del proximo cuadro. Los anchos ocupan dos casilleros seguidos.
    pub fn glyph(&mut self, text: &str, style: u8, wide: bool) -> u32 {
        let b = text.as_bytes();
        let ascii = b.len() == 1 && b[0] < 128 && !wide;
        let mut g = self.gl.borrow_mut();
        if ascii {
            let s = g.ascii[b[0] as usize * 4 + style as usize];
            if s != 0 {
                return s;
            }
        } else if let Some(s) = g.map.get(&(text.to_string(), style | if wide { 4 } else { 0 })) {
            return *s;
        }
        let mut slot = g.next_slot;
        if wide && slot % g.atlas.cols == g.atlas.cols - 1 {
            slot += 1; // que las dos mitades queden en la misma fila
        }
        let used = if wide { 2 } else { 1 };
        if slot + used > g.atlas.capacity {
            self.atlas_full = true;
            return 0;
        }
        g.next_slot = slot + used;
        if ascii {
            g.ascii[b[0] as usize * 4 + style as usize] = slot;
        } else {
            g.map.insert((text.to_string(), style | if wide { 4 } else { 0 }), slot);
        }
        g.pending.push((slot, text.to_string(), style, wide));
        slot
    }

    /// Origen en el atlas de imagenes (en pixeles) de la imagen `id`; la sube si no estaba.
    pub fn image(&mut self, id: u32, img: &Arc<sixel::Image>) -> Option<(u32, u32)> {
        if let Some(a) = &self.images {
            if let Some(o) = a.placed.get(&id) {
                return Some(*o);
            }
        }
        let (x, y) = self.place(id, img.w, img.h)?;
        self.upload(x, y, img.w, img.h, &img.px);
        Some((x, y))
    }

    /// Aparta lugar en el atlas de imagenes para `id` (w x h pixeles) y devuelve su origen.
    fn place(&mut self, id: u32, iw: u32, ih: u32) -> Option<(u32, u32)> {
        if self.images.is_none() {
            self.images = unsafe { make_image_atlas(&self.device) }.ok();
        }
        let a = self.images.as_mut()?;
        // Se reserva en multiplos de la celda de imagen, para que el ultimo pedazo lea transparente,
        // con un pixel transparente alrededor (el filtro bilineal lee un vecino de mas).
        let (cw, ch) = crate::emu::IMAGE_CELL;
        let w = iw.div_ceil(cw) * cw + 2;
        let h = ih.div_ceil(ch) * ch + 2;
        if w > a.size || h > a.size {
            return None;
        }
        let (mut x, mut y, mut sh) = a.shelf;
        if x + w > a.size {
            x = 0;
            y += sh;
            sh = 0;
        }
        if y + h > a.size {
            // Lleno: se vacia y se vuelven a subir las que se vean.
            a.placed.clear();
            self.live_n.clear();
            x = 0;
            y = 0;
            sh = 0;
        }
        // El borde transparente y el relleno hasta la celda (la imagen va adentro, en x+1, y+1).
        let clear = vec![0u32; (w * h) as usize];
        unsafe {
            let b = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
            self.ctx.UpdateSubresource(&a.tex, 0, Some(&b), clear.as_ptr() as *const _, w * 4, 0);
        }
        a.shelf = (x + w, y, sh.max(h));
        a.placed.insert(id, (x + 1, y + 1));
        Some((x + 1, y + 1))
    }

    fn upload(&mut self, x: u32, y: u32, w: u32, h: u32, px: &[u32]) {
        let Some(a) = &self.images else { return };
        if px.len() < (w * h) as usize || w == 0 || h == 0 {
            return;
        }
        unsafe {
            let b = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
            self.ctx.UpdateSubresource(&a.tex, 0, Some(&b), px.as_ptr() as *const _, w * 4, 0);
        }
    }

    /// Empieza un cuadro: las imagenes vivas se vuelven a mirar.
    pub fn live_begin(&mut self) {
        self.live_seen.clear();
        self.live_due = None;
    }

    /// Origen en el atlas del cuadro actual de la imagen viva; sube el cuadro si cambio desde el
    /// ultimo y anota cuando toca el proximo (`live_due`).
    pub fn live(&mut self, l: &crate::cover::live::Live) -> Option<(u32, u32)> {
        if let Some(o) = self.live_seen.get(&l.id) {
            return *o;
        }
        let o = self.live_frame(l);
        self.live_seen.insert(l.id, o);
        o
    }

    fn live_frame(&mut self, l: &crate::cover::live::Live) -> Option<(u32, u32)> {
        let cur = l.current(std::time::Instant::now())?;
        if let Some(n) = cur.next {
            self.live_due = Some(self.live_due.map_or(n, |d| d.min(n)));
        }
        let (fw, fh) = (cur.frame.w, cur.frame.h);
        let (cw, ch) = crate::emu::IMAGE_CELL;
        // El lugar es para el tamaño en celdas de la imagen (todos sus cuadros miden eso).
        let (w, h) = (l.cols as u32 * cw, l.rows as u32 * ch);
        let o = match self.images.as_ref().and_then(|a| a.placed.get(&l.id)) {
            Some(o) => *o,
            None => self.place(l.id, w, h)?,
        };
        if self.live_n.get(&l.id) != Some(&cur.n) {
            let mut buf = std::mem::take(&mut self.unpack);
            let px = cur.frame.unpack(&mut buf);
            if fw <= w && fh <= h {
                self.upload(o.0, o.1, fw, fh, px);
            }
            self.unpack = buf;
            self.live_n.insert(l.id, cur.n);
        }
        Some(o)
    }

    fn rasterize(&mut self) -> Result<()> {
        let gl = self.gl.clone();
        let mut g = gl.borrow_mut();
        if g.pending.is_empty() {
            return Ok(());
        }
        let g = &mut *g;
        let m = g.fonts.metrics;
        let aa = if g.fonts.aliased { D2D1_TEXT_ANTIALIAS_MODE_ALIASED } else { D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE };
        // Bloques y lineas de caja: a mano, directo a la textura (despues de Direct2D).
        let mut custom = Vec::new();
        unsafe {
            self.d2d.SetTarget(&g.atlas.target);
            self.d2d.BeginDraw();
            for (slot, text, style, wide) in std::mem::take(&mut g.pending) {
                let x = (slot % g.atlas.cols) * m.cell_w;
                let y = (slot / g.atlas.cols) * m.cell_h;
                let mut chars = text.chars();
                if let (true, false, Some(c), None) = (g.fonts.xterm, wide, chars.next(), chars.next()) {
                    if crate::glyphs::is_custom(c) {
                        if let Some(a) = crate::glyphs::draw(c, m.cell_w, m.cell_h, g.fonts.scale) {
                            custom.push((x, y, a));
                            continue;
                        }
                    }
                }
                let w = if wide { m.cell_w * 2 } else { m.cell_w };
                let rect = D2D_RECT_F { left: x as f32, top: y as f32, right: (x + w) as f32, bottom: (y + m.cell_h) as f32 };
                // La letra corrida para quedar centrada si la celda es mas ancha o angosta que su avance.
                let dx = g.fonts.pad_x * if wide { 2.0 } else { 1.0 };
                let text_rect = D2D_RECT_F { left: rect.left + dx, right: rect.right + dx, ..rect };
                self.d2d.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
                // Como Chromium con ClearType prendido: la cobertura de ClearType (blanco sobre negro
                // opaco, sin gamma) y el shader promedia los tres canales. Los anchos (emoji, CJK)
                // siguen en gris sobre transparente, por los colores de los emoji.
                let ct = g.fonts.cleartype.as_ref().filter(|_| !wide);
                if let Some(params) = ct {
                    self.d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                    self.d2d.SetTextRenderingParams(params);
                    self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
                } else {
                    self.d2d.SetTextAntialiasMode(aa);
                    self.d2d.SetTextRenderingParams(None);
                    self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                }
                let t: Vec<u16> = text.encode_utf16().collect();
                let fmt = &g.fonts.formats[style as usize & 3];
                // Una letra de una celda que sale del respaldo de Windows mas ancha que la celda (el
                // signo de reemplazo de Segoe UI Symbol, que deja una UTF-8 rota): achicada hasta
                // entrar, centrada en el alto. Si no, el recorte de la celda dejaba media letra.
                let spill = style & SPILL != 0;
                let icon = if (wide && !spill) || !icon_candidate(&text) {
                    None
                } else {
                    let c = text.chars().next().unwrap_or(' ');
                    ink(&self.dwrite, &t, fmt).and_then(|(l, r)| {
                        if spill {
                            Some(icon_spill(l, r, m.cell_w as f32, g.fonts.pad_x))
                        } else {
                            icon_fit(c, l, r, m.cell_w as f32)
                        }
                    })
                };
                if let Some((sx, sy, tx)) = icon {
                    // La tinta centrada (y achicada si no entra); el alto, desde el centro de la celda.
                    let cy = rect.top + m.cell_h as f32 / 2.0;
                    self.d2d.SetTransform(&windows_numerics::Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: sy, M31: rect.left * (1.0 - sx) + tx, M32: cy * (1.0 - sy) });
                    let r = D2D_RECT_F { right: rect.left + 4.0 * w as f32 / sx, ..rect };
                    self.d2d.DrawText(&t, fmt, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
                    self.d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
                    self.d2d.PopAxisAlignedClip();
                    continue;
                }
                let fit = if wide || !fit_candidate(&text) { 1.0 } else { fit_scale(advance(&self.dwrite, &t, fmt), m.cell_w as f32) };
                if fit < 1.0 {
                    let cy = rect.top + m.cell_h as f32 / 2.0;
                    self.d2d.SetTransform(&windows_numerics::Matrix3x2 { M11: fit, M12: 0.0, M21: 0.0, M22: fit, M31: rect.left * (1.0 - fit), M32: cy * (1.0 - fit) });
                    let r = D2D_RECT_F { right: rect.left + w as f32 / fit + 1.0, ..rect };
                    self.d2d.DrawText(&t, fmt, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
                    self.d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
                    self.d2d.PopAxisAlignedClip();
                    continue;
                }
                let layout = g.fonts.typography.as_ref().and_then(|typo| {
                    // Con caracteristicas OpenType: un layout con la tipografia (DrawText no la lleva).
                    let l = self.dwrite.CreateTextLayout(&t, fmt, text_rect.right - text_rect.left, text_rect.bottom - text_rect.top).ok()?;
                    l.SetTypography(typo, DWRITE_TEXT_RANGE { startPosition: 0, length: t.len() as u32 }).ok()?;
                    Some(l)
                });
                if let Some(l) = layout {
                    self.d2d.DrawTextLayout(windows_numerics::Vector2 { X: text_rect.left, Y: text_rect.top }, &l, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                } else {
                    self.d2d.DrawText(&t, fmt, &text_rect, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
                }
                self.d2d.PopAxisAlignedClip();
            }
            self.d2d.EndDraw(None, None)?;
            self.d2d.SetTarget(None);
            self.d2d.SetTextRenderingParams(None);
            self.d2d.SetTextAntialiasMode(aa);
            for (x, y, a) in custom {
                // Blanco premultiplicado. Los bordes a medio pixel salen en Ethereon un poco mas
                // llenos que la cobertura exacta (0,5 -> 0,515, 0,125 -> 0,133): medido en la captura.
                let px: Vec<u32> = a
                    .iter()
                    .map(|&v| {
                        let c = v as f32 / 255.0;
                        ((c + 0.07 * c * (1.0 - c)) * 255.0).round() as u32 * 0x0101_0101
                    })
                    .collect();
                let b = D3D11_BOX { left: x, top: y, front: 0, right: x + m.cell_w, bottom: y + m.cell_h, back: 1 };
                self.ctx.UpdateSubresource(&g.atlas.tex, 0, Some(&b), px.as_ptr() as *const _, m.cell_w * 4, 0);
            }
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        if width == self.width && height == self.height && self.rtv.is_some() {
            return Ok(());
        }
        self.rtv = None;
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.Flush();
            let Some(swap) = &self.swap else { return Ok(()) };
            swap.ResizeBuffers(0, width.max(1), height.max(1), DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn draw(&mut self, cells: &[GpuCell], consts: &Consts, quads: &[Quad]) -> Result<()> {
        crate::trace::mark_once("draw-start");
        self.rasterize()?;
        self.ui_rasterize()?;
        crate::trace::mark_once("raster");
        unsafe {
            if self.rtv.is_none() {
                let Some(swap) = &self.swap else { return Ok(()) };
                let back: ID3D11Texture2D = swap.GetBuffer(0)?;
                let mut rtv = None;
                self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
                self.rtv = rtv;
            }
            let n = cells.len().max(1);
            if self.cells.as_ref().map(|c| c.2 < n).unwrap_or(true) {
                let cap = n.next_power_of_two();
                let stride = std::mem::size_of::<GpuCell>();
                let buf = buffer(&self.device, (cap * stride) as u32, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, stride as u32)?;
                let mut srv = None;
                self.device.CreateShaderResourceView(&buf, None, Some(&mut srv))?;
                self.cells = Some((buf, srv.unwrap(), cap));
            }
            let (cbuf, csrv, _) = self.cells.as_ref().unwrap();
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(cells.as_ptr(), map.pData as *mut GpuCell, cells.len());
            self.ctx.Unmap(cbuf, 0);
            let g = self.gl.borrow();
            let xterm = g.fonts.xterm;
            let consts = Consts {
                text: g.fonts.cleartype.is_some() as u32,
                img_smooth: xterm as u32,
                img_offset: if xterm { image_offset(consts.origin, g.fonts.scale) } else { [0.0; 2] },
                cursor: self.fx.cursor.unwrap_or(consts.cursor),
                // Sin composicion (cadena opaca) el alfa no se ve: opaca siempre.
                opacity: if self.comp.is_some() { self.fx.opacity } else { 1.0 },
                dim: self.fx.dim,
                ..*consts
            };
            self.ctx.Map(&self.consts, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(&consts as *const Consts, map.pData as *mut Consts, 1);
            self.ctx.Unmap(&self.consts, 0);

            let vp = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: self.width as f32, Height: self.height as f32, MinDepth: 0.0, MaxDepth: 1.0 };
            self.ctx.RSSetViewports(Some(&[vp]));
            // Con un overlay, la terminal va a su textura y los shaders la llevan a la pantalla.
            let over = self.over.target(&self.device, self.width, self.height);
            self.ctx.OMSetRenderTargets(Some(&[over.clone().or_else(|| self.rtv.clone())]), None);
            self.ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.IASetInputLayout(None);
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx.PSSetShader(&self.ps, None);
            self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            let img = self.images.as_ref().map(|a| a.srv.clone());
            self.ctx.PSSetShaderResources(0, Some(&[Some(csrv.clone()), Some(g.atlas.srv.clone()), img]));
            drop(g);
            self.ctx.Draw(3, 0);
            // Los recursos atados no pueden ser destino de Direct2D en el proximo cuadro.
            self.ctx.PSSetShaderResources(0, Some(&[None, None, None]));
            if let (Some(_), Some(back)) = (over, &self.rtv) {
                self.over.run(&self.ctx, &self.vs, back);
            }
            self.ui_draw(quads)?;
            self.present()
        }
    }

    unsafe fn present(&mut self) -> Result<()> {
        if let Some(swap) = &self.swap {
            // Los paneles de embed comparten el dispositivo, que deja un solo cuadro en cola:
            // esperando el refresco, cada panel que se dibuja en la misma vuelta esperaria al
            // anterior. Sin esperar, DWM igual compone una vez por refresco (sin cortes).
            let r = match fake_loss(&self.device) {
                Some(e) => e,
                None => swap.Present(if self.share { 0 } else { 1 }, DXGI_PRESENT(0)),
            };
            if let Err(e) = r.ok() {
                if lost(&self.device, &e) {
                    self.over.blame();
                }
                return Err(e);
            }
            self.over.hidden = r == windows::Win32::Foundation::DXGI_STATUS_OCCLUDED;
        }
        Ok(())
    }

    /// Solo un cuadro nuevo del overlay, sobre la terminal del ultimo `draw`. false: no se puede (no
    /// hay overlay, cambio el tamaño): hay que dibujar todo.
    pub fn draw_over(&mut self, quads: &[Quad]) -> Result<bool> {
        let Some(back) = self.rtv.clone().filter(|_| self.over.ready(self.width, self.height)) else { return Ok(false) };
        unsafe {
            let vp = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: self.width as f32, Height: self.height as f32, MinDepth: 0.0, MaxDepth: 1.0 };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.over.run(&self.ctx, &self.vs, &back);
            self.ui_draw(quads)?;
            self.present()?;
        }
        Ok(true)
    }

    /// Le dice a los overlays donde quedaron la grilla y el cursor del ultimo `view::build`. `shift`:
    /// las columnas que se corrio el cover del diseño para quedar centrado (cover/design.rs); el
    /// overlay del cover ve la grilla empezar ahi, asi lo que busca en la columna 1 lo encuentra. El
    /// vivo ve la grilla entera.
    pub fn place_over(&mut self, c: &Consts, scale: f32, shift: u16) {
        let whole = over_place(c, scale, 0, None).0;
        let (grid, cell, scale, cursor) = over_place(c, scale, shift, self.cursor_cell);
        self.over.place([grid, whole], cell, scale, cursor);
    }

    /// Le dice al overlay donde quedo el cover del ultimo `view::build` (`Emu::cover_place`), en
    /// pixeles de la pantalla como la grilla de `place_over`. `mine`: el overlay es el del diseño
    /// del cover.
    pub fn place_cover(&mut self, c: &Consts, p: crate::cover::place::Place, mine: bool) {
        let (_, cell, _, _) = over_place(c, 1.0, 0, None);
        self.over.place_cover(p.shown([c.origin[0] as f32, c.origin[1] as f32], cell, mine));
    }

    /// Sin ventana: el tamaño de lo que se dibuja.
    pub fn canvas(&mut self, w: u32, h: u32) -> Result<()> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        unsafe {
            let (mut t, mut rtv) = (None, None);
            self.device.CreateTexture2D(&d, None, Some(&mut t))?;
            let t: ID3D11Texture2D = t.ok_or_else(windows::core::Error::empty)?;
            self.device.CreateRenderTargetView(&t, None, Some(&mut rtv))?;
            (self.canvas, self.rtv, self.width, self.height) = (Some(t), rtv, w, h);
        }
        Ok(())
    }

    /// Lo dibujado en `canvas`, opaco. Espera a la placa de video.
    pub fn read_back(&self) -> Result<crate::cover::style::Img> {
        let Some(src) = &self.canvas else { return Err(windows::core::Error::empty()) };
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut t = None;
            self.device.CreateTexture2D(&d, None, Some(&mut t))?;
            let t: ID3D11Texture2D = t.ok_or_else(windows::core::Error::empty)?;
            self.ctx.CopyResource(&t, src);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut px = Vec::with_capacity((d.Width * d.Height) as usize);
            for y in 0..d.Height as usize {
                let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize) as *const u32, d.Width as usize);
                px.extend(row.iter().map(|p| p | 0xFF00_0000));
            }
            self.ctx.Unmap(&t, 0);
            Ok(crate::cover::style::Img { w: d.Width, h: d.Height, px })
        }
    }

    /// Espera a que la placa de video termine lo que tiene pendiente (una consulta de evento: sin
    /// copiar nada a la memoria).
    pub fn finish(&self) {
        unsafe {
            let d = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
            let mut q = None;
            if self.device.CreateQuery(&d, Some(&mut q)).is_err() {
                return;
            }
            let Some(q) = q else { return };
            self.ctx.End(&q);
            let mut done = 0i32;
            let t0 = std::time::Instant::now();
            // Mientras no termino no escribe nada (S_FALSE); un dispositivo perdido da error.
            while done == 0 && self.ctx.GetData(&q, Some(&mut done as *mut i32 as *mut _), 4, 0).is_ok() {
                if t0.elapsed() > std::time::Duration::from_secs(10) {
                    break;
                }
                std::thread::yield_now();
            }
        }
    }

    pub fn atlas_cols(&self) -> u32 {
        self.gl.borrow().atlas.cols
    }

    /// Dibuja con alfa (fondo transparente, ver `swap_chain`).
    pub fn translucent(&self) -> bool {
        self.comp.is_some()
    }
}

/// Lo que ve el overlay (`place_over`): la grilla (izquierda corrida `shift` columnas, arriba,
/// derecha, abajo), la celda, `Scale` y el cursor, en pixeles de la pantalla. La vista previa de
/// settings va achicada: `zoom` son pixeles de la grilla por pixel de la pantalla (cells.hlsl), asi
/// que en la pantalla una celda mide `cell / zoom` y `Scale` tambien se achica (lo que se dibuja con
/// `DOT * Scale`, una mascota, queda del tamaño que tendria en esa ventana). Multiplicar por `zoom`
/// corria `Grid.x` (con el cover centrado) a la mitad del dibujo: el overlay no encontraba sus
/// celdas marca y no dibujaba nada.
fn over_place(c: &Consts, scale: f32, shift: u16, cursor_cell: Option<(usize, usize, bool)>) -> ([f32; 4], [f32; 2], f32, Option<[f32; 4]>) {
    let z = if c.zoom > 0.0 { c.zoom.max(1.0) } else { 1.0 };
    let cell = [c.cell[0] as f32 / z, c.cell[1] as f32 / z];
    let (x, y) = (c.origin[0] as f32, c.origin[1] as f32);
    let cursor = cursor_cell.map(|(col, row, wide)| [x + col as f32 * cell[0], y + row as f32 * cell[1], cell[0] * if wide { 2.0 } else { 1.0 }, cell[1]]);
    let right = x + c.grid[0] as f32 * cell[0];
    let left = (x + shift as f32 * cell[0]).min(right - cell[0]).max(x);
    ([left, y, right, y + c.grid[1] as f32 * cell[1]], cell, scale / z, cursor)
}

/// Si una letra de una celda puede salir mas ancha que la celda y hay que medirla: una sola, fuera
/// de ASCII y de los iconos (uso privado: los de Nerd Font ya vienen a la medida, y las fuentes de la
/// lista tienen su escala en el respaldo).
fn fit_candidate(text: &str) -> bool {
    let mut it = text.chars();
    let (Some(c), None) = (it.next(), it.next()) else { return false };
    let v = c as u32;
    v > 0x7F && !(0xE000..=0xF8FF).contains(&v) && v < 0xF0000
}

/// Los iconos que salen de Symbols Nerd Font Mono: el unicode-range de Ethereon (term-fonts.css).
const NERD: [(u32, u32); 6] = [(0x23FB, 0x23FE), (0x2665, 0x2665), (0x26A1, 0x26A1), (0x2B58, 0x2B58), (0xE000, 0xF8FF), (0xF0000, 0xFFFFD)];

/// Si `text` es un solo icono de Nerd Font (ver `icon_fit`).
fn icon_candidate(text: &str) -> bool {
    let mut it = text.chars();
    let (Some(c), None) = (it.next(), it.next()) else { return false };
    NERD.iter().any(|&(a, b)| (a..=b).contains(&(c as u32)))
}

/// Donde va un icono cuya tinta (de `l` a `r` pixeles desde el borde izquierdo) se sale de una
/// celda de `cell_w`: escala horizontal, vertical y corrimiento en x. Symbols Nerd Font Mono avanza
/// 1 em y la celda tiene 0,6 (JetBrains Mono) o 0,5 (PxPlus): sin esto el recorte de la celda dejaba
/// la mitad izquierda (la rama de git salia como una barra y el gato de GitHub como un parentesis).
/// La tinta queda centrada y, si no entra, achicada; los separadores de powerline (E0B0-E0D7) se
/// angostan sin cambiar el alto, para que sigan pegados arriba y abajo. `None` si ya entra.
fn icon_fit(c: char, l: f32, r: f32, cell_w: f32) -> Option<(f32, f32, f32)> {
    if l >= -0.5 && r <= cell_w + 0.5 {
        return None;
    }
    let ink = (r - l).max(1.0);
    let s = (cell_w / ink).min(1.0);
    let sy = if (0xE0B0..=0xE0D7).contains(&(c as u32)) { 1.0 } else { s };
    Some((s, sy, (cell_w - ink * s) / 2.0 - l * s))
}

/// Si el icono `c` puede seguir en la celda de al lado cuando es un espacio, como en Windows
/// Terminal y WezTerm: asi sale del tamaño de la letra (el gato de GitHub de oh-my-posh) y no
/// achicado a una celda. Los separadores de powerline no: tienen que tocar los bordes de la suya.
pub fn spills(c: char) -> bool {
    let v = c as u32;
    let mut b = [0u8; 4];
    icon_candidate(c.encode_utf8(&mut b)) && !(0xE0B0..=0xE0D7).contains(&v) && !crate::glyphs::is_custom(c)
}

/// Donde va un icono que puede usar dos celdas (la suya y un espacio): en su lugar, como lo
/// pone la fuente (con el corrimiento `pad` de la celda), y entero. Solo si asi se sale de las
/// dos, centrado y achicado hasta entrar.
fn icon_spill(l: f32, r: f32, cell_w: f32, pad: f32) -> (f32, f32, f32) {
    let two = 2.0 * cell_w;
    if l + pad >= -0.5 && r + pad <= two + 0.5 {
        return (1.0, 1.0, pad);
    }
    let ink = (r - l).max(1.0);
    let s = (two / ink).min(1.0);
    (s, s, (two - ink * s) / 2.0 - l * s)
}

/// Escala para que un avance de `adv` pixeles entre en la celda: 1 si entra o pasa el borde hasta
/// la mitad de una celda (con xterm la celda es el avance redondeado para abajo: todas pasan un
/// poco, ≡ del respaldo un 27 %; esas se ven como siempre).
fn fit_scale(adv: f32, cell_w: f32) -> f32 {
    if adv > cell_w * 1.5 {
        cell_w / adv
    } else {
        1.0
    }
}

/// El avance de `t` con el formato (con el respaldo), en pixeles. 0 si no se puede medir.
unsafe fn advance(dw: &IDWriteFactory2, t: &[u16], fmt: &IDWriteTextFormat) -> f32 {
    let Ok(l) = dw.CreateTextLayout(t, fmt, 4096.0, 1024.0) else { return 0.0 };
    let mut tm = DWRITE_TEXT_METRICS::default();
    if l.GetMetrics(&mut tm).is_err() {
        return 0.0;
    }
    tm.widthIncludingTrailingWhitespace
}

/// Donde empieza y termina la tinta de `t` con el formato (con el respaldo), en pixeles desde el
/// origen. `None` si no se puede medir.
unsafe fn ink(dw: &IDWriteFactory2, t: &[u16], fmt: &IDWriteTextFormat) -> Option<(f32, f32)> {
    const W: f32 = 4096.0;
    let l = dw.CreateTextLayout(t, fmt, W, 1024.0).ok()?;
    let o = l.GetOverhangMetrics().ok()?;
    // Lo que la tinta se sale de la caja del layout (alineado a la izquierda, de `W` de ancho).
    Some((-o.left, W + o.right))
}

/// Las familias monoespaciadas instaladas, con las que vienen adentro primero (JetBrains Mono),
/// para el selector de fuentes de settings (`IDWriteFont1::IsMonospacedFont`). Recorre las fuentes
/// del sistema la primera vez que se pide (nunca al arrancar) y queda guardada.
pub fn monospace_families() -> Vec<String> {
    static CACHE: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| unsafe { list_monospace() }.unwrap_or_else(|_| vec!["JetBrains Mono".into()])).clone()
}

unsafe fn list_monospace() -> Result<Vec<String>> {
    let dw: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let mut coll = None;
    dw.GetSystemFontCollection(&mut coll, false)?;
    let Some(coll) = coll else { return Ok(vec!["JetBrains Mono".into()]) };
    let mut found = Vec::new();
    for i in 0..coll.GetFontFamilyCount() {
        let Ok(fam) = coll.GetFontFamily(i) else { continue };
        let Ok(font) = fam.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL) else { continue };
        let mono = font.cast::<IDWriteFont1>().map(|f| f.IsMonospacedFont().as_bool()).unwrap_or(false);
        // Los simbolos (Wingdings, Marlett) dicen ser de ancho fijo y no sirven para texto.
        if !mono || font.IsSymbolFont().as_bool() {
            continue;
        }
        if let Some(name) = fam.GetFamilyNames().ok().and_then(|n| localized(&n)) {
            found.push(name);
        }
    }
    found.sort_by_key(|n| n.to_lowercase());
    found.dedup();
    let mut out = vec!["JetBrains Mono".to_string()];
    out.extend(found.into_iter().filter(|n| n != "JetBrains Mono"));
    Ok(out)
}

/// El nombre en ingles (o el primero que haya).
unsafe fn localized(n: &IDWriteLocalizedStrings) -> Option<String> {
    let mut idx = 0u32;
    let mut exists = windows::core::BOOL(0);
    let _ = n.FindLocaleName(&HSTRING::from("en-us"), &mut idx, &mut exists);
    if !exists.as_bool() {
        idx = 0;
    }
    let len = n.GetStringLength(idx).ok()?;
    let mut buf = vec![0u16; len as usize + 1];
    n.GetString(idx, &mut buf).ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Las caracteristicas OpenType de una sola letra que trae la familia (tabla GSUB): etiqueta y
/// descripcion, para las casillas de settings (`font.features`). Las de ligaduras y contexto no
/// se ofrecen (el atlas dibuja letra por letra).
pub fn font_features(family: &str) -> Vec<(String, String)> {
    unsafe { features_of(family) }.unwrap_or_default()
}

unsafe fn features_of(family: &str) -> Option<Vec<(String, String)>> {
    let dw: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
    let (w, s) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL);
    let own = if family == "JetBrains Mono" || family == "Symbols Nerd Font Mono" { embedded(&dw) } else { None };
    let font = own.as_ref().and_then(|e| find_font(&dw, Some(&e.main), family, w, s)).or_else(|| find_font(&dw, None, family, w, s))?;
    let face = font.CreateFontFace().ok()?;
    let mut data = std::ptr::null_mut();
    let mut size = 0u32;
    let mut ctx = std::ptr::null_mut();
    let mut exists = windows::core::BOOL(0);
    face.TryGetFontTable(u32::from_le_bytes(*b"GSUB"), &mut data, &mut size, &mut ctx, &mut exists).ok()?;
    if !exists.as_bool() {
        return Some(Vec::new());
    }
    let table = std::slice::from_raw_parts(data as *const u8, size as usize).to_vec();
    face.ReleaseFontTable(ctx);
    Some(gsub_features(&table))
}

/// Las etiquetas de la lista de caracteristicas de una tabla GSUB, sin repetir, solo las que
/// cambian una letra por otra.
fn gsub_features(t: &[u8]) -> Vec<(String, String)> {
    let be16 = |at: usize| t.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let Some(list) = be16(6) else { return Vec::new() };
    let Some(n) = be16(list) else { return Vec::new() };
    let mut out: Vec<(String, String)> = Vec::new();
    for i in 0..n {
        let at = list + 2 + i * 6;
        let Some(tag) = t.get(at..at + 4) else { break };
        let tag = String::from_utf8_lossy(tag).to_string();
        if out.iter().any(|(t, _)| *t == tag) {
            continue;
        }
        if let Some(d) = describe_feature(&tag) {
            out.push((tag, d));
        }
    }
    out.sort();
    out
}

fn describe_feature(tag: &str) -> Option<String> {
    let num = |p: &str| tag.strip_prefix(p).and_then(|n| n.parse::<u32>().ok());
    if let Some(n) = num("ss") {
        return Some(format!("Stylistic set {n}"));
    }
    if let Some(n) = num("cv") {
        return Some(format!("Character variant {n}"));
    }
    Some(
        match tag {
            "zero" => "Slashed zero",
            "salt" => "Stylistic alternates",
            "onum" => "Oldstyle figures",
            "lnum" => "Lining figures",
            "tnum" => "Tabular figures",
            "pnum" => "Proportional figures",
            "case" => "Case-sensitive forms",
            "sups" => "Superscript",
            "subs" => "Subscript",
            "sinf" => "Scientific inferiors",
            "ordn" => "Ordinals",
            "smcp" => "Small capitals",
            "c2sc" => "Capitals to small capitals",
            "hist" => "Historical forms",
            _ => return None,
        }
        .to_string(),
    )
}

/// Corrimiento de la capa de imagenes de Ethereon respecto de la grilla (que empieza en
/// `origin`), en pixeles de la pantalla. El texto de xterm cae en pixeles enteros, pero la capa del
/// addon de imagenes queda donde la pone el CSS: el contenido de la terminal empieza 12 + 1 + 12
/// px CSS a la izquierda de la ventana y 46 + 12 + 1 + 10 desde arriba (ver chrome.rs), que a
/// 125 % no son pixeles enteros. En vertical eso da justo lo medido en la captura (0,75 px); en
/// horizontal la captura dice 0,3 px y no -0,25: se suma la diferencia cuando la escala deja
/// fracciones. Vale para la grilla de una ventana con su barra: en otro lado (un panel de embed, la
/// vista previa, `--check-design`) no hay con que compararse y la imagen va justo en sus celdas.
fn image_offset(origin: [u32; 2], s: f32) -> [f32; 2] {
    let (x, y) = (25.0 * s, 69.0 * s);
    let fudge = if x.fract() != 0.0 { 0.55 } else { 0.0 };
    let o = [origin[0] as f32 - x + fudge, origin[1] as f32 - y];
    if o.iter().all(|v| v.abs() < 2.0) { o } else { [0.0; 2] }
}

pub(crate) unsafe fn buffer(device: &ID3D11Device, size: u32, bind: D3D11_BIND_FLAG, misc: u32, stride: u32) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: size,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: misc,
        StructureByteStride: stride,
    };
    let mut b = None;
    device.CreateBuffer(&desc, None, Some(&mut b))?;
    Ok(b.unwrap())
}

/// Los shaders compilados por build.rs (vacios si alli no se pudo: se compilan al arrancar, ~35 ms).
const CELLS_VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cells_vs.cso"));
const CELLS_PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cells_ps.cso"));

/// El bytecode ya compilado o, si no hay, compilado ahora.
pub(crate) unsafe fn bytecode(pre: &[u8], src: &str, entry: &str, target: &str) -> Result<Vec<u8>> {
    if pre.is_empty() {
        compile_src(src, entry, target)
    } else {
        Ok(pre.to_vec())
    }
}

#[allow(dead_code)]
unsafe fn compile(entry: &str, target: &str) -> Result<Vec<u8>> {
    compile_src(SHADER, entry, target)
}

/// El ultimo dispositivo perdido que ya se conto (`lost`).
static TOLD: AtomicUsize = AtomicUsize::new(0);

/// Un `Present` que fallo porque se perdio la placa de video (un TDR, un driver nuevo, a veces al
/// volver de suspender): se rehace todo (`App::recover_gpu`), y queda en events.rs con el motivo, una
/// vez por dispositivo. `true`: la primera vez, y lo que la colgo fue lo que dibuja Etherm.
fn lost(device: &ID3D11Device, e: &windows::core::Error) -> bool {
    let me = device.as_raw() as usize;
    if ![DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DEVICE_HUNG].contains(&e.code()) || TOLD.swap(me, Ordering::AcqRel) == me {
        return false;
    }
    let why = unsafe { device.GetDeviceRemovedReason() }.err().map_or(HRESULT(0), |r| r.code());
    crate::events::note(&format!("graphics device lost: Present {:#010x}, reason {:#010x}", e.code().0 as u32, why.0 as u32));
    why == DXGI_ERROR_DEVICE_HUNG
}

/// Pruebas (`ETHERM_TEST=1`): con `ETHERM_TEST_LOSE_GPU=N`, el dispositivo que dibuja el cuadro N se da
/// por perdido. No hay otra forma: D3D11 no deja perder uno a proposito.
static FAKE_LOST: AtomicUsize = AtomicUsize::new(0);

fn fake_loss(device: &ID3D11Device) -> Option<HRESULT> {
    static LEFT: std::sync::OnceLock<AtomicUsize> = std::sync::OnceLock::new();
    if !crate::test_mode() {
        return None;
    }
    let left = LEFT.get_or_init(|| AtomicUsize::new(std::env::var("ETHERM_TEST_LOSE_GPU").ok().and_then(|n| n.parse().ok()).unwrap_or(0)));
    let n = left.load(Ordering::Acquire);
    left.store(n.saturating_sub(1), Ordering::Release);
    if n == 1 {
        FAKE_LOST.store(device.as_raw() as usize, Ordering::Release);
    }
    (FAKE_LOST.load(Ordering::Acquire) == device.as_raw() as usize).then_some(DXGI_ERROR_DEVICE_REMOVED)
}

fn is_lost(device: &ID3D11Device) -> bool {
    unsafe { device.GetDeviceRemovedReason() }.is_err() || FAKE_LOST.load(Ordering::Acquire) == device.as_raw() as usize
}

pub(crate) unsafe fn compile_src(src: &str, entry: &str, target: &str) -> Result<Vec<u8>> {
    let mut code = None;
    let mut errors = None;
    let entry = std::ffi::CString::new(entry).unwrap();
    let target = std::ffi::CString::new(target).unwrap();
    let r = D3DCompile(
        src.as_ptr() as *const _,
        src.len(),
        PCSTR::null(),
        None,
        None,
        PCSTR(entry.as_ptr() as *const u8),
        PCSTR(target.as_ptr() as *const u8),
        D3DCOMPILE_OPTIMIZATION_LEVEL3,
        0,
        &mut code,
        Some(&mut errors),
    );
    if let Err(e) = r {
        if let Some(err) = errors {
            let msg = std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize());
            return Err(windows::core::Error::new(e.code(), String::from_utf8_lossy(msg).to_string()));
        }
        return Err(e);
    }
    let code = code.unwrap();
    Ok(std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize()).to_vec())
}

const D3DCOMPILE_OPTIMIZATION_LEVEL3: u32 = 1 << 15;

/// El vertex shader de pantalla entera, para probar los overlays sin renderer (cover/overlay.rs).
#[cfg(test)]
pub(crate) unsafe fn test_vs(device: &ID3D11Device) -> Result<ID3D11VertexShader> {
    shaders(device).map(|s| s.0)
}

unsafe fn shaders(device: &ID3D11Device) -> Result<(ID3D11VertexShader, ID3D11PixelShader)> {
    let vsb = bytecode(CELLS_VS, SHADER, "vs", "vs_4_0")?;
    let psb = bytecode(CELLS_PS, SHADER, "ps", "ps_4_0")?;
    let mut vs = None;
    let mut ps = None;
    device.CreateVertexShader(&vsb, None, Some(&mut vs))?;
    device.CreatePixelShader(&psb, None, Some(&mut ps))?;
    Ok((vs.unwrap(), ps.unwrap()))
}

unsafe fn make_atlas(device: &ID3D11Device, d2d: &ID2D1DeviceContext, m: Metrics) -> Result<Atlas> {
    let size = 2048u32;
    let cols = (size / m.cell_w).max(2);
    let rows = (size / m.cell_h).max(1);
    let desc = D3D11_TEXTURE2D_DESC {
        Width: cols * m.cell_w,
        Height: rows * m.cell_h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    device.CreateTexture2D(&desc, None, Some(&mut tex))?;
    let tex: ID3D11Texture2D = tex.unwrap();
    let mut srv = None;
    device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
    let surface: IDXGISurface = tex.cast()?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: ManuallyDrop::new(None),
    };
    let target = d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
    Ok(Atlas { tex, srv: srv.unwrap(), target, cols, capacity: cols * rows })
}

unsafe fn make_image_atlas(device: &ID3D11Device) -> Result<ImageAtlas> {
    let size = 4096u32;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size,
        Height: size,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    device.CreateTexture2D(&desc, None, Some(&mut tex))?;
    let tex: ID3D11Texture2D = tex.unwrap();
    let mut srv = None;
    device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
    Ok(ImageAtlas { tex, srv: srv.unwrap(), size, shelf: (0, 0, 0), placed: HashMap::new() })
}

// Fuentes adentro del exe: JetBrains Mono (la del tema neovim de Ethereon y la de la barra) como
// woff2 de @fontsource (latin y latin-ext, 400 y 700; OFL) y Symbols Nerd Font Mono (MIT, la misma
// que usa Ethereon) para los iconos. Asi Etherm se ve igual aunque no esten instaladas.
const JBM: [&[u8]; 2] = [include_bytes!("../fonts/JetBrainsMono-Regular-latin.woff2"), include_bytes!("../fonts/JetBrainsMono-Bold-latin.woff2")];
const JBM_EXT: [&[u8]; 2] = [include_bytes!("../fonts/JetBrainsMono-Regular-latin-ext.woff2"), include_bytes!("../fonts/JetBrainsMono-Bold-latin-ext.woff2")];
const SYMBOLS: &[u8] = include_bytes!("../../ethereon/src/fonts/SymbolsNerdFontMono-Regular.ttf");

#[derive(Clone)]
struct Embedded {
    /// JetBrains Mono (latin, regular y negrita) y Symbols Nerd Font Mono.
    main: IDWriteFontCollection,
    /// JetBrains Mono latin-ext: la misma familia en otra coleccion (en una sola, DirectWrite se
    /// quedaria con un archivo por peso y el otro rango no se veria). Va de respaldo de la principal.
    ext: Option<IDWriteFontCollection>,
}

/// Arma las colecciones con los bytes del exe (DirectWrite desempaca el woff2). Una vez por
/// renderer, sin recorrer las fuentes del sistema. Sin DirectWrite 3 (Windows viejo), `None`:
/// quedan las instaladas.
unsafe fn embedded(dw: &IDWriteFactory2) -> Option<Embedded> {
    let f5: IDWriteFactory5 = dw.cast().ok()?;
    let loader = f5.CreateInMemoryFontFileLoader().ok()?;
    f5.RegisterFontFileLoader(&loader).ok()?;
    let woff2 = |bytes: &[u8]| -> Option<IDWriteFontFile> {
        let stream = f5.UnpackFontFile(DWRITE_CONTAINER_TYPE_WOFF2, bytes.as_ptr() as *const _, bytes.len() as u32).ok()?;
        let size = stream.GetFileSize().ok()?;
        let mut start = std::ptr::null_mut();
        let mut ctx = std::ptr::null_mut();
        stream.ReadFileFragment(&mut start, 0, size, &mut ctx).ok()?;
        // Sin dueño: el cargador se hace una copia de los bytes desempacados (unos 50 KB).
        let file = loader.CreateInMemoryFontFileReference(&f5, start as *const _, size as u32, None).ok();
        stream.ReleaseFileFragment(ctx);
        file
    };
    let collection = |files: &[IDWriteFontFile]| -> Option<IDWriteFontCollection> {
        let builder = f5.CreateFontSetBuilder().ok()?;
        for f in files {
            builder.AddFontFile(f).ok()?;
        }
        let set = builder.CreateFontSet().ok()?;
        f5.CreateFontCollectionFromFontSet(&set).ok()?.cast().ok()
    };
    let mut main: Vec<IDWriteFontFile> = JBM.iter().filter_map(|b| woff2(b)).collect();
    // Los iconos (2,6 MB) se leen de los bytes del exe, sin copiarlos: el dueño es la fabrica,
    // que vive todo el programa.
    let owner: windows::core::IUnknown = f5.cast().ok()?;
    if let Ok(f) = loader.CreateInMemoryFontFileReference(&f5, SYMBOLS.as_ptr() as *const _, SYMBOLS.len() as u32, &owner) {
        main.push(f);
    }
    let ext: Vec<IDWriteFontFile> = JBM_EXT.iter().filter_map(|b| woff2(b)).collect();
    Some(Embedded { main: collection(&main)?, ext: collection(&ext) })
}

/// Busca la familia en `coll` o, sin coleccion, en las instaladas (las del usuario incluidas).
unsafe fn find_font(dw: &IDWriteFactory2, coll: Option<&IDWriteFontCollection>, family: &str, weight: DWRITE_FONT_WEIGHT, style: DWRITE_FONT_STYLE) -> Option<IDWriteFont> {
    let coll = match coll {
        Some(c) => c.clone(),
        None => {
            let mut c = None;
            dw.GetSystemFontCollection(&mut c, false).ok()?;
            c?
        }
    };
    let mut idx = 0u32;
    let mut exists = windows::core::BOOL(0);
    coll.FindFamilyName(&HSTRING::from(family), &mut idx, &mut exists).ok()?;
    if !exists.as_bool() {
        return None;
    }
    coll.GetFontFamily(idx).ok()?.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style).ok()
}

/// Ancho de avance de "0" y medidas verticales de una fuente, en pixeles para `px` de tamano.
unsafe fn font_metrics(font: &IDWriteFont, px: f32) -> Option<(f32, f32, f32, f32, f32, f32)> {
    let mut fm = DWRITE_FONT_METRICS::default();
    font.GetMetrics(&mut fm);
    let face = font.CreateFontFace().ok()?;
    let cp = [b'0' as u32];
    let mut gi = [0u16];
    face.GetGlyphIndices(cp.as_ptr(), 1, gi.as_mut_ptr()).ok()?;
    let mut gm = [DWRITE_GLYPH_METRICS::default()];
    face.GetDesignGlyphMetrics(gi.as_ptr(), 1, gm.as_mut_ptr(), false).ok()?;
    let s = px / fm.designUnitsPerEm as f32;
    Some((
        gm[0].advanceWidth as f32 * s,
        fm.ascent as f32 * s,
        fm.descent as f32 * s,
        fm.lineGap as f32 * s,
        fm.underlinePosition as f32 * s,
        fm.underlineThickness as f32 * s,
    ))
}

unsafe fn make_fonts(dw: &IDWriteFactory2, emb: Option<&Embedded>, style: &Style, dpi: u32) -> Result<Fonts> {
    let px = style.size_pt * dpi as f32 / 72.0;
    let normal = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL);
    // Cada familia de la lista, primero entre las del exe y si no entre las instaladas; la
    // principal es la primera que exista.
    let mut list: Vec<(String, Option<IDWriteFontCollection>)> = style
        .fonts
        .iter()
        .filter_map(|f| {
            let own = emb.map(|e| e.main.clone()).filter(|c| find_font(dw, Some(c), f, normal.0, normal.1).is_some());
            if own.is_some() || find_font(dw, None, f, normal.0, normal.1).is_some() {
                Some((f.clone(), own))
            } else {
                None
            }
        })
        .collect();
    if list.is_empty() {
        list.push(("Consolas".into(), None));
    }
    let (main, main_coll) = list[0].clone();
    let font = find_font(dw, main_coll.as_ref(), &main, normal.0, normal.1).or_else(|| find_font(dw, None, "Consolas", normal.0, normal.1));
    let scale = dpi as f32 / 96.0;
    let fallback_m = |p: f32| (p * 0.6, p * 0.8, p * 0.2, 0.0, -p * 0.1, p / 16.0);
    let (metrics, baseline) = if style.xterm {
        // Como xterm.js en Chromium: mide la letra en pixeles CSS (el ancho con decimales; el alto,
        // ascenso + descenso de la fuente, cada uno redondeado) y pasa a pixeles de la pantalla con
        // la escala: ancho hacia abajo, alto hacia arriba (WebglRenderer `_updateDimensions`). La
        // linea base queda a un descenso (redondeado, en pixeles de pantalla) del borde de abajo:
        // xterm dibuja con `textBaseline = "ideographic"` en `y = alto`.
        let css = style.size_pt * 96.0 / 72.0;
        let (adv, asc, desc, _gap, ul_pos, ul_th) = font.as_ref().and_then(|f| font_metrics(f, css)).unwrap_or(fallback_m(css));
        let cell_w = (adv * scale).floor().max(1.0) as u32;
        let cell_h = ((asc.round() + desc.round()) * scale).ceil().max(1.0) as u32;
        let baseline = cell_h as f32 - (desc * scale).round();
        let m = Metrics {
            cell_w,
            cell_h,
            underline_pos: ((baseline - ul_pos * scale).round() as u32).min(cell_h.saturating_sub(1)),
            underline_thick: ((ul_th * scale).round() as u32).max(1),
        };
        (m, baseline)
    } else {
        let (adv, asc, desc, gap, ul_pos, ul_th) = font.as_ref().and_then(|f| font_metrics(f, px)).unwrap_or(fallback_m(px));
        let cell_w = adv.round().max(1.0) as u32;
        let cell_h = (asc + desc + gap).round().max(1.0) as u32;
        let baseline = (asc + gap / 2.0).round();
        let m = Metrics {
            cell_w,
            cell_h,
            underline_pos: ((baseline - ul_pos).round() as u32).min(cell_h.saturating_sub(1)),
            underline_thick: (ul_th.round() as u32).max(1),
        };
        (m, baseline)
    };
    let fx = &style.font_x;
    let (metrics, baseline, pad_x) = adjust_cell(metrics, baseline, fx.line_height, fx.cell_width);
    let regular = DWRITE_FONT_WEIGHT(fx.weight as i32);
    let cell_w = metrics.cell_w;
    let cell_h = metrics.cell_h;

    // Respaldo: primero la misma familia en latin-ext (si es la del exe), despues las demas de la
    // lista y al final el de Windows. Sin xterm, las mas anchas que la celda se achican (para que
    // los iconos de Nerd Font no se corten); xterm las dibuja de su tamaño.
    let builder = dw.CreateFontFallbackBuilder()?;
    let range = [DWRITE_UNICODE_RANGE { first: 0, last: 0x10FFFF }];
    if let (Some(_), Some(ext)) = (&main_coll, emb.and_then(|e| e.ext.as_ref())) {
        let name = wide(&main);
        builder.AddMapping(&range, &[name.as_ptr()], ext, PCWSTR::null(), PCWSTR::null(), 1.0)?;
    }
    for (f, coll) in list.iter().skip(1) {
        // Symbols Nerd Font Mono solo para los iconos, con el unicode-range de Ethereon
        // (term-fonts.css): trae tambien flechas y signos (❯) que alla salen de otra fuente.
        let nerd = NERD.map(|(first, last)| DWRITE_UNICODE_RANGE { first, last });
        let ranges: &[DWRITE_UNICODE_RANGE] = if f == "Symbols Nerd Font Mono" { &nerd } else { &range };
        let scale = if style.xterm {
            1.0
        } else {
            find_font(dw, coll.as_ref(), f, normal.0, normal.1).and_then(|ff| font_metrics(&ff, px)).map(|m| (cell_w as f32 / m.0).min(1.0)).unwrap_or(1.0)
        };
        let name = wide(f);
        builder.AddMapping(ranges, &[name.as_ptr()], coll.as_ref(), PCWSTR::null(), PCWSTR::null(), scale)?;
    }
    builder.AddMappings(&dw.GetSystemFontFallback()?)?;
    let fallback = builder.CreateFontFallback()?;

    let make = |weight: DWRITE_FONT_WEIGHT, st: DWRITE_FONT_STYLE| -> Result<IDWriteTextFormat> {
        // `font.italic`: derecha (la cursiva sale como la normal) o siempre inclinada por Windows.
        let italic = st != DWRITE_FONT_STYLE_NORMAL;
        let st = if italic && fx.italic == Italic::Upright { DWRITE_FONT_STYLE_NORMAL } else { st };
        // Si la familia no tiene esa variante de verdad, la regular: una negrita simulada en una
        // fuente de pixeles se ve corrida. Con xterm, la que pida (el navegador la simula).
        let real = style.xterm || (italic && fx.italic == Italic::Synthetic) || find_font(dw, main_coll.as_ref(), &main, weight, st).map(|f| f.GetSimulations() == DWRITE_FONT_SIMULATIONS_NONE).unwrap_or(false);
        let (weight, st) = if real { (weight, st) } else { (regular, normal.1) };
        let fmt = dw.CreateTextFormat(&HSTRING::from(main.as_str()), main_coll.as_ref(), weight, st, DWRITE_FONT_STRETCH_NORMAL, px, &HSTRING::from("en-us"))?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, cell_h as f32, baseline)?;
        let f1: IDWriteTextFormat1 = fmt.cast()?;
        f1.SetFontFallback(&fallback)?;
        Ok(fmt)
    };
    // `font.weight` y `font.bold_weight` (400 y 700: lo de siempre).
    let bold = DWRITE_FONT_WEIGHT(fx.bold_weight as i32);
    let formats = [
        make(regular, DWRITE_FONT_STYLE_NORMAL)?,
        make(bold, DWRITE_FONT_STYLE_NORMAL)?,
        make(regular, DWRITE_FONT_STYLE_ITALIC)?,
        make(bold, DWRITE_FONT_STYLE_ITALIC)?,
    ];
    let cleartype = if style.xterm { dw.CreateCustomRenderingParams(1.0, 0.0, 0.0, 1.0, DWRITE_PIXEL_GEOMETRY_RGB, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_GRID_FIT_MODE_DEFAULT).ok().and_then(|p| p.cast().ok()) } else { None };
    let typography = typography(dw, &fx.features);
    Ok(Fonts { formats, metrics, aliased: style.aliased, xterm: style.xterm, scale, cleartype, pad_x, typography })
}

/// `font.line_height` y `font.cell_width` sobre la celda medida: el alto y el ancho
/// multiplicados (redondeados a pixeles) y la letra centrada (la linea de base y el subrayado bajan
/// la mitad de lo que crecio el alto; `pad_x`, lo que se corre a la derecha). Con 1 y 1, igual.
fn adjust_cell(m: Metrics, baseline: f32, line_height: f32, cell_width: f32) -> (Metrics, f32, f32) {
    let mut m = m;
    let mut baseline = baseline;
    let mut pad_x = 0.0;
    if line_height != 1.0 {
        let h = (m.cell_h as f32 * line_height).round().max(1.0);
        let dy = ((h - m.cell_h as f32) / 2.0).floor();
        baseline += dy;
        m.underline_pos = (m.underline_pos as f32 + dy).clamp(0.0, h - 1.0) as u32;
        m.cell_h = h as u32;
    }
    if cell_width != 1.0 {
        let w = (m.cell_w as f32 * cell_width).round().max(1.0);
        pad_x = ((w - m.cell_w as f32) / 2.0).floor();
        m.cell_w = w as u32;
    }
    (m, baseline, pad_x)
}

/// Las caracteristicas OpenType de `font.features` (`None` sin ninguna valida).
unsafe fn typography(dw: &IDWriteFactory2, features: &[String]) -> Option<IDWriteTypography> {
    let tags: Vec<([u8; 4], bool)> = features.iter().filter_map(|f| feature_tag(f)).collect();
    if tags.is_empty() {
        return None;
    }
    let t = dw.CreateTypography().ok()?;
    for (tag, on) in tags {
        let name = DWRITE_FONT_FEATURE_TAG(u32::from_le_bytes(tag));
        t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: name, parameter: on as u32 }).ok()?;
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::presets::{resolve, Env};
    use crate::config::sections::appearance::Preset;
    use crate::config::Config;

    /// Las medidas de la celda con JetBrains Mono 10,5 pt (el preset de Ethereon) a 120 ppp.
    fn cell(line_height: f64, cell_width: f64) -> (Metrics, f32) {
        let mut cfg = Config::default();
        cfg.appearance.preset = Preset::Ethereon;
        cfg.font.line_height = line_height;
        cfg.font.cell_width = cell_width;
        let style = resolve(&cfg, &Env::default()).style;
        unsafe {
            let dw: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let emb = embedded(&dw);
            let f = make_fonts(&dw, emb.as_ref(), &style, 120).unwrap();
            (f.metrics, f.pad_x)
        }
    }

    /// Los paneles de embed despues de perder la placa de video: cada uno pasa al dispositivo nuevo en
    /// su misma ventana, y las letras de uno viejo no se mezclan con las del nuevo.
    #[test]
    fn panes_move_to_a_new_device() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let style = resolve(&Config::default(), &Env::default()).style;
        let window = || unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WS_POPUP, 0, 0, 80, 60, None, None, None, None).unwrap() };
        let (one, two) = (window(), window());
        let mut old = Renderer::prepare(&style, 96, Kind::Warp).unwrap();
        let mut a = old.attach_shared(one, &style, 96).unwrap();
        let mut b = old.attach_shared(two, &style, 96).unwrap();
        assert!(Rc::ptr_eq(&a.gl, &b.gl) && !a.lost());
        a.resize(80, 60).unwrap();
        let mut new = Renderer::prepare(&style, 96, Kind::Warp).unwrap();
        a.renew(&mut new, one, &style, 96).unwrap();
        assert!(a.device == new.device && a.gl.borrow().device == new.device && (a.width, a.height) == (80, 60));
        a.draw(&[], &Consts::default(), &[]).unwrap();
        // El que todavia no se rehizo cambia de fuente: sus letras siguen en su dispositivo.
        b.set_font(&style, 120).unwrap();
        assert!(b.gl.borrow().device == old.device);
        a.set_font(&style, 120).unwrap();
        assert!(a.gl.borrow().device == new.device);
        b.renew(&mut new, two, &style, 120).unwrap();
        assert!(Rc::ptr_eq(&a.gl, &b.gl));
        drop((a, b));
        unsafe {
            let _ = (DestroyWindow(one), DestroyWindow(two));
        }
    }

    #[test]
    fn cell_metrics() {
        let (m, pad) = cell(1.0, 1.0);
        assert_eq!((m.cell_w, m.cell_h, pad), (10, 23, 0.0));
        let base = m.underline_pos;
        // 23 x 1,2 = 27,6 -> 28: dos pixeles arriba y tres abajo, el subrayado baja dos.
        let (m, _) = cell(1.2, 1.0);
        assert_eq!((m.cell_w, m.cell_h, m.underline_pos), (10, 28, base + 2));
        let (m, pad) = cell(1.0, 0.9);
        assert_eq!((m.cell_w, m.cell_h, pad), (9, 23, -1.0));
        let (m, pad) = cell(1.0, 1.2);
        assert_eq!((m.cell_w, pad), (12, 1.0));
    }

    /// La vista previa achicada: el overlay ve las celdas y `Scale` del tamaño que salen en la
    /// pantalla, y la grilla corrida lo mismo que el cover centrado (ahi estan las celdas marca de
    /// la columna 1).
    #[test]
    fn overlay_sees_the_shrunk_preview() {
        let c = Consts { cell: [8, 16], origin: [100, 50], grid: [192, 47], zoom: 2.0, ..Default::default() };
        let (grid, cell, scale, cursor) = over_place(&c, 1.5, 16, Some((3, 2, false)));
        assert_eq!((cell, scale), ([4.0, 8.0], 0.75));
        assert_eq!(grid, [100.0 + 16.0 * 4.0, 50.0, 100.0 + 192.0 * 4.0, 50.0 + 47.0 * 8.0]);
        assert_eq!(cursor, Some([112.0, 66.0, 4.0, 8.0]));
        // Sin achicar (una pestaña, --check-design), como siempre.
        let c = Consts { zoom: 1.0, ..c };
        let (grid, cell, scale, _) = over_place(&c, 1.5, 16, None);
        assert_eq!((grid[0], grid[2], cell, scale), (100.0 + 16.0 * 8.0, 100.0 + 192.0 * 8.0, [8.0, 16.0], 1.5));
    }

    #[test]
    fn gsub_feature_list() {
        // Cabecera GSUB (version, ScriptList, FeatureList en 10) y tres registros.
        let mut t = vec![0, 1, 0, 0, 0, 0, 0, 10, 0, 0];
        t.extend_from_slice(&[0, 4]);
        for tag in [b"liga", b"zero", b"ss02", b"zero"] {
            t.extend_from_slice(tag);
            t.extend_from_slice(&[0, 0]);
        }
        let f = gsub_features(&t);
        assert_eq!(f, [("ss02".to_string(), "Stylistic set 2".to_string()), ("zero".to_string(), "Slashed zero".to_string())]);
        assert!(gsub_features(&[0, 1]).is_empty());
    }

    #[test]
    fn nerd_icons_fit_their_cell() {
        assert!(icon_candidate("\u{E0A0}") && icon_candidate("\u{F408}") && icon_candidate("\u{F0001}") && icon_candidate("\u{26A1}"));
        assert!(!icon_candidate("a") && !icon_candidate("\u{276F}") && !icon_candidate("\u{E0A0}a"));
        // Ya entra: igual.
        assert_eq!(icon_fit('\u{E0A0}', 2.0, 8.0, 10.0), None);
        // Tinta de 6 que empieza en 5 (se sale): centrada sin achicar.
        assert_eq!(icon_fit('\u{E0A0}', 5.0, 11.0, 10.0), Some((1.0, 1.0, -3.0)));
        // Tinta de 20 en una celda de 10: a la mitad, de borde a borde.
        assert_eq!(icon_fit('\u{F408}', 0.0, 20.0, 10.0), Some((0.5, 0.5, 0.0)));
        // Powerline: mas angosto, el mismo alto.
        assert_eq!(icon_fit('\u{E0B0}', 0.0, 20.0, 10.0), Some((0.5, 1.0, 0.0)));
        // Seguido de un espacio: entero, en su lugar; achicado solo si no entra en dos celdas.
        assert!(spills('\u{F408}') && spills('\u{E0A0}') && !spills('\u{E0B0}') && !spills('a') && !spills('\u{2500}'));
        assert_eq!(icon_spill(0.0, 16.0, 10.0, 1.0), (1.0, 1.0, 1.0));
        assert_eq!(icon_spill(-2.0, 38.0, 10.0, 0.0), (0.5, 0.5, 1.0));
        unsafe {
            let dw: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let emb = embedded(&dw);
            let style = crate::config::Style {
                palette: crate::config::schemes::ETHEREON_NEOVIM.palette(),
                fonts: vec!["JetBrains Mono".into(), "Symbols Nerd Font Mono".into()],
                size_pt: 9.75,
                aliased: false,
                xterm: true,
                cols: 80,
                rows: 24,
                font_x: Default::default(),
            };
            let f = make_fonts(&dw, emb.as_ref(), &style, 96).unwrap();
            let cell = f.metrics.cell_w as f32;
            // El gato de GitHub de Symbols Nerd Font Mono mide 1 em: pasa la celda de 0,6 em.
            let s: Vec<u16> = "\u{F408}".encode_utf16().collect();
            let (l, r) = ink(&dw, &s, &f.formats[0]).unwrap();
            assert!(r > cell + 1.0, "{l} {r} {cell}");
            let (sx, _, tx) = icon_fit('\u{F408}', l, r, cell).unwrap();
            let (a, b) = (l * sx + tx, r * sx + tx);
            assert!(a >= -0.01 && b <= cell + 0.01, "{a} {b} {cell}");
        }
    }

    #[test]
    fn replacement_char_fits_its_cell() {
        // El signo de reemplazo (de una UTF-8 cortada, como el `type` de cmd que lee de a 512
        // bytes) sale del respaldo de Windows con dos celdas de ancho: se achica hasta entrar en una.
        assert!(fit_candidate("\u{FFFD}") && fit_candidate("\u{2261}"));
        assert!(!fit_candidate("a") && !fit_candidate("\u{F408}") && !fit_candidate("\u{F0001}") && !fit_candidate("ab"));
        assert_eq!(fit_scale(10.0, 10.0), 1.0);
        assert_eq!(fit_scale(15.0, 10.0), 1.0);
        assert_eq!(fit_scale(20.0, 10.0), 0.5);
        unsafe {
            let dw: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let emb = embedded(&dw);
            let style = crate::config::Style {
                palette: crate::config::schemes::ETHEREON_NEOVIM.palette(),
                fonts: vec!["JetBrains Mono".into(), "Symbols Nerd Font Mono".into()],
                size_pt: 9.75,
                aliased: false,
                xterm: true,
                cols: 80,
                rows: 24,
                font_x: Default::default(),
            };
            let f = make_fonts(&dw, emb.as_ref(), &style, 96).unwrap();
            let cell = f.metrics.cell_w as f32;
            let adv = |s: &str| advance(&dw, &s.encode_utf16().collect::<Vec<u16>>(), &f.formats[0]);
            // ≡ pasa un poco el borde y queda como estaba; la de reemplazo (casi dos celdas), achicada.
            let e = adv("\u{2261}");
            assert!(e > cell && fit_scale(e, cell) == 1.0, "{e} {cell}");
            let r = adv("\u{FFFD}");
            assert!(r > cell * 1.5, "{r} {cell}");
            assert!(r * fit_scale(r, cell) <= cell + 0.01);
        }
    }

    #[test]
    fn embedded_font_has_features_and_families_list() {
        // La JetBrains Mono que viene adentro es el recorte web (sin GSUB): ninguna.
        assert!(font_features("JetBrains Mono").is_empty());
        let f = font_features("Consolas");
        assert!(f.iter().any(|(t, _)| t == "ss01"), "{f:?}");
        let fams = monospace_families();
        assert_eq!(fams[0], "JetBrains Mono");
        assert!(fams.iter().any(|f| f == "Consolas"), "{fams:?}");
    }
}