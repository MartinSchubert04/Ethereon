//! Arma el cuadro: de la grilla de la emulacion al arreglo de celdas que sube el renderer
//! (colores ya resueltos, glifo del atlas, marcas), mas lo que Etherm dibuja encima: seleccion,
//! cursor, enlace bajo el mouse, resaltado, coincidencias de la busqueda y los paneles.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

use crate::config::Palette;
use crate::emu::{cell_mark, image_cell, is_mark_char, xterm256, Emu, Mark, IMAGE_CELL};
use crate::highlight::{Highlighter, Tone};
use crate::render::{flag, GpuCell, Renderer, BOLD, ITALIC};

pub struct Search {
    pub query: String,
    pub regex: Option<RegexSearch>,
    /// La coincidencia elegida (Enter / Shift+Enter): inicio y fin en coordenadas de la grilla.
    pub current: Option<(Point, Point)>,
    pub found: bool,
}

/// Enlace bajo el mouse: fila visible, columnas [desde, hasta] y destino.
#[derive(Clone, PartialEq)]
pub struct Link {
    pub row: usize,
    pub from: usize,
    pub to: usize,
    pub url: String,
}

pub struct ViewState {
    pub focused: bool,
    pub cursor_on: bool,
    pub link: Option<Link>,
    pub search: Option<Search>,
    pub highlighter: Option<Highlighter>,
    pub hud: Option<String>,
    pub message: Option<String>,
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 255) as f32;
        let y = ((b >> s) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

fn luma(c: u32) -> f32 {
    (((c >> 16) & 255) as f32 * 0.299 + ((c >> 8) & 255) as f32 * 0.587 + (c & 255) as f32 * 0.114) / 255.0
}

struct Resolver<'a> {
    pal: &'a Palette,
    colors: &'a Colors,
}

impl Resolver<'_> {
    fn idx(&self, i: usize) -> u32 {
        if let Some(c) = self.colors[i] {
            return ((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32;
        }
        if i < 16 {
            self.pal.ansi[i]
        } else {
            xterm256(i as u8)
        }
    }

    fn named(&self, n: NamedColor, fg_default: u32, bg_default: u32) -> u32 {
        let o = |i: usize| self.colors[i].map(|c| ((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32);
        match n as usize {
            i @ 0..=15 => self.idx(i),
            256 => o(256).unwrap_or(fg_default),
            257 => o(257).unwrap_or(bg_default),
            258 => o(258).unwrap_or(self.pal.cursor),
            // Dim*: el normal acercado al fondo.
            i @ 259..=266 => mix(self.idx(i - 259), bg_default, 0.34),
            267 => o(256).unwrap_or(fg_default),
            _ => mix(o(256).unwrap_or(fg_default), bg_default, 0.34),
        }
    }

    fn color(&self, c: Color, bold: bool) -> u32 {
        match c {
            Color::Spec(rgb) => ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | rgb.b as u32,
            // Negrita en los 8 basicos = el brillante (como Windows Terminal).
            Color::Indexed(i) if bold && i < 8 => self.idx(i as usize + 8),
            Color::Indexed(i) => self.idx(i as usize),
            Color::Named(n) if bold && (n as usize) < 8 => self.idx(n as usize + 8),
            Color::Named(n) => self.named(n, self.pal.fg, self.pal.bg),
        }
    }
}

fn is_emoji(c: char, extra: Option<&[char]>) -> bool {
    let v = c as u32;
    (0x1F000..=0x1FAFF).contains(&v) || extra.is_some_and(|z| z.contains(&'\u{FE0F}'))
}

/// Celdas del cuadro en `out` (columnas x filas). Devuelve si hubo que vaciar el atlas.
pub fn build(emu: &mut Emu, r: &mut Renderer, v: &mut ViewState, pal: &Palette, out: &mut Vec<GpuCell>) {
    let term = &emu.term;
    let cols = term.columns();
    let rows = term.screen_lines();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let res = Resolver { pal, colors: content.colors };
    let blank = GpuCell { glyph: 0, fg: pal.fg, bg: pal.bg, flags: 0, ul: 0 };
    out.clear();
    out.resize(cols * rows, blank);
    // Por celda: si la letra es la de por defecto (se puede resaltar) y el caracter (para el texto).
    let mut plain = vec![false; cols * rows];
    let mut chars = vec![' '; cols * rows];
    let mut spacer = vec![false; cols * rows];
    let selection = content.selection;
    let mut prev_slot = 0u32;
    let mut text = String::new();
    let mut marks: Vec<(usize, Mark)> = Vec::new();

    for item in content.display_iter {
        let row = item.point.line.0 + offset;
        if row < 0 || row as usize >= rows {
            continue;
        }
        let i = row as usize * cols + item.point.column.0;
        let cell = item.cell;
        if cell.extra.is_some() && marks.last().is_none_or(|m| m.0 != row as usize) {
            if let Some(m) = cell_mark(cell) {
                marks.push((row as usize, m));
            }
        }
        let f = cell.flags;
        let bold = f.contains(Flags::BOLD);
        let mut fg = res.color(cell.fg, bold);
        let mut bg = res.color(cell.bg, false);
        if f.contains(Flags::DIM) {
            fg = mix(fg, bg, 0.34);
        }
        if f.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        let default_colors = matches!(cell.fg, Color::Named(NamedColor::Foreground)) && matches!(cell.bg, Color::Named(NamedColor::Background)) && !f.intersects(Flags::INVERSE | Flags::DIM);
        let mut g = GpuCell { glyph: 0, fg, bg, flags: 0, ul: 0 };
        // Color de subrayado propio (SGR 58), como las terminales modernas; SGR 59 lo saca.
        if f.intersects(Flags::ALL_UNDERLINES) {
            if let Some(c) = cell.underline_color() {
                g.ul = res.color(c, false);
                g.flags |= flag::UL_COLOR;
            }
        }
        if f.contains(Flags::UNDERLINE) {
            g.flags |= flag::UNDERLINE;
        }
        if f.contains(Flags::DOUBLE_UNDERLINE) {
            g.flags |= flag::DOUBLE;
        }
        if f.contains(Flags::UNDERCURL) {
            g.flags |= flag::CURL;
        }
        if f.contains(Flags::DOTTED_UNDERLINE) {
            g.flags |= flag::DOTTED;
        }
        if f.contains(Flags::DASHED_UNDERLINE) {
            g.flags |= flag::DASHED;
        }
        if f.contains(Flags::STRIKEOUT) {
            g.flags |= flag::STRIKE;
        }
        if f.contains(Flags::WIDE_CHAR_SPACER) {
            g.glyph = if prev_slot != 0 { prev_slot + 1 } else { 0 };
            if i > 0 {
                g.fg = out[i - 1].fg;
                g.flags |= out[i - 1].flags & flag::COLOR;
            }
            spacer[i] = true;
        } else if f.contains(Flags::LEADING_WIDE_CHAR_SPACER) || f.contains(Flags::HIDDEN) {
            prev_slot = 0;
        } else if let Some((id, tr, tc)) = image_cell(cell.c, &cell.fg) {
            prev_slot = 0;
            g.fg = bg;
            if let Some(img) = emu.images.map.get(&id) {
                if let Some((ox, oy)) = r.image(id, img) {
                    g.glyph = (ox + tc * IMAGE_CELL.0) | ((oy + tr * IMAGE_CELL.1) << 16);
                    g.flags |= flag::IMAGE;
                }
            }
        } else if cell.c != ' ' && cell.c != '\0' {
            let zw = cell.zerowidth();
            let wide = f.contains(Flags::WIDE_CHAR);
            text.clear();
            text.push(cell.c);
            if let Some(z) = zw {
                text.extend(z.iter().filter(|c| !is_mark_char(**c)));
            }
            let style = (if bold { BOLD } else { 0 }) | (if f.contains(Flags::ITALIC) { ITALIC } else { 0 });
            g.glyph = r.glyph(&text, style, wide);
            if wide && is_emoji(cell.c, zw) {
                g.flags |= flag::COLOR;
            }
            prev_slot = if wide { g.glyph } else { 0 };
            chars[i] = cell.c;
        } else {
            prev_slot = 0;
        }
        if let Some(sel) = &selection {
            if sel.contains(item.point) {
                g.bg = mix(g.bg, pal.selection, 0.55);
            }
        }
        plain[i] = default_colors && g.flags & flag::IMAGE == 0;
        out[i] = g;
    }

    // Resaltado: solo lo que llego sin color propio, y no en la pantalla alternativa.
    if let Some(h) = &v.highlighter {
        if !content.mode.contains(TermMode::ALT_SCREEN) {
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
                if !(0..cols).any(|c| plain[base + c] && chars[base + c] != ' ') {
                    continue;
                }
                line.clear();
                starts.clear();
                for c in 0..cols {
                    starts.push(line.len());
                    if !spacer[base + c] {
                        line.push(chars[base + c]);
                    }
                }
                starts.push(line.len());
                h.spans(&line, &mut spans);
                for &(s, e, t) in &spans {
                    let color = tone(t);
                    for c in 0..cols {
                        if starts[c] >= s && starts[c] < e && plain[base + c] {
                            out[base + c].fg = color;
                        }
                    }
                }
            }
        }
    }

    // Coincidencias de la busqueda que se ven.
    if let Some(s) = v.search.as_mut() {
        if let Some(re) = s.regex.as_mut() {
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
                            out[i].bg = pal.accent;
                            out[i].fg = pal.bg;
                        } else {
                            out[i].bg = hit;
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
    }

    // Enlace bajo el mouse: subrayado.
    if let Some(l) = &v.link {
        if l.row < rows {
            for c in l.from..=l.to.min(cols - 1) {
                out[l.row * cols + c].flags |= flag::UNDERLINE;
            }
        }
    }

    // Cursor.
    let cur = content.cursor;
    let crow = cur.point.line.0 + offset;
    if crow >= 0 && (crow as usize) < rows && cur.shape != CursorShape::Hidden && v.search.is_none() {
        let i = crow as usize * cols + cur.point.column.0.min(cols - 1);
        let wide = term.grid()[cur.point].flags.contains(Flags::WIDE_CHAR) && cur.point.column.0 + 1 < cols;
        let targets: &[usize] = if wide { &[i, i + 1] } else { &[i] };
        for &t in targets {
            let c = &mut out[t];
            if !v.focused {
                c.flags |= flag::CURSOR_HOLLOW;
            } else if v.cursor_on {
                match cur.shape {
                    CursorShape::Beam => c.flags |= flag::CURSOR_BAR,
                    CursorShape::Underline => c.flags |= flag::CURSOR_UNDER,
                    CursorShape::HollowBlock => c.flags |= flag::CURSOR_HOLLOW,
                    _ => {
                        c.bg = pal.cursor;
                        c.fg = if c.flags & flag::IMAGE != 0 { c.fg } else { pal.bg };
                    }
                }
            }
        }
    }

    // Paneles de Etherm encima de la grilla.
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
    if let Some(m) = &v.message {
        let w = m.chars().count() + 2;
        let col0 = cols.saturating_sub(w) / 2;
        let row = rows / 2;
        fill(out, cols, row, col0, w, pal.bg, pal.accent, r);
        put(out, cols, row, col0 + 1, m, pal.bg, pal.accent, r);
    }
    emu.visible_marks = marks;
}

fn fill(out: &mut [GpuCell], cols: usize, row: usize, col: usize, n: usize, fg: u32, bg: u32, _r: &mut Renderer) {
    for c in col..(col + n).min(cols) {
        if let Some(cell) = out.get_mut(row * cols + c) {
            *cell = GpuCell { glyph: 0, fg, bg, flags: 0, ul: 0 };
        }
    }
}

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
