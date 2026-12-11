//! Lo que Etherm pinta encima de las celdas de la emulacion, despues de resolver sus colores
//! (view.rs): el resaltado de la salida, las coincidencias de la busqueda, el subrayado del enlace
//! bajo el mouse, las pistas (hints, todavia nada) y los paneles (busqueda, rendimiento, el aviso
//! de salida de la shell y el de la config).

use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::search::RegexIter;
use alacritty_terminal::term::Term;

use crate::config::Palette;
use crate::emu::Listener;
use crate::highlight::{Highlighter, Tone};
use crate::links::Link;
use crate::render::{flag, GpuCell, Renderer};
use crate::view::{luma, mix, Search, ViewState};

/// Las celdas del cuadro y lo que view.rs anoto de cada una.
pub struct Frame<'a> {
    pub out: &'a mut [GpuCell],
    pub cols: usize,
    pub rows: usize,
    /// La letra es la de por defecto (sin color propio): se puede resaltar.
    pub plain: &'a [bool],
    /// El caracter de cada celda (' ' si no hay).
    pub chars: &'a [char],
    /// Segunda mitad de un caracter ancho.
    pub spacer: &'a [bool],
}

/// Resaltado: solo lo que llego sin color propio (la pantalla alternativa ni llega aca).
pub fn highlight(f: &mut Frame, h: &Highlighter, pal: &Palette) {
    let (cols, rows) = (f.cols, f.rows);
    let o = if luma(pal.bg) < 0.5 { 8 } else { 0 };
    let tone = |t: Tone| match t {
        Tone::Red => pal.ansi[1 + o],
        Tone::Green => pal.ansi[2 + o],
        Tone::Yellow => pal.ansi[3 + o],
        Tone::Blue => pal.ansi[4 + o],
        Tone::Magenta => pal.ansi[5 + o],
        Tone::Cyan => pal.ansi[6 + o],
        Tone::Dim => pal.ansi[8],
    };
    let mut line = String::new();
    let mut starts: Vec<usize> = Vec::with_capacity(cols + 1);
    let mut spans = Vec::new();
    for row in 0..rows {
        let base = row * cols;
        // Sin texto sin color propio no hay nada que resaltar (los espacios no cuentan: el
        // splash es todo color y sin esto pasaba las reglas por sus 44 lineas).
        if !(0..cols).any(|c| f.plain[base + c] && f.chars[base + c] != ' ') {
            continue;
        }
        line.clear();
        starts.clear();
        for c in 0..cols {
            starts.push(line.len());
            if !f.spacer[base + c] {
                line.push(f.chars[base + c]);
            }
        }
        starts.push(line.len());
        h.spans(&line, &mut spans);
        for &(s, e, t) in &spans {
            let color = tone(t);
            for c in 0..cols {
                if starts[c] >= s && starts[c] < e && f.plain[base + c] {
                    f.out[base + c].fg = color;
                }
            }
        }
    }
}

/// Coincidencias de la busqueda que se ven. `offset`: cuanto esta desplazada la vista.
pub fn search(f: &mut Frame, term: &Term<Listener>, offset: i32, s: &mut Search, pal: &Palette) {
    let (cols, rows) = (f.cols, f.rows);
    let Some(re) = s.regex.as_mut() else { return };
    let start = Point::new(Line(-offset), Column(0));
    let end = Point::new(Line(rows as i32 - 1 - offset), Column(cols - 1));
    let hit = mix(pal.bg, pal.accent, 0.35);
    let current = s.current;
    for m in RegexIter::new(start, end, Direction::Right, term, re).take(2000) {
        let (a, b) = (*m.start(), *m.end());
        let is_current = current.is_some_and(|(cs, ce)| cs == a && ce == b);
        let mut p = a;
        loop {
            let row = p.line.0 + offset;
            if row >= 0 && (row as usize) < rows {
                let i = row as usize * cols + p.column.0;
                if is_current {
                    f.out[i].bg = pal.accent;
                    f.out[i].fg = pal.bg;
                } else {
                    f.out[i].bg = hit;
                }
            }
            if p == b {
                break;
            }
            p = if p.column.0 + 1 >= cols { Point::new(p.line + 1, Column(0)) } else { Point::new(p.line, p.column + 1) };
            if p.line.0 > b.line.0 {
                break;
            }
        }
    }
}

/// Enlace bajo el mouse: subrayado.
pub fn link(f: &mut Frame, l: &Link) {
    if l.row < f.rows {
        for c in l.from..=l.to.min(f.cols - 1) {
            f.out[l.row * f.cols + c].flags |= flag::UNDERLINE;
        }
    }
}

/// Las pistas (hints, plan S1): etiquetas encima de URLs, rutas, IPs. Lo completa el paquete C.
pub fn hints(_f: &mut Frame, _v: &ViewState, _pal: &Palette) {}

/// Paneles de Etherm encima de la grilla (despues del cursor).
pub fn panels(out: &mut [GpuCell], cols: usize, rows: usize, v: &ViewState, pal: &Palette, r: &mut Renderer) {
    let panel_bg = mix(pal.bg, pal.fg, 0.10);
    if let Some(s) = &v.search {
        let status = if s.query.is_empty() {
            "Enter: older  Shift+Enter: newer  Esc: close".to_string()
        } else if s.found {
            String::new()
        } else {
            "No matches".to_string()
        };
        let body = format!(" Find  {} ", s.query);
        let tail = if status.is_empty() { String::new() } else { format!(" {status} ") };
        let width = (body.chars().count() + 1 + tail.chars().count()).max(24).min(cols);
        let col0 = cols.saturating_sub(width + 1);
        fill(out, cols, 0, col0, width, pal.fg, panel_bg, r);
        put(out, cols, 0, col0, " Find ", pal.dim, panel_bg, r);
        let qcol = col0 + 7;
        put(out, cols, 0, qcol, &s.query, pal.fg, panel_bg, r);
        let ccol = qcol + s.query.chars().count();
        if ccol < cols {
            out[ccol].flags |= flag::CURSOR_BAR;
        }
        if !tail.is_empty() {
            let tcol = col0 + width - tail.chars().count();
            put(out, cols, 0, tcol, &tail, pal.dim, panel_bg, r);
        }
    }
    if let Some(h) = &v.hud {
        let w = h.chars().count() + 2;
        let col0 = cols.saturating_sub(w + 1);
        let row = rows.saturating_sub(1);
        fill(out, cols, row, col0, w, pal.fg, panel_bg, r);
        put(out, cols, row, col0 + 1, h, pal.fg, panel_bg, r);
    }
    // Un problema de etherm.toml (o de lo que nombra): abajo a la izquierda, hasta que se arregle.
    if let Some(n) = &v.notice {
        let w = (n.chars().count() + 2).min(cols.saturating_sub(2));
        let row = rows.saturating_sub(1);
        fill(out, cols, row, 1, w, pal.fg, panel_bg, r);
        put(out, cols, row, 2, n, pal.fg, panel_bg, r);
    }
    if let Some(m) = &v.message {
        let w = m.chars().count() + 2;
        let col0 = cols.saturating_sub(w) / 2;
        let row = rows / 2;
        fill(out, cols, row, col0, w, pal.bg, pal.accent, r);
        put(out, cols, row, col0 + 1, m, pal.bg, pal.accent, r);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill(out: &mut [GpuCell], cols: usize, row: usize, col: usize, n: usize, fg: u32, bg: u32, _r: &mut Renderer) {
    for c in col..(col + n).min(cols) {
        if let Some(cell) = out.get_mut(row * cols + c) {
            *cell = GpuCell { glyph: 0, fg, bg, flags: 0, ul: 0 };
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn put(out: &mut [GpuCell], cols: usize, row: usize, col: usize, s: &str, fg: u32, bg: u32, r: &mut Renderer) {
    let mut buf = [0u8; 4];
    for (k, ch) in s.chars().enumerate() {
        let c = col + k;
        if c >= cols {
            break;
        }
        let glyph = if ch == ' ' { 0 } else { r.glyph(ch.encode_utf8(&mut buf), 0, false) };
        if let Some(cell) = out.get_mut(row * cols + c) {
            *cell = GpuCell { glyph, fg, bg, flags: 0, ul: 0 };
        }
    }
}
