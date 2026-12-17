//! Estilos de imagen para el splash: de una imagen cualquiera (un cuadro de video, un GIF, una
//! animacion) a un cuadro del tamaño de las celdas (10x20 pixeles por celda), en la CPU.
//!
//! El camino de cada cuadro:
//! 1. `fit`: se achica (promediando) a la resolucion que necesita el modo: braille mira 2x4 puntos
//!    por celda, medio bloque 1x2, pixeles 10x20... Asi un video de 2560x1080 cuesta lo mismo que
//!    uno chico.
//! 2. Ajustes por pixel (brillo, contraste, gamma, saturacion, tono, invertir) y los efectos que
//!    miran la imagen (bordes, grabado, semitono, pixelado, posterizado).
//! 3. Colores: todos, los 16 de la paleta del tema, duotono (tinta y papel), una tinta, grises o N
//!    niveles; con dithering ordenado (Bayer, ruido) o por difusion de error (Floyd-Steinberg,
//!    Atkinson, Sierra, JJN, Stucki, Burkes).
//! 4. Dibujo: pixeles, o simbolos como los de chafa (medio bloque, cuadrantes, sextantes, octantes,
//!    braille, ASCII por brillo o por bordes), con dos colores por celda o solo la letra (fondo
//!    transparente, como `--fg-only`).
//! 5. Efectos sobre el cuadro (CRT, lineas, aberracion cromatica, glitch, VHS, grano, viñeta,
//!    barrido, bloom). Los que cambian con el tiempo usan el numero de cuadro.
//!
//! Todo es una funcion pura de (imagen, estilo, numero de cuadro) -> cuadro, para probarla.

use super::live::Frame;

/// Pixeles de imagen por celda (como emu::IMAGE_CELL).
pub const CW: usize = 10;
pub const CH: usize = 20;

/// Una imagen de entrada: 0xAARRGGBB premultiplicado (lo que dan WIC y el decodificador de Sixel).
#[derive(Clone)]
pub struct Img {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Pixels,
    Half,
    Quadrant,
    Sextant,
    Octant,
    Braille,
    Ascii,
    /// ASCII que dibuja los bordes con / \ | _ (como el shader ASCII de Acerola).
    AsciiEdges,
    /// Sombreado con ░▒▓█.
    Shade,
}

impl Mode {
    /// Puntos por celda que mira el modo (ancho, alto).
    pub fn sub(self) -> (usize, usize) {
        match self {
            Mode::Pixels => (CW, CH),
            Mode::Half => (1, 2),
            Mode::Quadrant => (2, 2),
            Mode::Sextant => (2, 3),
            Mode::Octant | Mode::Braille => (2, 4),
            Mode::Ascii | Mode::Shade => (1, 1),
            Mode::AsciiEdges => (2, 4),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Colors {
    Full,
    /// Los 16 colores del tema.
    Theme,
    /// Gradiente de papel (oscuro) a tinta (claro).
    Duotone,
    /// Solo la tinta, con el brillo como opacidad (el grabado de athanor).
    Ink,
    Gray,
    /// N niveles por canal.
    Levels(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dither {
    None,
    Bayer2,
    Bayer4,
    Bayer8,
    /// Ruido de gradiente intercalado (Jimenez): sin patron visible y estable en video.
    Noise,
    Floyd,
    Atkinson,
    Sierra,
    Jjn,
    Stucki,
    Burkes,
}

impl Dither {
    fn diffusion(self) -> Option<&'static [(i32, i32, f32)]> {
        // (dx, dy, peso)
        const FLOYD: [(i32, i32, f32); 4] = [(1, 0, 7.0 / 16.0), (-1, 1, 3.0 / 16.0), (0, 1, 5.0 / 16.0), (1, 1, 1.0 / 16.0)];
        const ATKINSON: [(i32, i32, f32); 6] = [(1, 0, 0.125), (2, 0, 0.125), (-1, 1, 0.125), (0, 1, 0.125), (1, 1, 0.125), (0, 2, 0.125)];
        const SIERRA: [(i32, i32, f32); 3] = [(1, 0, 0.5), (-1, 1, 0.25), (0, 1, 0.25)];
        const JJN: [(i32, i32, f32); 12] = [
            (1, 0, 7.0 / 48.0),
            (2, 0, 5.0 / 48.0),
            (-2, 1, 3.0 / 48.0),
            (-1, 1, 5.0 / 48.0),
            (0, 1, 7.0 / 48.0),
            (1, 1, 5.0 / 48.0),
            (2, 1, 3.0 / 48.0),
            (-2, 2, 1.0 / 48.0),
            (-1, 2, 3.0 / 48.0),
            (0, 2, 5.0 / 48.0),
            (1, 2, 3.0 / 48.0),
            (2, 2, 1.0 / 48.0),
        ];
        const STUCKI: [(i32, i32, f32); 12] = [
            (1, 0, 8.0 / 42.0),
            (2, 0, 4.0 / 42.0),
            (-2, 1, 2.0 / 42.0),
            (-1, 1, 4.0 / 42.0),
            (0, 1, 8.0 / 42.0),
            (1, 1, 4.0 / 42.0),
            (2, 1, 2.0 / 42.0),
            (-2, 2, 1.0 / 42.0),
            (-1, 2, 2.0 / 42.0),
            (0, 2, 4.0 / 42.0),
            (1, 2, 2.0 / 42.0),
            (2, 2, 1.0 / 42.0),
        ];
        const BURKES: [(i32, i32, f32); 7] = [(1, 0, 8.0 / 32.0), (2, 0, 4.0 / 32.0), (-2, 1, 2.0 / 32.0), (-1, 1, 4.0 / 32.0), (0, 1, 8.0 / 32.0), (1, 1, 4.0 / 32.0), (2, 1, 2.0 / 32.0)];
        Some(match self {
            Dither::Floyd => &FLOYD,
            Dither::Atkinson => &ATKINSON,
            Dither::Sierra => &SIERRA,
            Dither::Jjn => &JJN,
            Dither::Stucki => &STUCKI,
            Dither::Burkes => &BURKES,
            _ => return None,
        })
    }

    /// Umbral ordenado en [-0.5, 0.5) para el punto (x, y).
    fn ordered(self, x: usize, y: usize) -> f32 {
        match self {
            Dither::Bayer2 => bayer(1, x, y),
            Dither::Bayer4 => bayer(2, x, y),
            Dither::Bayer8 => bayer(3, x, y),
            Dither::Noise => {
                let v = 52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract();
                v.fract() - 0.5
            }
            _ => 0.0,
        }
    }

    fn is_ordered(self) -> bool {
        matches!(self, Dither::Bayer2 | Dither::Bayer4 | Dither::Bayer8 | Dither::Noise)
    }
}

/// Matriz de Bayer de 2^n x 2^n, normalizada a [-0.5, 0.5).
fn bayer(n: u32, x: usize, y: usize) -> f32 {
    // Los bits bajos de la posicion eligen el bloque grande (el par mas significativo): 0 2 / 3 1.
    let mut v = 0u32;
    for b in 0..n {
        let xb = ((x >> b) & 1) as u32;
        let yb = ((y >> b) & 1) as u32;
        v = (v << 2) | (((xb ^ yb) << 1) | yb);
    }
    (v as f32 + 0.5) / (1u32 << (2 * n)) as f32 - 0.5
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Entera, con bordes transparentes.
    Contain,
    /// Llena el lugar, recortando.
    Cover,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Effect {
    Scanlines,
    Crt,
    Chromatic,
    Glitch,
    Vhs,
    Grain,
    Vignette,
    Roll,
    Bloom,
    Edges,
    Engrave,
    Halftone,
    Pixelate,
    Posterize,
    Sharpen,
    Mirror,
    Flip,
    Rainbow,
    Pulse,
}

impl Effect {
    /// Cambia con el tiempo (una imagen quieta pasa a ser una animacion).
    pub fn animated(self) -> bool {
        matches!(self, Effect::Glitch | Effect::Vhs | Effect::Grain | Effect::Roll | Effect::Rainbow | Effect::Pulse | Effect::Crt)
    }
}

/// Un efecto con su fuerza (0..1, 0.5 = normal).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    pub effect: Effect,
    pub strength: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub mode: Mode,
    pub colors: Colors,
    pub dither: Dither,
    /// Solo la letra: el fondo de la celda queda transparente.
    pub fg_only: bool,
    /// Brillo a partir del cual un punto se prende (modos de simbolos con `fg_only`), 0..1.
    pub threshold: f32,
    pub fit: Fit,
    /// -1..1
    pub brightness: f32,
    /// 0..3 (1 = igual)
    pub contrast: f32,
    /// 0..3 (1 = igual)
    pub saturation: f32,
    /// 0.2..5 (1 = igual)
    pub gamma: f32,
    /// Grados.
    pub hue: f32,
    pub invert: bool,
    /// Tinta y papel (duotono y tinta), 0xRRGGBB.
    pub ink: u32,
    pub paper: u32,
    /// Los 16 colores del tema, 0xRRGGBB.
    pub palette: Vec<u32>,
    /// Caracteres del modo ASCII, de oscuro a claro.
    pub ramp: String,
    pub effects: Vec<Fx>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            mode: Mode::Pixels,
            colors: Colors::Full,
            dither: Dither::None,
            fg_only: false,
            threshold: 0.5,
            fit: Fit::Contain,
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            hue: 0.0,
            invert: false,
            ink: 0xFFFFFF,
            paper: 0x000000,
            palette: Vec::new(),
            ramp: " .:-=+*#%@".into(),
            effects: Vec::new(),
        }
    }
}

impl Style {
    pub fn animated(&self) -> bool {
        self.effects.iter().any(|f| f.effect.animated() && f.strength > 0.0)
    }

    /// Deja la imagen como esta.
    fn plain(&self) -> bool {
        self.mode == Mode::Pixels && self.colors == Colors::Full && self.effects.is_empty() && self.brightness == 0.0 && self.contrast == 1.0 && self.saturation == 1.0 && self.gamma == 1.0 && self.hue == 0.0 && !self.invert
    }

    fn has(&self, e: Effect) -> Option<f32> {
        self.effects.iter().find(|f| f.effect == e && f.strength > 0.0).map(|f| f.strength)
    }

    /// Una clave que cambia si cambia algo del estilo (para no reusar una imagen viva vieja).
    pub fn key(&self) -> String {
        format!("{self:?}")
    }
}

/// Un punto de trabajo: color lineal-ish (sRGB en 0..1, sin premultiplicar) y opacidad.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct P {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl P {
    fn lum(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }
    fn rgb(c: u32) -> Self {
        P { r: ((c >> 16) & 255) as f32 / 255.0, g: ((c >> 8) & 255) as f32 / 255.0, b: (c & 255) as f32 / 255.0, a: 1.0 }
    }
    fn pack(self) -> u32 {
        // A 0xAARRGGBB premultiplicado.
        let a = self.a.clamp(0.0, 1.0);
        let q = |v: f32| ((v.clamp(0.0, 1.0) * a) * 255.0 + 0.5) as u32;
        ((a * 255.0 + 0.5) as u32) << 24 | q(self.r) << 16 | q(self.g) << 8 | q(self.b)
    }
    fn dist(self, o: P) -> f32 {
        // "redmean": barata y bastante cercana a la percepcion.
        let rm = (self.r + o.r) * 0.5;
        let (dr, dg, db) = (self.r - o.r, self.g - o.g, self.b - o.b);
        (2.0 + rm) * dr * dr + 4.0 * dg * dg + (3.0 - rm) * db * db
    }
    fn mix(self, o: P, t: f32) -> P {
        P { r: self.r + (o.r - self.r) * t, g: self.g + (o.g - self.g) * t, b: self.b + (o.b - self.b) * t, a: self.a + (o.a - self.a) * t }
    }
}

/// Un mapa de trabajo de w x h puntos.
struct Map {
    w: usize,
    h: usize,
    p: Vec<P>,
}

impl Map {
    fn at(&self, x: isize, y: isize) -> P {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.p[y * self.w + x]
    }
}

/// Achica (o agranda) la imagen a w x h puntos, promediando hasta 4x4 muestras por punto.
fn fit(img: &Img, w: usize, h: usize, cell_aspect: f32, how: Fit) -> Map {
    let mut out = Map { w, h, p: vec![P::default(); w * h] };
    if img.w == 0 || img.h == 0 || w == 0 || h == 0 {
        return out;
    }
    // El lugar mide w x h puntos; un punto mide `cell_aspect` (ancho / alto) en pantalla.
    let (iw, ih) = (img.w as f32, img.h as f32);
    let area_w = w as f32 * cell_aspect;
    let area_h = h as f32;
    let (sx, sy) = match how {
        Fit::Stretch => (iw / w as f32, ih / h as f32),
        _ => {
            let s = if (how == Fit::Contain) == (iw / ih > area_w / area_h) { iw / area_w } else { ih / area_h };
            (s * cell_aspect, s)
        }
    };
    // Centrado.
    let ox = (iw - sx * w as f32) * 0.5;
    let oy = (ih - sy * h as f32) * 0.5;
    let n = sx.max(sy).ceil().clamp(1.0, 4.0) as usize;
    for y in 0..h {
        for x in 0..w {
            let (mut r, mut g, mut b, mut a, mut k) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for j in 0..n {
                let fy = oy + (y as f32 + (j as f32 + 0.5) / n as f32) * sy;
                if fy < 0.0 || fy >= ih {
                    k += n as f32;
                    continue;
                }
                let row = fy as usize * img.w as usize;
                for i in 0..n {
                    let fx = ox + (x as f32 + (i as f32 + 0.5) / n as f32) * sx;
                    k += 1.0;
                    if fx < 0.0 || fx >= iw {
                        continue;
                    }
                    let c = img.px[row + fx as usize];
                    // Premultiplicado: se suman tal cual y se divide por la opacidad al final.
                    a += (c >> 24) as f32;
                    r += ((c >> 16) & 255) as f32;
                    g += ((c >> 8) & 255) as f32;
                    b += (c & 255) as f32;
                }
            }
            if a > 0.0 {
                out.p[y * w + x] = P { r: r / a, g: g / a, b: b / a, a: a / (255.0 * k) };
            }
        }
    }
    out
}

fn adjust(m: &mut Map, s: &Style) {
    let identity = s.brightness == 0.0 && s.contrast == 1.0 && s.saturation == 1.0 && s.gamma == 1.0 && s.hue == 0.0 && !s.invert;
    if identity {
        return;
    }
    let (sin, cos) = s.hue.to_radians().sin_cos();
    // Rotacion de tono en YIQ.
    let hue = |p: P| -> P {
        let y = 0.299 * p.r + 0.587 * p.g + 0.114 * p.b;
        let i = 0.596 * p.r - 0.274 * p.g - 0.322 * p.b;
        let q = 0.211 * p.r - 0.523 * p.g + 0.312 * p.b;
        let (i, q) = (i * cos - q * sin, i * sin + q * cos);
        P { r: y + 0.956 * i + 0.621 * q, g: y - 0.272 * i - 0.647 * q, b: y - 1.106 * i + 1.703 * q, a: p.a }
    };
    let inv_g = 1.0 / s.gamma.max(0.05);
    for p in &mut m.p {
        let mut q = *p;
        if s.hue != 0.0 {
            q = hue(q);
        }
        let l = q.lum();
        let f = |v: f32| {
            let v = l + (v - l) * s.saturation;
            let v = (v - 0.5) * s.contrast + 0.5 + s.brightness;
            let v = v.clamp(0.0, 1.0).powf(inv_g);
            if s.invert {
                1.0 - v
            } else {
                v
            }
        };
        q = P { r: f(q.r), g: f(q.g), b: f(q.b), a: q.a };
        *p = q;
    }
}

/// Los efectos que miran la imagen entera (antes de los colores).
fn pre_effects(m: &mut Map, s: &Style) {
    if let Some(k) = s.has(Effect::Mirror) {
        if k > 0.0 {
            for y in 0..m.h {
                m.p[y * m.w..(y + 1) * m.w].reverse();
            }
        }
    }
    if s.has(Effect::Flip).is_some() {
        let w = m.w;
        let rows: Vec<Vec<P>> = m.p.chunks(w).rev().map(|r| r.to_vec()).collect();
        m.p = rows.concat();
    }
    if let Some(k) = s.has(Effect::Pixelate) {
        let b = (1.0 + k * 10.0) as usize;
        if b > 1 {
            for by in (0..m.h).step_by(b) {
                for bx in (0..m.w).step_by(b) {
                    let (mut acc, mut n) = (P::default(), 0.0);
                    for y in by..(by + b).min(m.h) {
                        for x in bx..(bx + b).min(m.w) {
                            let p = m.p[y * m.w + x];
                            acc = P { r: acc.r + p.r, g: acc.g + p.g, b: acc.b + p.b, a: acc.a + p.a };
                            n += 1.0;
                        }
                    }
                    let avg = P { r: acc.r / n, g: acc.g / n, b: acc.b / n, a: acc.a / n };
                    for y in by..(by + b).min(m.h) {
                        for x in bx..(bx + b).min(m.w) {
                            m.p[y * m.w + x] = avg;
                        }
                    }
                }
            }
        }
    }
    if let Some(k) = s.has(Effect::Sharpen) {
        let src = Map { w: m.w, h: m.h, p: m.p.clone() };
        for y in 0..m.h as isize {
            for x in 0..m.w as isize {
                let c = src.at(x, y);
                let n = [src.at(x - 1, y), src.at(x + 1, y), src.at(x, y - 1), src.at(x, y + 1)];
                let f = |v: f32, sel: fn(P) -> f32| (v + k * 2.0 * (4.0 * v - n.iter().map(|p| sel(*p)).sum::<f32>()) / 4.0).clamp(0.0, 1.0);
                m.p[y as usize * m.w + x as usize] = P { r: f(c.r, |p| p.r), g: f(c.g, |p| p.g), b: f(c.b, |p| p.b), a: c.a };
            }
        }
    }
    let edges = s.has(Effect::Edges);
    let engrave = s.has(Effect::Engrave);
    if edges.is_some() || engrave.is_some() {
        let src = Map { w: m.w, h: m.h, p: m.p.clone() };
        let l = |x: isize, y: isize| src.at(x, y).lum() * src.at(x, y).a;
        for y in 0..m.h as isize {
            for x in 0..m.w as isize {
                let gx = -l(x - 1, y - 1) - 2.0 * l(x - 1, y) - l(x - 1, y + 1) + l(x + 1, y - 1) + 2.0 * l(x + 1, y) + l(x + 1, y + 1);
                let gy = -l(x - 1, y - 1) - 2.0 * l(x, y - 1) - l(x + 1, y - 1) + l(x - 1, y + 1) + 2.0 * l(x, y + 1) + l(x + 1, y + 1);
                let mag = (gx * gx + gy * gy).sqrt();
                let i = y as usize * m.w + x as usize;
                let c = src.p[i];
                if let Some(k) = edges {
                    let e = (mag * (0.5 + k * 2.0)).clamp(0.0, 1.0);
                    m.p[i] = P { r: c.r * e + e * 0.3, g: c.g * e + e * 0.3, b: c.b * e + e * 0.3, a: e.max(c.a * 0.15 * (1.0 - k)) };
                } else if let Some(k) = engrave {
                    // Tinta donde hay borde o sombra, papel donde no: lineas de grabado.
                    let hatch = ((x as f32 * 0.7 + y as f32 * 0.35).sin() * 0.5 + 0.5) * (1.0 - c.lum());
                    let ink = (mag * (1.0 + k * 3.0) + hatch * k).clamp(0.0, 1.0);
                    let v = if ink > 0.45 { 0.0 } else { 1.0 };
                    m.p[i] = P { r: v, g: v, b: v, a: c.a };
                }
            }
        }
    }
    if let Some(k) = s.has(Effect::Halftone) {
        // Puntos de semitono en una trama girada 45 grados: el radio sigue al brillo.
        let cell = 3.0 + k * 6.0;
        let src = Map { w: m.w, h: m.h, p: m.p.clone() };
        let (sn, cs) = (std::f32::consts::FRAC_PI_4.sin(), std::f32::consts::FRAC_PI_4.cos());
        for y in 0..m.h {
            for x in 0..m.w {
                let (fx, fy) = (x as f32, y as f32);
                let (u, v) = (fx * cs + fy * sn, -fx * sn + fy * cs);
                let (cu, cv) = ((u / cell).floor() * cell + cell * 0.5, (v / cell).floor() * cell + cell * 0.5);
                let (px, py) = (cu * cs - cv * sn, cu * sn + cv * cs);
                let c = src.at(px as isize, py as isize);
                let r = c.lum().sqrt() * cell * 0.7;
                let d = ((u - cu).powi(2) + (v - cv).powi(2)).sqrt();
                let on = if d < r { 1.0 } else { 0.0 };
                let i = y * m.w + x;
                m.p[i] = P { r: c.r * on, g: c.g * on, b: c.b * on, a: c.a * on.max(0.0) };
            }
        }
    }
    if let Some(k) = s.has(Effect::Posterize) {
        let n = (2.0 + (1.0 - k) * 6.0).round();
        for p in &mut m.p {
            let q = |v: f32| (v * (n - 1.0)).round() / (n - 1.0);
            *p = P { r: q(p.r), g: q(p.g), b: q(p.b), a: p.a };
        }
    }
}

/// Lo que hace falta para llevar un color al juego de colores elegido.
struct Quant {
    colors: Colors,
    pal: Vec<P>,
    ink: P,
    paper: P,
    /// Paleta del tema: indice del mas cercano por cubo de 32^3.
    lut: Vec<u8>,
}

impl Quant {
    fn new(s: &Style) -> Self {
        let pal: Vec<P> = if s.palette.is_empty() { (0..16).map(|i| P::rgb(default_ansi(i))).collect() } else { s.palette.iter().map(|c| P::rgb(*c)).collect() };
        let mut lut = Vec::new();
        if s.colors == Colors::Theme {
            lut = vec![0u8; 32 * 32 * 32];
            for r in 0..32 {
                for g in 0..32 {
                    for b in 0..32 {
                        let p = P { r: (r as f32 + 0.5) / 32.0, g: (g as f32 + 0.5) / 32.0, b: (b as f32 + 0.5) / 32.0, a: 1.0 };
                        let best = pal.iter().enumerate().min_by(|a, b| p.dist(*a.1).total_cmp(&p.dist(*b.1))).map(|(i, _)| i).unwrap_or(0);
                        lut[(r * 32 + g) * 32 + b] = best as u8;
                    }
                }
            }
        }
        Self { colors: s.colors, pal, ink: P::rgb(s.ink), paper: P::rgb(s.paper), lut }
    }

    /// El color mas cercano (sin dithering).
    fn snap(&self, p: P) -> P {
        let q = |v: f32| (v.clamp(0.0, 0.9999) * 32.0) as usize;
        match self.colors {
            Colors::Full => p,
            Colors::Theme => {
                let i = self.lut[(q(p.r) * 32 + q(p.g)) * 32 + q(p.b)] as usize;
                P { a: p.a, ..self.pal[i] }
            }
            Colors::Gray => {
                let l = p.lum();
                P { r: l, g: l, b: l, a: p.a }
            }
            Colors::Levels(n) => {
                let n = n.max(2) as f32 - 1.0;
                let f = |v: f32| (v.clamp(0.0, 1.0) * n).round() / n;
                P { r: f(p.r), g: f(p.g), b: f(p.b), a: p.a }
            }
            Colors::Duotone => {
                let c = self.paper.mix(self.ink, p.lum());
                P { a: p.a, ..c }
            }
            Colors::Ink => P { a: p.a * p.lum(), ..self.ink },
        }
    }

    /// Con dithering ordenado: se corre el color antes de elegir (`d` en -0.5..0.5).
    fn snap_dither(&self, p: P, d: f32) -> P {
        let step = match self.colors {
            Colors::Full => return p,
            Colors::Levels(n) => 1.0 / (n.max(2) as f32 - 1.0),
            Colors::Theme => 0.35,
            Colors::Gray | Colors::Duotone | Colors::Ink => 0.25,
        };
        match self.colors {
            Colors::Duotone | Colors::Ink | Colors::Gray => {
                // Dos tonos: el brillo se corre y se elige uno de los dos extremos o 4 grises.
                let l = (p.lum() + d * step * 2.0).clamp(0.0, 1.0);
                let l = (l * 4.0).round() / 4.0;
                self.snap(P { r: l, g: l, b: l, a: p.a })
            }
            _ => self.snap(P { r: p.r + d * step, g: p.g + d * step, b: p.b + d * step, a: p.a }),
        }
    }
}

/// Paleta xterm por defecto (si el estilo no trae la del tema).
fn default_ansi(i: usize) -> u32 {
    [0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5, 0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff][i]
}

/// Lleva el mapa a los colores elegidos, con su dithering.
fn quantize(m: &mut Map, s: &Style, q: &Quant) {
    if q.colors == Colors::Full {
        return;
    }
    if let Some(kernel) = s.dither.diffusion() {
        // Difusion de error en serpentina (menos vetas).
        let mut err = vec![(0.0f32, 0.0f32, 0.0f32); m.w * m.h];
        for y in 0..m.h {
            let rev = y % 2 == 1;
            for i in 0..m.w {
                let x = if rev { m.w - 1 - i } else { i };
                let idx = y * m.w + x;
                let p = m.p[idx];
                let (er, eg, eb) = err[idx];
                let want = P { r: p.r + er, g: p.g + eg, b: p.b + eb, a: p.a };
                let got = q.snap(want);
                // En duotono y tinta el error es de brillo.
                let (dr, dg, db) = match q.colors {
                    Colors::Ink | Colors::Duotone => {
                        let d = want.lum() - got_lum(q, got, p.a);
                        (d, d, d)
                    }
                    _ => (want.r - got.r, want.g - got.g, want.b - got.b),
                };
                m.p[idx] = got;
                for &(dx, dy, w) in kernel {
                    let nx = if rev { x as i32 - dx } else { x as i32 + dx };
                    let ny = y as i32 + dy;
                    if nx >= 0 && (nx as usize) < m.w && (ny as usize) < m.h {
                        let e = &mut err[ny as usize * m.w + nx as usize];
                        e.0 += dr * w;
                        e.1 += dg * w;
                        e.2 += db * w;
                    }
                }
            }
        }
    } else if s.dither.is_ordered() {
        for y in 0..m.h {
            for x in 0..m.w {
                let i = y * m.w + x;
                m.p[i] = q.snap_dither(m.p[i], s.dither.ordered(x, y));
            }
        }
    } else {
        for p in &mut m.p {
            *p = q.snap(*p);
        }
    }
}

/// El brillo que representa un color ya elegido en duotono o tinta (para medir el error).
fn got_lum(q: &Quant, got: P, a: f32) -> f32 {
    match q.colors {
        Colors::Ink => {
            if a > 0.0 {
                got.a / a
            } else {
                0.0
            }
        }
        _ => {
            let (lp, li) = (q.paper.lum(), q.ink.lum());
            if (li - lp).abs() < 1e-4 {
                0.5
            } else {
                (got.lum() - lp) / (li - lp)
            }
        }
    }
}

/// Glifos de 5x7 para el modo ASCII (dibujados al doble en la celda de 10x20).
fn glyph5x7(c: char) -> [u8; 7] {
    match c {
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        ',' => [0, 0, 0, 0, 0b01100, 0b00100, 0b01000],
        ':' => [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0],
        ';' => [0, 0b01100, 0b01100, 0, 0b01100, 0b00100, 0b01000],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 0b11111],
        '=' => [0, 0, 0b11111, 0, 0b11111, 0, 0],
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        '*' => [0, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0],
        'o' => [0, 0, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110],
        'x' => [0, 0, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '\\' => [0b10000, 0b01000, 0b01000, 0b00100, 0b00010, 0b00010, 0b00001],
        '|' => [0b00100; 7],
        '#' => [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '@' => [0b01110, 0b10001, 0b10111, 0b10101, 0b10111, 0b10000, 0b01110],
        '$' => [0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100],
        '&' => [0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        '~' => [0, 0, 0b01000, 0b10101, 0b00010, 0, 0],
        '^' => [0b00100, 0b01010, 0b10001, 0, 0, 0, 0],
        '\'' => [0b00100, 0b00100, 0b01000, 0, 0, 0, 0],
        '`' => [0b01000, 0b00100, 0, 0, 0, 0, 0],
        '"' => [0b01010, 0b01010, 0, 0, 0, 0, 0],
        'i' => [0b00100, 0, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110],
        'l' => [0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'c' => [0, 0, 0b01110, 0b10000, 0b10000, 0b10001, 0b01110],
        'v' => [0, 0, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        _ => [0; 7],
    }
}

/// Las subceldas de una celda en el cuadro de 10x20: rectangulos de los modos de bloques.
fn block_rect(sw: usize, sh: usize, sx: usize, sy: usize) -> (usize, usize, usize, usize) {
    let x0 = sx * CW / sw;
    let x1 = (sx + 1) * CW / sw;
    let y0 = sy * CH / sh;
    let y1 = (sy + 1) * CH / sh;
    (x0, y0, x1, y1)
}

fn fill(f: &mut Frame, x0: usize, y0: usize, x1: usize, y1: usize, c: u32) {
    let w = f.w as usize;
    for y in y0..y1 {
        f.px[y * w + x0..y * w + x1].fill(c);
    }
}

/// Punto de braille (circulo) con borde suave.
fn dot(f: &mut Frame, cx: f32, cy: f32, r: f32, c: P) {
    let w = f.w as usize;
    let (x0, x1) = ((cx - r - 1.0).max(0.0) as usize, ((cx + r + 1.0) as usize).min(w));
    let (y0, y1) = ((cy - r - 1.0).max(0.0) as usize, ((cy + r + 1.0) as usize).min(f.h as usize));
    for y in y0..y1 {
        for x in x0..x1 {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let i = y * w + x;
                let under = f.px[i];
                let mut top = c;
                top.a *= cov;
                f.px[i] = over(top.pack(), under);
            }
        }
    }
}

/// `top` encima de `under` (los dos premultiplicados).
fn over(top: u32, under: u32) -> u32 {
    let ta = top >> 24;
    if ta == 255 {
        return top;
    }
    let k = 255 - ta;
    let ch = |s: u32| ((top >> s) & 255) + (((under >> s) & 255) * k + 127) / 255;
    ch(24) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

/// Estiliza una imagen al tamaño de `cols` x `rows` celdas. `t` es el numero de cuadro (los efectos
/// que se mueven).
pub fn render(img: &Img, cols: usize, rows: usize, s: &Style, q: &Quantizer, t: u32) -> Frame {
    let mut out = Frame::new((cols * CW) as u32, (rows * CH) as u32);
    if cols == 0 || rows == 0 {
        return out;
    }
    // Nada que cambiarle y ya del tamaño justo (los diseños): tal cual, sin pasar por el mapa.
    if (img.w, img.h) == (out.w, out.h) && s.plain() {
        out.px.copy_from_slice(&img.px);
        return out;
    }
    let (sw, sh) = s.mode.sub();
    let (mw, mh) = (cols * sw, rows * sh);
    // Un punto del mapa mide (10/sw) x (20/sh) en el cuadro: su forma (ancho / alto).
    let aspect = (CW as f32 / sw as f32) / (CH as f32 / sh as f32);
    let mut m = fit(img, mw, mh, aspect, s.fit);
    adjust(&mut m, s);
    pre_effects(&mut m, s);
    let q = &q.0;
    match s.mode {
        Mode::Pixels => {
            quantize(&mut m, s, q);
            for (i, p) in m.p.iter().enumerate() {
                out.px[i] = p.pack();
            }
        }
        Mode::Ascii | Mode::Shade | Mode::AsciiEdges => text_cells(&mut out, &mut m, cols, rows, s, q),
        _ => symbol_cells(&mut out, &mut m, cols, rows, s, q),
    }
    post_effects(&mut out, s, t);
    out
}

/// La parte del estilo que cuesta armar (la tabla de la paleta), para reusarla entre cuadros.
pub struct Quantizer(Quant);

impl Quantizer {
    pub fn new(s: &Style) -> Self {
        Self(Quant::new(s))
    }
}

/// Modos de bloques y braille: dos colores por celda (o solo la letra).
fn symbol_cells(out: &mut Frame, m: &mut Map, cols: usize, rows: usize, s: &Style, q: &Quant) {
    let (sw, sh) = s.mode.sub();
    let n = sw * sh;
    let mut sub = [P::default(); 8];
    let mut on = [false; 8];
    for cy in 0..rows {
        for cx in 0..cols {
            for j in 0..sh {
                for i in 0..sw {
                    sub[j * sw + i] = m.p[(cy * sh + j) * m.w + cx * sw + i];
                }
            }
            let (fg, bg) = if s.fg_only {
                // Prendido si pasa el umbral (con dithering ordenado si hay).
                let mut acc = (P::default(), 0.0f32);
                for k in 0..n {
                    let (i, j) = (k % sw, k / sw);
                    let d = if s.dither.is_ordered() { s.dither.ordered(cx * sw + i, cy * sh + j) } else { 0.0 };
                    let l = sub[k].lum() * sub[k].a;
                    on[k] = l + d * 0.5 > s.threshold;
                    if on[k] {
                        acc.0 = P { r: acc.0.r + sub[k].r, g: acc.0.g + sub[k].g, b: acc.0.b + sub[k].b, a: 1.0 };
                        acc.1 += 1.0;
                    }
                }
                if acc.1 == 0.0 {
                    continue;
                }
                let fg = P { r: acc.0.r / acc.1, g: acc.0.g / acc.1, b: acc.0.b / acc.1, a: 1.0 };
                (q.snap(fg), None)
            } else {
                // Dos colores: los mas claros y los mas oscuros de la celda (corte por el brillo medio).
                let mean = sub[..n].iter().map(|p| p.lum()).sum::<f32>() / n as f32;
                let (mut hi, mut lo, mut nh, mut nl) = (P::default(), P::default(), 0.0f32, 0.0f32);
                for k in 0..n {
                    let p = sub[k];
                    let add = |a: P, b: P| P { r: a.r + b.r, g: a.g + b.g, b: a.b + b.b, a: a.a + b.a };
                    if p.lum() >= mean {
                        hi = add(hi, p);
                        nh += 1.0;
                    } else {
                        lo = add(lo, p);
                        nl += 1.0;
                    }
                }
                let div = |p: P, n: f32| if n > 0.0 { P { r: p.r / n, g: p.g / n, b: p.b / n, a: p.a / n } } else { P::default() };
                let (hi, lo) = (div(hi, nh), div(lo, nl));
                for k in 0..n {
                    on[k] = nl == 0.0 || sub[k].dist(hi) <= sub[k].dist(lo);
                }
                (q.snap(hi), Some(q.snap(lo)))
            };
            let (ox, oy) = (cx * CW, cy * CH);
            if let Some(bg) = bg {
                if s.mode != Mode::Braille {
                    // Bloques: cada subcelda de su color.
                    for k in 0..n {
                        let (x0, y0, x1, y1) = block_rect(sw, sh, k % sw, k / sw);
                        fill(out, ox + x0, oy + y0, ox + x1, oy + y1, if on[k] { fg.pack() } else { bg.pack() });
                    }
                    continue;
                }
                fill(out, ox, oy, ox + CW, oy + CH, bg.pack());
            }
            for k in 0..n {
                if !on[k] {
                    continue;
                }
                let (i, j) = (k % sw, k / sw);
                if s.mode == Mode::Braille {
                    // Como la letra: dos columnas de puntos en el centro y cuatro filas.
                    let cxp = ox as f32 + 2.75 + i as f32 * 4.5;
                    let cyp = oy as f32 + 3.0 + j as f32 * 4.6;
                    dot(out, cxp, cyp, 1.45, fg);
                } else {
                    let (x0, y0, x1, y1) = block_rect(sw, sh, i, j);
                    fill(out, ox + x0, oy + y0, ox + x1, oy + y1, fg.pack());
                }
            }
        }
    }
}

/// ASCII y sombreado: un caracter por celda segun el brillo (o el borde).
fn text_cells(out: &mut Frame, m: &mut Map, cols: usize, rows: usize, s: &Style, q: &Quant) {
    let (sw, sh) = s.mode.sub();
    let ramp: Vec<char> = if s.mode == Mode::Shade { vec![' ', '░', '▒', '▓', '█'] } else { s.ramp.chars().collect() };
    if ramp.is_empty() {
        return;
    }
    let lum_at = |x: isize, y: isize| {
        let p = m.at(x, y);
        p.lum() * p.a
    };
    for cy in 0..rows {
        for cx in 0..cols {
            // Promedio de la celda.
            let (mut acc, mut n) = (P::default(), 0.0f32);
            let (mut gx, mut gy) = (0.0f32, 0.0f32);
            for j in 0..sh {
                for i in 0..sw {
                    let (x, y) = ((cx * sw + i) as isize, (cy * sh + j) as isize);
                    let p = m.at(x, y);
                    acc = P { r: acc.r + p.r * p.a, g: acc.g + p.g * p.a, b: acc.b + p.b * p.a, a: acc.a + p.a };
                    n += 1.0;
                    if s.mode == Mode::AsciiEdges {
                        gx += -lum_at(x - 1, y - 1) - 2.0 * lum_at(x - 1, y) - lum_at(x - 1, y + 1) + lum_at(x + 1, y - 1) + 2.0 * lum_at(x + 1, y) + lum_at(x + 1, y + 1);
                        gy += -lum_at(x - 1, y - 1) - 2.0 * lum_at(x, y - 1) - lum_at(x + 1, y - 1) + lum_at(x - 1, y + 1) + 2.0 * lum_at(x, y + 1) + lum_at(x + 1, y + 1);
                    }
                }
            }
            if acc.a <= 0.0 {
                continue;
            }
            let avg = P { r: acc.r / acc.a, g: acc.g / acc.a, b: acc.b / acc.a, a: acc.a / n };
            let l = (avg.lum() * avg.a).clamp(0.0, 1.0);
            let d = if s.dither.is_ordered() { s.dither.ordered(cx, cy) / ramp.len() as f32 } else { 0.0 };
            let mut ch = ramp[(((l + d).clamp(0.0, 0.9999)) * ramp.len() as f32) as usize];
            if s.mode == Mode::AsciiEdges {
                let mag = (gx * gx + gy * gy).sqrt() / n;
                if mag > 0.35 * (1.0 - s.threshold * 0.8) {
                    // El borde va perpendicular al gradiente.
                    let ang = gy.atan2(gx).to_degrees().rem_euclid(180.0);
                    ch = match ang {
                        a if !(22.5..157.5).contains(&a) => '|',
                        a if a < 67.5 => '\\',
                        a if a < 112.5 => '_',
                        _ => '/',
                    };
                }
            }
            let mut fg = q.snap(P { a: 1.0, ..avg });
            if !s.fg_only {
                // Fondo: el mismo color, oscuro (como chafa con dos colores).
                let bg = P { r: avg.r * 0.25, g: avg.g * 0.25, b: avg.b * 0.25, a: avg.a };
                fill(out, cx * CW, cy * CH, cx * CW + CW, cy * CH + CH, q.snap(bg).pack());
            }
            fg.a = 1.0;
            draw_char(out, cx * CW, cy * CH, ch, fg);
        }
    }
}

fn draw_char(out: &mut Frame, ox: usize, oy: usize, ch: char, c: P) {
    let w = out.w as usize;
    let col = c.pack();
    match ch {
        ' ' => {}
        '░' | '▒' | '▓' => {
            let every = match ch {
                '░' => 4,
                '▒' => 2,
                _ => 0,
            };
            for y in 0..CH {
                for x in 0..CW {
                    let lit = match every {
                        4 => x % 2 == 0 && y % 2 == 0,
                        2 => (x + y) % 2 == 0,
                        _ => !(x % 2 == 1 && y % 2 == 1),
                    };
                    if lit {
                        out.px[(oy + y) * w + ox + x] = col;
                    }
                }
            }
        }
        '█' => fill(out, ox, oy, ox + CW, oy + CH, col),
        _ => {
            let g = glyph5x7(ch);
            for (r, bits) in g.iter().enumerate() {
                for b in 0..5 {
                    if bits >> (4 - b) & 1 == 1 {
                        let (x, y) = (ox + b * 2, oy + 3 + r * 2);
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            out.px[(y + dy) * w + x + dx] = col;
                        }
                    }
                }
            }
        }
    }
}

/// Un numero pseudoaleatorio estable para (a, b).
fn hash(a: u32, b: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// Multiplica el color (no la opacidad), sin pasarse de la opacidad (premultiplicado).
fn scale(c: u32, k: f32) -> u32 {
    let a = (c >> 24) as f32;
    let f = |s: u32| ((((c >> s) & 255) as f32 * k).clamp(0.0, a) as u32) << s;
    (c & 0xFF00_0000) | f(16) | f(8) | f(0)
}

/// Los efectos sobre el cuadro ya dibujado.
fn post_effects(f: &mut Frame, s: &Style, t: u32) {
    let (w, h) = (f.w as usize, f.h as usize);
    if w == 0 || h == 0 {
        return;
    }
    if let Some(k) = s.has(Effect::Rainbow) {
        // Gira el tono con el tiempo (en el lugar, sin cambiar la opacidad).
        let ang = (t as f32 * 6.0 * (0.5 + k)).to_radians();
        let (sn, cs) = ang.sin_cos();
        for p in &mut f.px {
            let a = *p >> 24;
            if a == 0 {
                continue;
            }
            let (r, g, b) = (((*p >> 16) & 255) as f32, ((*p >> 8) & 255) as f32, (*p & 255) as f32);
            let y = 0.299 * r + 0.587 * g + 0.114 * b;
            let i = 0.596 * r - 0.274 * g - 0.322 * b;
            let qq = 0.211 * r - 0.523 * g + 0.312 * b;
            let (i, qq) = (i * cs - qq * sn, i * sn + qq * cs);
            let c = |v: f32| (v.clamp(0.0, a as f32)) as u32;
            *p = a << 24 | c(y + 0.956 * i + 0.621 * qq) << 16 | c(y - 0.272 * i - 0.647 * qq) << 8 | c(y - 1.106 * i + 1.703 * qq);
        }
    }
    if let Some(k) = s.has(Effect::Pulse) {
        let v = 1.0 - k * 0.35 * (0.5 + 0.5 * (t as f32 * 0.21).sin());
        for p in &mut f.px {
            *p = scale(*p, v);
        }
    }
    let glitch = s.has(Effect::Glitch).or(s.has(Effect::Vhs).map(|k| k * 0.5));
    if let Some(k) = glitch {
        // Algunos cuadros tienen bandas corridas de costado.
        if hash(t, 7) % 100 < (20.0 + k * 50.0) as u32 {
            let bands = 1 + hash(t, 11) % 4;
            for b in 0..bands {
                let y0 = (hash(t, 100 + b) as usize) % h;
                let bh = 2 + (hash(t, 200 + b) as usize) % (h / 8).max(3);
                let shift = ((hash(t, 300 + b) % 41) as isize - 20) * (1.0 + k * 2.0) as isize;
                for y in y0..(y0 + bh).min(h) {
                    let row = &mut f.px[y * w..(y + 1) * w];
                    if shift > 0 {
                        row.rotate_right((shift as usize) % w);
                    } else {
                        row.rotate_left(((-shift) as usize) % w);
                    }
                }
            }
        }
    }
    let chroma = s.has(Effect::Chromatic).or(s.has(Effect::Vhs).map(|k| k * 0.6)).or(s.has(Effect::Crt).map(|k| k * 0.3));
    if let Some(k) = chroma {
        let d = (1.0 + k * 4.0) as usize;
        let src = f.px.clone();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let r = src[y * w + x.saturating_sub(d)] & 0x00FF_0000;
                let b = src[y * w + (x + d).min(w - 1)] & 0x0000_00FF;
                let a = (src[i] >> 24).max(src[y * w + x.saturating_sub(d)] >> 24).max(src[y * w + (x + d).min(w - 1)] >> 24);
                f.px[i] = a << 24 | r | (src[i] & 0x0000_FF00) | b;
            }
        }
    }
    if let Some(k) = s.has(Effect::Bloom) {
        // Brillo difuso: los pixeles claros, borroneados a un cuarto y sumados.
        let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
        let mut small = vec![[0.0f32; 3]; bw * bh];
        for y in 0..h {
            for x in 0..w {
                let c = f.px[y * w + x];
                let l = (((c >> 16) & 255) + ((c >> 8) & 255) + (c & 255)) as f32 / 765.0;
                if l > 0.55 {
                    let s = &mut small[(y / 4) * bw + x / 4];
                    s[0] += ((c >> 16) & 255) as f32;
                    s[1] += ((c >> 8) & 255) as f32;
                    s[2] += (c & 255) as f32;
                }
            }
        }
        for _ in 0..2 {
            let src = small.clone();
            for y in 0..bh {
                for x in 0..bw {
                    let mut acc = [0.0f32; 3];
                    let mut n = 0.0;
                    for (dx, dy) in [(0i32, 0i32), (-1, 0), (1, 0), (0, -1), (0, 1), (-2, 0), (2, 0), (0, -2), (0, 2)] {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx >= 0 && ny >= 0 && (nx as usize) < bw && (ny as usize) < bh {
                            let v = src[ny as usize * bw + nx as usize];
                            acc[0] += v[0];
                            acc[1] += v[1];
                            acc[2] += v[2];
                            n += 1.0;
                        }
                    }
                    small[y * bw + x] = [acc[0] / n, acc[1] / n, acc[2] / n];
                }
            }
        }
        let gain = k * 0.12;
        for y in 0..h {
            for x in 0..w {
                let v = small[(y / 4) * bw + x / 4];
                let p = f.px[y * w + x];
                let add = |s: u32, v: f32| ((((p >> s) & 255) as f32 + v * gain).min(255.0)) as u32;
                let (r, g, b) = (add(16, v[0]), add(8, v[1]), add(0, v[2]));
                let a = (p >> 24).max(r.max(g).max(b));
                f.px[y * w + x] = a << 24 | r.min(a) << 16 | g.min(a) << 8 | b.min(a);
            }
        }
    }
    let scan = s.has(Effect::Scanlines).or(s.has(Effect::Crt));
    if let Some(k) = scan {
        let dark = 1.0 - k * 0.6;
        for y in (1..h).step_by(2) {
            for p in &mut f.px[y * w..(y + 1) * w] {
                *p = scale(*p, dark);
            }
        }
    }
    if let Some(k) = s.has(Effect::Crt) {
        // Mascara de fosforo: una columna de cada tres un poco mas de cada color.
        for y in 0..h {
            for x in 0..w {
                let p = f.px[y * w + x];
                let (m0, m1, m2) = match x % 3 {
                    0 => (1.0, 1.0 - 0.25 * k, 1.0 - 0.25 * k),
                    1 => (1.0 - 0.25 * k, 1.0, 1.0 - 0.25 * k),
                    _ => (1.0 - 0.25 * k, 1.0 - 0.25 * k, 1.0),
                };
                let c = |s: u32, m: f32| ((((p >> s) & 255) as f32 * m) as u32) << s;
                // Un parpadeo leve.
                let fl = 1.0 - 0.04 * k * ((t % 3) as f32);
                f.px[y * w + x] = scale((p & 0xFF00_0000) | c(16, m0) | c(8, m1) | c(0, m2), fl);
            }
        }
    }
    if let Some(k) = s.has(Effect::Roll) {
        // Una franja clara que baja (un ciclo cada ~3 s a 30 cuadros).
        let pos = (t as usize * h / 90) % (h + 40);
        for y in 0..h {
            let d = (y as isize - pos as isize).unsigned_abs();
            if d < 20 {
                let v = 1.0 + k * 0.5 * (1.0 - d as f32 / 20.0);
                for p in &mut f.px[y * w..(y + 1) * w] {
                    *p = scale(*p, v);
                }
            }
        }
    }
    let grain = s.has(Effect::Grain).or(s.has(Effect::Vhs).map(|k| k * 0.6));
    if let Some(k) = grain {
        let amt = k * 0.35;
        for (i, p) in f.px.iter_mut().enumerate() {
            if *p >> 24 == 0 {
                continue;
            }
            let n = (hash(i as u32, t) & 255) as f32 / 255.0 - 0.5;
            *p = scale(*p, 1.0 + n * amt);
        }
    }
    let vig = s.has(Effect::Vignette).or(s.has(Effect::Crt).map(|k| k * 0.6));
    if let Some(k) = vig {
        let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = ((x as f32 - cx) / cx, (y as f32 - cy) / cy);
                let v = (1.0 - k * 0.7 * (dx * dx + dy * dy) * 0.5).clamp(0.0, 1.0);
                let i = y * w + x;
                f.px[i] = scale(f.px[i], v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Img {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = (x * 255 / (w - 1).max(1)) as u32;
                let g = (y * 255 / (h - 1).max(1)) as u32;
                px.push(0xFF00_0000 | v << 16 | g << 8 | 0x40);
            }
        }
        Img { w, h, px }
    }

    fn run(s: &Style) -> Frame {
        render(&gradient(64, 32), 8, 4, s, &Quantizer::new(s), 3)
    }

    #[test]
    fn bayer_is_a_permutation() {
        for n in 1..=3 {
            let side = 1 << n;
            let mut v: Vec<f32> = (0..side * side).map(|i| bayer(n, i % side, i / side)).collect();
            v.sort_by(f32::total_cmp);
            v.dedup();
            assert_eq!(v.len(), side * side);
            assert!(v[0] >= -0.5 && *v.last().unwrap() < 0.5);
        }
        // La de 2x2 es 0 2 / 3 1.
        assert!(bayer(1, 0, 0) < bayer(1, 1, 1) && bayer(1, 1, 1) < bayer(1, 1, 0) && bayer(1, 1, 0) < bayer(1, 0, 1));
    }

    #[test]
    fn every_mode_and_dither_renders() {
        let modes = [Mode::Pixels, Mode::Half, Mode::Quadrant, Mode::Sextant, Mode::Octant, Mode::Braille, Mode::Ascii, Mode::AsciiEdges, Mode::Shade];
        let dithers = [Dither::None, Dither::Bayer4, Dither::Noise, Dither::Floyd, Dither::Atkinson, Dither::Jjn];
        let colors = [Colors::Full, Colors::Theme, Colors::Duotone, Colors::Ink, Colors::Gray, Colors::Levels(3)];
        for m in modes {
            for d in dithers {
                for c in colors {
                    for fg_only in [false, true] {
                        let s = Style { mode: m, dither: d, colors: c, fg_only, ..Style::default() };
                        let f = run(&s);
                        assert_eq!((f.w, f.h), (80, 80));
                        assert!(f.px.iter().any(|p| *p >> 24 != 0), "{m:?} {d:?} {c:?} {fg_only}: vacia");
                    }
                }
            }
        }
    }

    #[test]
    fn pixels_keep_the_picture() {
        let f = run(&Style::default());
        // Izquierda oscura, derecha clara (rojo sube con x).
        let red = |x: usize, y: usize| (f.px[y * 80 + x] >> 16) & 255;
        assert!(red(2, 40) < 40 && red(77, 40) > 200, "{} {}", red(2, 40), red(77, 40));
    }

    #[test]
    fn contain_leaves_transparent_bars() {
        // Una imagen muy ancha en un lugar cuadrado: arriba y abajo transparente.
        let img = gradient(200, 20);
        let s = Style::default();
        let f = render(&img, 10, 5, &s, &Quantizer::new(&s), 0);
        assert_eq!(f.px[0] >> 24, 0);
        assert_ne!(f.px[(f.h as usize / 2) * f.w as usize + 50] >> 24, 0);
    }

    #[test]
    fn theme_colors_come_from_the_palette() {
        let pal: Vec<u32> = (0..16).map(|i| if i % 2 == 0 { 0x102030 } else { 0xF0E0D0 }).collect();
        let s = Style { colors: Colors::Theme, palette: pal, ..Style::default() };
        let f = run(&s);
        for p in f.px.iter().filter(|p| **p >> 24 == 255) {
            assert!(p & 0xFF_FFFF == 0x102030 || p & 0xFF_FFFF == 0xF0E0D0, "{p:x}");
        }
    }

    #[test]
    fn braille_fg_only_is_dots_on_transparent() {
        let s = Style { mode: Mode::Braille, fg_only: true, threshold: 0.3, ..Style::default() };
        let f = run(&s);
        let clear = f.px.iter().filter(|p| **p >> 24 == 0).count();
        assert!(clear > f.px.len() / 2, "mas transparente que puntos");
        assert!(f.px.iter().any(|p| *p >> 24 == 255));
    }

    #[test]
    fn animated_effects_change_with_time() {
        let s = Style { effects: vec![Fx { effect: Effect::Grain, strength: 0.8 }], ..Style::default() };
        let q = Quantizer::new(&s);
        let a = render(&gradient(64, 32), 8, 4, &s, &q, 1);
        let b = render(&gradient(64, 32), 8, 4, &s, &q, 2);
        assert_ne!(a.px, b.px);
        assert!(s.animated());
        let still = Style::default();
        assert!(!still.animated());
    }

    #[test]
    fn all_effects_render() {
        let all = [
            Effect::Scanlines,
            Effect::Crt,
            Effect::Chromatic,
            Effect::Glitch,
            Effect::Vhs,
            Effect::Grain,
            Effect::Vignette,
            Effect::Roll,
            Effect::Bloom,
            Effect::Edges,
            Effect::Engrave,
            Effect::Halftone,
            Effect::Pixelate,
            Effect::Posterize,
            Effect::Sharpen,
            Effect::Mirror,
            Effect::Flip,
            Effect::Rainbow,
            Effect::Pulse,
        ];
        for e in all {
            let s = Style { effects: vec![Fx { effect: e, strength: 0.7 }], ..Style::default() };
            for t in 0..4 {
                let f = run(&s);
                let _ = t;
                assert_eq!(f.px.len(), 80 * 80, "{e:?}");
            }
        }
    }

    #[test]
    fn premultiplied_stays_valid() {
        // Ningun canal mayor que la opacidad (lo que espera el shader).
        let s = Style { effects: vec![Fx { effect: Effect::Bloom, strength: 1.0 }, Fx { effect: Effect::Grain, strength: 1.0 }], mode: Mode::Braille, fg_only: true, ..Style::default() };
        let f = run(&s);
        for p in &f.px {
            let a = p >> 24;
            assert!(((p >> 16) & 255) <= a && ((p >> 8) & 255) <= a && (p & 255) <= a, "{p:08x}");
        }
    }
}
