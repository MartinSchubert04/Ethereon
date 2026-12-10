//! Decodificador de Sixel (DCS P1;P2;P3 q ... ST). Devuelve la imagen en BGRA premultiplicado
//! (lo que sube el renderer tal cual) con transparente donde no se pinto nada.
//!
//! Soporta lo que usan img2sixel, chafa y los splash de athanor: atributos de raster (`"`),
//! registros de color RGB y HLS (`#`), repeticion (`!`), retorno de carro (`$`) y nueva banda (`-`).

pub struct Image {
    pub w: u32,
    pub h: u32,
    /// 0xAARRGGBB premultiplicado (en memoria queda B, G, R, A).
    pub px: Vec<u32>,
}

/// Tope de tamano: una imagen mas grande que esto se recorta (protege la memoria).
const MAX_W: usize = 4096;
const MAX_H: usize = 4096;

fn vt340() -> [u32; 256] {
    // Paleta inicial del VT340 (los primeros 16); el resto en negro.
    const BASE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (20, 20, 80),
        (80, 13, 13),
        (20, 80, 20),
        (80, 20, 80),
        (20, 80, 80),
        (80, 80, 20),
        (53, 53, 53),
        (26, 26, 26),
        (33, 33, 60),
        (60, 26, 26),
        (33, 60, 33),
        (60, 33, 60),
        (33, 60, 60),
        (60, 60, 33),
        (80, 80, 80),
    ];
    let mut p = [0xFF00_0000u32; 256];
    for (i, (r, g, b)) in BASE.iter().enumerate() {
        p[i] = rgb_pct(*r as u32, *g as u32, *b as u32);
    }
    p
}

fn rgb_pct(r: u32, g: u32, b: u32) -> u32 {
    let c = |v: u32| (v.min(100) * 255 + 50) / 100;
    0xFF00_0000 | (c(r) << 16) | (c(g) << 8) | c(b)
}

/// HLS de Sixel: el tono 0 es azul (no rojo como en HLS comun), por eso el corrimiento de 240.
fn hls(h: u32, l: u32, s: u32) -> u32 {
    let h = ((h + 240) % 360) as f32;
    let l = l.min(100) as f32 / 100.0;
    let s = s.min(100) as f32 / 100.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let q = |v: f32| (((v + m) * 255.0).round().clamp(0.0, 255.0)) as u32;
    0xFF00_0000 | (q(r) << 16) | (q(g) << 8) | q(b)
}

pub fn decode(data: &[u8]) -> Option<Image> {
    let mut pal = vt340();
    let mut color = pal[0];
    let (mut x, mut y) = (0usize, 0usize);
    let (mut w, mut h) = (0usize, 0usize); // lo que realmente se pinto
    let (mut rw, mut rh) = (0usize, 0usize); // lo que declara el raster
    let mut cap_w = 0usize;
    let mut px: Vec<u32> = Vec::new();
    let mut i = 0usize;

    // Asegura lugar para pintar hasta (need_w, need_h), copiando a un buffer mas grande.
    fn grow(px: &mut Vec<u32>, cap_w: &mut usize, need_w: usize, need_h: usize) {
        let cap_h = if *cap_w == 0 { 0 } else { px.len() / *cap_w };
        if need_w <= *cap_w && need_h <= cap_h {
            return;
        }
        let nw = need_w.max(*cap_w).next_power_of_two().min(MAX_W).max(need_w.min(MAX_W));
        let nh = need_h.max(cap_h).next_power_of_two().min(MAX_H).max(need_h.min(MAX_H));
        let mut n = vec![0u32; nw * nh];
        for row in 0..cap_h.min(nh) {
            n[row * nw..row * nw + *cap_w].copy_from_slice(&px[row * *cap_w..row * *cap_w + *cap_w]);
        }
        *px = n;
        *cap_w = nw;
    }

    let num = |data: &[u8], i: &mut usize| -> Vec<u32> {
        // Lee "n;n;n" (los vacios cuentan como 0).
        let mut out = vec![];
        let mut cur: Option<u32> = None;
        while *i < data.len() {
            match data[*i] {
                b'0'..=b'9' => cur = Some(cur.unwrap_or(0).saturating_mul(10).saturating_add((data[*i] - b'0') as u32)),
                b';' => out.push(cur.take().unwrap_or(0)),
                _ => break,
            }
            *i += 1;
        }
        if let Some(c) = cur {
            out.push(c);
        }
        out
    };

    while i < data.len() {
        let b = data[i];
        match b {
            b'"' => {
                i += 1;
                let p = num(data, &mut i);
                if p.len() >= 4 {
                    rw = (p[2] as usize).min(MAX_W);
                    rh = (p[3] as usize).min(MAX_H);
                    if rw > 0 && rh > 0 {
                        grow(&mut px, &mut cap_w, rw, rh);
                    }
                }
            }
            b'#' => {
                i += 1;
                let p = num(data, &mut i);
                let reg = *p.first().unwrap_or(&0) as usize & 255;
                if p.len() >= 5 {
                    pal[reg] = if p[1] == 1 { hls(p[2], p[3], p[4]) } else { rgb_pct(p[2], p[3], p[4]) };
                }
                color = pal[reg];
            }
            b'!' => {
                i += 1;
                let p = num(data, &mut i);
                let n = (*p.first().unwrap_or(&1)).max(1) as usize;
                if i < data.len() && (63..=126).contains(&data[i]) {
                    put(&mut px, &mut cap_w, &mut x, y, data[i] - 63, n, color, &mut w, &mut h);
                    i += 1;
                }
            }
            b'$' => {
                x = 0;
                i += 1;
            }
            b'-' => {
                x = 0;
                y += 6;
                i += 1;
            }
            63..=126 => {
                put(&mut px, &mut cap_w, &mut x, y, b - 63, 1, color, &mut w, &mut h);
                i += 1;
            }
            _ => i += 1,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn put(px: &mut Vec<u32>, cap_w: &mut usize, x: &mut usize, y: usize, bits: u8, n: usize, color: u32, w: &mut usize, h: &mut usize) {
        if *x >= MAX_W || y >= MAX_H {
            *x += n;
            return;
        }
        let n = n.min(MAX_W - *x);
        if bits != 0 {
            grow(px, cap_w, *x + n, (y + 6).min(MAX_H));
            for bit in 0..6 {
                if bits & (1 << bit) != 0 && y + bit < MAX_H {
                    let row = (y + bit) * *cap_w;
                    px[row + *x..row + *x + n].fill(color);
                    *h = (*h).max(y + bit + 1);
                }
            }
            *w = (*w).max(*x + n);
        }
        *x += n;
    }

    // El tamano final: el del raster si lo hay (las bandas de 6 se pasan del alto declarado).
    let fw = if rw > 0 { rw.max(w.min(MAX_W)) } else { w };
    let fh = if rh > 0 { rh } else { h };
    if fw == 0 || fh == 0 {
        return None;
    }
    let mut out = vec![0u32; fw * fh];
    let cap_h = if cap_w == 0 { 0 } else { px.len() / cap_w };
    for row in 0..fh.min(cap_h) {
        let n = fw.min(cap_w);
        out[row * fw..row * fw + n].copy_from_slice(&px[row * cap_w..row * cap_w + n]);
    }
    Some(Image { w: fw as u32, h: fh as u32, px: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_raster_and_colors() {
        // 2x6: una columna roja y una transparente, con raster 2x6.
        let img = decode(b"\"1;1;2;6#1;2;100;0;0#1~?").unwrap();
        assert_eq!((img.w, img.h), (2, 6));
        assert_eq!(img.px[0], 0xFFFF0000);
        assert_eq!(img.px[1], 0);
        assert_eq!(img.px[5 * 2], 0xFFFF0000);
    }

    #[test]
    fn repeat_and_bands() {
        let img = decode(b"#0;2;0;100;0!3~-!2@").unwrap();
        assert_eq!((img.w, img.h), (3, 7));
        assert_eq!(img.px[2], 0xFF00FF00);
        assert_eq!(img.px[6 * 3], 0xFF00FF00);
        assert_eq!(img.px[6 * 3 + 2], 0);
    }
}
