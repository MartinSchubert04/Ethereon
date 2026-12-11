//! Bloques, sombreados y lineas de caja dibujados a mano, como `customGlyphs` de xterm.js
//! (addon-webgl, `CustomGlyphs.ts`), con sus mismas definiciones: asi los relojes de pixeles, el
//! sigilo y las barras del splash quedan nitidos y sin costuras entre celdas, igual que en Ethereon.
//! Las fuentes casi nunca llenan la celda justa (y el subconjunto latin de JetBrains Mono ni los trae).
//!
//! Se rasteriza en software, una vez por glifo: cada pixel se muestrea con 16x16 puntos, asi los
//! bordes que caen en medio pixel (un bloque de media celda en una celda de 23 px de alto, una
//! linea de 1,25 px) quedan con la misma cobertura parcial que pinta el canvas del navegador.

/// Puntos por lado con que se muestrea cada pixel.
const SS: usize = 16;

/// Si `c` se dibuja aca y no con la fuente.
pub fn is_custom(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0x1FB70..=0x1FB8B | 0x1FB95..=0x1FB97)
}

/// Cobertura (0 a 255) de `c` en una celda de `w` x `h` pixeles, fila por fila. `s`: la escala del
/// monitor (las lineas de caja miden 1 px CSS, 3 las gruesas).
pub fn draw(c: char, w: u32, h: u32, s: f32) -> Option<Vec<u8>> {
    let mut cv = Canvas::new(w, h);
    if let Some(rects) = block(c) {
        let (ex, ey) = (w as f32 / 8.0, h as f32 / 8.0);
        for &(x, y, bw, bh) in rects {
            cv.rect(x as f32 * ex, y as f32 * ey, (x + bw) as f32 * ex, (y + bh) as f32 * ey);
        }
    } else if let Some(p) = pattern(c) {
        for y in 0..h as usize {
            for x in 0..w as usize {
                if p[y % p.len()][x % p[0].len()] == 1 {
                    cv.rect(x as f32, y as f32, x as f32 + 1.0, y as f32 + 1.0);
                }
            }
        }
    } else {
        let paths = box_drawing(c, w as f32, h as f32)?;
        for (weight, d) in paths {
            stroke(&mut cv, &d, w as f32, h as f32, s * weight);
        }
    }
    Some(cv.coverage())
}

/// Cada pixel guarda que puntos de su muestreo quedaron adentro (una fila de bits por fila de
/// puntos): la union de figuras que se pisan no cuenta dos veces.
struct Canvas {
    w: usize,
    h: usize,
    masks: Vec<[u16; SS]>,
    /// Los bordes de arriba y abajo de los rectangulos, a cuartos de pixel (ver `stroke`).
    quarter_y: bool,
}

/// Indices de los puntos de muestreo (centrados: (i + 0,5) / SS) que caen en [a, b) dentro del
/// pixel que empieza en `p`.
fn span(p: f32, a: f32, b: f32) -> std::ops::Range<usize> {
    let lo = ((a - p) * SS as f32 - 0.5).ceil().clamp(0.0, SS as f32) as usize;
    let hi = ((b - p) * SS as f32 - 0.5).ceil().clamp(0.0, SS as f32) as usize;
    lo..hi.max(lo)
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        Self { w: w as usize, h: h as usize, masks: vec![[0; SS]; (w * h) as usize], quarter_y: false }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let q = |v: f32| (v * 4.0 + 0.5).floor() / 4.0;
        let (y0, y1) = if self.quarter_y { (q(y0), q(y1)) } else { (y0, y1) };
        let (x0, x1) = (x0.max(0.0), x1.min(self.w as f32));
        let (y0, y1) = (y0.max(0.0), y1.min(self.h as f32));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for py in y0.floor() as usize..(y1.ceil() as usize).min(self.h) {
            let rows = span(py as f32, y0, y1);
            if rows.is_empty() {
                continue;
            }
            for px in x0.floor() as usize..(x1.ceil() as usize).min(self.w) {
                let cols = span(px as f32, x0, x1);
                if cols.is_empty() {
                    continue;
                }
                let bits = (((1u32 << cols.end) - 1) & !((1u32 << cols.start) - 1)) as u16;
                let m = &mut self.masks[py * self.w + px];
                for r in rows.clone() {
                    m[r] |= bits;
                }
            }
        }
    }

    /// Los puntos que cumplen `inside`, dentro de la caja x0 y0 x1 y1.
    fn fill(&mut self, bx: [f32; 4], inside: impl Fn(f32, f32) -> bool) {
        let x0 = bx[0].floor().max(0.0) as usize;
        let y0 = bx[1].floor().max(0.0) as usize;
        let x1 = (bx[2].ceil().max(0.0) as usize).min(self.w);
        let y1 = (bx[3].ceil().max(0.0) as usize).min(self.h);
        for py in y0..y1 {
            for px in x0..x1 {
                let m = &mut self.masks[py * self.w + px];
                for (r, row) in m.iter_mut().enumerate() {
                    let y = py as f32 + (r as f32 + 0.5) / SS as f32;
                    for c in 0..SS {
                        let x = px as f32 + (c as f32 + 0.5) / SS as f32;
                        if inside(x, y) {
                            *row |= 1 << c;
                        }
                    }
                }
            }
        }
    }

    /// Segmento de grosor `lw` con puntas rectas (sin pasarse de los extremos).
    fn segment(&mut self, a: (f32, f32), b: (f32, f32), lw: f32) {
        let hw = lw / 2.0;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len == 0.0 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let bx = [a.0.min(b.0) - hw, a.1.min(b.1) - hw, a.0.max(b.0) + hw, a.1.max(b.1) + hw];
        self.fill(bx, |x, y| {
            let (px, py) = (x - a.0, y - a.1);
            let t = px * ux + py * uy;
            let n = px * uy - py * ux;
            t >= 0.0 && t < len && n.abs() < hw
        });
    }

    fn disc(&mut self, c: (f32, f32), r: f32) {
        self.fill([c.0 - r, c.1 - r, c.0 + r, c.1 + r], |x, y| (x - c.0).powi(2) + (y - c.1).powi(2) < r * r);
    }

    fn coverage(&self) -> Vec<u8> {
        let n = (SS * SS) as u32;
        self.masks.iter().map(|m| ((m.iter().map(|r| r.count_ones()).sum::<u32>() * 255 + n / 2) / n) as u8).collect()
    }
}

/// `translateArgs` de xterm: de 0..1 a pixeles de la celda; lo que no es 0 cae en medio pixel,
/// asi una linea de 1 px queda nitida a 100 %.
fn snap(v: f32, size: f32) -> f32 {
    let r = v * size;
    if r == 0.0 {
        0.0
    } else {
        ((r + 1.0).floor() - 0.5).clamp(0.0, size)
    }
}

/// Traza un camino SVG (solo M, L y C, como los de xterm) con puntas rectas y uniones en
/// inglete (lo que hace el canvas por defecto).
fn stroke(cv: &mut Canvas, d: &str, w: f32, h: f32, lw: f32) {
    let hw = lw / 2.0;
    let mut subpaths: Vec<Vec<(f32, f32)>> = Vec::new();
    for ins in d.split(' ') {
        let Some(kind) = ins.chars().next() else { continue };
        let nums: Vec<f32> = ins[1..].split(',').filter_map(|v| v.parse().ok()).collect();
        if nums.len() < 2 {
            continue;
        }
        let pts: Vec<(f32, f32)> = nums.chunks(2).map(|p| (snap(p[0], w), snap(p[1], h))).collect();
        match kind {
            'M' => subpaths.push(vec![pts[0]]),
            'L' => {
                if let Some(sp) = subpaths.last_mut() {
                    sp.push(pts[0]);
                }
            }
            'C' if pts.len() == 3 => {
                if let Some(sp) = subpaths.last_mut() {
                    let p0 = *sp.last().unwrap();
                    let (p1, p2, p3) = (pts[0], pts[1], pts[2]);
                    for i in 1..=24 {
                        let t = i as f32 / 24.0;
                        let u = 1.0 - t;
                        let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                        sp.push((a * p0.0 + b * p1.0 + c * p2.0 + e * p3.0, a * p0.1 + b * p1.1 + c * p2.1 + e * p3.1));
                    }
                }
            }
            _ => {}
        }
    }
    // Una linea sola es un rectangulo y Skia la pinta con su cobertura exacta; un camino con
    // esquinas o varios tramos va por el rasterizador de caminos, que muestrea 4 lineas por pixel:
    // los bordes de arriba y abajo quedan a cuartos de pixel (en una esquina de 1,25 px, la franja
    // de arriba desaparece y la de abajo pesa 1/4, como en la captura).
    cv.quarter_y = !(subpaths.len() == 1 && subpaths[0].len() == 2);
    for sp in subpaths {
        let n = sp.len();
        for i in 1..n {
            let (a, b) = (sp[i - 1], sp[i]);
            // Las uniones del medio se extienden medio grosor: en una esquina recta, eso es el inglete.
            let ext_a = if i > 1 { hw } else { 0.0 };
            let ext_b = if i + 1 < n { hw } else { 0.0 };
            if a.1 == b.1 {
                let (l, r) = if a.0 <= b.0 { (a.0 - ext_a, b.0 + ext_b) } else { (b.0 - ext_b, a.0 + ext_a) };
                cv.rect(l, a.1 - hw, r, a.1 + hw);
            } else if a.0 == b.0 {
                let (t, btm) = if a.1 <= b.1 { (a.1 - ext_a, b.1 + ext_b) } else { (b.1 - ext_b, a.1 + ext_a) };
                cv.rect(a.0 - hw, t, a.0 + hw, btm);
            } else {
                cv.segment(a, b, lw);
                // Curvas: los tramos cortos se unen redondeados.
                if i + 1 < n {
                    cv.disc(b, hw);
                }
            }
        }
    }
}

/// `blockElementDefinitions`: rectangulos en octavos de celda (x, y, ancho, alto).
fn block(c: char) -> Option<&'static [(u8, u8, u8, u8)]> {
    Some(match c {
        '\u{2580}' => &[(0, 0, 8, 4)],
        '\u{2581}' => &[(0, 7, 8, 1)],
        '\u{2582}' => &[(0, 6, 8, 2)],
        '\u{2583}' => &[(0, 5, 8, 3)],
        '\u{2584}' => &[(0, 4, 8, 4)],
        '\u{2585}' => &[(0, 3, 8, 5)],
        '\u{2586}' => &[(0, 2, 8, 6)],
        '\u{2587}' => &[(0, 1, 8, 7)],
        '\u{2588}' => &[(0, 0, 8, 8)],
        '\u{2589}' => &[(0, 0, 7, 8)],
        '\u{258A}' => &[(0, 0, 6, 8)],
        '\u{258B}' => &[(0, 0, 5, 8)],
        '\u{258C}' => &[(0, 0, 4, 8)],
        '\u{258D}' => &[(0, 0, 3, 8)],
        '\u{258E}' => &[(0, 0, 2, 8)],
        '\u{258F}' => &[(0, 0, 1, 8)],
        '\u{2590}' => &[(4, 0, 4, 8)],
        '\u{2594}' => &[(0, 0, 8, 1)],
        '\u{2595}' => &[(7, 0, 1, 8)],
        '\u{2596}' => &[(0, 4, 4, 4)],
        '\u{2597}' => &[(4, 4, 4, 4)],
        '\u{2598}' => &[(0, 0, 4, 4)],
        '\u{2599}' => &[(0, 0, 4, 8), (0, 4, 8, 4)],
        '\u{259A}' => &[(0, 0, 4, 4), (4, 4, 4, 4)],
        '\u{259B}' => &[(0, 0, 4, 8), (4, 0, 4, 4)],
        '\u{259C}' => &[(0, 0, 8, 4), (4, 0, 4, 8)],
        '\u{259D}' => &[(4, 0, 4, 4)],
        '\u{259E}' => &[(4, 0, 4, 4), (0, 4, 4, 4)],
        '\u{259F}' => &[(4, 0, 4, 8), (0, 4, 8, 4)],
        '\u{1FB70}' => &[(1, 0, 1, 8)],
        '\u{1FB71}' => &[(2, 0, 1, 8)],
        '\u{1FB72}' => &[(3, 0, 1, 8)],
        '\u{1FB73}' => &[(4, 0, 1, 8)],
        '\u{1FB74}' => &[(5, 0, 1, 8)],
        '\u{1FB75}' => &[(6, 0, 1, 8)],
        '\u{1FB76}' => &[(0, 1, 8, 1)],
        '\u{1FB77}' => &[(0, 2, 8, 1)],
        '\u{1FB78}' => &[(0, 3, 8, 1)],
        '\u{1FB79}' => &[(0, 4, 8, 1)],
        '\u{1FB7A}' => &[(0, 5, 8, 1)],
        '\u{1FB7B}' => &[(0, 6, 8, 1)],
        '\u{1FB7C}' => &[(0, 0, 1, 8), (0, 7, 8, 1)],
        '\u{1FB7D}' => &[(0, 0, 1, 8), (0, 0, 8, 1)],
        '\u{1FB7E}' => &[(7, 0, 1, 8), (0, 0, 8, 1)],
        '\u{1FB7F}' => &[(7, 0, 1, 8), (0, 7, 8, 1)],
        '\u{1FB80}' => &[(0, 0, 8, 1), (0, 7, 8, 1)],
        '\u{1FB81}' => &[(0, 0, 8, 1), (0, 2, 8, 1), (0, 4, 8, 1), (0, 7, 8, 1)],
        '\u{1FB82}' => &[(0, 0, 8, 2)],
        '\u{1FB83}' => &[(0, 0, 8, 3)],
        '\u{1FB84}' => &[(0, 0, 8, 5)],
        '\u{1FB85}' => &[(0, 0, 8, 6)],
        '\u{1FB86}' => &[(0, 0, 8, 7)],
        '\u{1FB87}' => &[(6, 0, 2, 8)],
        '\u{1FB88}' => &[(5, 0, 3, 8)],
        '\u{1FB89}' => &[(3, 0, 5, 8)],
        '\u{1FB8A}' => &[(2, 0, 6, 8)],
        '\u{1FB8B}' => &[(1, 0, 7, 8)],
        '\u{1FB95}' => &[(0, 0, 2, 2), (4, 0, 2, 2), (2, 2, 2, 2), (6, 2, 2, 2), (0, 4, 2, 2), (4, 4, 2, 2), (2, 6, 2, 2), (6, 6, 2, 2)],
        '\u{1FB96}' => &[(2, 0, 2, 2), (6, 0, 2, 2), (0, 2, 2, 2), (4, 2, 2, 2), (2, 4, 2, 2), (6, 4, 2, 2), (0, 6, 2, 2), (4, 6, 2, 2)],
        '\u{1FB97}' => &[(0, 2, 8, 2), (0, 6, 8, 2)],
        _ => return None,
    })
}

/// `patternCharacterDefinitions`: los sombreados, un pixel por punto, desde el origen de la celda.
fn pattern(c: char) -> Option<&'static [[u8; 4]]> {
    Some(match c {
        '\u{2591}' => &[[1, 0, 0, 0], [0, 0, 0, 0], [0, 0, 1, 0], [0, 0, 0, 0]],
        // Los de 2 de ancho, repetidos a 4 (da lo mismo).
        '\u{2592}' => &[[1, 0, 1, 0], [0, 0, 0, 0], [0, 1, 0, 1], [0, 0, 0, 0]],
        '\u{2593}' => &[[0, 1, 0, 1], [1, 1, 1, 1], [1, 0, 1, 0], [1, 1, 1, 1]],
        _ => return None,
    })
}

/// `boxDrawingDefinitions`: por grosor (1 normal, 3 grueso), un camino en coordenadas de 0 a 1.
/// Generado del archivo de xterm (las funciones con xp e yp, ya evaluadas).
fn box_drawing(c: char, w: f32, h: f32) -> Option<Vec<(f32, String)>> {
    let xp = 0.15f32;
    let yp = 0.15 / h * w;
    Some(match c {
        '\u{2500}' => vec![(1.0, "M0,.5 L1,.5".to_string())],
        '\u{2501}' => vec![(3.0, "M0,.5 L1,.5".to_string())],
        '\u{2502}' => vec![(1.0, "M.5,0 L.5,1".to_string())],
        '\u{2503}' => vec![(3.0, "M.5,0 L.5,1".to_string())],
        '\u{250C}' => vec![(1.0, "M0.5,1 L.5,.5 L1,.5".to_string())],
        '\u{250F}' => vec![(3.0, "M0.5,1 L.5,.5 L1,.5".to_string())],
        '\u{2510}' => vec![(1.0, "M0,.5 L.5,.5 L.5,1".to_string())],
        '\u{2513}' => vec![(3.0, "M0,.5 L.5,.5 L.5,1".to_string())],
        '\u{2514}' => vec![(1.0, "M.5,0 L.5,.5 L1,.5".to_string())],
        '\u{2517}' => vec![(3.0, "M.5,0 L.5,.5 L1,.5".to_string())],
        '\u{2518}' => vec![(1.0, "M.5,0 L.5,.5 L0,.5".to_string())],
        '\u{251B}' => vec![(3.0, "M.5,0 L.5,.5 L0,.5".to_string())],
        '\u{251C}' => vec![(1.0, "M.5,0 L.5,1 M.5,.5 L1,.5".to_string())],
        '\u{2523}' => vec![(3.0, "M.5,0 L.5,1 M.5,.5 L1,.5".to_string())],
        '\u{2524}' => vec![(1.0, "M.5,0 L.5,1 M.5,.5 L0,.5".to_string())],
        '\u{252B}' => vec![(3.0, "M.5,0 L.5,1 M.5,.5 L0,.5".to_string())],
        '\u{252C}' => vec![(1.0, "M0,.5 L1,.5 M.5,.5 L.5,1".to_string())],
        '\u{2533}' => vec![(3.0, "M0,.5 L1,.5 M.5,.5 L.5,1".to_string())],
        '\u{2534}' => vec![(1.0, "M0,.5 L1,.5 M.5,.5 L.5,0".to_string())],
        '\u{253B}' => vec![(3.0, "M0,.5 L1,.5 M.5,.5 L.5,0".to_string())],
        '\u{253C}' => vec![(1.0, "M0,.5 L1,.5 M.5,0 L.5,1".to_string())],
        '\u{254B}' => vec![(3.0, "M0,.5 L1,.5 M.5,0 L.5,1".to_string())],
        '\u{2574}' => vec![(1.0, "M.5,.5 L0,.5".to_string())],
        '\u{2578}' => vec![(3.0, "M.5,.5 L0,.5".to_string())],
        '\u{2575}' => vec![(1.0, "M.5,.5 L.5,0".to_string())],
        '\u{2579}' => vec![(3.0, "M.5,.5 L.5,0".to_string())],
        '\u{2576}' => vec![(1.0, "M.5,.5 L1,.5".to_string())],
        '\u{257A}' => vec![(3.0, "M.5,.5 L1,.5".to_string())],
        '\u{2577}' => vec![(1.0, "M.5,.5 L.5,1".to_string())],
        '\u{257B}' => vec![(3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2550}' => vec![(1.0, format!("M0,{} L1,{} M0,{} L1,{}", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{2551}' => vec![(1.0, format!("M{},0 L{},1 M{},0 L{},1", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{2552}' => vec![(1.0, format!("M.5,1 L.5,{} L1,{} M.5,{} L1,{}", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{2553}' => vec![(1.0, format!("M{},1 L{},.5 L1,.5 M{},.5 L{},1", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{2554}' => vec![(1.0, format!("M1,{} L{},{} L{},1 M1,{} L{},{} L{},1", 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 - xp, 0.5 + yp, 0.5 + xp, 0.5 + yp, 0.5 + xp))],
        '\u{2555}' => vec![(1.0, format!("M0,{} L.5,{} L.5,1 M0,{} L.5,{}", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{2556}' => vec![(1.0, format!("M{},1 L{},.5 L0,.5 M{},.5 L{},1", 0.5 + xp, 0.5 + xp, 0.5 - xp, 0.5 - xp))],
        '\u{2557}' => vec![(1.0, format!("M0,{} L{},{} L{},1 M0,{} L{},{} L{},1", 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 - xp, 0.5 - yp, 0.5 + xp, 0.5 - yp, 0.5 + xp))],
        '\u{2558}' => vec![(1.0, format!("M.5,0 L.5,{} L1,{} M.5,{} L1,{}", 0.5 + yp, 0.5 + yp, 0.5 - yp, 0.5 - yp))],
        '\u{2559}' => vec![(1.0, format!("M1,.5 L{},.5 L{},0 M{},.5 L{},0", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{255A}' => vec![(1.0, format!("M1,{} L{},{} L{},0 M1,{} L{},{} L{},0", 0.5 - yp, 0.5 + xp, 0.5 - yp, 0.5 + xp, 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 - xp))],
        '\u{255B}' => vec![(1.0, format!("M0,{} L.5,{} L.5,0 M0,{} L.5,{}", 0.5 + yp, 0.5 + yp, 0.5 - yp, 0.5 - yp))],
        '\u{255C}' => vec![(1.0, format!("M0,.5 L{},.5 L{},0 M{},.5 L{},0", 0.5 + xp, 0.5 + xp, 0.5 - xp, 0.5 - xp))],
        '\u{255D}' => vec![(1.0, format!("M0,{} L{},{} L{},0 M0,{} L{},{} L{},0", 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 - xp, 0.5 + yp, 0.5 + xp, 0.5 + yp, 0.5 + xp))],
        '\u{255E}' => vec![(1.0, format!("M.5,0 L.5,1 M.5,{} L1,{} M.5,{} L1,{}", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{255F}' => vec![(1.0, format!("M{},0 L{},1 M{},0 L{},1 M{},.5 L1,.5", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp, 0.5 + xp))],
        '\u{2560}' => vec![(1.0, format!("M{},0 L{},1 M1,{} L{},{} L{},1 M1,{} L{},{} L{},0", 0.5 - xp, 0.5 - xp, 0.5 + yp, 0.5 + xp, 0.5 + yp, 0.5 + xp, 0.5 - yp, 0.5 + xp, 0.5 - yp, 0.5 + xp))],
        '\u{2561}' => vec![(1.0, format!("M.5,0 L.5,1 M0,{} L.5,{} M0,{} L.5,{}", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{2562}' => vec![(1.0, format!("M0,.5 L{},.5 M{},0 L{},1 M{},0 L{},1", 0.5 - xp, 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{2563}' => vec![(1.0, format!("M{},0 L{},1 M0,{} L{},{} L{},1 M0,{} L{},{} L{},0", 0.5 + xp, 0.5 + xp, 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 - xp, 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 - xp))],
        '\u{2564}' => vec![(1.0, format!("M0,{} L1,{} M0,{} L1,{} M.5,{} L.5,1", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp, 0.5 + yp))],
        '\u{2565}' => vec![(1.0, format!("M0,.5 L1,.5 M{},.5 L{},1 M{},.5 L{},1", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{2566}' => vec![(1.0, format!("M0,{} L1,{} M0,{} L{},{} L{},1 M1,{} L{},{} L{},1", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 + xp, 0.5 + yp, 0.5 + xp))],
        '\u{2567}' => vec![(1.0, format!("M.5,0 L.5,{} M0,{} L1,{} M0,{} L1,{}", 0.5 - yp, 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{2568}' => vec![(1.0, format!("M0,.5 L1,.5 M{},.5 L{},0 M{},.5 L{},0", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{2569}' => vec![(1.0, format!("M0,{} L1,{} M0,{} L{},{} L{},0 M1,{} L{},{} L{},0", 0.5 + yp, 0.5 + yp, 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 + xp, 0.5 - yp, 0.5 + xp))],
        '\u{256A}' => vec![(1.0, format!("M.5,0 L.5,1 M0,{} L1,{} M0,{} L1,{}", 0.5 - yp, 0.5 - yp, 0.5 + yp, 0.5 + yp))],
        '\u{256B}' => vec![(1.0, format!("M0,.5 L1,.5 M{},0 L{},1 M{},0 L{},1", 0.5 - xp, 0.5 - xp, 0.5 + xp, 0.5 + xp))],
        '\u{256C}' => vec![(1.0, format!("M0,{} L{},{} L{},1 M1,{} L{},{} L{},1 M0,{} L{},{} L{},0 M1,{} L{},{} L{},0", 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 - xp, 0.5 + yp, 0.5 + xp, 0.5 + yp, 0.5 + xp, 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 - xp, 0.5 - yp, 0.5 + xp, 0.5 - yp, 0.5 + xp))],
        '\u{2571}' => vec![(1.0, "M1,0 L0,1".to_string())],
        '\u{2572}' => vec![(1.0, "M0,0 L1,1".to_string())],
        '\u{2573}' => vec![(1.0, "M1,0 L0,1 M0,0 L1,1".to_string())],
        '\u{257C}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{257D}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{257E}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{257F}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{250D}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{250E}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2511}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{2512}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2515}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{2516}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{2519}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{251A}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{251D}' => vec![(1.0, "M.5,0 L.5,1".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{251E}' => vec![(1.0, "M0.5,1 L.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{251F}' => vec![(1.0, "M.5,0 L.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2520}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M.5,0 L.5,1".to_string())],
        '\u{2521}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M.5,0 L.5,.5 L1,.5".to_string())],
        '\u{2522}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M0.5,1 L.5,.5 L1,.5".to_string())],
        '\u{2525}' => vec![(1.0, "M.5,0 L.5,1".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{2526}' => vec![(1.0, "M0,.5 L.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{2527}' => vec![(1.0, "M.5,0 L.5,.5 L0,.5".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2528}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M.5,0 L.5,1".to_string())],
        '\u{2529}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M.5,0 L.5,.5 L0,.5".to_string())],
        '\u{252A}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M0,.5 L.5,.5 L.5,1".to_string())],
        '\u{252D}' => vec![(1.0, "M0.5,1 L.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{252E}' => vec![(1.0, "M0,.5 L.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{252F}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M0,.5 L1,.5".to_string())],
        '\u{2530}' => vec![(1.0, "M0,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2531}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M0,.5 L.5,.5 L.5,1".to_string())],
        '\u{2532}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M0.5,1 L.5,.5 L1,.5".to_string())],
        '\u{2535}' => vec![(1.0, "M.5,0 L.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{2536}' => vec![(1.0, "M.5,0 L.5,.5 L0,.5".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{2537}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M0,.5 L1,.5".to_string())],
        '\u{2538}' => vec![(1.0, "M0,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{2539}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M.5,0 L.5,.5 L0,.5".to_string())],
        '\u{253A}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M.5,0 L.5,.5 L1,.5".to_string())],
        '\u{253D}' => vec![(1.0, "M.5,0 L.5,1 M.5,.5 L1,.5".to_string()), (3.0, "M.5,.5 L0,.5".to_string())],
        '\u{253E}' => vec![(1.0, "M.5,0 L.5,1 M.5,.5 L0,.5".to_string()), (3.0, "M.5,.5 L1,.5".to_string())],
        '\u{253F}' => vec![(1.0, "M.5,0 L.5,1".to_string()), (3.0, "M0,.5 L1,.5".to_string())],
        '\u{2540}' => vec![(1.0, "M0,.5 L1,.5 M.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L.5,0".to_string())],
        '\u{2541}' => vec![(1.0, "M.5,.5 L.5,0 M0,.5 L1,.5".to_string()), (3.0, "M.5,.5 L.5,1".to_string())],
        '\u{2542}' => vec![(1.0, "M0,.5 L1,.5".to_string()), (3.0, "M.5,0 L.5,1".to_string())],
        '\u{2543}' => vec![(1.0, "M0.5,1 L.5,.5 L1,.5".to_string()), (3.0, "M.5,0 L.5,.5 L0,.5".to_string())],
        '\u{2544}' => vec![(1.0, "M0,.5 L.5,.5 L.5,1".to_string()), (3.0, "M.5,0 L.5,.5 L1,.5".to_string())],
        '\u{2545}' => vec![(1.0, "M.5,0 L.5,.5 L1,.5".to_string()), (3.0, "M0,.5 L.5,.5 L.5,1".to_string())],
        '\u{2546}' => vec![(1.0, "M.5,0 L.5,.5 L0,.5".to_string()), (3.0, "M0.5,1 L.5,.5 L1,.5".to_string())],
        '\u{2547}' => vec![(1.0, "M.5,.5 L.5,1".to_string()), (3.0, "M.5,.5 L.5,0 M0,.5 L1,.5".to_string())],
        '\u{2548}' => vec![(1.0, "M.5,.5 L.5,0".to_string()), (3.0, "M0,.5 L1,.5 M.5,.5 L.5,1".to_string())],
        '\u{2549}' => vec![(1.0, "M.5,.5 L1,.5".to_string()), (3.0, "M.5,0 L.5,1 M.5,.5 L0,.5".to_string())],
        '\u{254A}' => vec![(1.0, "M.5,.5 L0,.5".to_string()), (3.0, "M.5,0 L.5,1 M.5,.5 L1,.5".to_string())],
        '\u{254C}' => vec![(1.0, "M.1,.5 L.4,.5 M.6,.5 L.9,.5".to_string())],
        '\u{254D}' => vec![(3.0, "M.1,.5 L.4,.5 M.6,.5 L.9,.5".to_string())],
        '\u{2504}' => vec![(1.0, "M.0667,.5 L.2667,.5 M.4,.5 L.6,.5 M.7333,.5 L.9333,.5".to_string())],
        '\u{2505}' => vec![(3.0, "M.0667,.5 L.2667,.5 M.4,.5 L.6,.5 M.7333,.5 L.9333,.5".to_string())],
        '\u{2508}' => vec![(1.0, "M.05,.5 L.2,.5 M.3,.5 L.45,.5 M.55,.5 L.7,.5 M.8,.5 L.95,.5".to_string())],
        '\u{2509}' => vec![(3.0, "M.05,.5 L.2,.5 M.3,.5 L.45,.5 M.55,.5 L.7,.5 M.8,.5 L.95,.5".to_string())],
        '\u{254E}' => vec![(1.0, "M.5,.1 L.5,.4 M.5,.6 L.5,.9".to_string())],
        '\u{254F}' => vec![(3.0, "M.5,.1 L.5,.4 M.5,.6 L.5,.9".to_string())],
        '\u{2506}' => vec![(1.0, "M.5,.0667 L.5,.2667 M.5,.4 L.5,.6 M.5,.7333 L.5,.9333".to_string())],
        '\u{2507}' => vec![(3.0, "M.5,.0667 L.5,.2667 M.5,.4 L.5,.6 M.5,.7333 L.5,.9333".to_string())],
        '\u{250A}' => vec![(1.0, "M.5,.05 L.5,.2 M.5,.3 L.5,.45 L.5,.55 M.5,.7 L.5,.95".to_string())],
        '\u{250B}' => vec![(3.0, "M.5,.05 L.5,.2 M.5,.3 L.5,.45 L.5,.55 M.5,.7 L.5,.95".to_string())],
        '\u{256D}' => vec![(1.0, format!("M.5,1 L.5,{} C.5,{},.5,.5,1,.5", 0.5 + (yp / 0.15 * 0.5), 0.5 + (yp / 0.15 * 0.5)))],
        '\u{256E}' => vec![(1.0, format!("M.5,1 L.5,{} C.5,{},.5,.5,0,.5", 0.5 + (yp / 0.15 * 0.5), 0.5 + (yp / 0.15 * 0.5)))],
        '\u{256F}' => vec![(1.0, format!("M.5,0 L.5,{} C.5,{},.5,.5,0,.5", 0.5 - (yp / 0.15 * 0.5), 0.5 - (yp / 0.15 * 0.5)))],
        '\u{2570}' => vec![(1.0, format!("M.5,0 L.5,{} C.5,{},.5,.5,1,.5", 0.5 - (yp / 0.15 * 0.5), 0.5 - (yp / 0.15 * 0.5)))],

        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(v: &[u8], w: u32, x: u32, y: u32) -> u8 {
        v[(y * w + x) as usize]
    }

    #[test]
    fn media_celda_como_el_canvas() {
        // 10x23 a 1,25: el borde de la mitad cae en 11,5 (una fila a medias, como en Ethereon).
        let v = draw('\u{2580}', 10, 23, 1.25).unwrap();
        assert_eq!(at(&v, 10, 0, 0), 255);
        assert_eq!(at(&v, 10, 9, 10), 255);
        assert_eq!(at(&v, 10, 4, 11), 128);
        assert_eq!(at(&v, 10, 4, 12), 0);
        let full = draw('\u{2588}', 10, 23, 1.25).unwrap();
        assert!(full.iter().all(|&a| a == 255));
    }

    #[test]
    fn lineas_de_1_25_px() {
        // Como en la captura: centro en 5,5 / 11,5, un pixel lleno y un octavo a cada lado.
        let v = draw('\u{2502}', 10, 23, 1.25).unwrap();
        assert_eq!((at(&v, 10, 4, 3), at(&v, 10, 5, 3), at(&v, 10, 6, 3), at(&v, 10, 7, 3)), (32, 255, 32, 0));
        let v = draw('\u{2500}', 10, 23, 1.25).unwrap();
        assert_eq!((at(&v, 10, 0, 10), at(&v, 10, 0, 11), at(&v, 10, 9, 12), at(&v, 10, 9, 13)), (32, 255, 32, 0));
        // Esquina: el brazo de abajo y el de la derecha, sin nada arriba ni a la izquierda; el
        // brazo horizontal a cuartos de pixel: va de 11 a 12,25.
        let v = draw('\u{250C}', 10, 23, 1.25).unwrap();
        assert_eq!((at(&v, 10, 5, 22), at(&v, 10, 9, 11), at(&v, 10, 5, 5), at(&v, 10, 1, 11)), (255, 255, 0, 0));
        assert_eq!((at(&v, 10, 5, 11), at(&v, 10, 9, 10), at(&v, 10, 9, 12)), (255, 0, 64));
    }

    #[test]
    fn sombreado_desde_el_origen() {
        let v = draw('\u{2591}', 10, 23, 1.25).unwrap();
        assert_eq!((at(&v, 10, 0, 0), at(&v, 10, 4, 0), at(&v, 10, 8, 0), at(&v, 10, 2, 2), at(&v, 10, 1, 0)), (255, 255, 255, 255, 0));
    }

    #[test]
    fn todos_los_de_caja() {
        for c in 0x2500..=0x259F {
            let c = char::from_u32(c).unwrap();
            let v = draw(c, 10, 23, 1.25).unwrap_or_else(|| panic!("{c}"));
            assert!(v.iter().any(|&a| a > 0), "{c} vacio");
        }
    }
}
