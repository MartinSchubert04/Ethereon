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
    pub _pad: u32,
    /// Barra de desplazamiento: x, y inicial, y final, opacidad.
    pub scroll: [f32; 4],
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
    uint cursorColor; uint scrollColor; float flash; uint pad0;
    float4 scroll;
};

float3 rgb(uint c) { return float3((c >> 16) & 255, (c >> 8) & 255, c & 255) / 255.0; }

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
                float4 px = images.Load(int3(org + (ic * imgCell) / cellSize, 0));
                col = col * (1 - px.a) + px.rgb;
            } else if (c.glyph != 0) {
                uint2 a = uint2(c.glyph % atlasCols, c.glyph / atlasCols) * cellSize + ic;
                float4 t = atlas.Load(int3(a, 0));
                if (c.flags & 64) col = col * (1 - t.a) + t.rgb;
                else col = lerp(col, fg, t.a);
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
}

struct Atlas {
    _tex: ID3D11Texture2D,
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
            let fonts = make_fonts(&dwrite, style, dpi)?;
            let atlas = make_atlas(&device, &d2d, fonts.metrics)?;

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
            self.fonts = make_fonts(&self.dwrite, style, dpi)?;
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
        // Se reserva en multiplos de la celda de imagen, para que el ultimo pedazo lea transparente.
        let (cw, ch) = crate::emu::IMAGE_CELL;
        let w = img.w.div_ceil(cw) * cw;
        let h = img.h.div_ceil(ch) * ch;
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
            px[row * w as usize..row * w as usize + img.w as usize].copy_from_slice(&img.px[row * img.w as usize..(row + 1) * img.w as usize]);
        }
        unsafe {
            let b = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
            self.ctx.UpdateSubresource(&a.tex, 0, Some(&b), px.as_ptr() as *const _, w * 4, 0);
        }
        a.shelf = (x + w, y, sh.max(h));
        a.placed.insert(id, (x, y));
        Some((x, y))
    }

    fn rasterize(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let m = self.fonts.metrics;
        unsafe {
            self.d2d.SetTarget(&self.atlas.target);
            self.d2d.BeginDraw();
            for (slot, text, style, wide) in self.pending.drain(..) {
                let x = (slot % self.atlas.cols) * m.cell_w;
                let y = (slot / self.atlas.cols) * m.cell_h;
                let w = if wide { m.cell_w * 2 } else { m.cell_w };
                let rect = D2D_RECT_F { left: x as f32, top: y as f32, right: (x + w) as f32, bottom: (y + m.cell_h) as f32 };
                self.d2d.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
                self.d2d.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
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

    pub fn draw(&mut self, cells: &[GpuCell], consts: &Consts) -> Result<()> {
        self.rasterize()?;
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
            self.ctx.Map(&self.consts, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))?;
            std::ptr::copy_nonoverlapping(consts as *const Consts, map.pData as *mut Consts, 1);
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
            self.swap.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }

    pub fn atlas_cols(&self) -> u32 {
        self.atlas.cols
    }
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
    let mut code = None;
    let mut errors = None;
    let entry = std::ffi::CString::new(entry).unwrap();
    let target = std::ffi::CString::new(target).unwrap();
    let r = D3DCompile(
        SHADER.as_ptr() as *const _,
        SHADER.len(),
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
    Ok(Atlas { _tex: tex, srv: srv.unwrap(), target, cols, capacity: cols * rows })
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

/// Busca la familia en las fuentes instaladas (las del usuario incluidas).
unsafe fn find_font(dw: &IDWriteFactory2, family: &str, weight: DWRITE_FONT_WEIGHT, style: DWRITE_FONT_STYLE) -> Option<IDWriteFont> {
    let mut coll = None;
    dw.GetSystemFontCollection(&mut coll, false).ok()?;
    let coll = coll?;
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

unsafe fn make_fonts(dw: &IDWriteFactory2, style: &Style, dpi: u32) -> Result<Fonts> {
    let px = style.size_pt * dpi as f32 / 72.0;
    // La principal es la primera instalada de la lista.
    let mut list: Vec<String> = style.fonts.iter().filter(|f| find_font(dw, f, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL).is_some()).cloned().collect();
    if list.is_empty() {
        list.push("Consolas".into());
    }
    let main = list[0].clone();
    let font = find_font(dw, &main, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL).or_else(|| find_font(dw, "Consolas", DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL));
    let (adv, asc, desc, gap, ul_pos, ul_th) = font.as_ref().and_then(|f| font_metrics(f, px)).unwrap_or((px * 0.6, px * 0.8, px * 0.2, 0.0, -px * 0.1, px / 16.0));
    let cell_w = adv.round().max(1.0) as u32;
    let cell_h = (asc + desc + gap).round().max(1.0) as u32;
    let baseline = (asc + gap / 2.0).round();
    let metrics = Metrics {
        cell_w,
        cell_h,
        underline_pos: ((baseline - ul_pos).round() as u32).min(cell_h.saturating_sub(1)),
        underline_thick: (ul_th.round() as u32).max(1),
    };

    // Respaldo: primero las demas de la lista (achicadas si son mas anchas que la celda, para que
    // los iconos de Nerd Font no se corten), despues el de Windows.
    let builder = dw.CreateFontFallbackBuilder()?;
    for f in list.iter().skip(1) {
        let scale = find_font(dw, f, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)
            .and_then(|ff| font_metrics(&ff, px))
            .map(|m| (cell_w as f32 / m.0).min(1.0))
            .unwrap_or(1.0);
        let name = wide(f);
        let range = DWRITE_UNICODE_RANGE { first: 0, last: 0x10FFFF };
        builder.AddMapping(&[range], &[name.as_ptr()], None, PCWSTR::null(), PCWSTR::null(), scale)?;
    }
    builder.AddMappings(&dw.GetSystemFontFallback()?)?;
    let fallback = builder.CreateFontFallback()?;

    let make = |weight: DWRITE_FONT_WEIGHT, st: DWRITE_FONT_STYLE| -> Result<IDWriteTextFormat> {
        // Si la familia no tiene esa variante de verdad, la regular: una negrita simulada en una
        // fuente de pixeles se ve corrida.
        let real = find_font(dw, &main, weight, st).map(|f| f.GetSimulations() == DWRITE_FONT_SIMULATIONS_NONE).unwrap_or(false);
        let (weight, st) = if real { (weight, st) } else { (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL) };
        let fmt = dw.CreateTextFormat(&HSTRING::from(main.as_str()), None, weight, st, DWRITE_FONT_STRETCH_NORMAL, px, &HSTRING::from("en-us"))?;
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
    Ok(Fonts { formats, metrics, aliased: style.aliased })
}
