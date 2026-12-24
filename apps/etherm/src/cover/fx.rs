//! Lo comun a los shaders de un diseño (docs/etherm-designs.md): lo que reciben (`Globals`), el
//! texto que se les pone adelante (shaders/design/common.hlsl y los `params` del JSON) y compilarlos.
//!
//! Un shader es un archivo `.hlsl` del diseño o uno de los de Etherm (`dust`, `fade`, `burn`). Se
//! compila al usarlo, con el d3dcompiler_47.dll de Windows, siempre en un hilo aparte.

use std::path::Path;

use windows::core::{Error, Result};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::athanor::{self, Now};
use super::audio;
use super::people;
use super::style::Img;
use crate::config::Palette;

const COMMON: &str = include_str!("../shaders/design/common.hlsl");
/// Los que trae Etherm.
pub const BUILTIN: [(&str, &str); 3] = [
    ("dust", include_str!("../shaders/design/dust.hlsl")),
    ("fade", include_str!("../shaders/design/fade.hlsl")),
    ("burn", include_str!("../shaders/design/burn.hlsl")),
];
/// La pasada de los modos genericos (ASCII, dither, puntos) sobre lo que dibujo un overlay.
pub const RENDER: &str = include_str!("../shaders/design/render.hlsl");
/// Hasta cuantas imagenes ve un shader (`ImageSize` de common.hlsl).
pub const MAX_IMAGES: usize = 16;

/// El cbuffer de common.hlsl, en el mismo orden.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Globals {
    pub size: [f32; 2],
    pub time: f32,
    pub delta: f32,
    pub progress: f32,
    pub frame: u32,
    pub slide: u32,
    pub slides: u32,
    pub clock: [f32; 4],
    pub fg: [f32; 4],
    pub bg: [f32; 4],
    pub accent: [f32; 4],
    pub ansi: [[f32; 4]; 16],
    pub grid: [f32; 4],
    pub cursor: [f32; 4],
    pub cursor_prev: [f32; 4],
    pub cell: [f32; 2],
    pub cursor_time: f32,
    pub key_time: f32,
    pub focus: f32,
    pub scale: f32,
    pub seed: f32,
    pub pad: f32,
    pub mouse: [f32; 4],
    pub shell: [f32; 4],
    pub image_size: [[f32; 4]; MAX_IMAGES],
    pub audio: [f32; 4],
    pub beat: [f32; 4],
    pub spectrum: [f32; audio::BANDS],
    pub wave: [f32; audio::WAVE],
    /// Donde quedo el cover de la pestaña (place.rs); sin cover, todo en cero.
    pub cover_rect: [f32; 4],
    pub cover_on: u32,
    pub cover_layout: u32,
    pub cover_row: i32,
    pub cover_rows: u32,
    pub cover_col: u32,
    pub cover_mine: u32,
    pub cover_spare: [u32; 2],
    /// Quienes estan conectados (people.rs); sin `"people": true`, todo en cero.
    pub online: [u32; 4],
    pub people: [[f32; 4]; people::SLOTS],
    pub names: [[u32; 4]; people::SLOTS],
}

pub fn rgba(c: u32) -> [f32; 4] {
    [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, 1.0]
}

impl Globals {
    pub fn new(pal: &Palette) -> Self {
        // Todos numeros: en cero vale.
        let mut g: Globals = unsafe { std::mem::zeroed() };
        g.colors(pal);
        g.scale = 1.0;
        g.cell = [super::style::CW as f32, super::style::CH as f32];
        g
    }

    pub fn colors(&mut self, pal: &Palette) {
        (self.fg, self.bg, self.accent) = (rgba(pal.fg), rgba(pal.bg), rgba(pal.accent));
        self.ansi = pal.ansi.map(rgba);
    }

    /// La hora local y la luna.
    pub fn tell_time(&mut self) {
        let now = Now::current();
        let ms = (now.utc_ms + now.offset_min as i64 * 60_000).rem_euclid(86_400_000);
        self.clock = [(ms / 3_600_000) as f32, (ms / 60_000 % 60) as f32, (ms % 60_000) as f32 / 1000.0, athanor::sky(now).lit as f32];
    }

    /// Lo que suena (audio.rs).
    pub fn hear(&mut self, h: &audio::Heard) {
        (self.audio, self.beat, self.spectrum, self.wave) = (h.levels, h.beat, h.bands, h.wave);
    }

    /// Quienes estan (people.rs).
    pub fn meet(&mut self, f: &people::Folk) {
        (self.online, self.people, self.names) = (f.online, f.people, f.names);
    }

    /// Donde quedo el cover (place.rs).
    pub fn cover(&mut self, s: &super::place::Shown) {
        let p = &s.place;
        self.cover_rect = s.rect;
        (self.cover_on, self.cover_layout, self.cover_row, self.cover_rows, self.cover_col) = (p.on as u32, p.layout as u32, p.row, p.rows, p.col);
        self.cover_mine = s.mine as u32;
    }

    pub fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self as *const Self as *const u8, std::mem::size_of::<Self>()) }
    }
}

/// Un shader listo para compilar.
#[derive(Clone, Debug, PartialEq)]
pub struct Code {
    /// Como se llama en los errores (`dust.hlsl`).
    pub name: String,
    pub text: String,
    /// Los `params` del JSON, ya en HLSL.
    pub params: String,
}

impl Code {
    /// `dust` (los de Etherm) o un archivo de la carpeta del diseño.
    pub fn read(dir: &Path, name: &str, params: String) -> std::result::Result<Self, String> {
        if let Some((n, t)) = BUILTIN.iter().find(|(n, _)| *n == name) {
            return Ok(Self { name: format!("{n}.hlsl"), text: t.to_string(), params });
        }
        let path = dir.join(super::fetch::expand_path(name));
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e} (or one of Etherm's: dust, fade, burn)", path.display()))?;
        Ok(Self { name: name.to_string(), text: text.trim_start_matches('\u{feff}').to_string(), params })
    }

    /// Si el archivo define la funcion `f` (sin contar los comentarios de linea).
    pub fn has(&self, f: &str) -> bool {
        self.text.lines().map(|l| l.split("//").next().unwrap_or("")).any(|l| {
            l.match_indices(f).any(|(i, _)| {
                // Una definicion: el tipo, un espacio, el nombre y `(`.
                let word = l[..i].trim_end().rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                l[..i].ends_with(char::is_whitespace) && !word.is_empty() && word != "return" && l[i + f.len()..].trim_start().starts_with('(')
            })
        })
    }

    /// Si nombra alguna de estas palabras (sin contar los comentarios de linea).
    pub fn uses(&self, words: &[&str]) -> bool {
        self.text.lines().map(|l| l.split("//").next().unwrap_or("")).any(|l| l.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| words.contains(&w)))
    }

    /// Compila `entry`. `tail`: lo que va despues del archivo (el `main` que Etherm le agrega). Lo ya
    /// compilado sale de la cache (shader_cache.rs): compilar uno grande tarda hasta 20 segundos.
    pub fn compile(&self, entry: &str, target: &str, tail: &str) -> std::result::Result<Vec<u8>, String> {
        let src = format!("#line 1 \"common.hlsl\"\n{COMMON}\n#line 1 \"params\"\n{}\n#line 1 \"{}\"\n{}\n#line 1 \"etherm\"\n{tail}\n", self.params, self.name, self.text);
        super::shader_cache::get_or(&src, entry, target, || self.compile_now(&src, entry, target))
    }

    fn compile_now(&self, src: &str, entry: &str, target: &str) -> std::result::Result<Vec<u8>, String> {
        unsafe { crate::render::compile_src(src, entry, target) }.map_err(|e| {
            // Cada linea trae la carpeta de trabajo adelante del nombre: sobra.
            let m = e.message();
            let cwd = std::env::current_dir().map(|d| format!("{}\\", d.display())).unwrap_or_default();
            let lines: Vec<String> = m.lines().map(|l| l.trim().trim_end_matches('\0').replace(&cwd, "")).filter(|l| l.contains("error")).collect();
            if lines.is_empty() { format!("{}: {}", self.name, m.trim()) } else { lines.join("\n") }
        })
    }
}

// --- Direct3D ---

pub fn fail(m: &str) -> Error {
    Error::new(E_FAIL, m)
}

/// Un dispositivo propio (los cuadros de una imagen se hacen en su hilo): la placa de video o WARP.
pub unsafe fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut d, mut c) = (None, None);
        if D3D11CreateDevice(None, kind, Default::default(), D3D11_CREATE_DEVICE_FLAG(0), Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)).is_ok() {
            if let (Some(d), Some(c)) = (d, c) {
                return Ok((d, c));
            }
        }
    }
    Err(fail("no Direct3D 11 device"))
}

pub unsafe fn constants(d: &ID3D11Device) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC { ByteWidth: (std::mem::size_of::<Globals>() as u32).next_multiple_of(16), Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
    let mut b = None;
    d.CreateBuffer(&desc, None, Some(&mut b))?;
    b.ok_or_else(Error::empty)
}

/// `n` float4 en cero que se leen y se escriben: lo que un shader recuerda.
pub unsafe fn state(d: &ID3D11Device, n: u32) -> Result<(ID3D11UnorderedAccessView, ID3D11ShaderResourceView)> {
    let n = n.clamp(1, 1 << 20);
    let zero = vec![0u8; n as usize * 16];
    let desc = D3D11_BUFFER_DESC { ByteWidth: n * 16, Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_UNORDERED_ACCESS.0) as u32, CPUAccessFlags: 0, MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32, StructureByteStride: 16 };
    let init = D3D11_SUBRESOURCE_DATA { pSysMem: zero.as_ptr() as *const _, ..Default::default() };
    let (mut b, mut u, mut s) = (None, None, None);
    d.CreateBuffer(&desc, Some(&init), Some(&mut b))?;
    let b = b.ok_or_else(Error::empty)?;
    d.CreateUnorderedAccessView(&b, None, Some(&mut u))?;
    d.CreateShaderResourceView(&b, None, Some(&mut s))?;
    Ok((u.ok_or_else(Error::empty)?, s.ok_or_else(Error::empty)?))
}

/// Las imagenes en una textura con capas, sin premultiplicar.
pub unsafe fn images(d: &ID3D11Device, imgs: &[&Img]) -> Result<ID3D11ShaderResourceView> {
    let (w, h) = (imgs.iter().map(|i| i.w).max().unwrap_or(1).max(1), imgs.iter().map(|i| i.h).max().unwrap_or(1).max(1));
    let layers: Vec<Vec<u32>> = if imgs.is_empty() {
        vec![vec![0; (w * h) as usize]]
    } else {
        imgs.iter()
            .map(|i| {
                let mut px = vec![0u32; (w * h) as usize];
                for y in 0..i.h as usize {
                    for x in 0..i.w as usize {
                        px[y * w as usize + x] = straight(i.px[y * i.w as usize + x]);
                    }
                }
                px
            })
            .collect()
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: layers.len() as u32,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init: Vec<D3D11_SUBRESOURCE_DATA> = layers.iter().map(|l| D3D11_SUBRESOURCE_DATA { pSysMem: l.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 }).collect();
    let mut t = None;
    d.CreateTexture2D(&desc, Some(init.as_ptr()), Some(&mut t))?;
    let t = t.ok_or_else(Error::empty)?;
    // Con una sola capa la vista por defecto no es de array.
    let vd = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2DArray: D3D11_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: 0, ArraySize: layers.len() as u32 } },
    };
    let mut s = None;
    d.CreateShaderResourceView(&t, Some(&vd), Some(&mut s))?;
    s.ok_or_else(Error::empty)
}

fn straight(p: u32) -> u32 {
    let a = p >> 24;
    if a == 0 || a == 255 {
        return p;
    }
    let c = |s: u32| (((p >> s & 255) * 255 + a / 2) / a).min(255) << s;
    a << 24 | c(16) | c(8) | c(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_functions() {
        let c = |t: &str| Code { name: "x".into(), text: t.into(), params: String::new() };
        assert!(c("float4 image(float2 px) {").has("image"));
        assert!(c("[numthreads(1,1,1)] void update ()").has("update"));
        assert!(!c("return image(px);").has("image") && !c("x = image(px);").has("image"));
        assert!(!c("// float4 image(float2 px)").has("image"));
        assert!(!c("float4 my_image(float2 px)").has("image"));
        assert!(!c("x = image_at(0, px);").has("image"));
    }

    /// El cbuffer mide lo mismo en los dos lados: el ultimo campo cae donde dice HLSL.
    #[test]
    fn globals_match_the_shader() {
        assert_eq!(std::mem::size_of::<Globals>(), 16 * (6 + 16 + 3 + 2 + 2 + 16 + 2 + 16 + 64 + 3 + 1 + 24 + 24));
        assert_eq!(std::mem::offset_of!(Globals, image_size), 16 * 29);
        assert_eq!(std::mem::offset_of!(Globals, audio), 16 * 45);
        assert_eq!(std::mem::offset_of!(Globals, cover_rect), 16 * 127);
        assert_eq!(std::mem::offset_of!(Globals, cover_on), 16 * 128);
        assert_eq!(std::mem::offset_of!(Globals, cover_col), 16 * 129);
        assert_eq!(std::mem::offset_of!(Globals, online), 16 * 130);
        assert_eq!(std::mem::offset_of!(Globals, names), 16 * 155);
        assert_eq!(std::mem::offset_of!(Globals, cell) % 16, 0);
    }

    #[test]
    fn errors_say_the_line() {
        let c = Code { name: "mine.hlsl".into(), text: "float4 image(float2 px) {\n  return nope;\n}".into(), params: String::new() };
        let e = c.compile("image", "ps_5_0", "").unwrap_err();
        assert!(e.starts_with("mine.hlsl(2,"), "{e}");
    }
}
