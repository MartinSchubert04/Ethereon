//! Lo que Etherm pinta encima de las celdas de la emulacion, despues de resolver sus colores
//! (view.rs): el resaltado de la salida, las coincidencias de la busqueda, el subrayado del enlace
//! bajo el mouse, las pistas (hints.rs) y la duracion de los comandos al lado de su prompt, y los
//! paneles (busqueda, pistas, pegado por confirmar, rendimiento, el aviso de salida de la shell y
//! el de la config).

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::search::RegexIter;
use alacritty_terminal::term::Term;

use crate::config::sections::terminal::{CmdInfo, HintAction, SearchCase};
use crate::config::Palette;
use crate::emu::{cell_mark, cell_stamp, format_duration, Emu, Listener};
use crate::highlight::{ink_color, tone_color, Highlighter, Tone};
use crate::hints::{Hints, Hit};
use crate::links::Link;
use crate::render::{flag, GpuCell, Renderer, BOLD};
use crate::view::{mix, Search, ViewState};

/// Las celdas del cuadro y lo que view.rs anoto de cada una.
pub struct Frame<'a> {
    pub out: &'a mut [GpuCell],
    pub cols: usize,
    pub rows: usize,
    /// La letra es la de por defecto (sin color propio): se puede resaltar.
    pub plain: &'a [bool],
    /// El caracter de cada celda (' ' si no hay).
    pub chars: &'a [char],
    /// Segunda mitad de un caracter ancho (o de un icono que sigue en un espacio).
    pub spacer: &'a [bool],
    /// Un icono que sigue en la celda de al lado (`render::SPILL`).
    pub spill: &'a [bool],
}

/// Resaltado: solo lo que llego sin color propio (la pantalla alternativa ni llega aca). Las reglas
/// del usuario pueden poner fondo, negrita, cursiva y subrayado (`r`: el glifo con otro estilo).
pub fn highlight(f: &mut Frame, h: &Highlighter, pal: &Palette, r: &mut Renderer) {
    if h.off {
        return;
    }
    let (cols, rows) = (f.cols, f.rows);
    // Los colores de cada `Paint` con la paleta de ahora (por defecto, los tonos de siempre).
    let colors: Vec<(Option<u32>, Option<u32>)> = h.paints.iter().map(|p| (p.fg.map(|i| ink_color(&i, pal, &h.tones)), p.bg.map(|i| ink_color(&i, pal, &h.tones)))).collect();
    let mut buf = [0u8; 4];
    let mut line = String::new();
    let mut starts: Vec<usize> = Vec::with_capacity(cols + 1);
    let mut spans = Vec::new();
    for row in 0..rows {
        let base = row * cols;
        // Sin texto sin color propio no hay nada que resaltar (los espacios no cuentan: el
        // cover es todo color y sin esto pasaba las reglas por sus 44 lineas).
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
        for &(s, e, p) in &spans {
            let (fg, bg) = colors[p as usize];
            let paint = &h.paints[p as usize];
            for c in 0..cols {
                if starts[c] >= s && starts[c] < e && f.plain[base + c] {
                    let cell = &mut f.out[base + c];
                    if let Some(fg) = fg {
                        cell.fg = fg;
                    }
                    if let Some(bg) = bg {
                        cell.bg = bg;
                    }
                    cell.flags |= paint.ul;
                    // Negrita o cursiva: el glifo con ese estilo (y su mitad derecha si es ancho).
                    if paint.style != 0 && f.chars[base + c] != ' ' && !f.spacer[base + c] {
                        let wide = c + 1 < cols && f.spacer[base + c + 1];
                        let style = paint.style | if f.spill[base + c] { crate::render::SPILL } else { 0 };
                        let g = r.glyph(f.chars[base + c].encode_utf8(&mut buf), style, wide);
                        f.out[base + c].glyph = g;
                        if wide {
                            f.out[base + c + 1].glyph = g + 1;
                        }
                    }
                }
            }
        }
    }
}

/// Coincidencias de la busqueda que se ven. `offset`: cuanto esta desplazada la vista. Sin
/// `[search] highlight_all`, solo la elegida.
pub fn search(f: &mut Frame, term: &Term<Listener>, offset: i32, s: &mut Search, pal: &Palette) {
    let (cols, rows) = (f.cols, f.rows);
    let Some(re) = s.regex.as_mut() else { return };
    let start = Point::new(Line(-offset), Column(0));
    let end = Point::new(Line(rows as i32 - 1 - offset), Column(cols - 1));
    let hit = mix(pal.bg, pal.accent, 0.35);
    let current = s.current;
    let all = crate::search::mode().all;
    for m in RegexIter::new(start, end, Direction::Right, term, re).take(2000) {
        let (a, b) = (*m.start(), *m.end());
        let is_current = current.is_some_and(|(cs, ce)| cs == a && ce == b);
        if !all && !is_current {
            continue;
        }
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

/// Lo del paquete C antes del cursor: las etiquetas del modo pistas (hints.rs) y la duracion de
/// los comandos al lado de su prompt (`[commands] show_time`).
pub fn hints(f: &mut Frame, emu: &Emu, v: &ViewState, pal: &Palette, r: &mut Renderer) {
    if emu.opts.show_time != CmdInfo::Off {
        timings(f, emu, pal, r);
    }
    if let Some(Hints::Labels { hits, typed }) = &v.hints {
        labels(f, hits, typed, pal, r);
    }
}

/// Celdas visibles de un rango (fila, columna) a (fila, columna), en orden.
fn cells_of(start: (usize, usize), end: (usize, usize), cols: usize, rows: usize) -> impl Iterator<Item = usize> {
    (start.0..=end.0.min(rows.saturating_sub(1))).flat_map(move |row| {
        let a = if row == start.0 { start.1 } else { 0 };
        let b = if row == end.0 { end.1 } else { cols - 1 };
        (a..=b.min(cols - 1)).map(move |c| row * cols + c)
    })
}

/// Modo pistas: todo se apaga menos lo que se puede elegir, que lleva su etiqueta encima (lo ya
/// tipeado, mas tenue). Las que no empiezan con lo tipeado desaparecen.
fn labels(f: &mut Frame, hits: &[Hit], typed: &str, pal: &Palette, r: &mut Renderer) {
    let (cols, rows) = (f.cols, f.rows);
    let live: Vec<&Hit> = hits.iter().filter(|h| h.label.starts_with(typed)).collect();
    let mut keep = vec![false; cols * rows];
    for h in &live {
        for i in cells_of(h.start, h.end, cols, rows) {
            keep[i] = true;
        }
    }
    for (i, c) in f.out.iter_mut().enumerate() {
        if !keep[i] && c.flags & flag::IMAGE == 0 {
            c.fg = mix(c.fg, c.bg, 0.55);
        }
    }
    let label_bg = tone_color(Tone::Yellow, pal, &[None; 7]);
    let typed_bg = mix(label_bg, pal.bg, 0.5);
    let mut buf = [0u8; 4];
    for h in &live {
        for i in cells_of(h.start, h.end, cols, rows) {
            f.out[i].flags |= flag::UNDERLINE;
        }
        // La etiqueta encima del comienzo; si es mas larga que lo que marca, sigue al costado.
        let first = h.start.0 * cols + h.start.1;
        let mut at: Vec<usize> = cells_of(h.start, h.end, cols, rows).collect();
        while at.len() < h.label.chars().count() {
            at.push(first + at.len());
        }
        for (k, (ch, &i)) in h.label.chars().zip(at.iter()).enumerate() {
            if i >= f.out.len() {
                break;
            }
            let bg = if k < typed.len() { typed_bg } else { label_bg };
            f.out[i] = GpuCell { glyph: r.glyph(ch.encode_utf8(&mut buf), BOLD, false), fg: pal.bg, bg, flags: 0, ul: 0 };
        }
    }
}

/// La duracion y el codigo de cada comando terminado, a la derecha de la linea de su prompt (si
/// ahi no hay nada escrito). Solo los que tienen duracion (OSC 133;C y D).
fn timings(f: &mut Frame, emu: &Emu, pal: &Palette, r: &mut Renderer) {
    let term = &emu.term;
    let (cols, rows) = (f.cols, f.rows);
    let offset = term.grid().display_offset() as i32;
    let red = tone_color(Tone::Red, pal, &[None; 7]);
    let mut buf = [0u8; 4];
    for row in 0..rows.min(term.screen_lines()) {
        let line = &term.grid()[Line(row as i32 - offset)];
        let Some(n) = (0..cols).map(|c| &line[Column(c)]).find(|c| c.extra.is_some() && cell_mark(c).is_some()).and_then(cell_stamp) else { continue };
        if emu.opts.show_time == CmdInfo::Last && emu.last_stamp != Some(n) {
            continue;
        }
        let Some(t) = emu.timing(n) else { continue };
        if t.code == 0 && t.took < emu.opts.min_time {
            continue;
        }
        let text = if t.code == 0 { format_duration(t.took) } else { format!("exit {} \u{b7} {}", t.code, format_duration(t.took)) };
        let w = text.chars().count();
        if w + 3 > cols {
            continue;
        }
        // Con un espacio libre antes y uno despues.
        let c0 = cols - 1 - w;
        let base = row * cols;
        let free = (c0 - 1..cols).all(|c| f.chars[base + c] == ' ' && f.out[base + c].bg == pal.bg && f.out[base + c].glyph == 0);
        if !free {
            continue;
        }
        let fg = if t.code == 0 { pal.dim } else { red };
        for (k, ch) in text.chars().enumerate() {
            let glyph = if ch == ' ' { 0 } else { r.glyph(ch.encode_utf8(&mut buf), 0, false) };
            let cell = &mut f.out[base + c0 + k];
            cell.glyph = glyph;
            cell.fg = fg;
        }
    }
}

/// Paneles de Etherm encima de la grilla (despues del cursor).
pub fn panels(out: &mut [GpuCell], cols: usize, rows: usize, v: &ViewState, pal: &Palette, r: &mut Renderer) {
    let panel_bg = mix(pal.bg, pal.fg, 0.10);
    if let Some(s) = &v.search {
        let status = if s.query.is_empty() {
            "Enter: older  Shift+Enter: newer  Esc: close".to_string()
        } else if s.regex.is_none() {
            "Invalid regex".to_string()
        } else if s.found {
            String::new()
        } else {
            "No matches".to_string()
        };
        // El modo, solo si no es el de siempre: " Find regex Aa ".
        let m = crate::search::mode();
        let mut label = String::from(" Find ");
        if m.regex {
            label.push_str("regex ");
        }
        match m.case {
            SearchCase::Smart => {}
            SearchCase::Sensitive => label.push_str("Aa "),
            SearchCase::Insensitive => label.push_str("aa "),
        }
        let body = format!("{label} {} ", s.query);
        let tail = if status.is_empty() { String::new() } else { format!(" {status} ") };
        let width = (body.chars().count() + 1 + tail.chars().count()).max(24).min(cols);
        let col0 = cols.saturating_sub(width + 1);
        fill(out, cols, 0, col0, width, pal.fg, panel_bg, r);
        put(out, cols, 0, col0, &label, pal.dim, panel_bg, r);
        let qcol = col0 + label.chars().count() + 1;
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
    // La capa modal del paquete C (hints.rs): la barra del modo pistas o la pregunta de pegado.
    match &v.hints {
        Some(Hints::Labels { hits, .. }) => {
            let text = if hits.is_empty() {
                " Nothing to pick on screen. Any key closes. ".to_string()
            } else {
                let act = match crate::emu::options().hint_action {
                    HintAction::Copy => "copy",
                    HintAction::Paste => "paste",
                    HintAction::Open => "open",
                };
                format!(" Type a label to {act}  Shift: paste  Alt: open  Esc: close ")
            };
            bar(out, cols, " Hints ", &text, pal.dim, pal, panel_bg, r);
        }
        Some(Hints::Paste { why, .. }) => {
            let red = tone_color(Tone::Red, pal, &[None; 7]);
            bar(out, cols, " Paste? ", &format!(" {why}  Enter: paste  Esc: cancel "), red, pal, panel_bg, r);
        }
        None => {}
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

/// Lo que pasaria al soltar lo que se arrastra encima (dragdrop.rs): una barra arriba a la derecha,
/// con el titulo en el color de acento, o en rojo si no se puede.
pub fn drop_bar(out: &mut [GpuCell], cols: usize, text: &str, ok: bool, pal: &Palette, r: &mut Renderer) {
    let panel_bg = mix(pal.bg, pal.fg, 0.10);
    let accent = if ok { pal.accent } else { tone_color(Tone::Red, pal, &[None; 7]) };
    bar(out, cols, " Drop ", &format!(" {text} "), accent, pal, panel_bg, r);
}

/// Una barra arriba a la derecha (como la de busqueda): el titulo en el color `accent` y el texto.
#[allow(clippy::too_many_arguments)]
fn bar(out: &mut [GpuCell], cols: usize, title: &str, text: &str, accent: u32, pal: &Palette, bg: u32, r: &mut Renderer) {
    let width = (title.chars().count() + text.chars().count()).min(cols);
    let col0 = cols.saturating_sub(width + 1);
    fill(out, cols, 0, col0, width, pal.fg, bg, r);
    put(out, cols, 0, col0, title, accent, bg, r);
    put(out, cols, 0, col0 + title.chars().count(), text, pal.fg, bg, r);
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
