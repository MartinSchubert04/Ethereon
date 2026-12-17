//! De un archivo a imagenes: video con Media Foundation, imagenes y GIF animados con WIC, y los
//! `.six` de athanor con el decodificador de Sixel. Todo viene con Windows (nada de ffmpeg).
//!
//! Cada fuente abre el archivo recien en el primer `next`, en el hilo de la imagen viva (ahi se
//! inicia COM), y pide el tamaño justo: Media Foundation achica el video al decodificarlo (con la
//! placa de video si puede) y WIC achica las fotos grandes, asi un video de 2560x1080 no le cuesta
//! a la CPU mas que uno chico.

use std::path::{Path, PathBuf};

use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::*;

use super::style::Img;

/// Imagenes en orden, con cuantos ms dura cada una.
pub trait Raw: Send {
    fn next(&mut self) -> Option<(Img, u32)>;
    /// Vuelve al principio (false si no se puede).
    fn rewind(&mut self) -> bool;
}

/// Las extensiones que se abren como video.
const VIDEO: [&str; 9] = ["mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "mpg", "mpeg"];
/// Las que se abren con WIC (las que tengan codec en este Windows).
const IMAGE: [&str; 12] = ["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp", "ico", "heic", "avif", "jxr"];

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Si el archivo es algo que se puede mostrar.
pub fn supported(p: &Path) -> bool {
    let e = ext(p);
    VIDEO.contains(&e.as_str()) || IMAGE.contains(&e.as_str()) || e == "six" || e == "sixel"
}

/// Los archivos que se pueden mostrar de una carpeta, ordenados por nombre.
pub fn folder(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file() && supported(p)).collect()).unwrap_or_default();
    // En athanor hay `x.six` y `x.ink.six` (la tinta para paletas claras): se queda la comun.
    v.retain(|p| !p.to_string_lossy().to_ascii_lowercase().ends_with(".ink.six"));
    v.sort();
    v
}

/// La fuente para el archivo, que pide imagenes de hasta `max` pixeles (ancho, alto).
pub fn open(path: &Path, max: (u32, u32)) -> Box<dyn Raw> {
    let e = ext(path);
    if VIDEO.contains(&e.as_str()) {
        Box::new(Video { path: path.to_path_buf(), max, reader: None, failed: false, size: (0, 0), stride: 0, dev: None, _mgr: None, staging: None })
    } else if e == "six" || e == "sixel" {
        Box::new(Still { path: path.to_path_buf(), max, img: None, done: false, sixel: true })
    } else if e == "gif" || e == "webp" {
        Box::new(Anim { path: path.to_path_buf(), max, frames: None, i: 0 })
    } else {
        Box::new(Still { path: path.to_path_buf(), max, img: None, done: false, sixel: false })
    }
}

pub(super) fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// El tamaño que entra en `max` manteniendo la forma (nunca mas grande que el original).
fn fit_size(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (w, h);
    }
    let s = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64).min(1.0);
    (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
}

// --- Imagenes quietas (WIC o Sixel) ---

struct Still {
    path: PathBuf,
    max: (u32, u32),
    img: Option<Img>,
    done: bool,
    sixel: bool,
}

impl Raw for Still {
    fn next(&mut self) -> Option<(Img, u32)> {
        if self.done {
            return None;
        }
        self.done = true;
        if self.img.is_none() {
            self.img = if self.sixel {
                decode_sixel(&std::fs::read(&self.path).ok()?)
            } else {
                com();
                wic_still(&self.path, self.max).ok()
            };
        }
        self.img.clone().map(|i| (i, 1000))
    }
    fn rewind(&mut self) -> bool {
        self.done = false;
        true
    }
}

/// Una imagen Sixel que ya esta en memoria (un grabado de athanor con el color de la paleta).
pub fn sixel(bytes: &[u8]) -> Box<dyn Raw> {
    Box::new(Still { path: PathBuf::new(), max: (0, 0), img: decode_sixel(bytes), done: false, sixel: true })
}

/// El archivo trae la secuencia entera (ESC P ... q ... ESC \): el decodificador quiere lo de
/// despues de la `q`.
fn decode_sixel(bytes: &[u8]) -> Option<Img> {
    let start = bytes.iter().position(|&b| b == b'q').map(|i| i + 1).unwrap_or(0);
    let end = bytes.iter().rposition(|&b| b == 0x1b).filter(|&e| e > start).unwrap_or(bytes.len());
    crate::sixel::decode(&bytes[start..end]).map(|i| Img { w: i.w, h: i.h, px: i.px })
}

fn factory() -> windows::core::Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Copia una fuente de WIC a BGRA premultiplicado, achicada a `size` si hace falta.
fn wic_pixels(f: &IWICImagingFactory, src: &IWICBitmapSource, size: Option<(u32, u32)>) -> windows::core::Result<Img> {
    unsafe {
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut w, mut h) = (0, 0);
        conv.GetSize(&mut w, &mut h)?;
        let source: IWICBitmapSource = match size.filter(|s| *s != (w, h)) {
            Some((sw, sh)) => {
                let sc = f.CreateBitmapScaler()?;
                sc.Initialize(&conv, sw, sh, WICBitmapInterpolationModeFant)?;
                w = sw;
                h = sh;
                sc.into()
            }
            None => conv.into(),
        };
        let mut px = vec![0u32; (w * h) as usize];
        let bytes = std::slice::from_raw_parts_mut(px.as_mut_ptr() as *mut u8, px.len() * 4);
        source.CopyPixels(std::ptr::null(), w * 4, bytes)?;
        Ok(Img { w, h, px })
    }
}

fn wic_still(path: &Path, max: (u32, u32)) -> windows::core::Result<Img> {
    unsafe {
        let f = factory()?;
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        wic_pixels(&f, &frame.into(), Some(fit_size(w, h, max)))
    }
}

// --- GIF y WebP animados ---

/// Todos los cuadros se decodifican al abrir (un GIF de 43 cuadros tarda ~20 ms): el lienzo
/// compuesto de cada uno con su demora.
struct Anim {
    path: PathBuf,
    max: (u32, u32),
    frames: Option<Vec<(Img, u32)>>,
    i: usize,
}

impl Raw for Anim {
    fn next(&mut self) -> Option<(Img, u32)> {
        if self.frames.is_none() {
            com();
            self.frames = Some(load_anim(&self.path, self.max).unwrap_or_default());
        }
        let f = self.frames.as_ref()?.get(self.i)?.clone();
        self.i += 1;
        Some(f)
    }
    fn rewind(&mut self) -> bool {
        self.i = 0;
        self.frames.as_ref().is_some_and(|f| !f.is_empty())
    }
}

/// Lee un entero de un PROPVARIANT (UI1/UI2/UI4/UI8/I4/I8) y lo libera.
unsafe fn pv_take(mut pv: PROPVARIANT) -> Option<u64> {
    let inner = &*pv.Anonymous.Anonymous;
    let r = match inner.vt {
        VT_UI1 => Some(inner.Anonymous.bVal as u64),
        VT_UI2 => Some(inner.Anonymous.uiVal as u64),
        VT_UI4 | VT_UINT => Some(inner.Anonymous.ulVal as u64),
        VT_I4 | VT_INT => Some(inner.Anonymous.lVal as u64),
        VT_UI8 => Some(inner.Anonymous.uhVal),
        VT_I8 => Some(inner.Anonymous.hVal as u64),
        _ => None,
    };
    let _ = PropVariantClear(&mut pv);
    r
}

fn pv_i8(v: i64) -> PROPVARIANT {
    let mut pv = PROPVARIANT::default();
    unsafe {
        let inner = &mut *pv.Anonymous.Anonymous;
        inner.vt = VT_I8;
        inner.Anonymous.hVal = v;
    }
    pv
}

unsafe fn meta(q: &IWICMetadataQueryReader, name: &str) -> Option<u64> {
    let mut pv = PROPVARIANT::default();
    q.GetMetadataByName(&HSTRING::from(name), &mut pv).ok()?;
    pv_take(pv)
}

/// GIF (compuesto aca: posiciones, disposal 2 y 3, demoras como los navegadores) o WebP animado
/// (WIC ya da cada cuadro compuesto).
fn load_anim(path: &Path, max: (u32, u32)) -> windows::core::Result<Vec<(Img, u32)>> {
    unsafe {
        let f = factory()?;
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let n = dec.GetFrameCount()?;
        let fmt = dec.GetContainerFormat()?;
        let mut out = Vec::new();
        if fmt != GUID_ContainerFormatGif {
            for i in 0..n {
                let fr = dec.GetFrame(i)?;
                let (mut w, mut h) = (0, 0);
                fr.GetSize(&mut w, &mut h)?;
                let delay = fr.GetMetadataQueryReader().ok().and_then(|q| meta(&q, "/ANMF/FrameDuration")).map(|d| d as u32).unwrap_or(100).max(10);
                out.push((wic_pixels(&f, &fr.cast()?, Some(fit_size(w, h, max)))?, delay));
            }
            return Ok(out);
        }
        let gq = dec.GetMetadataQueryReader()?;
        let mut cw = meta(&gq, "/logscrdesc/Width").unwrap_or(0) as u32;
        let mut ch = meta(&gq, "/logscrdesc/Height").unwrap_or(0) as u32;
        if cw == 0 || ch == 0 {
            dec.GetFrame(0)?.GetSize(&mut cw, &mut ch)?;
        }
        let (ow, oh) = fit_size(cw, ch, max);
        let mut canvas = Img { w: cw, h: ch, px: vec![0; (cw * ch) as usize] };
        let mut saved: Option<Vec<u32>> = None;
        for i in 0..n {
            let fr = dec.GetFrame(i)?;
            let q = fr.GetMetadataQueryReader()?;
            let left = meta(&q, "/imgdesc/Left").unwrap_or(0) as i64;
            let top = meta(&q, "/imgdesc/Top").unwrap_or(0) as i64;
            let disposal = meta(&q, "/grctlext/Disposal").unwrap_or(0);
            let d = meta(&q, "/grctlext/Delay").unwrap_or(0) as u32;
            let delay = if d <= 1 { 100 } else { d * 10 };
            if disposal == 3 {
                saved = Some(canvas.px.clone());
            }
            let img = wic_pixels(&f, &fr.cast()?, None)?;
            let (x0, y0) = (left.max(0), top.max(0));
            let (x1, y1) = ((left + img.w as i64).min(cw as i64), (top + img.h as i64).min(ch as i64));
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = img.px[((y - top) as u32 * img.w + (x - left) as u32) as usize];
                    let d = &mut canvas.px[(y as u32 * cw + x as u32) as usize];
                    *d = blend(p, *d);
                }
            }
            let shot = if (ow, oh) != (cw, ch) { scale(&f, &canvas, ow, oh)? } else { canvas.clone() };
            out.push((shot, delay));
            match disposal {
                2 => {
                    for y in y0..y1 {
                        let o = (y as u32 * cw) as usize;
                        canvas.px[o + x0 as usize..o + x1 as usize].fill(0);
                    }
                }
                3 => {
                    if let Some(s) = saved.take() {
                        canvas.px = s;
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }
}

/// `top` encima de `under` (premultiplicados).
fn blend(top: u32, under: u32) -> u32 {
    match top >> 24 {
        255 => top,
        0 => under,
        a => {
            let k = 255 - a;
            let ch = |s: u32| ((top >> s) & 255) + (((under >> s) & 255) * k + 127) / 255;
            ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
        }
    }
}

/// Achica con WIC (Fant: promedio por area).
fn scale(f: &IWICImagingFactory, img: &Img, w: u32, h: u32) -> windows::core::Result<Img> {
    unsafe {
        let bytes = std::slice::from_raw_parts(img.px.as_ptr() as *const u8, img.px.len() * 4);
        let bmp = f.CreateBitmapFromMemory(img.w, img.h, &GUID_WICPixelFormat32bppPBGRA, img.w * 4, bytes)?;
        let sc = f.CreateBitmapScaler()?;
        sc.Initialize(&bmp, w, h, WICBitmapInterpolationModeFant)?;
        let mut px = vec![0u32; (w * h) as usize];
        let out = std::slice::from_raw_parts_mut(px.as_mut_ptr() as *mut u8, px.len() * 4);
        sc.CopyPixels(std::ptr::null(), w * 4, out)?;
        Ok(Img { w, h, px })
    }
}

// --- Video (Media Foundation) ---
//
// Con la placa de video (DXVA): decodifica y achica en la GPU (~1.5 ms por cuadro de CPU contra
// ~43 ms en la CPU para el agujero negro de 2560x1080). La textura se copia a una propia y se lee
// con Map (IMF2DBuffer::Lock2D tarda 3-8 ms y despues de volver al principio ~60 ms). Si no hay
// placa de video, Media Foundation en la CPU.

struct Video {
    path: PathBuf,
    max: (u32, u32),
    reader: Option<IMFSourceReader>,
    failed: bool,
    size: (u32, u32),
    stride: i32,
    dev: Option<ID3D11Device>,
    _mgr: Option<IMFDXGIDeviceManager>,
    staging: Option<ID3D11Texture2D>,
}

// Media Foundation en MTA: el lector se usa desde el hilo de la imagen.
unsafe impl Send for Video {}

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Video {
    fn open(&mut self, gpu: bool) -> windows::core::Result<()> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.ok_or_else(windows::core::Error::empty)?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            if gpu {
                let mut d = None;
                D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, Default::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, None)?;
                let d: ID3D11Device = d.ok_or_else(windows::core::Error::empty)?;
                // Media Foundation usa el dispositivo desde sus hilos.
                let _ = d.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
                let mut token = 0u32;
                let mut m = None;
                MFCreateDXGIDeviceManager(&mut token, &mut m)?;
                let m = m.ok_or_else(windows::core::Error::empty)?;
                m.ResetDevice(&d, token)?;
                attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &m)?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                self.dev = Some(d);
                self._mgr = Some(m);
            }
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(self.path.as_os_str()), &attrs)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(STREAM, true)?;
            let native = reader.GetNativeMediaType(STREAM, 0)?;
            let ns = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
            // Achicado al tamaño justo, con la misma forma (si no, Media Foundation pone barras).
            let (tw, th) = fit_size((ns >> 32) as u32, ns as u32, self.max);
            let mt = MFCreateMediaType()?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            mt.SetUINT64(&MF_MT_FRAME_SIZE, ((tw as u64) << 32) | th as u64)?;
            reader.SetCurrentMediaType(STREAM, None, &mt)?;
            self.reader = Some(reader);
            self.read_type()?;
        }
        Ok(())
    }

    unsafe fn read_type(&mut self) -> windows::core::Result<()> {
        let r = self.reader.as_ref().ok_or_else(windows::core::Error::empty)?;
        let cur = r.GetCurrentMediaType(STREAM)?;
        let fs = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
        self.size = ((fs >> 32) as u32, fs as u32);
        self.stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(self.size.0 as i32 * 4);
        self.staging = None;
        Ok(())
    }

    fn read(&mut self) -> Option<(Img, u32)> {
        unsafe {
            loop {
                let reader = self.reader.as_ref()?;
                let (mut flags, mut ts) = (0u32, 0i64);
                let mut sample: Option<IMFSample> = None;
                reader.ReadSample(STREAM, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).ok()?;
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return None;
                }
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    self.read_type().ok()?;
                }
                if let Some(s) = sample {
                    let dur = s.GetSampleDuration().unwrap_or(333_333);
                    let img = self.copy(&s).ok()?;
                    // 100 ns -> ms.
                    let ms = ((dur + 5_000) / 10_000).clamp(1, 10_000) as u32;
                    return Some((img, ms));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return None;
                }
                // STREAMTICK: un hueco sin cuadro, se sigue leyendo.
            }
        }
    }

    unsafe fn copy(&mut self, s: &IMFSample) -> windows::core::Result<Img> {
        let (w, h) = self.size;
        let mut px = vec![0u32; (w * h) as usize];
        let buf = s.GetBufferByIndex(0)?;
        let row = w as usize;
        if let (Some(dev), Ok(db)) = (self.dev.as_ref(), buf.cast::<IMFDXGIBuffer>()) {
            let mut raw = std::ptr::null_mut();
            db.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let tex = ID3D11Texture2D::from_raw(raw);
            let sub = db.GetSubresourceIndex()?;
            let ctx = dev.GetImmediateContext()?;
            if self.staging.is_none() {
                let mut d = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut d);
                let sd = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: d.Format, SampleDesc: d.SampleDesc, Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0 };
                let mut st = None;
                dev.CreateTexture2D(&sd, None, Some(&mut st))?;
                self.staging = st;
            }
            let st = self.staging.as_ref().ok_or_else(windows::core::Error::empty)?;
            let bx = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
            ctx.CopySubresourceRegion(st, 0, 0, 0, 0, &tex, sub, Some(&bx));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping((m.pData as *const u8).add(y * m.RowPitch as usize) as *const u32, px.as_mut_ptr().add(y * row), row);
            }
            ctx.Unmap(st, 0);
        } else {
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            buf.Lock(&mut p, None, Some(&mut len))?;
            let stride = self.stride as isize;
            let base = if stride < 0 { p.offset(-stride * (h as isize - 1)) } else { p };
            if (stride.unsigned_abs() * h as usize) <= len as usize + stride.unsigned_abs() {
                for y in 0..h as usize {
                    std::ptr::copy_nonoverlapping(base.offset(y as isize * stride) as *const u32, px.as_mut_ptr().add(y * row), row);
                }
            }
            let _ = buf.Unlock();
        }
        // RGB32: el cuarto byte no esta definido.
        for p in &mut px {
            *p |= 0xFF00_0000;
        }
        Ok(Img { w, h, px })
    }
}

impl Raw for Video {
    fn next(&mut self) -> Option<(Img, u32)> {
        if self.failed {
            return None;
        }
        if self.reader.is_none() {
            com();
            unsafe {
                let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
            }
            if self.open(true).is_err() {
                self.dev = None;
                self._mgr = None;
                self.reader = None;
                if self.open(false).is_err() {
                    self.failed = true;
                    return None;
                }
            }
        }
        self.read()
    }

    fn rewind(&mut self) -> bool {
        let Some(r) = self.reader.as_ref() else { return false };
        unsafe { r.SetCurrentPosition(&GUID::zeroed(), &pv_i8(0)).is_ok() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_keep_the_shape() {
        assert_eq!(fit_size(2560, 1080, (220, 200)), (220, 93));
        assert_eq!(fit_size(100, 50, (400, 400)), (100, 50));
        assert_eq!(fit_size(0, 5, (10, 10)), (0, 5));
    }

    #[test]
    fn knows_what_it_can_open() {
        assert!(supported(Path::new("a/b.MP4")));
        assert!(supported(Path::new("x.gif")));
        assert!(supported(Path::new("x.six")));
        assert!(!supported(Path::new("x.txt")));
    }

    /// Con un video y un GIF reales de la maquina (si estan).
    #[test]
    fn decodes_real_files() {
        let Some(home) = std::env::var_os("USERPROFILE") else { return };
        let mp4 = PathBuf::from(&home).join(".config/fastfetch/blackhole.mp4");
        if mp4.is_file() {
            let mut v = open(&mp4, (220, 200));
            let t = std::time::Instant::now();
            let (img, ms) = v.next().expect("primer cuadro");
            assert!(img.w <= 222 && img.h <= 200, "{}x{}", img.w, img.h);
            assert!((30..=40).contains(&ms), "{ms}");
            assert!(img.px.iter().any(|p| p & 0xFF_FFFF != 0));
            let mut n = 1;
            while v.next().is_some() {
                n += 1;
            }
            assert!(n >= 80, "{n} cuadros");
            assert!(v.rewind());
            assert!(v.next().is_some());
            eprintln!("video: {n} cuadros de {}x{} en {:?}", img.w, img.h, t.elapsed());
        }
        let six = PathBuf::from(&home).join(".config/athanor/splash");
        if let Some(p) = folder(&six).into_iter().find(|p| ext(p) == "six") {
            let mut s = open(&p, (640, 800));
            let (img, _) = s.next().expect("sixel");
            assert!(img.w > 100 && img.h > 100);
            assert!(s.next().is_none());
        }
        if let Some(p) = folder(&six).into_iter().find(|p| ext(p) == "png") {
            let mut s = open(&p, (64, 64));
            let (img, _) = s.next().expect("png");
            assert!(img.w <= 64 && img.h <= 64);
        }
    }
}
