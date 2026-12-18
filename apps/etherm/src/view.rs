//! Arma el cuadro: de la grilla de la emulacion al arreglo de celdas que sube el renderer
//! (colores ya resueltos, glifo del atlas, marcas), con la seleccion y el cursor. Lo que Etherm
//! pinta encima (resaltado, busqueda, enlace bajo el mouse, paneles) esta en overlay.rs.
//!
//! Tambien guarda la apariencia que publico la ventana (`set_look`, de `[appearance]`,
//! `[cursor]` y `[window]`): la leen este archivo (cursor, contraste minimo, negrita, texto
//! atenuado), chrome.rs (margen y relleno del panel) y render.rs (transparencia).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor};

use crate::config::sections::appearance::{self, Unfocused};
use crate::config::{resolve_color, Config, Palette};
use crate::emu::{cell_mark, image_cell, is_mark_char, is_mark_color, xterm256, Emu, Mark, IMAGE_CELL};
use crate::highlight::Highlighter;
use crate::links::Link;
use crate::overlay;
use crate::render::{flag, GpuCell, Renderer, BOLD, ITALIC, SPILL};

pub struct Search {
    pub query: String,
    pub regex: Option<RegexSearch>,
    /// La coincidencia elegida (Enter / Shift+Enter): inicio y fin en coordenadas de la grilla.
    pub current: Option<(Point, Point)>,
    pub found: bool,
}

pub struct ViewState {
    pub focused: bool,
    pub cursor_on: bool,
    pub link: Option<Link>,
    pub search: Option<Search>,
    pub highlighter: Option<Highlighter>,
    pub hud: Option<String>,
    pub message: Option<String>,
    /// Un problema de la config (`etherm.toml:3:7: ...`), abajo a la izquierda.
    pub notice: Option<String>,
    /// El modo pistas abierto (hints.rs, paquete C).
    #[allow(dead_code)]
    pub hints: Option<crate::hints::Hints>,
}

/// La apariencia de la ventana: copia de las tablas de la config que se leen al dibujar.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub appearance: appearance::Appearance,
    pub cursor: appearance::Cursor,
    pub window: appearance::Window,
}

impl Look {
    /// El fondo deja ver lo de atras (`window.opacity` < 1).
    pub fn translucent(&self) -> bool {
        self.window.opacity < 0.999
    }

    /// Opacidad del fondo, 0..1.
    pub fn opacity(&self) -> f32 {
        (self.window.opacity as f32).clamp(0.0, 1.0)
    }
}

thread_local! {
    static LOOK: RefCell<Rc<Look>> = RefCell::new(Rc::new(Look::default()));
    /// Contraste minimo: (letra, fondo) -> letra corregida (se vacia al cambiar la apariencia).
    static CONTRAST: RefCell<HashMap<(u32, u32), u32>> = RefCell::new(HashMap::new());
}

/// La apariencia publicada (la de por defecto hasta que la ventana publique la suya).
pub fn look() -> Rc<Look> {
    LOOK.with(|l| l.borrow().clone())
}

/// La ventana publica la apariencia de `cfg` (al arrancar, antes de medir la ventana, y en cada
/// recarga de la config).
pub fn set_look(cfg: &Config) {
    set_look_for(cfg, cfg);
}

/// Igual, con `[appearance]` y `[cursor]` de `own` (la config del perfil de la pestaña que se ve,
/// con sus opciones propias) y `[window]` de la ventana: el marco, el relleno y la barra son uno
/// para todas las pestañas.
pub fn set_look_for(cfg: &Config, own: &Config) {
    let l = Look { appearance: own.appearance.clone(), cursor: own.cursor.clone(), window: cfg.window.clone() };
    CONTRAST.with(|c| c.borrow_mut().clear());
    LOOK.with(|g| *g.borrow_mut() = Rc::new(l));
}

/// Periodo del timer de parpadeo. Sin parpadeo, el maximo de Windows (24 dias): no hace falta
/// tocar el timer, y el cursor se dibuja prendido igual (`build`).
pub fn blink_ms() -> u32 {
    let c = &look().cursor;
    if c.blink {
        c.blink_ms.clamp(50, 10_000)
    } else {
        0x7FFF_FFFF
    }
}

/// Si se ve la barra de desplazamiento (`window.scrollbar`); `auto`: lo que decide la ventana
/// (mientras se desplaza o la vista no esta abajo).
pub fn scrollbar(auto: bool) -> bool {
    match look().window.scrollbar {
        appearance::Scrollbar::Auto => auto,
        appearance::Scrollbar::Always => true,
        appearance::Scrollbar::Never => false,
    }
}

/// Luminancia relativa (WCAG 2) de un color sRGB.
fn lum(c: u32) -> f32 {
    let ch = |s: u32| {
        let v = ((c >> s) & 255) as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// Relacion de contraste WCAG entre dos colores (1 a 21).
pub(crate) fn contrast(a: u32, b: u32) -> f32 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// La letra `fg` lo menos cambiada posible para que tenga contraste `min` contra `bg`: se acerca
/// al blanco o al negro (el que llegue, o el que mas contraste de si ninguno llega), como el
/// "minimum contrast" de iTerm2 y Ghostty.
pub(crate) fn ensure_contrast(fg: u32, bg: u32, min: f32) -> u32 {
    if contrast(fg, bg) >= min {
        return fg;
    }
    let toward = |target: u32| -> (u32, f32) {
        if contrast(target, bg) < min {
            return (target, contrast(target, bg));
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..12 {
            let mid = (lo + hi) / 2.0;
            if contrast(mix(fg, target, mid), bg) >= min {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let c = mix(fg, target, hi);
        (c, contrast(c, bg))
    };
    let (w, cw) = toward(0xFFFFFF);
    let (b, cb) = toward(0x000000);
    match (cw >= min, cb >= min) {
        // Las dos llegan: la que menos se aleja del color original (en luminancia).
        (true, true) => {
            if (lum(w) - lum(fg)).abs() <= (lum(b) - lum(fg)).abs() {
                w
            } else {
                b
            }
        }
        (true, false) => w,
        (false, true) => b,
        _ => {
            if cw >= cb {
                w
            } else {
                b
            }
        }
    }
}

/// El estilo de cursor al que vuelve DECSCUSR 0 (`cursor.shape`).
fn cursor_style(shape: appearance::CursorShape) -> CursorStyle {
    let shape = match shape {
        appearance::CursorShape::Block => CursorShape::Block,
        appearance::CursorShape::Bar => CursorShape::Beam,
        appearance::CursorShape::Underline => CursorShape::Underline,
        appearance::CursorShape::Hollow => CursorShape::HollowBlock,
    };
    // Como el de alacritty por defecto (sin parpadeo propio: el parpadeo es el timer de la ventana).
    CursorStyle { shape, blinking: false }
}

pub(crate) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 255) as f32;
        let y = ((b >> s) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

pub(crate) fn luma(c: u32) -> f32 {
    (((c >> 16) & 255) as f32 * 0.299 + ((c >> 8) & 255) as f32 * 0.587 + (c & 255) as f32 * 0.114) / 255.0
}

struct Resolver<'a> {
    pal: &'a Palette,
    colors: &'a Colors,
    /// `appearance.bold_is_bright` y `appearance.faint_mix`.
    bright: bool,
    faint: f32,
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
            i @ 259..=266 => mix(self.idx(i - 259), bg_default, self.faint),
            267 => o(256).unwrap_or(fg_default),
            _ => mix(o(256).unwrap_or(fg_default), bg_default, self.faint),
        }
    }

    fn color(&self, c: Color, bold: bool) -> u32 {
        let bold = bold && self.bright;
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

/// Los emoji del plano basico que salen a color sin pedirlo (Emoji_Presentation de Unicode, todos
/// anchos): ✅ ❌ ⭐ ✨ ⌛ ☕ ⚽... Sin esta lista se teñian con el color de la letra (✅ gris). ⚡
/// (26A1) no: la dibuja Symbols Nerd Font, de un color (el icono de oh-my-posh).
const BMP_EMOJI: [(u32, u32); 32] = [
    (0x231A, 0x231B), (0x23E9, 0x23EC), (0x23F0, 0x23F0), (0x23F3, 0x23F3), (0x25FD, 0x25FE), (0x2614, 0x2615),
    (0x2648, 0x2653), (0x267F, 0x267F), (0x2693, 0x2693), (0x26AA, 0x26AB), (0x26BD, 0x26BE), (0x26C4, 0x26C5),
    (0x26CE, 0x26CE), (0x26D4, 0x26D4), (0x26EA, 0x26EA), (0x26F2, 0x26F3), (0x26F5, 0x26F5), (0x26FA, 0x26FA),
    (0x26FD, 0x26FD), (0x2705, 0x2705), (0x270A, 0x270B), (0x2728, 0x2728), (0x274C, 0x274C), (0x274E, 0x274E),
    (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797), (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2B1B, 0x2B1C),
    (0x2B50, 0x2B50), (0x2B55, 0x2B55),
];

fn is_emoji(c: char, extra: Option<&[char]>) -> bool {
    let v = c as u32;
    (0x1F000..=0x1FAFF).contains(&v) || BMP_EMOJI.iter().any(|&(a, b)| (a..=b).contains(&v)) || extra.is_some_and(|z| z.contains(&'\u{FE0F}'))
}

/// Celdas del cuadro en `out` (columnas x filas). Devuelve si hubo que vaciar el atlas.
pub fn build(emu: &mut Emu, r: &mut Renderer, v: &mut ViewState, pal: &Palette, out: &mut Vec<GpuCell>) {
    let look = look();
    r.live_begin();
    // La forma a la que vuelve el cursor cuando la aplicacion no pide otra (o pide DECSCUSR 0).
    emu.set_cursor_default(cursor_style(look.cursor.shape));
    let cursor_color = resolve_color(&look.cursor.color, pal);
    r.fx = crate::render::Fx { cursor: Some(cursor_color), opacity: look.opacity(), dim: if v.focused { 0.0 } else { look.window.unfocused_dim as f32 } };
    // Celdas marca que ya no son del cover (algo escribio encima, un ancho menor partio sus filas):
    // van sin su color, asi el overlay del diseño no dibuja sobre lo que haya ahi.
    let stale_marks = (!emu.cover_marks_ok()).then_some(emu.cover_shift as usize);
    // Sin el overlay del diseño del cover dibujando (otro en su lugar, uno que fallo o que todavia se
    // lee, WARP) nadie tapa las marcas: todas en blanco.
    let no_art = !r.over.draws_art();
    let term = &emu.term;
    let cols = term.columns();
    let rows = term.screen_lines();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let res = Resolver { pal, colors: content.colors, bright: look.appearance.bold_is_bright, faint: look.appearance.faint_mix as f32 };
    let blank = GpuCell { glyph: 0, fg: pal.fg, bg: pal.bg, flags: 0, ul: 0 };
    out.clear();
    out.resize(cols * rows, blank);
    // Por celda: si la letra es la de por defecto (se puede resaltar) y el caracter (para el texto).
    let mut plain = vec![false; cols * rows];
    let mut chars = vec![' '; cols * rows];
    let mut spacer = vec![false; cols * rows];
    let mut spills = vec![false; cols * rows];
    let selection = content.selection;
    let mut prev_slot = 0u32;
    // El icono de la celda anterior, que sigue en esta (un espacio).
    let mut spill_slot = 0u32;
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
        let spilled = std::mem::take(&mut spill_slot);
        let bold = f.contains(Flags::BOLD);
        let mut fg = res.color(cell.fg, bold);
        let mut bg = res.color(cell.bg, false);
        if f.contains(Flags::DIM) {
            fg = mix(fg, bg, res.faint);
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
            let at = match emu.images.map.get(&id) {
                Some(img) => r.image(id, img),
                None => emu.images.live.get(&id).and_then(|l| r.live(l)),
            };
            if let Some((ox, oy)) = at {
                g.glyph = (ox + tc * IMAGE_CELL.0) | ((oy + tr * IMAGE_CELL.1) << 16);
                g.flags |= flag::IMAGE;
            }
        } else if cell.c != ' ' && cell.c != '\0' {
            let zw = cell.zerowidth();
            let mut wide = f.contains(Flags::WIDE_CHAR);
            // Un icono de Nerd Font seguido de un espacio sigue en esa celda (Windows Terminal y
            // WezTerm hacen lo mismo): entero, del tamaño de la letra.
            let spill = !wide && zw.is_none() && crate::render::spills(cell.c) && item.point.column.0 + 1 < cols && {
                let next = &term.grid()[Point::new(item.point.line, item.point.column + 1)];
                matches!(next.c, ' ' | '\0') && !next.flags.intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            };
            wide |= spill;
            text.clear();
            text.push(cell.c);
            if let Some(z) = zw {
                text.extend(z.iter().filter(|c| !is_mark_char(**c)));
            }
            let style = (if bold { BOLD } else { 0 }) | (if f.contains(Flags::ITALIC) { ITALIC } else { 0 }) | (if spill { SPILL } else { 0 });
            g.glyph = r.glyph(&text, style, wide);
            if wide && is_emoji(cell.c, zw) {
                g.flags |= flag::COLOR;
            }
            prev_slot = if wide && !spill { g.glyph } else { 0 };
            spill_slot = if spill { g.glyph } else { 0 };
            spills[i] = spill;
            chars[i] = cell.c;
        } else {
            prev_slot = 0;
            // La mitad derecha del icono de al lado, con su color; el fondo sigue siendo el suyo.
            if spilled != 0 && i > 0 {
                g.glyph = spilled + 1;
                g.fg = out[i - 1].fg;
                spacer[i] = true;
            }
        }
        if let Some(sel) = &selection {
            if sel.contains(item.point) {
                g.bg = mix(g.bg, pal.selection, 0.55);
            }
        }
        // Sin el overlay que la tapaba, la marca tampoco se ve: fondo del esquema y la letra del color
        // del fondo.
        if no_art || stale_marks == Some(item.point.column.0) {
            if is_mark_color(g.bg & 0xFF_FFFF) {
                g.bg = pal.bg;
            }
            if is_mark_color(g.fg & 0xFF_FFFF) {
                g.fg = g.bg;
            }
        }
        plain[i] = default_colors && g.flags & flag::IMAGE == 0;
        out[i] = g;
    }

    // Encima de las celdas (overlay.rs): resaltado (no en la pantalla alternativa), coincidencias
    // de la busqueda, enlace bajo el mouse y pistas.
    let mut f = overlay::Frame { out: &mut out[..], cols, rows, plain: &plain, chars: &chars, spacer: &spacer, spill: &spills };
    if let Some(h) = &v.highlighter {
        if !content.mode.contains(TermMode::ALT_SCREEN) {
            overlay::highlight(&mut f, h, pal, r);
        }
    }
    if let Some(s) = v.search.as_mut() {
        overlay::search(&mut f, term, offset, s, pal);
    }
    if let Some(l) = &v.link {
        overlay::link(&mut f, l);
    }
    overlay::hints(&mut f, emu, v, pal, r);

    // Contraste minimo (`appearance.minimum_contrast`): solo las celdas con letra; los colores ya
    // corregidos se recuerdan (son pocos pares distintos por pantalla).
    let min = look.appearance.minimum_contrast as f32;
    if min > 1.0 {
        CONTRAST.with(|cache| {
            let mut cache = cache.borrow_mut();
            // Las celdas seguidas suelen tener los mismos colores: el ultimo par sin buscarlo.
            let mut last = (u32::MAX, u32::MAX, 0u32);
            for c in out.iter_mut() {
                if c.glyph != 0 && c.flags & (flag::IMAGE | flag::COLOR) == 0 && c.fg != c.bg {
                    if (c.fg, c.bg) != (last.0, last.1) {
                        let fixed = *cache.entry((c.fg, c.bg)).or_insert_with(|| ensure_contrast(c.fg, c.bg, min));
                        last = (c.fg, c.bg, fixed);
                    }
                    c.fg = last.2;
                }
            }
        });
    }

    // Cursor.
    let cur = content.cursor;
    let crow = cur.point.line.0 + offset;
    r.cursor_cell = None;
    if crow >= 0 && (crow as usize) < rows && cur.shape != CursorShape::Hidden && v.search.is_none() {
        let i = crow as usize * cols + cur.point.column.0.min(cols - 1);
        let wide = term.grid()[cur.point].flags.contains(Flags::WIDE_CHAR) && cur.point.column.0 + 1 < cols;
        let targets: &[usize] = if wide { &[i, i + 1] } else { &[i] };
        r.cursor_cell = Some((i % cols, crow as usize, wide));
        let text = resolve_color(&look.cursor.text_color, pal);
        // Sin foco: hueco (lo de siempre), igual que con foco (sin parpadear) o nada.
        let (shape, on) = match (v.focused, look.cursor.unfocused) {
            (true, _) => (cur.shape, v.cursor_on || !look.cursor.blink),
            (false, Unfocused::Hollow) => (CursorShape::HollowBlock, true),
            (false, Unfocused::Same) => (cur.shape, true),
            (false, Unfocused::Hidden) => (cur.shape, false),
        };
        for &t in targets {
            let c = &mut out[t];
            if on {
                match shape {
                    CursorShape::Beam => c.flags |= flag::CURSOR_BAR,
                    CursorShape::Underline => c.flags |= flag::CURSOR_UNDER,
                    CursorShape::HollowBlock => c.flags |= flag::CURSOR_HOLLOW,
                    _ => {
                        c.bg = cursor_color;
                        c.fg = if c.flags & flag::IMAGE != 0 { c.fg } else { text };
                    }
                }
            }
        }
    }

    // Paneles de Etherm encima de la grilla.
    overlay::panels(out, cols, rows, v, pal, r);
    emu.visible_marks = marks;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_in_color() {
        for c in ['🚀', '✅', '❌', '⭐', '✨', '⌛', '☕'] {
            assert!(is_emoji(c, None), "{c}");
        }
        // ⚡ es de Symbols Nerd Font; las flechas y los signos de texto, de la letra.
        for c in ['⚡', '❯', '✓', '→', 'a'] {
            assert!(!is_emoji(c, None), "{c}");
        }
        assert!(is_emoji('❤', Some(&['\u{FE0F}'])));
    }

    #[test]
    fn minimum_contrast() {
        // Ya alcanza: igual.
        assert_eq!(ensure_contrast(0xFFFFFF, 0x000000, 4.5), 0xFFFFFF);
        // Gris oscuro sobre negro: sube hasta 4,5 y no mas.
        let c = ensure_contrast(0x303030, 0x0C0C0C, 4.5);
        assert!(contrast(c, 0x0C0C0C) >= 4.5 && contrast(c, 0x0C0C0C) < 4.8, "{c:06x}");
        // Sobre blanco va hacia el negro.
        let c = ensure_contrast(0xE0E0E0, 0xFFFFFF, 3.0);
        assert!(contrast(c, 0xFFFFFF) >= 3.0 && lum(c) < lum(0xE0E0E0));
        // Imposible (21 sobre gris medio): el mas contrastado de los dos extremos.
        assert!(matches!(ensure_contrast(0x777777, 0x777777, 21.0), 0x000000 | 0xFFFFFF));
    }

    #[test]
    fn look_defaults_keep_today() {
        let l = Look::default();
        assert!(!l.translucent());
        assert_eq!(cursor_style(l.cursor.shape), CursorStyle::default());
        assert!(scrollbar(true) && !scrollbar(false));
        assert_eq!(blink_ms(), 530);
    }
}