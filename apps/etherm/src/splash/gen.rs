//! Animaciones generadas (sin archivo): el agujero negro, plasma, estrellas, lluvia de Matrix,
//! fuego de Doom, la dona de donut.c, el juego de la vida, tunel, metaballs, reaccion-difusion,
//! Voronoi y ondas. Cada una dibuja imagenes chicas (unos 4x8 puntos por celda) que despues pasan
//! por el mismo estilo que un video: braille, dithering, CRT...
//!
//! Las que tienen calculo caro lo hacen una vez (el agujero negro curva los rayos de luz al empezar
//! y despues cada cuadro es mirar dos tablas).

use super::media::Raw;
use super::style::Img;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    BlackHole,
    Plasma,
    Starfield,
    Matrix,
    Fire,
    Donut,
    Life,
    Tunnel,
    Metaballs,
    Reaction,
    Voronoi,
    Waves,
}

#[cfg(test)]
impl Kind {
    pub const ALL: [(&'static str, Kind); 12] = [
        ("blackhole", Kind::BlackHole),
        ("plasma", Kind::Plasma),
        ("starfield", Kind::Starfield),
        ("matrix", Kind::Matrix),
        ("fire", Kind::Fire),
        ("donut", Kind::Donut),
        ("life", Kind::Life),
        ("tunnel", Kind::Tunnel),
        ("metaballs", Kind::Metaballs),
        ("reaction", Kind::Reaction),
        ("voronoi", Kind::Voronoi),
        ("waves", Kind::Waves),
    ];

    pub fn parse(s: &str) -> Option<Kind> {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_prefix("gen:").unwrap_or(&s);
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, k)| *k)
    }
}

/// Un numero pseudoaleatorio estable (lowbias32).
fn h32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

fn rnd(a: u32, b: u32) -> f32 {
    (h32(a.wrapping_mul(0x9E37_79B9) ^ h32(b)) & 0xFFFF) as f32 / 65535.0
}

fn rgb(r: f32, g: f32, b: f32) -> u32 {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    0xFF00_0000 | c(r) << 16 | c(g) << 8 | c(b)
}

/// Rgb con opacidad (premultiplicado): lo negro queda transparente si `clear`.
fn rgba(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let a = a.clamp(0.0, 1.0);
    let c = |v: f32| ((v.clamp(0.0, 1.0) * a) * 255.0 + 0.5) as u32;
    ((a * 255.0 + 0.5) as u32) << 24 | c(r) << 16 | c(g) << 8 | c(b)
}

/// Gradiente de temperatura: negro, rojo, naranja, amarillo, blanco.
fn heat(t: f32) -> (f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    ((t * 3.0).min(1.0), ((t - 0.33) * 3.0).clamp(0.0, 1.0), ((t - 0.66) * 3.0).clamp(0.0, 1.0))
}

pub struct Gen {
    kind: Kind,
    w: u32,
    h: u32,
    t: u32,
    fps: u32,
    seed: u32,
    /// Estado de las que lo tienen (fuego, vida, ondas, reaccion, estrellas...).
    buf: Vec<f32>,
    buf2: Vec<f32>,
    /// Para no pedir memoria en cada paso (reaccion-difusion).
    tmp: Vec<f32>,
    tmp2: Vec<f32>,
    lens: Vec<Lens>,
}

/// Lo que ve cada punto del agujero negro: hasta dos cruces con el disco y el cielo de fondo.
#[derive(Clone, Copy, Default)]
struct Lens {
    hits: [(f32, f32, f32); 2],
    n: u8,
    /// Escapo: brillo de la estrella de fondo (0 = cielo negro o horizonte).
    star: f32,
}

impl Gen {
    /// `w` x `h` puntos (casi cuadrados), a `fps` cuadros por segundo.
    pub fn new(kind: Kind, w: u32, h: u32, fps: u32) -> Self {
        let n = (w * h) as usize;
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1);
        let mut g = Self { kind, w: w.max(8), h: h.max(8), t: 0, fps: fps.clamp(1, 60), seed, buf: vec![0.0; n], buf2: vec![0.0; n], tmp: vec![0.0; n], tmp2: vec![0.0; n], lens: Vec::new() };
        g.reset();
        g
    }

    fn reset(&mut self) {
        let n = (self.w * self.h) as usize;
        self.buf = vec![0.0; n];
        self.buf2 = vec![0.0; n];
        match self.kind {
            Kind::Life => {
                for i in 0..n {
                    self.buf[i] = if rnd(self.seed, i as u32) < 0.3 { 1.0 } else { 0.0 };
                }
            }
            Kind::Reaction => {
                // A en 1 y B en manchas.
                self.buf.fill(1.0);
                for k in 0..12 {
                    let cx = (rnd(self.seed, 1000 + k) * self.w as f32) as i32;
                    let cy = (rnd(self.seed, 2000 + k) * self.h as f32) as i32;
                    for dy in -3..=3 {
                        for dx in -3..=3 {
                            let (x, y) = ((cx + dx).rem_euclid(self.w as i32), (cy + dy).rem_euclid(self.h as i32));
                            self.buf2[(y as u32 * self.w + x as u32) as usize] = 1.0;
                        }
                    }
                }
            }
            Kind::Starfield => {
                // 400 estrellas: x, y en -1..1 y z en 0..1 (tres floats cada una).
                self.buf = (0..1200).map(|i| if i % 3 == 2 { rnd(self.seed, i) } else { rnd(self.seed, i) * 2.0 - 1.0 }).collect();
                self.buf2 = vec![0.0; n];
            }
            Kind::Matrix => {
                // Por columna: cabeza, velocidad y largo.
                self.buf = (0..self.w * 3)
                    .map(|i| match i % 3 {
                        0 => -rnd(self.seed, i) * self.h as f32,
                        1 => 0.3 + rnd(self.seed, i) * 0.9,
                        _ => 6.0 + rnd(self.seed, i) * self.h as f32 * 0.6,
                    })
                    .collect();
            }
            Kind::BlackHole => self.lens = black_hole_lens(self.w, self.h),
            _ => {}
        }
    }

    fn frame(&mut self) -> Img {
        let (w, h) = (self.w as usize, self.h as usize);
        let t = self.t as f32 / self.fps as f32;
        let mut px = vec![0u32; w * h];
        match self.kind {
            Kind::Plasma => {
                for y in 0..h {
                    for x in 0..w {
                        let (fx, fy) = (x as f32 / w as f32 * 10.0, y as f32 / h as f32 * 10.0);
                        let v = (fx + t).sin() + ((fy + t * 0.7) * 1.1).sin() + ((fx + fy + t * 1.3) * 0.7).sin() + ((fx * fx + fy * fy).sqrt() * 0.9 - t * 1.6).sin();
                        let a = v * std::f32::consts::PI * 0.25;
                        px[y * w + x] = rgb(0.5 + 0.5 * a.sin(), 0.5 + 0.5 * (a + 2.1).sin(), 0.5 + 0.5 * (a + 4.2).sin());
                    }
                }
            }
            Kind::Starfield => {
                // Estela: lo anterior se apaga de a poco.
                for v in &mut self.buf2 {
                    *v *= 0.72;
                }
                let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
                let f = w.min(h) as f32 * 0.5;
                for s in 0..400usize {
                    let z = &mut self.buf[s * 3 + 2];
                    *z -= 0.012;
                    if *z <= 0.02 {
                        *z = 1.0;
                        self.buf[s * 3] = rnd(self.seed ^ self.t, s as u32 * 2) * 2.0 - 1.0;
                        self.buf[s * 3 + 1] = rnd(self.seed ^ self.t, s as u32 * 2 + 1) * 2.0 - 1.0;
                    }
                    let (sx, sy, z) = (self.buf[s * 3], self.buf[s * 3 + 1], self.buf[s * 3 + 2]);
                    let (px_, py_) = (cx + sx / z * f, cy + sy / z * f);
                    if px_ >= 0.0 && py_ >= 0.0 && (px_ as usize) < w && (py_ as usize) < h {
                        let b = (1.0 - z).powi(2) * 1.4;
                        let i = py_ as usize * w + px_ as usize;
                        self.buf2[i] = self.buf2[i].max(b);
                    }
                }
                for (i, v) in self.buf2.iter().enumerate() {
                    let v = v.min(1.0);
                    px[i] = rgba(0.85 + 0.15 * v, 0.9, 1.0, v);
                }
            }
            Kind::Matrix => {
                for x in 0..w {
                    let (head, speed, len) = (self.buf[x * 3], self.buf[x * 3 + 1], self.buf[x * 3 + 2]);
                    for y in 0..h {
                        let d = head - y as f32;
                        if d >= 0.0 && d < len {
                            let k = 1.0 - d / len;
                            // Puntitos como letras: un hueco cada tanto, que cambia de a poco.
                            let glyph = rnd(x as u32 * 977 + y as u32, self.t / 6 + (x as u32 % 5)) > 0.25;
                            if glyph {
                                px[y * w + x] = if d < 1.0 { rgba(0.85, 1.0, 0.85, 1.0) } else { rgba(0.1 * k, 0.4 + 0.6 * k, 0.15 * k, k.max(0.25)) };
                            }
                        }
                    }
                    self.buf[x * 3] = head + speed;
                    if head - len > h as f32 {
                        self.buf[x * 3] = -rnd(self.seed ^ self.t, x as u32) * h as f32 * 0.5;
                        self.buf[x * 3 + 1] = 0.3 + rnd(self.t, x as u32) * 0.9;
                    }
                }
            }
            Kind::Fire => {
                // Fuego de Doom: la fila de abajo es la fuente y cada punto sube enfriandose (las
                // llamas llegan a algo mas de la mitad de la altura).
                let max = (h as f32 * 0.45).max(12.0);
                for x in 0..w {
                    self.buf[(h - 1) * w + x] = max;
                }
                for y in 1..h {
                    for x in 0..w {
                        let src = y * w + x;
                        let r = h32(self.seed ^ (self.t.wrapping_mul(7919)) ^ src as u32) & 3;
                        let dx = (x as i32 - r as i32 + 1).clamp(0, w as i32 - 1) as usize;
                        let v = (self.buf[src] - (r & 1) as f32).max(0.0);
                        self.buf[(y - 1) * w + dx] = v;
                    }
                }
                for (i, v) in self.buf.iter().enumerate() {
                    let k = v / max;
                    let (r, g, b) = heat(k * 1.1);
                    px[i] = rgba(r, g, b, (k * 3.0).min(1.0));
                }
            }
            Kind::Donut => {
                let (a, b) = (t * 1.0, t * 0.5);
                let (ca, sa, cb, sb) = (a.cos(), a.sin(), b.cos(), b.sin());
                let mut zb = vec![0.0f32; w * h];
                let k1 = w.min(h) as f32 * 5.0 * 3.0 / (8.0 * 3.0);
                let mut th = 0.0f32;
                while th < std::f32::consts::TAU {
                    let (ct, st) = (th.cos(), th.sin());
                    let mut ph = 0.0f32;
                    while ph < std::f32::consts::TAU {
                        let (cp, sp) = (ph.cos(), ph.sin());
                        let cx = 2.0 + ct;
                        let x = cx * (cb * cp + sa * sb * sp) - ca * sb * st;
                        let y = cx * (cp * sb - cb * sa * sp) + ca * cb * st;
                        let z = 5.0 + ca * cx * sp + sa * st;
                        let oz = 1.0 / z;
                        let xp = (w as f32 * 0.5 + k1 * oz * x) as isize;
                        let yp = (h as f32 * 0.5 - k1 * oz * y) as isize;
                        let l = cp * ct * sb - ca * ct * sp - sa * st + cb * (ca * st - ct * sa * sp);
                        if xp >= 0 && yp >= 0 && (xp as usize) < w && (yp as usize) < h {
                            let i = yp as usize * w + xp as usize;
                            if oz > zb[i] {
                                zb[i] = oz;
                                let v = (l * 0.7).max(0.0) + 0.15;
                                px[i] = rgb(v * 1.0, v * 0.85, v * 0.6);
                            }
                        }
                        ph += 0.02;
                    }
                    th += 0.07;
                }
            }
            Kind::Life => {
                // Paso cada 3 cuadros; reaparece si se apaga.
                if self.t % 3 == 0 {
                    let mut alive = 0;
                    for y in 0..h {
                        for x in 0..w {
                            let mut s = 0.0;
                            for dy in [h - 1, 0, 1] {
                                for dx in [w - 1, 0, 1] {
                                    if dx == 0 && dy == 0 {
                                        continue;
                                    }
                                    s += (self.buf[((y + dy) % h) * w + (x + dx) % w] >= 1.0) as u8 as f32;
                                }
                            }
                            let i = y * w + x;
                            let on = self.buf[i] >= 1.0;
                            let next = s == 3.0 || (on && s == 2.0);
                            self.buf2[i] = if next { 1.0 } else { (self.buf[i] * 0.8).min(0.99) };
                            alive += next as usize;
                        }
                    }
                    std::mem::swap(&mut self.buf, &mut self.buf2);
                    if alive < w * h / 40 || self.t % 900 == 0 && self.t > 0 {
                        self.seed = h32(self.seed.wrapping_add(self.t));
                        for i in 0..w * h {
                            if rnd(self.seed, i as u32) < 0.25 {
                                self.buf[i] = 1.0;
                            }
                        }
                    }
                }
                for (i, v) in self.buf.iter().enumerate() {
                    px[i] = if *v >= 1.0 { rgb(0.9, 1.0, 0.9) } else { rgba(0.2, 0.6 * v, 0.9 * v, v * 0.9) };
                }
            }
            Kind::Tunnel => {
                let (cx, cy) = (w as f32 * 0.5 + (t * 0.7).sin() * w as f32 * 0.12, h as f32 * 0.5 + (t * 0.5).cos() * h as f32 * 0.1);
                for y in 0..h {
                    for x in 0..w {
                        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                        let d = (dx * dx + dy * dy).sqrt().max(0.5);
                        let u = (32.0 * h as f32 / 8.0 / d + t * 6.0) as i32;
                        let v = (dy.atan2(dx) / std::f32::consts::TAU * 64.0 + t * 4.0) as i32;
                        let tex = ((u ^ v) & 31) as f32 / 31.0;
                        let shade = (d / (w.min(h) as f32 * 0.5)).min(1.0);
                        px[y * w + x] = rgb(tex * shade * 0.6, tex * shade * 0.8, shade * (0.4 + tex * 0.6));
                    }
                }
            }
            Kind::Metaballs => {
                let balls: Vec<(f32, f32, f32)> = (0..6)
                    .map(|i| {
                        let fi = i as f32;
                        (
                            w as f32 * (0.5 + 0.38 * (t * (0.5 + fi * 0.13) + fi * 1.7).sin()),
                            h as f32 * (0.5 + 0.38 * (t * (0.4 + fi * 0.11) + fi * 2.3).cos()),
                            w.min(h) as f32 * (0.1 + 0.03 * fi % 0.08),
                        )
                    })
                    .collect();
                for y in 0..h {
                    for x in 0..w {
                        let mut f = 0.0;
                        for (bx, by, r) in &balls {
                            let d2 = (x as f32 - bx).powi(2) + (y as f32 - by).powi(2) + 1.0;
                            f += r * r / d2;
                        }
                        let (r, g, b) = if f >= 1.0 { (0.4 + 0.6 * (f - 1.0).min(1.0), 0.2, 0.9) } else { (0.3 * f, 0.1 * f, 0.6 * f) };
                        px[y * w + x] = rgba(r, g, b, if f >= 1.0 { 1.0 } else { f * f });
                    }
                }
            }
            Kind::Reaction => {
                // Gray-Scott (Karl Sims): coral.
                let (da, db, feed, kill) = (1.0f32, 0.5f32, 0.0545f32, 0.062f32);
                self.tmp.resize(w * h, 0.0);
                self.tmp2.resize(w * h, 0.0);
                for _ in 0..8 {
                    let (a, b) = (&self.buf, &self.buf2);
                    let (na, nb) = (&mut self.tmp, &mut self.tmp2);
                    for y in 0..h {
                        let (ym, yp) = ((y + h - 1) % h * w, (y + 1) % h * w);
                        let yc = y * w;
                        for x in 0..w {
                            let (xm, xp) = ((x + w - 1) % w, (x + 1) % w);
                            let i = yc + x;
                            let lap = |v: &[f32]| -v[i] + 0.2 * (v[yc + xp] + v[yc + xm] + v[yp + x] + v[ym + x]) + 0.05 * (v[yp + xp] + v[yp + xm] + v[ym + xp] + v[ym + xm]);
                            let abb = a[i] * b[i] * b[i];
                            na[i] = (a[i] + da * lap(a) - abb + feed * (1.0 - a[i])).clamp(0.0, 1.0);
                            nb[i] = (b[i] + db * lap(b) + abb - (kill + feed) * b[i]).clamp(0.0, 1.0);
                        }
                    }
                    std::mem::swap(&mut self.buf, &mut self.tmp);
                    std::mem::swap(&mut self.buf2, &mut self.tmp2);
                }
                for i in 0..w * h {
                    let v = (self.buf[i] - self.buf2[i]).clamp(0.0, 1.0);
                    let k = 1.0 - v;
                    px[i] = rgba(0.3 + 0.7 * k, 0.8 * k, 0.6 + 0.4 * k, k.powf(0.6));
                }
            }
            Kind::Voronoi => {
                let seeds: Vec<(f32, f32)> = (0..14)
                    .map(|i| {
                        let fi = i as f32;
                        (w as f32 * (0.5 + 0.45 * (t * 0.3 * (1.0 + fi * 0.07) + fi * 2.1).sin()), h as f32 * (0.5 + 0.45 * (t * 0.25 * (1.0 + fi * 0.05) + fi * 1.3).cos()))
                    })
                    .collect();
                for y in 0..h {
                    for x in 0..w {
                        // Distancias al cuadrado; la raiz solo de las dos mas cercanas.
                        let (mut d1, mut d2, mut id) = (f32::MAX, f32::MAX, 0);
                        for (k, (sx, sy)) in seeds.iter().enumerate() {
                            let (dx, dy) = (x as f32 - sx, y as f32 - sy);
                            let d = dx * dx + dy * dy;
                            if d < d1 {
                                d2 = d1;
                                d1 = d;
                                id = k;
                            } else if d < d2 {
                                d2 = d;
                            }
                        }
                        let edge = ((d2.sqrt() - d1.sqrt()) / 3.0).min(1.0);
                        let hue = id as f32 * 0.45;
                        px[y * w + x] = rgb((0.5 + 0.4 * hue.sin()) * edge, (0.5 + 0.4 * (hue + 2.0).sin()) * edge, (0.5 + 0.4 * (hue + 4.0).sin()) * edge);
                    }
                }
            }
            Kind::Waves => {
                // Ondas en el agua: dos buffers y gotas al azar.
                if self.t % 9 == 0 {
                    let x = 2 + (rnd(self.seed, self.t) * (w - 4) as f32) as usize;
                    let y = 2 + (rnd(self.seed, self.t + 1) * (h - 4) as f32) as usize;
                    self.buf[y * w + x] = 24.0;
                }
                for y in 1..h - 1 {
                    for x in 1..w - 1 {
                        let i = y * w + x;
                        let v = (self.buf[i - 1] + self.buf[i + 1] + self.buf[i - w] + self.buf[i + w]) / 2.0 - self.buf2[i];
                        self.buf2[i] = v * 0.97;
                    }
                }
                std::mem::swap(&mut self.buf, &mut self.buf2);
                for (i, v) in self.buf.iter().enumerate() {
                    let k = (v * 0.08).clamp(-1.0, 1.0);
                    px[i] = rgb(0.1 + 0.3 * k.max(0.0), 0.3 + 0.4 * (k * 0.5 + 0.5), 0.5 + 0.5 * (k * 0.5 + 0.5));
                }
            }
            Kind::BlackHole => {
                // El disco gira (Kepler: mas rapido adentro) y se mira en la tabla de rayos.
                for (i, l) in self.lens.iter().enumerate() {
                    let (mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32);
                    for k in 0..l.n as usize {
                        let (rad, phi, gain) = l.hits[k];
                        let rot = phi + t * 2.2 * rad.powf(-1.5) * 3.0;
                        // Vetas: ruido periodico en el angulo.
                        let s1 = (rot * 3.0 + rad * 2.1).sin() * 0.5 + 0.5;
                        let s2 = (rot * 7.0 - rad * 5.3 + 1.7).sin() * 0.5 + 0.5;
                        let s3 = (rot * 13.0 + rad * 9.1).sin() * 0.5 + 0.5;
                        let streak = 0.45 + 0.35 * s1 + 0.15 * s2 + 0.08 * s3;
                        // Mas caliente adentro.
                        let temp = ((12.0 - rad) / 9.5).clamp(0.0, 1.0);
                        let (hr, hg, hb) = heat(0.35 + temp * 0.75);
                        let v = streak * gain * (0.7 + temp);
                        r += hr * v;
                        g += hg * v;
                        b += hb * v + 0.05 * v;
                    }
                    if l.n == 0 && l.star > 0.0 {
                        let tw = 0.7 + 0.3 * (t * 3.0 + i as f32).sin();
                        r = l.star * tw;
                        g = l.star * tw;
                        b = l.star * tw;
                    }
                    let a = r.max(g).max(b).min(1.0);
                    px[i] = rgba(r, g, b, a);
                }
            }
        }
        self.t = self.t.wrapping_add(1);
        Img { w: self.w, h: self.h, px }
    }
}

/// Curva los rayos de luz alrededor de un agujero negro de Schwarzschild (unidades del radio:
/// horizonte en 1, disco de 2.6 a 12) y anota donde cruza cada uno el disco. Como en Starless
/// (rantonels): la luz es una particula con x'' = -1.5 h^2 x / |x|^5.
fn black_hole_lens(w: u32, h: u32) -> Vec<Lens> {
    let mut out = vec![Lens::default(); (w * h) as usize];
    // Camara: lejos, un poco arriba del plano del disco, mirando al centro.
    let (tilt, dist) = (0.21f32, 30.0f32);
    let cam = [0.0f32, dist * tilt.sin(), -dist * tilt.cos()];
    let fwd = norm([-cam[0], -cam[1], -cam[2]]);
    let right = norm(cross([0.0, 1.0, 0.0], fwd));
    let up = cross(fwd, right);
    // Lo justo para que entre el disco (radio 12) con un poco de cielo.
    let fov = 0.46f32;
    let aspect = w as f32 / h as f32;
    for py in 0..h {
        for px in 0..w {
            let u = ((px as f32 + 0.5) / w as f32 * 2.0 - 1.0) * fov * aspect;
            let v = (1.0 - (py as f32 + 0.5) / h as f32 * 2.0) * fov;
            let mut d = norm([fwd[0] + right[0] * u + up[0] * v, fwd[1] + right[1] * u + up[1] * v, fwd[2] + right[2] * u + up[2] * v]);
            let mut p = cam;
            let c = cross(p, d);
            let h2 = dot(c, c);
            let mut lens = Lens::default();
            let mut escaped = false;
            for _ in 0..600 {
                let r2 = dot(p, p);
                let r = r2.sqrt();
                if r < 1.0 {
                    break;
                }
                if r > dist + 5.0 && dot(p, d) > 0.0 {
                    escaped = true;
                    break;
                }
                // Paso mas fino cerca del agujero.
                let dt = (0.04 * r).clamp(0.02, 0.6);
                let acc = -1.5 * h2 / (r2 * r2 * r);
                let prev = p;
                d = [d[0] + p[0] * acc * dt, d[1] + p[1] * acc * dt, d[2] + p[2] * acc * dt];
                p = [p[0] + d[0] * dt, p[1] + d[1] * dt, p[2] + d[2] * dt];
                // Cruce del plano del disco (y = 0).
                if prev[1].signum() != p[1].signum() && (lens.n as usize) < 2 {
                    let k = prev[1] / (prev[1] - p[1]);
                    let hx = prev[0] + (p[0] - prev[0]) * k;
                    let hz = prev[2] + (p[2] - prev[2]) * k;
                    let hr = (hx * hx + hz * hz).sqrt();
                    if (2.6..12.0).contains(&hr) {
                        let phi = hz.atan2(hx);
                        // Doppler: el lado que viene hacia la camara brilla mas.
                        let vel = norm([-hz, 0.0, hx]);
                        let beta = (0.5 / (hr - 1.0)).sqrt().min(0.6);
                        let cosv = -dot(vel, norm(d));
                        let dop = ((1.0 - beta * beta).sqrt() / (1.0 - beta * cosv)).powi(3);
                        let grav = (1.0 - 1.0 / hr).sqrt();
                        let gain = (dop * grav * if lens.n == 0 { 1.0 } else { 0.85 }).min(1.8) * 0.8;
                        lens.hits[lens.n as usize] = (hr, phi, gain);
                        lens.n += 1;
                    }
                }
            }
            if escaped && lens.n == 0 {
                // Estrellas de fondo segun la direccion final (las de cerca del borde, corridas por la lente).
                let dn = norm(d);
                let q = ((dn[0] * 90.0) as i32, (dn[1] * 90.0) as i32, (dn[2] * 90.0) as i32);
                let hsh = h32((q.0 as u32).wrapping_mul(73_856_093) ^ (q.1 as u32).wrapping_mul(19_349_663) ^ (q.2 as u32).wrapping_mul(83_492_791));
                if hsh % 97 == 0 {
                    lens.star = 0.4 + (hsh >> 8 & 255) as f32 / 400.0;
                }
            }
            out[(py * w + px) as usize] = lens;
        }
    }
    out
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-6);
    [a[0] / l, a[1] / l, a[2] / l]
}

impl Raw for Gen {
    fn next(&mut self) -> Option<(Img, u32)> {
        Some((self.frame(), 1000 / self.fps))
    }
    fn rewind(&mut self) -> bool {
        self.t = 0;
        self.reset();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_generator_draws_something() {
        for (name, k) in Kind::ALL {
            let mut g = Gen::new(k, 40, 32, 30);
            let mut lit = false;
            for _ in 0..12 {
                let (img, ms) = g.next().unwrap();
                assert_eq!((img.w, img.h), (40, 32), "{name}");
                assert_eq!(ms, 33);
                lit |= img.px.iter().any(|p| p >> 24 != 0 && p & 0xFF_FFFF != 0);
            }
            assert!(lit, "{name} no dibujo nada");
            assert_eq!(Kind::parse(name), Some(k));
            assert_eq!(Kind::parse(&format!("gen:{}", name.to_uppercase())), Some(k));
        }
    }

    #[test]
    fn black_hole_has_a_shadow_and_a_disk() {
        let lens = black_hole_lens(60, 40);
        // El centro es la sombra (sin disco ni estrellas) y hay disco alrededor.
        let c = lens[(20 * 60 + 30) as usize];
        assert_eq!(c.star, 0.0);
        assert!(lens.iter().filter(|l| l.n > 0).count() > 200);
        // Hay rayos que cruzan el disco dos veces (la parte de atras, curvada por encima).
        assert!(lens.iter().any(|l| l.n == 2));
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::splash::style::{self, Mode, Quantizer, Style};

    /// Cuanto cuesta un cuadro de cada animacion, generada y con estilo (correr con --ignored).
    #[test]
    #[ignore]
    fn frame_cost() {
        for mode in [Mode::Pixels, Mode::Octant, Mode::Braille] {
            let s = Style { mode, ..Default::default() };
            let q = Quantizer::new(&s);
            let (sw, _) = mode.sub();
            for (name, k) in Kind::ALL {
                let gw = (34 * sw).min(320) as u32;
                let mut g = Gen::new(k, gw.min(200), gw.min(200), 30);
                let _ = g.next();
                let t = std::time::Instant::now();
                let mut tg = std::time::Duration::ZERO;
                for i in 0..20 {
                    let t0 = std::time::Instant::now();
                    let (img, _) = g.next().unwrap();
                    tg += t0.elapsed();
                    let _ = style::render(&img, 34, 17, &s, &q, i);
                }
                println!("{mode:?} {name:10} gen {:6.2} ms  total {:6.2} ms", tg.as_secs_f64() * 50.0, t.elapsed().as_secs_f64() * 50.0);
            }
        }
    }
}
