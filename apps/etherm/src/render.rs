//! Renderer: Direct3D 11 + DirectWrite, a la refterm.
//!
//! - Cada glifo distinto (con su estilo) se dibuja una sola vez con Direct2D en una textura atlas,
//!   en un casillero del tamano de una celda (dos si es ancho). Despues no se vuelve a tocar.
//! - Por cuadro se sube la grilla entera como un arreglo de celdas (glifo, letra, fondo, marcas: 16
//!   bytes cada una) y un solo shader de pixel pinta toda la ventana: cada pixel busca su celda, lee
//!   su pedazo del atlas y mezcla. Sin geometria por letra, sin cortes por color: el costo de un
//!   cuadro no depende de cuanto texto haya.
//! - Las imagenes (Sixel) van a otro atlas y se leen igual, con el pedazo que le toca a cada celda.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use windows::core::{Interface, Result, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::config::Style;
use crate::sixel;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
pub struct GpuCell {
    pub glyph: u32,
    pub fg: u32,
    pub bg: u32,
    pub flags: u32,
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
}

/// Estilo del glifo dentro del atlas.
pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;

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
}

const SHADER: &str = r#"
struct Cell { uint glyph; uint fg; uint bg; uint flags; };
StructuredBuffer<Cell> cells : register(t0);
Texture2D<float4> atlas : register(t1);
Texture2D<float4> images : register(t2);
cbuffer Consts : register(b0) {
    uint2 cellSize; uint2 origin;
    uint2 grid; uint atlasCols; uint bgColor;
    uint2 imgCell; uint2 underline;
    uint cursorColor; uint scrollColor; float flash; uint textMode;
    float4 scroll;
    uint imgSmooth; float2 imgOffset; uint pad1;
};

float3 rgb(uint c) { return float3((c >> 16) & 255, (c >> 8) & 255, c & 255) / 255.0; }

// Como Skia (Chromium) dibuja una mascara A8 sobre transparente (SkMaskGamma): luminancia de la
// letra (SkComputeLuminance, cuantizada a 3 bits), el fondo supuesto es su opuesto, y la cobertura
// se corrige para que la mezcla en sRGB de lo que daria mezclar en luz lineal (con contraste).
// Gamma y contraste ajustados contra la captura de Ethereon (texto ambar, crema y gris).
static const float TEXT_GAMMA = 2.3;
static const float TEXT_CONTRAST = 1.5;
float skia(float a, uint c) {
    uint l = (((c >> 16) & 255) * 54 + ((c >> 8) & 255) * 183 + (c & 255) * 19) >> 8;
    uint b = l >> 5;
    float src = ((b << 5) | (b << 2) | (b >> 1)) / 255.0;
    float dst = 1 - src;
    // pow(0, y) puede dar NaN en la GPU.
    float linSrc = pow(max(src, 1e-6), TEXT_GAMMA);
    float linDst = pow(max(dst, 1e-6), TEXT_GAMMA);
    float sa = a + (1 - a) * TEXT_CONTRAST * linDst * a;
    if (abs(src - dst) < 1.0 / 256) return sa;
    float o = pow(max(linSrc * sa + (1 - sa) * linDst, 1e-6), 1 / TEXT_GAMMA);
    return saturate((o - dst) / (src - dst));
}

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 ps(float4 pos : SV_Position) : SV_Target {
    int2 p = int2(pos.xy) - int2(origin);
    float3 col = rgb(bgColor);
    if (p.x >= 0 && p.y >= 0) {
        uint2 cp = uint2(p) / cellSize;
        if (cp.x < grid.x && cp.y < grid.y) {
            uint2 ic = uint2(p) % cellSize;
            Cell c = cells[cp.y * grid.x + cp.x];
            col = rgb(c.bg);
            float3 fg = rgb(c.fg);
            if (c.flags & 128) {
                uint2 org = uint2(c.glyph & 0xffff, c.glyph >> 16);
                float4 px;
                if (imgSmooth == 1) {
                    // Como el addon de imagenes de xterm: la imagen estirada al tamaño de la celda con
                    // suavizado (bilineal), en una capa corrida una fraccion de pixel respecto de la
                    // grilla. Los vecinos pueden ser de la celda de al lado (la imagen esta entera en
                    // el atlas) o del margen transparente que la rodea.
                    float2 s = ((float2)ic + 0.5 + imgOffset) * (float2)imgCell / (float2)cellSize - 0.5;
                    int2 p0 = (int2)org + (int2)floor(s);
                    float2 f = s - floor(s);
                    float4 a = images.Load(int3(p0, 0));
                    float4 b = images.Load(int3(p0 + int2(1, 0), 0));
                    float4 d = images.Load(int3(p0 + int2(0, 1), 0));
                    float4 e = images.Load(int3(p0 + int2(1, 1), 0));
                    px = lerp(lerp(a, b, f.x), lerp(d, e, f.x), f.y);
                } else {
                    px = images.Load(int3(org + (ic * imgCell) / cellSize, 0));
                }
                col = col * (1 - px.a) + px.rgb;
            } else if (c.glyph != 0) {
                uint2 a = uint2(c.glyph % atlasCols, c.glyph / atlasCols) * cellSize + ic;
                float4 t = atlas.Load(int3(a, 0));
                // Mascara: el promedio de los canales (ClearType o gris premultiplicado).
                if (c.flags & 64) col = col * (1 - t.a) + t.rgb;
                else {
                    float a = (t.r + t.g + t.b) / 3;
                    // Solo el texto de ClearType (casillero opaco); los bloques y lineas de
                    // caja (alfa = cobertura) van sin corregir, como los rectangulos del canvas.
                    if (textMode == 1 && t.a > 0.999) a = skia(a, c.fg);
                    col = lerp(col, fg, a);
                }
            }
            uint ul = underline.x;
            uint th = max(underline.y, 1);
            bool onLine = ic.y >= ul && ic.y < ul + th;
            uint gx = cp.x * cellSize.x + ic.x;
            if ((c.flags & 1) && onLine) col = fg;
            if ((c.flags & 2) && (onLine || (ic.y + 2 * th >= ul && ic.y + th < ul))) col = fg;
            if (c.flags & 4) {
                float wave = ul + th - (sin(gx * 6.2831853 / cellSize.x) * 0.5 + 0.5) * th * 2.0;
                if (abs((float)ic.y - wave) < th * 0.75) col = fg;
            }
            if ((c.flags & 8) && onLine && ((gx / (th * 2)) % 2 == 0)) col = fg;
            if ((c.flags & 16) && onLine && ((gx / max(cellSize.x / 2, 1)) % 2 == 0)) col = fg;
            if ((c.flags & 32) && ic.y >= cellSize.y / 2 - th / 2 && ic.y < cellSize.y / 2 - th / 2 + th) col = fg;
            uint cw = max(th, 1);
            if ((c.flags & 256) && (ic.x < cw || ic.x >= cellSize.x - cw || ic.y < cw || ic.y >= cellSize.y - cw)) col = rgb(cursorColor);
            if ((c.flags & 512) && ic.x < max(cw * 2, 2)) col = rgb(cursorColor);
            if ((c.flags & 1024) && ic.y >= cellSize.y - max(cw * 2, 2)) col = rgb(cursorColor);
        }
    }
    if (scroll.w > 0 && pos.x >= scroll.x && pos.y >= scroll.y && pos.y < scroll.z) col = lerp(col, rgb(scrollColor), scroll.w);
    col = lerp(col, float3(1, 1, 1), flash);
    return float4(col, 1);
}
"#;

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
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    consts: ID3D11Buffer,
    cells: Option<(ID3D11Buffer, ID3D11ShaderResourceView, usize)>,
    d2d: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    dwrite: IDWriteFactory2,
    /// Las fuentes que van adentro del exe (`None` en un Windows sin DirectWrite 3).
    embedded: Option<Embedded>,
    fonts: Fonts,
    atlas: Atlas,
    images: Option<ImageAtlas>,
    /// Glifo -> casillero del atlas. ASCII va en una tabla aparte, sin hash.
    ascii: Vec<u32>,
    glyphs: HashMap<(String, u8), u32>,
    next_slot: u32,
    pending: Vec<(u32, String, u8, bool)>,
    pub width: u32,
    pub height: u32,
    /// El atlas se lleno en este cuadro: hay que vaciarlo y armar el cuadro de nuevo.
    pub atlas_full: bool,
    /// La barra de titulo y el panel (ver `Ui`).
    ui: Ui,
}

impl Renderer {
    pub fn new(hwnd: HWND, style: &Style, dpi: u32) -> Result<Self> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
            let hw = D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx));
            if hw.is_err() {
                // Sin GPU usable (escritorio remoto viejo, VM): WARP, por software.
                D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx))?;
            }
            let device: ID3D11Device = device.unwrap();
            let ctx: ID3D11DeviceContext = ctx.unwrap();
            let dxgi_device: IDXGIDevice1 = device.cast()?;
            // Un cuadro en cola como mucho: menos latencia entre la tecla y la pantalla.
            dxgi_device.SetMaximumFrameLatency(1)?;
            let adapter = dxgi_device.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            let (vs, ps) = shaders(&device)?;
            let consts = buffer(&device, std::mem::size_of::<Consts>() as u32, D3D11_BIND_CONSTANT_BUFFER, 0, 0)?;

            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d.SetDpi(96.0, 96.0);
            let brush = d2d.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            let dwrite: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let embedded = embedded(&dwrite);
            let fonts = make_fonts(&dwrite, embedded.as_ref(), style, dpi)?;
            let atlas = make_atlas(&device, &d2d, fonts.metrics)?;
            let ui = Ui::new(&device, &d2d, embedded.as_ref().map(|e| e.main.clone()))?;

            let r = Self {
                device,
                ctx,
                swap,
                rtv: None,
                vs,
                ps,
                consts,
                cells: None,
                d2d,
                brush,
                dwrite,
                embedded,
                fonts,
                atlas,
                images: None,
                ascii: vec![0; 128 * 4],
                glyphs: HashMap::new(),
                next_slot: 1,
                pending: Vec::new(),
                width: 0,
                height: 0,
                atlas_full: false,
                ui,
            };
            r.apply_aa();
            Ok(r)
        }
    }

    pub fn metrics(&self) -> Metrics {
        self.fonts.metrics
    }

    fn apply_aa(&self) {
        unsafe {
            self.d2d.SetTextAntialiasMode(if self.fonts.aliased { D2D1_TEXT_ANTIALIAS_MODE_ALIASED } else { D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE });
        }
    }

    /// Fuente o escala nuevas: medidas nuevas y el atlas desde cero.
    pub fn set_font(&mut self, style: &Style, dpi: u32) -> Result<()> {
        unsafe {
            self.fonts = make_fonts(&self.dwrite, self.embedded.as_ref(), style, dpi)?;
            self.atlas = make_atlas(&self.device, &self.d2d, self.fonts.metrics)?;
        }
        self.apply_aa();
        self.clear_glyphs();
        Ok(())
    }

    pub fn clear_glyphs(&mut self) {
        self.ascii.iter_mut().for_each(|s| *s = 0);
        self.glyphs.clear();
        self.pending.clear();
        self.next_slot = 1;
        self.atlas_full = false;
    }

    pub fn glyph_count(&self) -> u32 {
        self.next_slot - 1
    }

    /// Casillero del atlas para este texto (un caracter mas sus marcas combinadas). Si es nuevo, queda
    /// pendiente de dibujar antes del proximo cuadro. Los anchos ocupan dos casilleros seguidos.
    pub fn glyph(&mut self, text: &str, style: u8, wide: bool) -> u32 {
        let b = text.as_bytes();
        let ascii = b.len() == 1 && b[0] < 128 && !wide;
        if ascii {
            let s = self.ascii[b[0] as usize * 4 + style as usize];
            if s != 0 {
                return s;
            }
        } else if let Some(s) = self.glyphs.get(&(text.to_string(), style | if wide { 4 } else { 0 })) {
            return *s;
        }
        let mut slot = self.next_slot;
        if wide && slot % self.atlas.cols == self.atlas.cols - 1 {
            slot += 1; // que las dos mitades queden en la misma fila
        }
        let used = if wide { 2 } else { 1 };
        if slot + used > self.atlas.capacity {
            self.atlas_full = true;
            return 0;
        }
        self.next_slot = slot + used;
        if ascii {
            self.ascii[b[0] as usize * 4 + style as usize] = slot;
        } else {
            self.glyphs.insert((text.to_string(), style | if wide { 4 } else { 0 }), slot);
        }
        self.pending.push((slot, text.to_string(), style, wide));
        slot
    }

    /// Origen en el atlas de imagenes (en pixeles) de la imagen `id`; la sube si no estaba.
    pub fn image(&mut self, id: u32, img: &Arc<sixel::Image>) -> Option<(u32, u32)> {
        if let Some(a) = &self.images {
            if let Some(o) = a.placed.get(&id) {
                return Some(*o);
            }
        }
        if self.images.is_none() {
            self.images = unsafe { make_image_atlas(&self.device) }.ok();
        }
        let a = self.images.as_mut()?;
        // Se reserva en multiplos de la celda de imagen, para que el ultimo pedazo lea transparente,
        // con un pixel transparente alrededor (el filtro bilineal lee un vecino de mas).
        let (cw, ch) = crate::emu::IMAGE_CELL;
        let w = img.w.div_ceil(cw) * cw + 2;
        let h = img.h.div_ceil(ch) * ch + 2;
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
            x = 0;
            y = 0;
            sh = 0;
        }
        let mut px = vec![0u32; (w * h) as usize];
        for row in 0..img.h as usize {
            let at = (row + 1) * w as usize + 1;
            px[at..at + img.w as usize].copy_from_slice(&img.px[row * img.w as usize..(row + 1) * img.w as usize]);
        }
        unsafe {
            let b = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
            self.ctx.UpdateSubresource(&a.tex, 0, Some(&b), px.as_ptr() as *const _, w * 4, 0);
        }
        a.shelf = (x + w, y, sh.max(h));
        a.placed.insert(id, (x + 1, y + 1));
        Some((x + 1, y + 1))
    }

    fn rasterize(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let m = self.fonts.metrics;
        // Bloques y lineas de caja: a mano, directo a la textura (despues de Direct2D).
        let mut custom = Vec::new();
        unsafe {
            self.d2d.SetTarget(&self.atlas.target);
            self.d2d.BeginDraw();
            for (slot, text, style, wide) in std::mem::take(&mut self.pending) {
                let x = (slot % self.atlas.cols) * m.cell_w;
                let y = (slot / self.atlas.cols) * m.cell_h;
                let mut chars = text.chars();
                if let (true, false, Some(c), None) = (self.fonts.xterm, wide, chars.next(), chars.next()) {
                    if crate::glyphs::is_custom(c) {
                        if let Some(a) = crate::glyphs::draw(c, m.cell_w, m.cell_h, self.fonts.scale) {
                            custom.push((x, y, a));
                            continue;
                        }
                    }
                }
                let w = if wide { m.cell_w * 2 } else { m.cell_w };
                let rect = D2D_RECT_F { left: x as f32, top: y as f32, right: (x + w) as f32, bottom: (y + m.cell_h) as f32 };
                self.d2d.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
                // Como Chromium con ClearType prendido: la cobertura de ClearType (blanco sobre negro
                // opaco, sin gamma) y el shader promedia los tres canales. Los anchos (emoji, CJK)
                // siguen en gris sobre transparente, por los colores de los emoji.
                let ct = self.fonts.cleartype.as_ref().filter(|_| !wide);
                if let Some(params) = ct {
                    self.d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                    self.d2d.SetTextRenderingParams(params);
                    self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
                } else {
                    self.apply_aa();
                    self.d2d.SetTextRenderingParams(None);
                    self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                }
                let t: Vec<u16> = text.encode_utf16().collect();
                self.d2d.DrawText(
                    &t,
                    &self.fonts.formats[style as usize & 3],
                    &rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                self.d2d.PopAxisAlignedClip();
            }
            self.d2d.EndDraw(None, None)?;
            self.d2d.SetTarget(None);
            self.d2d.SetTextRenderingParams(None);
            self.apply_aa();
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
                self.ctx.UpdateSubresource(&self.atlas.tex, 0, Some(&b), px.as_ptr() as *const _, m.cell_w * 4, 0);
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
            self.swap.ResizeBuffers(0, width.max(1), height.max(1), DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn draw(&mut self, cells: &[GpuCell], consts: &Consts, quads: &[Quad]) -> Result<()> {
        self.rasterize()?;
        self.ui_rasterize()?;
        unsafe {
            if self.rtv.is_none() {
                let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
                let mut rtv = None;
                self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
                self.rtv = rtv;
            }
            let n = cells.len().max(1);
            if self.cells.as_ref().map(|c| c.2 < n).unwrap_or(true) {
                let cap = n.next_power_of_two();
                let buf = buffer(&self.device, (cap * 16) as u32, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, 16)?;
                let mut srv = None;
                self.device.CreateShaderResourceView(&buf, None, Some(&mut srv))?;
                self.cells = Some((buf, srv.unwrap(), cap));
            }
            let (cbuf, csrv, _) = self.cells.as_ref().unwrap();
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(cells.as_ptr(), map.pData as *mut GpuCell, cells.len());
            self.ctx.Unmap(cbuf, 0);
            let xterm = self.fonts.xterm;
            let consts = Consts {
                text: self.fonts.cleartype.is_some() as u32,
                img_smooth: xterm as u32,
                img_offset: if xterm { image_offset(consts.origin, self.fonts.scale) } else { [0.0; 2] },
                ..*consts
            };
            self.ctx.Map(&self.consts, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(&consts as *const Consts, map.pData as *mut Consts, 1);
            self.ctx.Unmap(&self.consts, 0);

            let vp = D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: self.width as f32, Height: self.height as f32, MinDepth: 0.0, MaxDepth: 1.0 };
            self.ctx.RSSetViewports(Some(&[vp]));
            self.ctx.OMSetRenderTargets(Some(&[self.rtv.clone()]), None);
            self.ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.ctx.IASetInputLayout(None);
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx.PSSetShader(&self.ps, None);
            self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.consts.clone())]));
            let img = self.images.as_ref().map(|a| a.srv.clone());
            self.ctx.PSSetShaderResources(0, Some(&[Some(csrv.clone()), Some(self.atlas.srv.clone()), img]));
            self.ctx.Draw(3, 0);
            // Los recursos atados no pueden ser destino de Direct2D en el proximo cuadro.
            self.ctx.PSSetShaderResources(0, Some(&[None, None, None]));
            self.ui_draw(quads)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }

    pub fn atlas_cols(&self) -> u32 {
        self.atlas.cols
    }
}

/// Corrimiento de la capa de imagenes de Ethereon respecto de la grilla (que empieza en
/// `origin`), en pixeles de la pantalla. El texto de xterm cae en pixeles enteros, pero la capa del
/// addon de imagenes queda donde la pone el CSS: el contenido de la terminal empieza 12 + 1 + 12
/// px CSS a la izquierda de la ventana y 46 + 12 + 1 + 10 desde arriba (ver chrome.rs), que a
/// 125 % no son pixeles enteros. En vertical eso da justo lo medido en la captura (0,75 px); en
/// horizontal la captura dice 0,3 px y no -0,25: se suma la diferencia cuando la escala deja
/// fracciones.
fn image_offset(origin: [u32; 2], s: f32) -> [f32; 2] {
    let (x, y) = (25.0 * s, 69.0 * s);
    let fudge = if x.fract() != 0.0 { 0.55 } else { 0.0 };
    [origin[0] as f32 - x + fudge, origin[1] as f32 - y]
}

unsafe fn buffer(device: &ID3D11Device, size: u32, bind: D3D11_BIND_FLAG, misc: u32, stride: u32) -> Result<ID3D11Buffer> {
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

unsafe fn compile(entry: &str, target: &str) -> Result<Vec<u8>> {
    compile_src(SHADER, entry, target)
}

unsafe fn compile_src(src: &str, entry: &str, target: &str) -> Result<Vec<u8>> {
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

unsafe fn shaders(device: &ID3D11Device) -> Result<(ID3D11VertexShader, ID3D11PixelShader)> {
    let vsb = compile("vs", "vs_4_0")?;
    let psb = compile("ps", "ps_4_0")?;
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
const SYMBOLS: &[u8] = include_bytes!("../../desktop/src/fonts/SymbolsNerdFontMono-Regular.ttf");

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
        let nerd = [(0x23FB, 0x23FE), (0x2665, 0x2665), (0x26A1, 0x26A1), (0x2B58, 0x2B58), (0xE000, 0xF8FF), (0xF0000, 0xFFFFD)].map(|(first, last)| DWRITE_UNICODE_RANGE { first, last });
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
        // Si la familia no tiene esa variante de verdad, la regular: una negrita simulada en una
        // fuente de pixeles se ve corrida. Con xterm, la que pida (el navegador la simula).
        let real = style.xterm || find_font(dw, main_coll.as_ref(), &main, weight, st).map(|f| f.GetSimulations() == DWRITE_FONT_SIMULATIONS_NONE).unwrap_or(false);
        let (weight, st) = if real { (weight, st) } else { normal };
        let fmt = dw.CreateTextFormat(&HSTRING::from(main.as_str()), main_coll.as_ref(), weight, st, DWRITE_FONT_STRETCH_NORMAL, px, &HSTRING::from("en-us"))?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, cell_h as f32, baseline)?;
        let f1: IDWriteTextFormat1 = fmt.cast()?;
        f1.SetFontFallback(&fallback)?;
        Ok(fmt)
    };
    let formats = [
        make(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?,
        make(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
        make(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC)?,
        make(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_ITALIC)?,
    ];
    let cleartype = if style.xterm { dw.CreateCustomRenderingParams(1.0, 0.0, 0.0, 1.0, DWRITE_PIXEL_GEOMETRY_RGB, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_GRID_FIT_MODE_DEFAULT).ok().and_then(|p| p.cast().ok()) } else { None };
    Ok(Fonts { formats, metrics, aliased: style.aliased, xterm: style.xterm, scale, cleartype })
}

// --- Interfaz: barra de titulo, pestañas y el panel de la terminal ---
//
// Un segundo paso despues de la grilla: rectangulos con relleno, borde y esquinas redondeadas
// (una funcion de distancia en el shader, asi el borde de 1 px y las esquinas salen suaves sin
// geometria) y pedazos de un atlas propio con los textos y los iconos de la barra, teñidos del
// color que toque. Son unas decenas de rectangulos: no cambia lo que cuesta un cuadro.

/// Un rectangulo de la interfaz, en pixeles de la ventana.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Quad {
    /// x0, y0, x1, y1.
    pub rect: [f32; 4],
    /// ARGB (alfa 0 = sin relleno).
    pub fill: u32,
    /// ARGB del borde, de `border_w` pixeles hacia adentro.
    pub border: u32,
    pub radius: f32,
    pub border_w: f32,
    /// Origen en el atlas de la interfaz del pedazo a pintar (texto o icono), si `tint` tiene alfa.
    pub uv: [f32; 2],
    /// ARGB con que se tiñe el pedazo del atlas.
    pub tint: u32,
    pub _pad: u32,
}

/// Iconos de la barra: los de lucide que usa Ethereon, con sus mismos trazos (caja de 24, linea
/// de 2, puntas y uniones redondeadas).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Menu,
    X,
    Plus,
    Minus,
    Square,
    Copy,
    Terminal,
}

/// Un texto o icono ya ubicado en el atlas de la interfaz. `lead`: pixeles vacios a la izquierda
/// (lo que sobresale de la letra no se corta).
#[derive(Clone, Copy, Debug, Default)]
pub struct Sprite {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub lead: u32,
    /// Ancho exacto del texto (o lado del icono), en pixeles.
    pub adv: f32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum UiKey {
    /// Texto, tamaño en centesimos de pixel.
    Text(String, u32),
    Icon(Icon, u32),
}

enum UiDraw {
    Text(IDWriteTextLayout),
    Icon(Icon, f32),
}

const UI_SHADER: &str = r#"
struct Quad { float4 rect; uint fill; uint border; float radius; float bw; float2 uv; uint tint; uint pad; };
StructuredBuffer<Quad> quads : register(t0);
Texture2D<float4> ui : register(t1);
cbuffer C : register(b0) { float2 screen; float2 pad0; };
struct V { float4 pos : SV_Position; nointerpolation uint id : QUAD; };

V qvs(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
    Quad q = quads[iid];
    float2 c = float2(vid & 1, vid >> 1);
    float2 p = lerp(q.rect.xy, q.rect.zw, c);
    V o;
    o.pos = float4(p / screen * float2(2, -2) + float2(-1, 1), 0, 1);
    o.id = iid;
    return o;
}

// Premultiplicado.
float4 argb(uint c) {
    float a = (c >> 24) / 255.0;
    return float4(float3((c >> 16) & 255, (c >> 8) & 255, c & 255) / 255.0 * a, a);
}

float4 qps(V i) : SV_Target {
    Quad q = quads[i.id];
    float2 p = i.pos.xy;
    float2 h = (q.rect.zw - q.rect.xy) * 0.5;
    float2 e = abs(p - (q.rect.xy + h)) - h + q.radius;
    float d = length(max(e, 0)) + min(max(e.x, e.y), 0) - q.radius;
    float cov = saturate(0.5 - d);
    float4 col = argb(q.fill) * cov;
    if (q.bw > 0) {
        float4 b = argb(q.border) * (cov - saturate(0.5 - (d + q.bw)));
        col = b + col * (1 - b.a);
    }
    if ((q.tint >> 24) != 0) {
        float a = ui.Load(int3(int2(q.uv + p - q.rect.xy), 0)).a;
        float4 t = argb(q.tint) * a;
        col = t + col * (1 - t.a);
    }
    return col;
}
"#;

/// La fuente de la barra de Ethereon (tema neovim): JetBrains Mono en negrita (la pestaña pide
/// peso 560 y el navegador, que solo tiene 400 y 700, usa 700). Va adentro del exe (`Embedded`).
const UI_FAMILY: &str = "JetBrains Mono";

struct Ui {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    blend: ID3D11BlendState,
    consts: ID3D11Buffer,
    quads: Option<(ID3D11Buffer, ID3D11ShaderResourceView, usize)>,
    _tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    target: ID2D1Bitmap1,
    size: u32,
    /// Estante actual: x, y, alto.
    shelf: (u32, u32, u32),
    map: HashMap<UiKey, Sprite>,
    pending: Vec<(Sprite, UiDraw)>,
    full: bool,
    collection: Option<IDWriteFontCollection>,
    formats: HashMap<u32, IDWriteTextFormat>,
    factory: ID2D1Factory,
    stroke: ID2D1StrokeStyle,
}

impl Ui {
    /// `collection`: las fuentes del exe (sin ellas, la barra usa una monoespaciada del sistema).
    unsafe fn new(device: &ID3D11Device, d2d: &ID2D1DeviceContext, collection: Option<IDWriteFontCollection>) -> Result<Self> {
        let vsb = compile_src(UI_SHADER, "qvs", "vs_4_0")?;
        let psb = compile_src(UI_SHADER, "qps", "ps_4_0")?;
        let mut vs = None;
        let mut ps = None;
        device.CreateVertexShader(&vsb, None, Some(&mut vs))?;
        device.CreatePixelShader(&psb, None, Some(&mut ps))?;
        let mut bd = D3D11_BLEND_DESC::default();
        bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blend = None;
        device.CreateBlendState(&bd, Some(&mut blend))?;
        let consts = buffer(device, 16, D3D11_BIND_CONSTANT_BUFFER, 0, 0)?;

        let size = 1024u32;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size,
            Height: size,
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
        let factory = d2d.GetFactory()?;
        let sp = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let stroke = factory.CreateStrokeStyle(&sp, None)?;
        Ok(Self {
            vs: vs.unwrap(),
            ps: ps.unwrap(),
            blend: blend.unwrap(),
            consts,
            quads: None,
            _tex: tex,
            srv: srv.unwrap(),
            target,
            size,
            shelf: (0, 0, 0),
            map: HashMap::new(),
            pending: Vec::new(),
            full: false,
            collection,
            formats: HashMap::new(),
            factory,
            stroke,
        })
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (mut x, mut y, mut sh) = self.shelf;
        if x + w > self.size {
            x = 0;
            y += sh;
            sh = 0;
        }
        if w > self.size || y + h > self.size {
            self.full = true;
            return None;
        }
        self.shelf = (x + w, y, sh.max(h));
        Some((x, y))
    }
}

impl Renderer {
    fn ui_format(&mut self, px: f32) -> Result<IDWriteTextFormat> {
        let key = (px * 100.0).round() as u32;
        if let Some(f) = self.ui.formats.get(&key) {
            return Ok(f.clone());
        }
        let f = unsafe {
            let (family, coll): (&str, Option<IDWriteFontCollection>) = match &self.ui.collection {
                Some(c) => (UI_FAMILY, Some(c.clone())),
                None => ("Cascadia Mono", None),
            };
            let f = self.dwrite.CreateTextFormat(&HSTRING::from(family), coll.as_ref(), DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, px, &HSTRING::from("en-us"))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f
        };
        self.ui.formats.insert(key, f.clone());
        Ok(f)
    }

    /// Texto de la barra (en la fuente de la interfaz, `px` pixeles). Ancho y alto: los de la
    /// linea, como la mide el navegador.
    pub fn ui_text(&mut self, text: &str, px: f32) -> Option<Sprite> {
        let key = UiKey::Text(text.to_string(), (px * 100.0).round() as u32);
        if let Some(s) = self.ui.map.get(&key) {
            return Some(*s);
        }
        let fmt = self.ui_format(px).ok()?;
        let w16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.dwrite.CreateTextLayout(&w16, &fmt, 4096.0, 1024.0) }.ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.ok()?;
        let lead = 2;
        let w = m.widthIncludingTrailingWhitespace.ceil() as u32 + 2 * lead;
        let h = m.height.ceil() as u32;
        let (x, y) = self.ui.alloc(w, h)?;
        let s = Sprite { x, y, w, h, lead, adv: m.widthIncludingTrailingWhitespace };
        self.ui.map.insert(key, s);
        self.ui.pending.push((s, UiDraw::Text(layout)));
        Some(s)
    }

    /// Icono de `px` pixeles de lado.
    pub fn ui_icon(&mut self, icon: Icon, px: f32) -> Option<Sprite> {
        let key = UiKey::Icon(icon, (px * 100.0).round() as u32);
        if let Some(s) = self.ui.map.get(&key) {
            return Some(*s);
        }
        let n = px.ceil() as u32 + 1;
        let (x, y) = self.ui.alloc(n, n)?;
        let s = Sprite { x, y, w: n, h: n, lead: 0, adv: px };
        self.ui.map.insert(key, s);
        self.ui.pending.push((s, UiDraw::Icon(icon, px)));
        Some(s)
    }

    /// El atlas de la interfaz se lleno en este cuadro: hay que vaciarlo y armar la barra de nuevo.
    pub fn ui_full(&self) -> bool {
        self.ui.full
    }

    pub fn ui_clear(&mut self) {
        self.ui.map.clear();
        self.ui.pending.clear();
        self.ui.shelf = (0, 0, 0);
        self.ui.full = false;
    }

    fn ui_rasterize(&mut self) -> Result<()> {
        if self.ui.pending.is_empty() {
            return Ok(());
        }
        unsafe {
            self.d2d.SetTarget(&self.ui.target);
            self.d2d.BeginDraw();
            self.d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let pending = std::mem::take(&mut self.ui.pending);
            for (s, what) in pending {
                let rect = D2D_RECT_F { left: s.x as f32, top: s.y as f32, right: (s.x + s.w) as f32, bottom: (s.y + s.h) as f32 };
                self.d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
                self.d2d.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
                self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                match what {
                    UiDraw::Text(layout) => {
                        let origin = windows_numerics::Vector2 { X: (s.x + s.lead) as f32, Y: s.y as f32 };
                        self.d2d.DrawTextLayout(origin, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                    UiDraw::Icon(icon, px) => {
                        let k = px / 24.0;
                        let m = windows_numerics::Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: s.x as f32, M32: s.y as f32 };
                        self.d2d.SetTransform(&m);
                        self.draw_icon(icon);
                    }
                }
                self.d2d.PopAxisAlignedClip();
            }
            self.d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
            self.d2d.EndDraw(None, None)?;
            self.d2d.SetTarget(None);
        }
        self.apply_aa();
        Ok(())
    }

    /// Los trazos de lucide, en su caja de 24.
    unsafe fn draw_icon(&self, icon: Icon) {
        let p = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
        let line = |a: (f32, f32), b: (f32, f32)| self.d2d.DrawLine(p(a.0, a.1), p(b.0, b.1), &self.brush, 2.0, &self.ui.stroke);
        let rrect = |x: f32, y: f32, w: f32, h: f32| {
            let r = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: 2.0, radiusY: 2.0 };
            self.d2d.DrawRoundedRectangle(&r, &self.brush, 2.0, &self.ui.stroke);
        };
        let path = |pts: &[(f32, f32)]| {
            if let Ok(g) = self.ui.factory.CreatePathGeometry() {
                if let Ok(sink) = g.Open() {
                    sink.BeginFigure(p(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
                    for q in &pts[1..] {
                        sink.AddLine(p(q.0, q.1));
                    }
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    self.d2d.DrawGeometry(&g, &self.brush, 2.0, &self.ui.stroke);
                }
            }
        };
        match icon {
            Icon::Menu => {
                line((4.0, 5.0), (20.0, 5.0));
                line((4.0, 12.0), (20.0, 12.0));
                line((4.0, 19.0), (20.0, 19.0));
            }
            Icon::X => {
                line((18.0, 6.0), (6.0, 18.0));
                line((6.0, 6.0), (18.0, 18.0));
            }
            Icon::Plus => {
                line((5.0, 12.0), (19.0, 12.0));
                line((12.0, 5.0), (12.0, 19.0));
            }
            Icon::Minus => line((5.0, 12.0), (19.0, 12.0)),
            Icon::Square => rrect(3.0, 3.0, 18.0, 18.0),
            Icon::Copy => {
                rrect(8.0, 8.0, 14.0, 14.0);
                // M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2
                if let Ok(g) = self.ui.factory.CreatePathGeometry() {
                    if let Ok(sink) = g.Open() {
                        let bz = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| D2D1_BEZIER_SEGMENT { point1: p(a.0, a.1), point2: p(b.0, b.1), point3: p(c.0, c.1) };
                        sink.BeginFigure(p(4.0, 16.0), D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddBezier(&bz((2.9, 16.0), (2.0, 15.1), (2.0, 14.0)));
                        sink.AddLine(p(2.0, 4.0));
                        sink.AddBezier(&bz((2.0, 2.9), (2.9, 2.0), (4.0, 2.0)));
                        sink.AddLine(p(14.0, 2.0));
                        sink.AddBezier(&bz((15.1, 2.0), (16.0, 2.9), (16.0, 4.0)));
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        self.d2d.DrawGeometry(&g, &self.brush, 2.0, &self.ui.stroke);
                    }
                }
            }
            Icon::Terminal => {
                path(&[(7.0, 11.0), (9.0, 9.0), (7.0, 7.0)]);
                line((11.0, 13.0), (15.0, 13.0));
                rrect(3.0, 3.0, 18.0, 18.0);
            }
        }
    }

    /// Segundo paso: los rectangulos de la interfaz encima de la grilla.
    unsafe fn ui_draw(&mut self, quads: &[Quad]) -> Result<()> {
        if quads.is_empty() {
            return Ok(());
        }
        let n = quads.len();
        let stride = std::mem::size_of::<Quad>();
        if self.ui.quads.as_ref().map(|q| q.2 < n).unwrap_or(true) {
            let cap = n.next_power_of_two().max(64);
            let buf = buffer(&self.device, (cap * stride) as u32, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, stride as u32)?;
            let mut srv = None;
            self.device.CreateShaderResourceView(&buf, None, Some(&mut srv))?;
            self.ui.quads = Some((buf, srv.unwrap(), cap));
        }
        let (qbuf, qsrv, _) = self.ui.quads.as_ref().unwrap();
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(qbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
        std::ptr::copy_nonoverlapping(quads.as_ptr(), map.pData as *mut Quad, n);
        self.ctx.Unmap(qbuf, 0);
        let screen = [self.width as f32, self.height as f32, 0.0, 0.0];
        self.ctx.Map(&self.ui.consts, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
        std::ptr::copy_nonoverlapping(screen.as_ptr(), map.pData as *mut f32, 4);
        self.ctx.Unmap(&self.ui.consts, 0);
        self.ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        self.ctx.VSSetShader(&self.ui.vs, None);
        self.ctx.PSSetShader(&self.ui.ps, None);
        self.ctx.VSSetShaderResources(0, Some(&[Some(qsrv.clone())]));
        self.ctx.PSSetShaderResources(0, Some(&[Some(qsrv.clone()), Some(self.ui.srv.clone())]));
        self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.ui.consts.clone())]));
        self.ctx.VSSetConstantBuffers(0, Some(&[Some(self.ui.consts.clone())]));
        self.ctx.OMSetBlendState(&self.ui.blend, None, 0xFFFF_FFFF);
        self.ctx.DrawInstanced(4, n as u32, 0, 0);
        self.ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        self.ctx.VSSetShaderResources(0, Some(&[None]));
        self.ctx.PSSetShaderResources(0, Some(&[None, None]));
        Ok(())
    }
}
