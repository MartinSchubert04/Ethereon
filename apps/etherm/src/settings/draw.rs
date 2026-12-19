//! El dibujo del cajon de settings (y las piezas que usa la paleta de comandos): rectangulos
//! redondeados y textos del atlas de la interfaz, en pixeles CSS de Ethereon pasados a la pantalla
//! con la escala del monitor, como chrome.rs. Los colores salen de la paleta de ahora con las
//! proporciones del tema neovim (`chrome::Colors`), asi el cajon cambia con el esquema que se
//! esta eligiendo.
//!
//! Cada cuadro se arma de nuevo: primero se miden las filas (la enfocada se abre con su ayuda),
//! despues se ajusta el desplazamiento y se dibuja solo lo que se ve, recortado entre el buscador y
//! el pie. Las zonas que se pueden tocar quedan en `Drawer::hits`.

use std::time::Duration;

use super::rows::{Btn, Row, RowKind, SegField, Target};
use super::textfield::TextField;
use super::{Drawer, Edits, Foot, Hit, Popup, Recording, Zone, FOOT, REFS};
use crate::chrome::{Colors, Geom};
use crate::config::schema::{Kind, Section, Value};
use crate::config::{self, Apply, Config, Palette, Style};
use crate::keys;
use crate::render::Renderer;
use crate::ui::{Face, Icon, Quad, Sprite};

/// Ancho del cajon y de su columna de secciones, en px CSS.
pub const WIDTH: f32 = 540.0;
pub const RAIL: f32 = 156.0;
const HEAD: f32 = 46.0;
const SEARCH_H: f32 = 30.0;
const FOOT_H: f32 = 40.0;
const ROW: f32 = 32.0;
const PAD: f32 = 14.0;
pub const FS: f32 = 12.5;
pub const FS_SM: f32 = 11.5;
const FS_TITLE: f32 = 13.0;
pub const LINE: f32 = 16.0;
const RADIUS: f32 = 6.0;
const RADIUS_SM: f32 = 4.0;
/// Lo que tarda en aparecer.
pub const ANIM: Duration = Duration::from_millis(180);

pub const OPAQUE: u32 = 0xFF00_0000;

pub fn alpha(c: u32, a: f32) -> u32 {
    (((a.clamp(0.0, 1.0) * 255.0).round() as u32) << 24) | (c & 0xFF_FFFF)
}

/// Los colores de settings: los de la barra mas los de avisos.
pub struct Theme {
    pub c: Colors,
    pub float: u32,
    pub warn: u32,
    pub err: u32,
    pub bg: u32,
}

impl Theme {
    pub fn new(p: &Palette) -> Self {
        let c = Colors::new(p);
        Theme { float: crate::view::mix(p.bg, p.fg, 0.045), warn: p.ansi[3], err: p.ansi[1], bg: p.bg, c }
    }
}

/// Dibuja en px CSS; todo lo que agrega lleva el recorte de ahora.
pub struct Pen<'a> {
    pub s: f32,
    pub q: &'a mut Vec<Quad>,
    pub clip: [f32; 2],
}

impl Pen<'_> {
    pub fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    pub fn hair(&self) -> f32 {
        self.s.floor().max(1.0)
    }

    fn push(&mut self, mut q: Quad) {
        q.clip = self.clip;
        self.q.push(q);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: u32, radius: f32) -> [f32; 4] {
        let r = [self.px(x), self.px(y), self.px(x + w), self.px(y + h)];
        if fill >> 24 != 0 {
            let radius = radius * self.s;
            self.push(Quad { rect: r, fill, radius, ..Default::default() });
        }
        r
    }

    pub fn framed(&mut self, x: f32, y: f32, w: f32, h: f32, fill: u32, border: u32, radius: f32) -> [f32; 4] {
        let r = [self.px(x), self.px(y), self.px(x + w), self.px(y + h)];
        let (bw, radius) = (self.hair(), radius * self.s);
        self.push(Quad { rect: r, fill, border, border_w: bw, radius, ..Default::default() });
        r
    }

    /// Degrade horizontal de `a` a `b`.
    pub fn grad(&mut self, x: f32, y: f32, w: f32, h: f32, a: u32, b: u32, radius: f32) {
        let r = [self.px(x), self.px(y), self.px(x + w), self.px(y + h)];
        let radius = radius * self.s;
        self.push(Quad { rect: r, fill: a, fill2: b, radius, ..Default::default() });
    }

    pub fn sprite(&mut self, sp: Sprite, x: f32, y: f32, tint: u32) {
        let x = x.round() - sp.lead as f32;
        let y = y.round();
        self.push(Quad { rect: [x, y, x + sp.w as f32, y + sp.h as f32], uv: [sp.x as f32, sp.y as f32], tint, ..Default::default() });
    }

    /// Texto con el borde izquierdo en `x` y centrado en `cy` (px CSS). Devuelve el ancho.
    pub fn text(&mut self, r: &mut Renderer, t: &str, size: f32, face: &Face, x: f32, cy: f32, color: u32) -> f32 {
        if t.is_empty() {
            return 0.0;
        }
        let s = self.s;
        match r.ui_text_face(t, size * s, face) {
            Some(sp) => {
                self.sprite(sp, x * s, cy * s - sp.h as f32 / 2.0, color);
                sp.adv / s
            }
            None => 0.0,
        }
    }

    /// Como `text`, cortado con "…" si no entra en `max` px CSS.
    pub fn text_max(&mut self, r: &mut Renderer, t: &str, size: f32, face: &Face, x: f32, cy: f32, max: f32, color: u32) -> f32 {
        let short = fit(r, t, size, face, max, self.s);
        self.text(r, &short, size, face, x, cy, color)
    }

    /// Texto con el borde derecho en `x1`.
    pub fn text_right(&mut self, r: &mut Renderer, t: &str, size: f32, face: &Face, x1: f32, cy: f32, color: u32) -> f32 {
        let w = measure(r, t, size, face, self.s);
        self.text(r, t, size, face, x1 - w, cy, color);
        w
    }

    pub fn icon(&mut self, r: &mut Renderer, icon: Icon, size: f32, cx: f32, cy: f32, color: u32) {
        let s = self.s;
        if let Some(sp) = r.ui_icon(icon, size * s) {
            self.sprite(sp, (cx - size / 2.0) * s, (cy - size / 2.0) * s, color);
        }
    }
}

/// Ancho de un texto en px CSS.
pub fn measure(r: &mut Renderer, t: &str, size: f32, face: &Face, s: f32) -> f32 {
    if t.is_empty() {
        return 0.0;
    }
    r.ui_text_face(t, size * s, face).map(|sp| sp.adv / s).unwrap_or(0.0)
}

/// Ancho de un caracter de la fuente de la interfaz (monoespaciada).
pub fn char_w(r: &mut Renderer, size: f32, s: f32) -> f32 {
    measure(r, "0", size, &Face::Regular, s).max(1.0)
}

/// El texto que entra en `max` px CSS (con "…" al final si se corta).
pub fn fit(r: &mut Renderer, t: &str, size: f32, face: &Face, max: f32, s: f32) -> String {
    let w = measure(r, t, size, face, s);
    if w <= max + 0.5 {
        return t.to_string();
    }
    let n = t.chars().count().max(1);
    let keep = ((max / (w / n as f32)).floor() as usize).saturating_sub(1);
    if keep == 0 {
        return String::new();
    }
    t.chars().take(keep).collect::<String>().trim_end().to_string() + "…"
}

/// Parte un texto en lineas de hasta `n` caracteres, por palabras.
pub fn wrap(text: &str, n: usize) -> Vec<String> {
    let n = n.max(8);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let (lw, ww) = (line.chars().count(), word.chars().count());
            if lw > 0 && lw + 1 + ww > n {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line += word;
            while line.chars().count() > n {
                let head: String = line.chars().take(n).collect();
                line = line.chars().skip(n).collect();
                out.push(head);
            }
        }
        out.push(line);
    }
    out
}

/// La parte visible de un rectangulo dentro del recorte vertical (para las zonas del mouse).
pub fn vis(r: [f32; 4], clip: [f32; 2]) -> Option<[f32; 4]> {
    if clip == [0.0, 0.0] {
        return Some(r);
    }
    let (y0, y1) = (r[1].max(clip[0]), r[3].min(clip[1]));
    (y1 > y0).then_some([r[0], y0, r[2], y1])
}

/// Un campo de texto: el valor (o lo que se esta escribiendo, con cursor y seleccion) o un texto
/// de ejemplo apagado.
#[allow(clippy::too_many_arguments)]
pub fn field(p: &mut Pen, r: &mut Renderer, th: &Theme, x: f32, y: f32, w: f32, h: f32, edit: Option<&TextField>, text: &str, placeholder: &str, focused: bool, bad: bool) -> [f32; 4] {
    let border = if bad { OPAQUE | th.err } else if focused { OPAQUE | th.c.accent } else { OPAQUE | th.c.line };
    let rr = p.framed(x, y, w, h, OPAQUE | th.c.bar, border, RADIUS_SM);
    let cy = y + h / 2.0;
    let tx = x + 8.0;
    let room = w - 16.0;
    match edit {
        Some(f) => {
            let cw = char_w(r, FS, p.s);
            let cap = ((room / cw).floor() as usize).max(1);
            let first = f.caret.saturating_sub(cap.saturating_sub(1));
            let shown: String = f.text.chars().skip(first).take(cap).collect();
            let (a, b) = f.selection();
            if a != b {
                let (a, b) = (a.max(first) - first, b.max(first) - first);
                let (a, b) = (a.min(cap), b.min(cap));
                p.rect(tx + a as f32 * cw, y + 5.0, (b - a) as f32 * cw, h - 10.0, alpha(th.c.accent, 0.28), 2.0);
            }
            p.text(r, &shown, FS, &Face::Regular, tx, cy, OPAQUE | th.c.text);
            let cx = tx + (f.caret - first) as f32 * cw;
            let x0 = p.px(cx);
            let hair = p.hair();
            let (y0, y1) = (p.px(y + 6.0), p.px(y + h - 6.0));
            let clip = p.clip;
            p.q.push(Quad { rect: [x0, y0, x0 + hair, y1], fill: OPAQUE | th.c.text, clip, ..Default::default() });
        }
        None if text.is_empty() => {
            p.text_max(r, placeholder, FS, &Face::Regular, tx, cy, room, OPAQUE | th.c.text3);
        }
        None => {
            p.text_max(r, text, FS, &Face::Regular, tx, cy, room, OPAQUE | th.c.text);
        }
    }
    rr
}

/// Un atajo en su cajita (`Ctrl+Shift+T`).
pub fn chip(p: &mut Pen, r: &mut Renderer, th: &Theme, x1: f32, cy: f32, text: &str, on: bool, accent: bool) -> [f32; 4] {
    let w = measure(r, text, FS_SM, &Face::Regular, p.s) + 12.0;
    let x = x1 - w;
    let border = if on { OPAQUE | th.c.accent } else { OPAQUE | th.c.line_strong };
    let fill = if accent { alpha(th.c.accent, 0.16) } else { OPAQUE | th.c.panel2 };
    let rr = p.framed(x, cy - 10.0, w, 20.0, fill, border, RADIUS_SM);
    p.text(r, text, FS_SM, &Face::Regular, x + 6.0, cy, OPAQUE | if accent || on { th.c.text } else { th.c.text2 });
    rr
}

/// Muestra de un esquema: el fondo con cuatro colores encima.
pub fn swatch(p: &mut Pen, th: &Theme, x: f32, cy: f32, pal: &Palette) {
    p.framed(x, cy - 8.0, 28.0, 16.0, OPAQUE | pal.bg, OPAQUE | th.c.line_strong, 3.0);
    for (i, c) in [pal.fg, pal.ansi[1], pal.ansi[2], pal.ansi[4]].iter().enumerate() {
        p.rect(x + 4.0 + i as f32 * 5.5, cy - 2.5, 4.0, 5.0, OPAQUE | c, 1.0);
    }
}

/// El nombre que se muestra de un esquema.
pub fn scheme_name(id: &str) -> String {
    if let Some(b) = config::schemes::builtins().find(|b| b.id == id) {
        return b.name.to_string();
    }
    if let Some(n) = id.strip_prefix("athanor:") {
        return format!("athanor {n}");
    }
    id.to_string()
}

/// El valor que muestra una fila, como texto, y si es el automatico (se muestra apagado).
fn shown(kind: Kind, target: &Target, cfg: &Config, base: &Style) -> (String, bool) {
    let v = target.get(cfg);
    let listed = matches!(kind, Kind::Choice(c) if c.iter().any(|(k, _)| *k == "auto"));
    let auto = match &v {
        None => true,
        Some(Value::Str(s)) => s == "auto" && !listed,
        _ => false,
    };
    if !auto {
        let v = v.unwrap();
        return (
            match kind {
                Kind::Scheme => scheme_name(v.as_str().unwrap_or("")),
                _ => super::show_value(kind, &v),
            },
            false,
        );
    }
    let inherited = matches!(target, Target::Path(..));
    let eff = super::effective(&target.window_key(), base, cfg);
    let text = match (inherited, eff) {
        (true, _) => "Same as the window".to_string(),
        (false, Some(e)) => format!("Auto · {}", super::show_value(kind, &e)),
        (false, None) => "Auto".to_string(),
    };
    (text, true)
}

/// Lo que esta enfocado o bajo el mouse en una fila.
fn row_of(h: Option<Hit>) -> Option<usize> {
    match h? {
        Hit::Row(i) | Hit::Ctl(i) | Hit::Seg(i, _) | Hit::Slider(i) | Hit::Reset(i) | Hit::Remove(i) | Hit::Chip(i, _) => Some(i),
        _ => None,
    }
}

/// Lo que dice la segunda linea de la fila abierta: la clave y cuando se aplica.
fn key_line(row: &Row) -> String {
    match &row.kind {
        RowKind::Edit { target, .. } => {
            let s = target.setting();
            let mut t = target.id();
            if s.apply.has(Apply::RESTART) {
                t += " · after restarting Etherm";
            } else if s.apply.has(Apply::NEW_TABS) && !s.apply.has(Apply::PALETTE) {
                t += " · new tabs";
            }
            t
        }
        RowKind::Binding(a) => format!("keys · {}", a.id()),
        RowKind::Send(c) => format!("keys · \"{c}\""),
        _ => String::new(),
    }
}

/// Alto de cada fila (la enfocada se abre con la ayuda).
fn heights(d: &Drawer, r: &mut Renderer, s: f32, text_w: f32) -> Vec<f32> {
    let cw = char_w(r, FS_SM, s);
    let n = (text_w / cw).floor() as usize;
    d.rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let mut h = match row.kind {
                RowKind::Header(_) => 38.0,
                RowKind::Note => wrap(&row.label, n).len() as f32 * LINE + 10.0 + if row.help.is_empty() { 0.0 } else { wrap(&row.help, n).len() as f32 * LINE },
                _ => ROW,
            };
            let open = i == d.sel && d.zone == Zone::Rows && !matches!(row.kind, RowKind::Note | RowKind::Header(_));
            if open && !row.help.is_empty() && !matches!(row.kind, RowKind::Item { .. } | RowKind::Seg { .. }) {
                h += wrap(&row.help, n.saturating_sub(row.depth as usize * 2)).len() as f32 * LINE;
            }
            if open && !key_line(row).is_empty() {
                h += LINE;
            }
            if open && h > ROW {
                h += 6.0;
            }
            if d.note.as_ref().is_some_and(|(id, _)| *id == row.id()) {
                h += LINE + 2.0;
            }
            h
        })
        .collect()
}

pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub base: &'a Style,
    pub edits: Option<&'a Edits>,
    pub keymap: &'a keys::Keymap,
    pub pal: &'a Palette,
}

/// El marco de la vista previa del cover (a la izquierda del cajon) y lo que va abajo: Replay, el
/// tamaño de la ventana que muestra y por que no se ve o no saldria, si pasa.
fn cover_frame(d: &Drawer, r: &mut Renderer, p: &mut Pen, hits: &mut Vec<(Hit, [f32; 4])>, th: &Theme) {
    let Some(v) = d.cover.as_ref().filter(|v| v.on) else { return };
    let s = p.s;
    let f = v.frame.map(|x| x / s);
    let hair = p.hair() / s;
    p.framed(f[0] - hair, f[1] - hair, f[2] - f[0] + 2.0 * hair, f[3] - f[1] + 2.0 * hair, 0, OPAQUE | th.c.line_strong, 0.0);
    let cy = f[3] + 8.0 + 12.0;
    let mut x = f[0];
    if !v.shot.bytes.is_empty() {
        let w = measure(r, "Replay", FS_SM, &Face::Regular, s) + 34.0;
        let on = d.hover == Some(Hit::Replay);
        let rr = p.framed(x, cy - 12.0, w, 24.0, if on { th.c.hover } else { 0 }, OPAQUE | th.c.line_strong, RADIUS_SM);
        hits.push((Hit::Replay, rr));
        p.icon(r, Icon::Reset, 12.0, x + 14.0, cy, OPAQUE | if on { th.c.text } else { th.c.text2 });
        p.text(r, "Replay", FS_SM, &Face::Regular, x + 25.0, cy, OPAQUE | if on { th.c.text } else { th.c.text2 });
        x += w + 12.0;
    }
    if v.shot.cols > 0 {
        p.text_max(r, &format!("New window, {}×{}", v.shot.cols, v.shot.rows), FS_SM, &Face::Regular, x, cy, f[2] - x, OPAQUE | th.c.text3);
    }
    if let Some(n) = &v.shot.note {
        let cw = char_w(r, FS_SM, s);
        let mut y = cy + 12.0 + 8.0 + LINE / 2.0;
        for l in wrap(n, ((f[2] - f[0]) / cw).floor().max(8.0) as usize).iter().take(COVER_NOTE) {
            p.text(r, l, FS_SM, &Face::Regular, f[0], y, OPAQUE | th.c.text2);
            y += LINE;
        }
    }
}

/// Lo que se reserva abajo del marco de la vista previa (px CSS), segun si hay algo que avisar.
pub fn cover_caption(note: bool) -> f32 {
    8.0 + 24.0 + if note { 8.0 + COVER_NOTE as f32 * LINE } else { 0.0 } + 8.0
}
const COVER_NOTE: usize = 4;

/// Arma el cajon en `q`. `g`: la ventana; `t`: cuanto aparecio (0..1).
pub fn draw(d: &mut Drawer, r: &mut Renderer, q: &mut Vec<Quad>, g: Geom, cx: &Ctx, t: f32) {
    let s = g.s;
    let th = Theme::new(cx.pal);
    let win_w = g.w as f32 / s;
    let win_h = g.h as f32 / s;
    let top = g.bar_height() as f32 / s;
    let w = WIDTH.min(win_w);
    let x0 = win_w - w + (1.0 - t) * 16.0;
    d.x0 = ((win_w - w) * s).round();
    d.hits.clear();
    let start = q.len();
    let mut p = Pen { s, q, clip: [0.0, 0.0] };
    let mut hits: Vec<(Hit, [f32; 4])> = Vec::new();

    // Fondo y borde izquierdo.
    hits.push((Hit::Panel, p.rect(x0, top, w + 1.0, win_h - top, OPAQUE | th.float, 0.0)));
    let hair = p.hair() / s;
    p.rect(x0, top, hair, win_h - top, OPAQUE | th.c.line, 0.0);

    cover_frame(d, r, &mut p, &mut hits, &th);

    // Encabezado: titulo, This tab / Sample (o Preview) y cerrar.
    let hy = top + HEAD / 2.0;
    p.icon(r, Icon::Settings, 15.0, x0 + PAD + 7.5, hy, OPAQUE | th.c.text2);
    p.text(r, "Settings", FS_TITLE, &Face::Bold, x0 + PAD + 22.0, hy, OPAQUE | th.c.text);
    let close_x = x0 + w - 10.0 - 26.0;
    let on = d.hover == Some(Hit::Close);
    let rr = p.rect(close_x, hy - 13.0, 26.0, 26.0, if on { th.c.hover } else { 0 }, RADIUS_SM);
    hits.push((Hit::Close, rr));
    p.icon(r, Icon::X, 14.0, close_x + 13.0, hy, OPAQUE | if on { th.c.text } else { th.c.text2 });
    {
        let labels = ["This tab", if d.on_cover() { "Preview" } else { "Sample" }];
        let ws: Vec<f32> = labels.iter().map(|l| measure(r, l, FS_SM, &Face::Regular, s) + 16.0).collect();
        let total: f32 = ws.iter().sum::<f32>() + 4.0;
        let mut x = close_x - 8.0 - total;
        // "Compare" (mantenido) a la izquierda.
        let cl = "Compare";
        let cw = measure(r, cl, FS_SM, &Face::Regular, s) + 16.0;
        let on = d.hover == Some(Hit::Compare);
        let held = d.comparing;
        let fill = if held { OPAQUE | th.c.panel2 } else if on { th.c.hover } else { 0 };
        let rr = p.framed(x - 8.0 - cw, hy - 12.0, cw, 24.0, fill, OPAQUE | if held { th.c.accent } else { th.c.line }, RADIUS_SM);
        hits.push((Hit::Compare, rr));
        p.text(r, cl, FS_SM, &Face::Regular, x - cw, hy, OPAQUE | if held { th.c.accent } else if on { th.c.text } else { th.c.text3 });
        p.framed(x, hy - 12.0, total, 24.0, OPAQUE | th.c.bar, OPAQUE | th.c.line, RADIUS_SM);
        x += 2.0;
        for (k, l) in labels.iter().enumerate() {
            let sel = d.mode() == (k == 1);
            let hov = d.hover == Some(Hit::Mode(k == 1));
            let rr = p.rect(x, hy - 10.0, ws[k], 20.0, if sel { OPAQUE | th.c.panel2 } else if hov { th.c.hover } else { 0 }, 3.0);
            hits.push((Hit::Mode(k == 1), rr));
            p.text(r, l, FS_SM, &Face::Regular, x + 8.0, hy, OPAQUE | if sel { th.c.text } else { th.c.text3 });
            x += ws[k];
        }
    }

    // Buscador.
    let sy = top + HEAD;
    let sx = x0 + PAD;
    let sw = w - 2.0 * PAD;
    let focused = d.focused && d.zone == Zone::Search;
    let rr = field(&mut p, r, &th, sx, sy, sw, SEARCH_H, None, "", "", focused, false);
    hits.push((Hit::Search, rr));
    p.icon(r, Icon::Search, 14.0, sx + 14.0, sy + SEARCH_H / 2.0, OPAQUE | th.c.text3);
    let fx = sx + 26.0;
    let room = sw - 26.0 - 30.0;
    if focused || !d.search.text.is_empty() {
        let f = if focused { Some(&d.search) } else { None };
        // El campo sin su marco (ya esta dibujado): texto y cursor.
        draw_inline(&mut p, r, &th, fx, sy, room, SEARCH_H, f, &d.search.text);
    }
    if d.search.text.is_empty() {
        p.text(r, "Search settings", FS, &Face::Regular, fx + 2.0, sy + SEARCH_H / 2.0, OPAQUE | th.c.text3);
        if !focused {
            p.text_right(r, "Ctrl+F", FS_SM, &Face::Regular, sx + sw - 10.0, sy + SEARCH_H / 2.0, OPAQUE | th.c.text3);
        }
    }
    if !d.search.text.is_empty() {
        let bx = sx + sw - 26.0;
        let on = d.hover == Some(Hit::SearchClear);
        let rr = p.rect(bx, sy + 5.0, 20.0, 20.0, if on { th.c.hover } else { 0 }, RADIUS_SM);
        hits.push((Hit::SearchClear, rr));
        p.icon(r, Icon::X, 12.0, bx + 10.0, sy + SEARCH_H / 2.0, OPAQUE | th.c.text2);
    }

    let body_top = sy + SEARCH_H + 10.0;
    let msg_h = if d.message.is_some() { 26.0 } else { 0.0 };
    let body_bot = win_h - FOOT_H - msg_h;
    p.rect(x0 + hair, body_top - hair, w, hair, OPAQUE | th.c.line, 0.0);

    // Riel de secciones.
    let rail = if w >= 420.0 { RAIL } else { 0.0 };
    if rail > 0.0 {
        let searching = !d.search.text.trim().is_empty();
        let mut y = body_top + 6.0;
        for sec in super::rows::visible_sections() {
            let sel = !searching && sec == d.section;
            let hov = d.hover == Some(Hit::Rail(sec));
            let rr = if sel && d.focused && d.zone == Zone::Rail {
                p.framed(x0 + 6.0, y, rail - 12.0, 26.0, OPAQUE | th.c.panel2, OPAQUE | th.c.accent, RADIUS_SM)
            } else {
                p.rect(x0 + 6.0, y, rail - 12.0, 26.0, if sel { OPAQUE | th.c.panel2 } else if hov { th.c.hover } else { 0 }, RADIUS_SM)
            };
            hits.push((Hit::Rail(sec), rr));
            let color = if sel || hov { th.c.text } else { th.c.text2 };
            p.text_max(r, sec.title(), FS, &Face::Regular, x0 + 14.0, y + 13.0, rail - 34.0, OPAQUE | color);
            if super::rows::changed_in(sec, cx.cfg) > 0 {
                p.rect(x0 + rail - 18.0, y + 10.5, 5.0, 5.0, OPAQUE | th.c.accent, 2.5);
            }
            y += 28.0;
            if y > body_bot - 28.0 {
                break;
            }
        }
        p.rect(x0 + rail, body_top, hair, body_bot - body_top, OPAQUE | th.c.line, 0.0);
    }

    // Filas.
    let cx0 = x0 + rail;
    let cx1 = x0 + w;
    let text_w = cx1 - cx0 - 2.0 * PAD;
    let hs = heights(d, r, s, text_w);
    let total: f32 = hs.iter().sum::<f32>() + 16.0;
    d.view_h = body_bot - body_top;
    d.content_h = total;
    if d.follow {
        d.follow = false;
        let y0: f32 = hs.iter().take(d.sel).sum::<f32>() + 8.0;
        let y1 = y0 + hs.get(d.sel).copied().unwrap_or(ROW);
        // La de la seccion de arriba (el titulo) tambien, si es la primera.
        let y0 = if d.sel <= 1 { 0.0 } else { y0 };
        if y0 < d.scroll {
            d.scroll = y0;
        } else if y1 > d.scroll + d.view_h {
            d.scroll = y1 - d.view_h;
        }
    }
    d.scroll = d.scroll.clamp(0.0, (total - d.view_h).max(0.0));
    p.clip = [p.px(body_top), p.px(body_bot)];
    let hover_row = row_of(d.hover);
    let mut y = body_top + 8.0 - d.scroll;
    if d.rows.is_empty() || (d.rows.len() == 0 && !d.search.text.is_empty()) {
        p.text(r, "Nothing matches.", FS, &Face::Regular, cx0 + PAD, body_top + 24.0, OPAQUE | th.c.text3);
    }
    let keymap = cx.keymap;
    for (i, row) in d.rows.iter().enumerate() {
        let h = hs[i];
        if y + h < body_top || y > body_bot {
            y += h;
            continue;
        }
        let sel = i == d.sel && d.zone == Zone::Rows && d.focused;
        let hov = hover_row == Some(i);
        let indent = row.depth as f32 * 14.0;
        let lx = cx0 + PAD + indent;
        let rx = cx1 - PAD;
        let cy = y + ROW / 2.0;
        match &row.kind {
            RowKind::Header(sec) => {
                let hy = y + 22.0;
                p.text(r, sec.title(), FS_TITLE, &Face::Bold, cx0 + PAD, hy, OPAQUE | th.c.text);
                let n = super::rows::changed_in(*sec, cx.cfg);
                if n > 0 && *sec != Section::Keys {
                    let label = "Reset section";
                    let on = d.hover == Some(Hit::ResetSection(*sec));
                    let lw = measure(r, label, FS_SM, &Face::Regular, s);
                    let rr = p.rect(rx - lw - 12.0, hy - 10.0, lw + 12.0, 20.0, if on { th.c.hover } else { 0 }, RADIUS_SM);
                    if let Some(v) = vis(rr, p.clip) {
                        hits.push((Hit::ResetSection(*sec), v));
                    }
                    p.text(r, label, FS_SM, &Face::Regular, rx - lw - 6.0, hy, OPAQUE | if on { th.c.text } else { th.c.text3 });
                    let changed = format!("{n} changed");
                    let cw = measure(r, &changed, FS_SM, &Face::Regular, s);
                    p.text(r, &changed, FS_SM, &Face::Regular, rx - lw - 20.0 - cw, hy, OPAQUE | th.c.text3);
                }
                y += h;
                continue;
            }
            RowKind::Note => {
                let cw = char_w(r, FS_SM, s);
                let n = ((rx - lx) / cw).floor() as usize;
                let mut ly = y + 5.0 + LINE / 2.0;
                let warn = row.label.contains(':') && row.help.is_empty();
                for l in wrap(&row.label, n) {
                    p.text(r, &l, FS_SM, &Face::Regular, lx, ly, OPAQUE | if warn { th.warn } else { th.c.text2 });
                    ly += LINE;
                }
                for l in wrap(&row.help, n) {
                    p.text(r, &l, FS_SM, &Face::Regular, lx, ly, OPAQUE | th.c.text3);
                    ly += LINE;
                }
                y += h;
                continue;
            }
            _ => {}
        }
        // Fondo de la fila: enfocada o bajo el mouse.
        let bg = if sel { OPAQUE | th.c.panel2 } else if hov { th.c.hover } else { 0 };
        let rr = p.rect(cx0 + 6.0, y, cx1 - cx0 - 12.0, h, bg, RADIUS_SM);
        if let Some(v) = vis(rr, p.clip) {
            hits.push((Hit::Row(i), v));
        }
        let changed = row.changed(cx.cfg, keymap);
        if changed {
            p.rect(cx0 + 6.0, y + 6.0, 2.0, ROW - 12.0, OPAQUE | th.c.accent, 1.0);
        }
        let label_color = OPAQUE | if sel || hov { th.c.text } else { th.c.text2 };
        // El control, a la derecha; devuelve donde empieza.
        let mut cl = rx;
        // Volver al valor por defecto (solo si cambio).
        let resettable = changed && matches!(row.kind, RowKind::Edit { .. } | RowKind::Binding(_) | RowKind::Send(_));
        let ctl_r = if resettable { rx - 24.0 } else { rx };
        match &row.kind {
            RowKind::Edit { kind, target } => {
                let editing = d.edit.as_ref().filter(|(k, _, _)| *k == i).map(|(_, f, _)| f);
                let (text, auto) = shown(*kind, target, cx.cfg, cx.base);
                let bad = d.note.as_ref().is_some_and(|(id, _)| *id == row.id());
                // Botones segmentados si entran sin cortar la etiqueta; si no, una lista.
                let seg_fits = |r: &mut Renderer| {
                    let room = ctl_r - lx - measure(r, &row.label, FS, &Face::Regular, s) - 16.0;
                    let need: f32 = super::choices(Some(target.setting()), *kind).iter().map(|(_, l)| measure(r, l, FS_SM, &Face::Regular, s) + 14.0).sum::<f32>() + 4.0;
                    need <= room
                };
                match kind {
                    Kind::Bool => {
                        let on = target.get(cx.cfg) == Some(Value::Bool(true));
                        let x = ctl_r - 30.0;
                        let rr = p.rect(x, cy - 8.0, 30.0, 16.0, OPAQUE | if on { th.c.accent } else { th.c.line_strong }, 8.0);
                        let kx = if on { x + 16.0 } else { x + 2.0 };
                        p.rect(kx, cy - 6.0, 12.0, 12.0, OPAQUE | if on { th.bg } else { th.c.text2 }, 6.0);
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                        cl = x;
                    }
                    Kind::Choice(c) if c.len() + target.setting().has_auto() as usize <= 3 && matches!(target, Target::Setting(_)) && seg_fits(r) => {
                        let items = super::choices(Some(target.setting()), *kind);
                        let cur = target.get(cx.cfg);
                        let ws: Vec<f32> = items.iter().map(|(_, l)| measure(r, l, FS_SM, &Face::Regular, s) + 14.0).collect();
                        let total: f32 = ws.iter().sum::<f32>() + 4.0;
                        let mut x = ctl_r - total;
                        cl = x;
                        p.framed(x, cy - 12.0, total, 24.0, OPAQUE | th.c.bar, OPAQUE | if sel { th.c.line_strong } else { th.c.line }, RADIUS_SM);
                        x += 2.0;
                        for (k, (v, l)) in items.iter().enumerate() {
                            let on = cur.as_ref() == Some(v);
                            let hv = d.hover == Some(Hit::Seg(i, k));
                            let rr = p.rect(x, cy - 10.0, ws[k], 20.0, if on { OPAQUE | th.c.panel2 } else if hv { th.c.hover } else { 0 }, 3.0);
                            if on {
                                p.framed(x, cy - 10.0, ws[k], 20.0, 0, OPAQUE | th.c.line_strong, 3.0);
                            }
                            if let Some(v) = vis(rr, p.clip) {
                                hits.push((Hit::Seg(i, k), v));
                            }
                            p.text(r, l, FS_SM, &Face::Regular, x + 7.0, cy, OPAQUE | if on { th.c.text } else { th.c.text3 });
                            x += ws[k];
                        }
                    }
                    Kind::Choice(_) | Kind::Scheme | Kind::Font => {
                        let ww = 196.0;
                        let x = ctl_r - ww;
                        cl = x;
                        let open = matches!(&d.popup, Some(Popup::List { row, .. }) if *row == i);
                        let rr = p.framed(x, cy - 12.0, ww, 24.0, OPAQUE | th.c.bar, OPAQUE | if open { th.c.accent } else if sel { th.c.line_strong } else { th.c.line }, RADIUS_SM);
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                        let mut tx = x + 8.0;
                        if *kind == Kind::Scheme && matches!(target, Target::Setting(_)) {
                            swatch(&mut p, &th, tx, cy, cx.pal);
                            tx += 34.0;
                        }
                        let face = match (kind, auto) {
                            (Kind::Font, false) => Face::Family(target.get(cx.cfg).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()),
                            _ => Face::Regular,
                        };
                        p.text_max(r, &text, FS, &face, tx, cy, x + ww - 24.0 - tx, OPAQUE | if auto { th.c.text3 } else { th.c.text });
                        p.icon(r, Icon::ChevronDown, 13.0, x + ww - 12.0, cy, OPAQUE | th.c.text3);
                    }
                    Kind::Text if super::picks(target.setting().key) => {
                        let ww = 196.0;
                        let x = ctl_r - ww;
                        cl = x;
                        let rr = p.framed(x, cy - 12.0, ww, 24.0, OPAQUE | th.c.bar, OPAQUE | if sel { th.c.line_strong } else { th.c.line }, RADIUS_SM);
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                        let id = target.get(cx.cfg).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                        let misfit = super::misfit(target.setting().key, &id);
                        let name = match (target.setting().key, id.as_str()) {
                            // El del diseño que se ve (el que recuerda, o el de todos), con su nombre.
                            ("cover.render", _) => {
                                let design = &cx.cfg.cover.design;
                                crate::cover::design::mode_label(crate::cover::design::find(design).as_deref(), &crate::cover::design::mode_for(cx.cfg, design))
                            }
                            ("profiles.default", _) => crate::pty::profiles(cx.cfg).into_iter().find(|p| p.id == id).map(|p| p.name).unwrap_or(id),
                            (_, "") => "None".into(),
                            (_, "auto") => "Auto".into(),
                            (_, "off") => "Off".into(),
                            _ => id,
                        };
                        // Un valor que ya estaba y no es de la lista (un efecto como Design): con lo que le pasa.
                        let hw = match misfit {
                            Some(h) => p.text_right(r, h, FS_SM, &Face::Regular, x + ww - 24.0, cy, OPAQUE | th.c.text3) + 8.0,
                            None => 0.0,
                        };
                        p.text_max(r, &name, FS, &Face::Regular, x + 8.0, cy, ww - 32.0 - hw, OPAQUE | th.c.text);
                        p.icon(r, Icon::ChevronDown, 13.0, x + ww - 12.0, cy, OPAQUE | th.c.text3);
                    }
                    Kind::Int { .. } | Kind::Float { .. } if slider_ok(*kind) => {
                        let (lo, hi) = range(*kind);
                        let vw = 78.0;
                        let tw = 100.0;
                        let x = ctl_r - vw - 10.0 - tw;
                        cl = x;
                        let cur = target.get(cx.cfg).and_then(|v| num(&v)).or_else(|| super::effective(&target.window_key(), cx.base, cx.cfg).and_then(|v| num(&v))).unwrap_or(lo);
                        let f = ((cur - lo) / (hi - lo).max(1e-9)).clamp(0.0, 1.0) as f32;
                        let rr = p.rect(x, cy - 9.0, tw, 18.0, 0, 0.0);
                        p.rect(x, cy - 2.0, tw, 4.0, OPAQUE | th.c.line_strong, 2.0);
                        p.rect(x, cy - 2.0, tw * f, 4.0, OPAQUE | if auto { th.c.text3 } else { th.c.accent }, 2.0);
                        let dragging = d.drag == Some(Hit::Slider(i));
                        let kr = if dragging || d.hover == Some(Hit::Slider(i)) { 7.0 } else { 6.0 };
                        p.framed(x + tw * f - kr, cy - kr, 2.0 * kr, 2.0 * kr, OPAQUE | if auto { th.c.text2 } else { th.c.text }, OPAQUE | th.c.bar, kr);
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Slider(i), v));
                        }
                        let fx = ctl_r - vw;
                        let short = if auto { super::show_value(*kind, &Value::Float(cur)) } else { text.clone() };
                        let rr = field(&mut p, r, &th, fx, cy - 12.0, vw, 24.0, editing, &short, "", editing.is_some(), bad);
                        if auto && editing.is_none() {
                            // Apagado: el del preset.
                            p.rect(fx + 1.0, cy - 11.0, vw - 2.0, 22.0, alpha(th.c.bar, 0.45), RADIUS_SM);
                        }
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                    }
                    Kind::Color => {
                        let ww = 150.0;
                        let x = ctl_r - ww;
                        cl = x;
                        let open = matches!(&d.popup, Some(Popup::Color { row, .. }) if *row == i);
                        let rr = p.framed(x, cy - 12.0, ww, 24.0, OPAQUE | th.c.bar, OPAQUE | if open { th.c.accent } else if sel { th.c.line_strong } else { th.c.line }, RADIUS_SM);
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                        let rgb = target.get(cx.cfg).and_then(|v| v.as_str().and_then(config::ColorRef::parse)).map(|c| config::resolve_color(&c, cx.pal));
                        if let Some(c) = rgb {
                            p.framed(x + 6.0, cy - 7.0, 14.0, 14.0, OPAQUE | c, OPAQUE | th.c.line_strong, 3.0);
                        }
                        p.text_max(r, if text.is_empty() { "None" } else { &text }, FS, &Face::Regular, x + 26.0, cy, ww - 32.0, OPAQUE | if rgb.is_some() { th.c.text } else { th.c.text3 });
                    }
                    Kind::Combo => {
                        let rec = matches!(&d.record, Some((k, Recording::Hotkey)) if *k == i);
                        let t = if rec { "Press keys…  Esc cancels".to_string() } else if text == "off" { "Off".to_string() } else { text.clone() };
                        let rr = chip(&mut p, r, &th, ctl_r, cy, &t, sel, rec);
                        cl = rr[0] / s;
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                    }
                    _ => {
                        let ww = (rx - lx - 150.0).clamp(150.0, 220.0);
                        let x = ctl_r - ww;
                        cl = x;
                        // Sin escribir: lo que usa en su lugar, apagado.
                        let unset = auto || (matches!(target, Target::Path(..)) && target.get(cx.cfg).is_none());
                        let shown_text = if unset { String::new() } else { text.clone() };
                        // Vacio en un perfil: lo que usa en su lugar.
                        let prof = target.profile_id().and_then(|id| crate::pty::profiles(cx.cfg).into_iter().find(|p| p.id == id));
                        let ph_own;
                        let ph = match (kind, target.window_key().as_str(), &prof) {
                            _ if auto && !matches!(target, Target::Path(..)) => &text,
                            (Kind::Regex, ..) => "regular expression",
                            (Kind::FontList | Kind::Features, ..) => "comma separated",
                            (_, "name", Some(p)) => {
                                ph_own = p.name.clone();
                                &ph_own
                            }
                            (_, "command", Some(p)) if p.builtin => "the built-in one",
                            (_, "cwd", Some(_)) => "like the window",
                            _ if matches!(target, Target::Path(..)) => "empty",
                            _ => "",
                        };
                        let rr = field(&mut p, r, &th, x, cy - 12.0, ww, 24.0, editing, &shown_text, ph, editing.is_some(), bad);
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                    }
                }
            }
            RowKind::Item { removable, target } => {
                let open = d.open.contains(&row.id());
                p.icon(r, if open { Icon::ChevronDown } else { Icon::ChevronRight }, 13.0, lx + 6.0, cy, OPAQUE | th.c.text3);
                let tw = p.text_max(r, &row.label, FS, &Face::Regular, lx + 18.0, cy, (rx - lx) * 0.5, label_color);
                let _ = target;
                if *removable && (sel || hov) {
                    let on = d.hover == Some(Hit::Remove(i));
                    let rr = p.rect(rx - 22.0, cy - 11.0, 22.0, 22.0, if on { th.c.hover } else { 0 }, RADIUS_SM);
                    if let Some(v) = vis(rr, p.clip) {
                        hits.push((Hit::Remove(i), v));
                    }
                    p.icon(r, Icon::X, 12.0, rx - 11.0, cy, OPAQUE | if on { th.err } else { th.c.text3 });
                    cl = rx - 26.0;
                }
                let sx = lx + 18.0 + tw + 10.0;
                if cl - sx > 30.0 {
                    p.text_max(r, &row.help, FS_SM, &Face::Regular, sx, cy, cl - sx - 6.0, OPAQUE | th.c.text3);
                }
                y += h;
                continue;
            }
            RowKind::Add(_) => {
                p.icon(r, Icon::Plus, 13.0, lx + 6.0, cy, OPAQUE | th.c.text3);
                p.text(r, &row.label, FS, &Face::Regular, lx + 18.0, cy, OPAQUE | if sel || hov { th.c.text } else { th.c.text3 });
                y += h;
                continue;
            }
            RowKind::Button(b) => {
                let icon = match b {
                    Btn::ImportScheme | Btn::ImportWt | Btn::Profile | Btn::PickPrompt | Btn::PickMedia | Btn::JsonEdit | Btn::JsonCopy | Btn::JsonPaste => Icon::File,
                    Btn::Replay => Icon::Reset,
                    Btn::PickMediaFolder => Icon::Folder,
                    Btn::AddProfile | Btn::AddSend | Btn::AddSegment(_) => Icon::Plus,
                    Btn::MoveToLive => Icon::ChevronRight,
                };
                p.icon(r, icon, 13.0, lx + 6.0, cy, OPAQUE | th.c.text3);
                let tw = p.text_max(r, &row.label, FS, &Face::Regular, lx + 18.0, cy, rx - lx - 130.0, OPAQUE | if sel || hov { th.c.text } else { th.c.text2 });
                // El del perfil dice en que estado esta, a la derecha.
                if let (Btn::Profile, Some(Ok(st))) = (b, &d.shell.hook) {
                    let (_, state) = super::rows::hook_label(*st);
                    let connected = *st == crate::shell::hook::Status::Connected;
                    let sw = measure(r, state, FS_SM, &Face::Regular, s);
                    if lx + 18.0 + tw + 16.0 < rx - sw - 14.0 {
                        p.rect(rx - sw - 14.0, cy - 3.0, 6.0, 6.0, OPAQUE | if connected { th.c.accent } else { th.c.text3 }, 3.0);
                        p.text_right(r, state, FS_SM, &Face::Regular, rx, cy, OPAQUE | if connected { th.c.text2 } else { th.c.text3 });
                    }
                }
                // Enfocado: su ayuda abajo (como las opciones).
                if sel && !row.help.is_empty() {
                    let cw = char_w(r, FS_SM, s);
                    let n = ((rx - lx) / cw).floor() as usize;
                    let mut ly = y + ROW + LINE / 2.0 - 4.0;
                    for l in wrap(&row.help, n) {
                        p.text(r, &l, FS_SM, &Face::Regular, lx, ly, OPAQUE | th.c.text2);
                        ly += LINE;
                    }
                }
                y += h;
                continue;
            }
            RowKind::Seg { block, index } => {
                let open = d.open.contains(&row.id());
                p.icon(r, if open { Icon::ChevronDown } else { Icon::ChevronRight }, 13.0, lx + 6.0, cy, OPAQUE | th.c.text3);
                // Una muestra de su color (el de la letra, o el fondo si lo tiene).
                let seg = d.shell.segment(*block, *index);
                let mut tx = lx + 18.0;
                if let Some(c) = seg.and_then(|g| d.shell.color(&g.background).or_else(|| d.shell.color(&g.foreground))) {
                    p.framed(tx, cy - 5.0, 10.0, 10.0, OPAQUE | c, OPAQUE | th.c.line_strong, 2.0);
                    tx += 16.0;
                }
                let hidden = row.help.starts_with("hidden");
                let tw = p.text_max(r, &row.label, FS, &Face::Regular, tx, cy, (rx - tx) * 0.4, if hidden { OPAQUE | th.c.text3 } else { label_color });
                if sel || hov {
                    let on = d.hover == Some(Hit::Remove(i));
                    let rr = p.rect(rx - 22.0, cy - 11.0, 22.0, 22.0, if on { th.c.hover } else { 0 }, RADIUS_SM);
                    if let Some(v) = vis(rr, p.clip) {
                        hits.push((Hit::Remove(i), v));
                    }
                    p.icon(r, Icon::X, 12.0, rx - 11.0, cy, OPAQUE | if on { th.err } else { th.c.text3 });
                    cl = rx - 26.0;
                }
                let sx = tx + tw + 10.0;
                if cl - sx > 30.0 {
                    p.text_max(r, &row.help, FS_SM, &Face::Regular, sx, cy, cl - sx - 6.0, OPAQUE | th.c.text3);
                }
                y += h;
                continue;
            }
            RowKind::SegField { block, index, field: sf } => {
                let field_kind = sf;
                let seg = d.shell.segment(*block, *index);
                let editing = d.edit.as_ref().filter(|(k, _, _)| *k == i).map(|(_, f, _)| f);
                let bad = d.note.as_ref().is_some_and(|(id, _)| *id == row.id());
                match field_kind {
                    SegField::Style | SegField::Order => {
                        let right = seg.is_some_and(|g| g.right);
                        let items: Vec<&str> = match field_kind {
                            SegField::Style => super::rows::SEG_STYLES.iter().map(|(_, l)| *l).collect(),
                            _ => vec!["Up", "Down", if right { "To the left" } else { "To the right" }],
                        };
                        let cur = match field_kind {
                            SegField::Style => seg.and_then(|g| super::rows::SEG_STYLES.iter().position(|(v, _)| *v == g.style)).or(Some(0)),
                            _ => sel.then_some(d.chip.min(2)),
                        };
                        let ws: Vec<f32> = items.iter().map(|l| measure(r, l, FS_SM, &Face::Regular, s) + 14.0).collect();
                        let total: f32 = ws.iter().sum::<f32>() + 4.0;
                        let mut x = rx - total;
                        cl = x;
                        p.framed(x, cy - 12.0, total, 24.0, OPAQUE | th.c.bar, OPAQUE | if sel { th.c.line_strong } else { th.c.line }, RADIUS_SM);
                        x += 2.0;
                        for (k, l) in items.iter().enumerate() {
                            let on = cur == Some(k);
                            let hv = d.hover == Some(Hit::Seg(i, k));
                            let rr = p.rect(x, cy - 10.0, ws[k], 20.0, if on { OPAQUE | th.c.panel2 } else if hv { th.c.hover } else { 0 }, 3.0);
                            if on {
                                p.framed(x, cy - 10.0, ws[k], 20.0, 0, OPAQUE | if *field_kind == SegField::Order { th.c.accent } else { th.c.line_strong }, 3.0);
                            }
                            if let Some(v) = vis(rr, p.clip) {
                                hits.push((Hit::Seg(i, k), v));
                            }
                            p.text(r, l, FS_SM, &Face::Regular, x + 7.0, cy, OPAQUE | if on || hv { th.c.text } else { th.c.text3 });
                            x += ws[k];
                        }
                    }
                    _ => {
                        let value = seg.map(|g| match field_kind {
                            SegField::Template => g.template.clone(),
                            SegField::Foreground => g.foreground.clone(),
                            _ => g.background.clone(),
                        }).unwrap_or_default();
                        let ww = (rx - lx - 110.0).clamp(150.0, 240.0);
                        let x = rx - ww;
                        cl = x;
                        let color = if *field_kind == SegField::Template { None } else { d.shell.color(&value) };
                        let rr = if editing.is_some() || color.is_none() {
                            let ph = match field_kind {
                                SegField::Template => "the segment's own",
                                SegField::Foreground => "the theme's",
                                _ => "none",
                            };
                            field(&mut p, r, &th, x, cy - 12.0, ww, 24.0, editing, &value, ph, editing.is_some(), bad)
                        } else {
                            // Un color conocido: su muestra y el nombre, como las filas de color.
                            let rr = p.framed(x, cy - 12.0, ww, 24.0, OPAQUE | th.c.bar, OPAQUE | if sel { th.c.line_strong } else { th.c.line }, RADIUS_SM);
                            p.framed(x + 6.0, cy - 7.0, 14.0, 14.0, OPAQUE | color.unwrap(), OPAQUE | th.c.line_strong, 3.0);
                            p.text_max(r, &value, FS, &Face::Regular, x + 26.0, cy, ww - 32.0, OPAQUE | th.c.text);
                            rr
                        };
                        if let Some(v) = vis(rr, p.clip) {
                            hits.push((Hit::Ctl(i), v));
                        }
                    }
                }
            }
            RowKind::Binding(a) => {
                let chords = keymap.chords_of(a);
                let rec = matches!(&d.record, Some((k, Recording::Binding(..))) if *k == i);
                let mut x1 = ctl_r;
                // "+" para agregar otro.
                let on_add = sel && d.chip >= chords.len();
                let plus = chip(&mut p, r, &th, x1, cy, if rec { "Press keys…  Esc cancels" } else { "+" }, on_add && !rec, rec);
                if let Some(v) = vis(plus, p.clip) {
                    hits.push((Hit::Chip(i, chords.len()), v));
                }
                x1 = plus[0] / s - 4.0;
                for (k, c) in chords.iter().enumerate().rev() {
                    let rr = chip(&mut p, r, &th, x1, cy, &c.label(), sel && d.chip == k, false);
                    if let Some(v) = vis(rr, p.clip) {
                        hits.push((Hit::Chip(i, k), v));
                    }
                    x1 = rr[0] / s - 4.0;
                    if x1 < lx + 120.0 {
                        break;
                    }
                }
                cl = x1;
            }
            RowKind::Send(c) => {
                let editing = d.edit.as_ref().filter(|(k, _, _)| *k == i).map(|(_, f, _)| f);
                let label = keys::Chord::parse(c).map(|c| c.label()).unwrap_or_else(|_| c.clone());
                let rr = chip(&mut p, r, &th, ctl_r, cy, &label, false, false);
                let x = rr[0] / s - 8.0;
                if let Some(f) = editing {
                    let ww = (x - lx - 10.0).max(120.0);
                    field(&mut p, r, &th, x - ww, cy - 12.0, ww, 24.0, Some(f), "", "", true, false);
                    cl = x - ww;
                } else {
                    cl = x;
                }
            }
            _ => {}
        }
        if resettable && (sel || hov) {
            let on = d.hover == Some(Hit::Reset(i));
            let rr = p.rect(rx - 20.0, cy - 10.0, 20.0, 20.0, if on { th.c.hover } else { 0 }, RADIUS_SM);
            if let Some(v) = vis(rr, p.clip) {
                hits.push((Hit::Reset(i), v));
            }
            p.icon(r, Icon::Reset, 12.0, rx - 10.0, cy, OPAQUE | if on { th.c.text } else { th.c.text3 });
        }
        // La etiqueta, con lo que coincide con la busqueda marcado.
        let room = cl - lx - 10.0;
        let lw = measure(r, &row.label, FS, &Face::Regular, s);
        if !d.search.text.trim().is_empty() && lw <= room {
            let cw = char_w(r, FS, s);
            for word in d.search.text.split_whitespace() {
                if let Some((_, pos)) = super::rows::fuzzy(word, &row.label) {
                    for k in pos {
                        p.rect(lx + k as f32 * cw, cy + 7.0, cw, 1.5, alpha(th.c.accent, 0.8), 0.0);
                    }
                }
            }
        }
        p.text_max(r, &row.label, FS, &Face::Regular, lx, cy, room, label_color);
        // Abierta: la ayuda y la clave.
        let mut ly = y + ROW + LINE / 2.0 - 4.0;
        let open = sel && !row.help.is_empty() || sel && !key_line(row).is_empty();
        if open {
            let cw = char_w(r, FS_SM, s);
            let n = ((rx - lx) / cw).floor() as usize;
            if !row.help.is_empty() {
                for l in wrap(&row.help, n) {
                    p.text(r, &l, FS_SM, &Face::Regular, lx, ly, OPAQUE | th.c.text2);
                    ly += LINE;
                }
            }
            let k = key_line(row);
            if !k.is_empty() {
                p.text_max(r, &k, FS_SM, &Face::Regular, lx, ly, rx - lx, OPAQUE | th.c.text3);
                ly += LINE;
            }
        }
        if let Some((_, msg)) = d.note.as_ref().filter(|(id, _)| *id == row.id()) {
            let color = if msg.contains("wins") { th.warn } else { th.err };
            p.text_max(r, msg, FS_SM, &Face::Regular, lx, if open { ly } else { y + ROW + LINE / 2.0 - 4.0 }, rx - lx, OPAQUE | color);
        }
        y += h;
    }
    // La barra de desplazamiento del contenido.
    if total > d.view_h + 1.0 {
        let track = d.view_h - 8.0;
        let len = (d.view_h / total * track).max(24.0);
        let ty = body_top + 4.0 + d.scroll / (total - d.view_h) * (track - len);
        p.rect(cx1 - 6.0, ty, 3.0, len, alpha(th.c.text3, 0.55), 1.5);
    }
    p.clip = [0.0, 0.0];

    // Aviso (importar, errores) y pie.
    if let Some(m) = &d.message {
        let my = body_bot;
        p.rect(x0 + hair, my, w, msg_h, OPAQUE | th.c.panel2, 0.0);
        p.text_max(r, m, FS_SM, &Face::Regular, x0 + PAD, my + msg_h / 2.0, w - 2.0 * PAD, OPAQUE | th.c.text2);
    }
    let fy = win_h - FOOT_H;
    p.rect(x0 + hair, fy, w, hair, OPAQUE | th.c.line, 0.0);
    let fcy = fy + FOOT_H / 2.0;
    let n = cx.edits.map(|e| e.changed_since_start()).unwrap_or(0);
    let pending = cx.edits.is_some_and(|e| e.save_due.is_some());
    let status = match (n, pending) {
        _ if d.comparing => "Showing how it was before".to_string(),
        (0, _) => "No changes".to_string(),
        (n, true) => format!("{n} changed · saving"),
        (n, false) => format!("{n} changed · saved"),
    };
    p.text(r, &status, FS_SM, &Face::Regular, x0 + PAD, fcy, OPAQUE | if d.comparing { th.c.accent } else { th.c.text3 });
    let mut x = x0 + w - PAD;
    let (can_undo, can_redo) = cx.edits.map(|e| (e.can_undo(), e.can_redo())).unwrap_or((false, false));
    for (k, f) in FOOT.iter().enumerate().rev() {
        let enabled = match f {
            Foot::Undo => can_undo,
            Foot::Redo => can_redo,
            Foot::Revert => n > 0,
            _ => true,
        };
        let (icon, label) = match f {
            Foot::Undo => (Icon::Undo, ""),
            Foot::Redo => (Icon::Redo, ""),
            Foot::Revert => (Icon::Reset, "Revert all"),
            Foot::Open => (Icon::File, "etherm.toml"),
            Foot::Json => (Icon::File, "JSON"),
            Foot::Reveal => (Icon::Folder, ""),
        };
        let lw = if label.is_empty() { 0.0 } else { measure(r, label, FS_SM, &Face::Regular, s) + 6.0 };
        let bw = 26.0 + lw + if label.is_empty() { 0.0 } else { 6.0 };
        x -= bw;
        let on = d.hover == Some(Hit::Foot(*f));
        let focus = d.focused && d.zone == Zone::Footer && d.foot == k;
        let rr = if focus { p.framed(x, fcy - 13.0, bw, 26.0, OPAQUE | th.c.panel2, OPAQUE | th.c.accent, RADIUS_SM) } else { p.rect(x, fcy - 13.0, bw, 26.0, if on && enabled { th.c.hover } else { 0 }, RADIUS_SM) };
        hits.push((Hit::Foot(*f), rr));
        let color = if !enabled { alpha(th.c.text3, 0.5) } else if on || focus { OPAQUE | th.c.text } else { OPAQUE | th.c.text2 };
        p.icon(r, icon, 13.0, x + 13.0, fcy, color);
        if !label.is_empty() {
            p.text(r, label, FS_SM, &Face::Regular, x + 24.0, fcy, color);
        }
        x -= 2.0;
        if matches!(f, Foot::Open | Foot::Undo) {
            x -= 6.0;
        }
    }

    d.hits = hits;
    // Lo que esta abierto encima de todo.
    if let Some(pop) = &d.popup {
        let anchor = d.hits.iter().find(|(h, _)| *h == Hit::Ctl(pop_row(pop))).or_else(|| d.hits.iter().find(|(h, _)| *h == Hit::Row(pop_row(pop)))).map(|(_, r)| [r[0] / s, r[1] / s, r[2] / s, r[3] / s]);
        let anchor = anchor.unwrap_or([x0 + w - PAD - 260.0, body_top, x0 + w - PAD, body_top + 24.0]);
        draw_popup(d, &mut p, r, &th, cx, anchor, win_h);
    }
    let _ = start;
}

fn pop_row(p: &Popup) -> usize {
    match p {
        Popup::List { row, .. } | Popup::Color { row, .. } => *row,
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Int(n) => Some(*n as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

fn range(k: Kind) -> (f64, f64) {
    match k {
        Kind::Int { min, max, .. } => (min as f64, max as f64),
        Kind::Float { min, max, .. } => (min, max),
        _ => (0.0, 1.0),
    }
}

/// Los numeros con un rango razonable llevan deslizador; los demas, solo el campo.
fn slider_ok(k: Kind) -> bool {
    let (lo, hi) = range(k);
    hi - lo <= 100_000.0 && hi > lo
}

/// Texto y cursor de un campo cuyo marco ya esta dibujado (el buscador).
#[allow(clippy::too_many_arguments)]
fn draw_inline(p: &mut Pen, r: &mut Renderer, th: &Theme, x: f32, y: f32, w: f32, h: f32, f: Option<&TextField>, text: &str) {
    let cy = y + h / 2.0;
    let Some(f) = f else {
        p.text_max(r, text, FS, &Face::Regular, x, cy, w, OPAQUE | th.c.text);
        return;
    };
    let cw = char_w(r, FS, p.s);
    let cap = ((w / cw).floor() as usize).max(1);
    let first = f.caret.saturating_sub(cap.saturating_sub(1));
    let shown: String = f.text.chars().skip(first).take(cap).collect();
    let (a, b) = f.selection();
    if a != b {
        let (a, b) = ((a.max(first) - first).min(cap), (b.max(first) - first).min(cap));
        p.rect(x + a as f32 * cw, y + 6.0, (b - a) as f32 * cw, h - 12.0, alpha(th.c.accent, 0.28), 2.0);
    }
    p.text(r, &shown, FS, &Face::Regular, x, cy, OPAQUE | th.c.text);
    let x0 = p.px(x + (f.caret - first) as f32 * cw);
    let (y0, y1) = (p.px(y + 7.0), p.px(y + h - 7.0));
    let hair = p.hair();
    let clip = p.clip;
    p.q.push(Quad { rect: [x0, y0, x0 + hair, y1], fill: OPAQUE | th.c.text, clip, ..Default::default() });
}

/// La lista desplegable o el selector de color, debajo (o encima) del control.
fn draw_popup(d: &mut Drawer, p: &mut Pen, r: &mut Renderer, th: &Theme, cx: &Ctx, anchor: [f32; 4], win_h: f32) {
    let s = p.s;
    // La lista: cuantas filas entran en la ventana (debajo del control, o encima si abajo no da) y
    // desde cual se ve, siempre dentro de la lista (ver `scroll.rs`). Se hace al dibujar porque
    // depende del alto de la ventana, que puede cambiar con la lista abierta.
    let ih = 28.0;
    if let Some(Popup::List { items, sel, scroll, rows, filter, .. }) = d.popup.as_mut() {
        let vis_idx = crate::App::filtered(items, &filter.text);
        let fh = if super::scroll::has_filter(items.len()) { 34.0 } else { 0.0 };
        let room_below = win_h - 8.0 - (anchor[3] + 4.0);
        let room_above = anchor[1] - 4.0 - 8.0;
        let want = fh + vis_idx.len().clamp(1, super::scroll::ROWS) as f32 * ih + 8.0;
        let room = if want <= room_below { room_below } else { room_above.max(room_below) };
        let fit = super::scroll::fit(vis_idx.len(), room - fh - 8.0, ih);
        let pos = vis_idx.iter().position(|i| i == sel);
        if fit != *rows {
            // Cambio el alto (la ventana o el filtro): la elegida sigue a la vista.
            *rows = fit;
            if let Some(p) = pos {
                *scroll = super::scroll::reveal(*scroll, p, vis_idx.len(), fit);
            }
        }
        *scroll = super::scroll::clamp(*scroll, vis_idx.len(), fit);
    }
    match d.popup.as_ref().unwrap() {
        Popup::List { items, sel, scroll, rows, filter, row, .. } => {
            let vis_idx = crate::App::filtered(items, &filter.text);
            let with_filter = super::scroll::has_filter(items.len());
            let shown = (*rows).min(vis_idx.len());
            let fh = if with_filter { 34.0 } else { 0.0 };
            let ph = fh + shown.max(1) as f32 * ih + 8.0;
            let pw = (anchor[2] - anchor[0]).max(260.0);
            let px = anchor[2] - pw;
            let below = anchor[3] + 4.0;
            let py = if below + ph > win_h - 8.0 { (anchor[1] - 4.0 - ph).max(8.0) } else { below };
            let rr = p.framed(px, py, pw, ph, OPAQUE | th.c.panel2, OPAQUE | th.c.line_strong, RADIUS);
            d.hits.push((Hit::PopPanel, rr));
            let mut y = py + 4.0;
            if with_filter {
                let fcopy = filter.clone();
                field(p, r, th, px + 6.0, y, pw - 12.0, 26.0, Some(&fcopy), "", "", true, false);
                if filter.text.is_empty() {
                    p.text(r, "Type to filter", FS, &Face::Regular, px + 16.0, y + 13.0, OPAQUE | th.c.text3);
                }
                y += fh;
            }
            if vis_idx.is_empty() {
                p.text(r, "Nothing matches.", FS, &Face::Regular, px + 12.0, y + ih / 2.0, OPAQUE | th.c.text3);
            }
            let cur = match d.rows.get(*row).map(|r| &r.kind) {
                Some(RowKind::Edit { target, .. }) => d.edits_value(target, cx.cfg),
                _ => None,
            };
            let features = matches!(d.rows.get(*row).map(|r| &r.kind), Some(RowKind::Edit { kind: Kind::Features, .. }));
            for &k in vis_idx.iter().skip(*scroll).take(shown) {
                let it = &items[k];
                let on = k == *sel;
                let hv = d.hover == Some(Hit::Pop(k));
                let rr = p.rect(px + 4.0, y, pw - 8.0, ih, if on { alpha(th.c.accent, 0.14) } else if hv { th.c.hover } else { 0 }, RADIUS_SM);
                d.hits.push((Hit::Pop(k), rr));
                let mut tx = px + 12.0;
                if let Some(pal) = &it.swatch {
                    swatch(p, th, tx, y + ih / 2.0, pal);
                    tx += 36.0;
                }
                let hw = if it.hint.is_empty() { 0.0 } else { measure(r, &it.hint, FS_SM, &Face::Regular, s) + 10.0 };
                p.text_max(r, &it.label, FS, &it.face, tx, y + ih / 2.0, px + pw - 30.0 - hw - tx, OPAQUE | if on { th.c.text } else { th.c.text2 });
                if hw > 0.0 {
                    p.text_right(r, &it.hint, FS_SM, &Face::Regular, px + pw - 28.0, y + ih / 2.0, OPAQUE | th.c.text3);
                }
                // `font.features`: la marca de cada casilla prendida (la de texto no lleva).
                let is_cur = if features {
                    matches!((&it.value, &cur), (Some(Value::Str(t)), Some(Value::List(l))) if l.iter().any(|v| v.as_str() == Some(t.as_str())))
                } else {
                    it.value == cur || (it.value.is_none() && cur.is_none())
                };
                if is_cur {
                    p.icon(r, Icon::Check, 13.0, px + pw - 16.0, y + ih / 2.0, OPAQUE | th.c.accent);
                }
                y += ih;
            }
            if vis_idx.len() > shown {
                let track = shown as f32 * ih - 4.0;
                let len = (shown as f32 / vis_idx.len() as f32 * track).max(16.0).min(track);
                let ty = py + 4.0 + fh + 2.0 + *scroll as f32 / (vis_idx.len() - shown) as f32 * (track - len);
                p.rect(px + pw - 5.0, ty, 2.5, len, alpha(th.c.text3, 0.6), 1.25);
            }
        }
        Popup::Color { text, hsl, .. } => {
            let pw = 268.0;
            let ph = 222.0;
            let px = anchor[2] - pw;
            let below = anchor[3] + 4.0;
            let py = if below + ph > win_h - 8.0 { (anchor[1] - 4.0 - ph).max(8.0) } else { below };
            let rr = p.framed(px, py, pw, ph, OPAQUE | th.c.panel2, OPAQUE | th.c.line_strong, RADIUS);
            d.hits.push((Hit::PopPanel, rr));
            let mut y = py + 10.0;
            p.text(r, "Scheme colors", FS_SM, &Face::Regular, px + 10.0, y + 6.0, OPAQUE | th.c.text3);
            y += 16.0;
            // Los seis del esquema, despues los 16 ANSI en dos filas.
            let cur = text.text.trim().to_string();
            for (k, name) in REFS.iter().enumerate() {
                let (col, rowi) = if k < 6 { (k, 0) } else { ((k - 6) % 8, 1 + (k - 6) / 8) };
                let sx = px + 10.0 + col as f32 * 31.0;
                let sy = y + rowi as f32 * 28.0;
                let c = config::ColorRef::parse(name).map(|c| config::resolve_color(&c, cx.pal)).unwrap_or(0);
                let on = cur == *name;
                let hv = d.hover == Some(Hit::Swatch(k));
                let rr = p.framed(sx, sy, 26.0, 22.0, OPAQUE | c, OPAQUE | if on { th.c.accent } else if hv { th.c.text2 } else { th.c.line_strong }, RADIUS_SM);
                d.hits.push((Hit::Swatch(k), rr));
            }
            y += 3.0 * 28.0 + 4.0;
            let fcopy = text.clone();
            let bad = config::ColorRef::parse(&fcopy.text).is_none() && !fcopy.text.trim().is_empty();
            field(p, r, th, px + 10.0, y, pw - 20.0, 26.0, Some(&fcopy), "", "", true, bad);
            y += 34.0;
            // Matiz, saturacion y luz.
            let h = *hsl;
            for k in 0..3u8 {
                let tx = px + 24.0;
                let tw = pw - 34.0;
                p.text(r, ["H", "S", "L"][k as usize], FS_SM, &Face::Regular, px + 10.0, y + 6.0, OPAQUE | th.c.text3);
                let stops: Vec<u32> = match k {
                    0 => (0..=6).map(|i| super::from_hsl([i as f32 / 6.0, h[1].max(0.35), h[2].clamp(0.25, 0.75)])).collect(),
                    1 => vec![super::from_hsl([h[0], 0.0, h[2]]), super::from_hsl([h[0], 1.0, h[2]])],
                    _ => vec![0x000000, super::from_hsl([h[0], h[1], 0.5]), 0xFFFFFF],
                };
                let seg = tw / (stops.len() - 1) as f32;
                for i in 0..stops.len() - 1 {
                    p.grad(tx + i as f32 * seg, y + 2.0, seg + 0.5, 8.0, OPAQUE | stops[i], OPAQUE | stops[i + 1], 0.0);
                }
                p.framed(tx, y + 2.0, tw, 8.0, 0, OPAQUE | th.c.line_strong, 2.0);
                let kx = tx + h[k as usize].clamp(0.0, 1.0) * tw;
                p.framed(kx - 3.0, y - 1.0, 6.0, 14.0, OPAQUE | 0xFFFFFF, OPAQUE | 0x000000, 2.0);
                let rr = [p.px(tx), p.px(y - 3.0), p.px(tx + tw), p.px(y + 15.0)];
                d.hits.push((Hit::Hsl(k), rr));
                y += 20.0;
            }
        }
    }
}

impl Drawer {
    /// El valor de una fila en la config que se ve (para la marca de la lista; una que muestra cada
    /// opcion al recorrerla, el de antes de abrirla).
    fn edits_value(&self, target: &Target, cfg: &Config) -> Option<Value> {
        let cfg = match self.popup.as_ref() {
            Some(Popup::List { before, preview: true, .. }) => before,
            _ => cfg,
        };
        // Render: el del diseño que se ve (el que recuerda, o el de todos).
        if target.setting().key == "cover.render" {
            return Some(Value::Str(crate::cover::design::mode_for(cfg, &cfg.cover.design)));
        }
        target.get(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words() {
        assert_eq!(wrap("one two three four", 9), vec!["one two", "three", "four"]);
        assert_eq!(wrap("abcdefghijkl", 8), vec!["abcdefgh", "ijkl"]);
        assert_eq!(wrap("a\nb", 20), vec!["a", "b"]);
    }

    #[test]
    fn clip_hits() {
        assert_eq!(vis([0.0, 10.0, 5.0, 20.0], [15.0, 30.0]), Some([0.0, 15.0, 5.0, 20.0]));
        assert_eq!(vis([0.0, 10.0, 5.0, 20.0], [25.0, 30.0]), None);
        assert_eq!(vis([0.0, 10.0, 5.0, 20.0], [0.0, 0.0]), Some([0.0, 10.0, 5.0, 20.0]));
    }
}
