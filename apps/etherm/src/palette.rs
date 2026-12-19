//! La paleta de comandos (Ctrl+Shift+P): una caja flotante debajo de la barra con un buscador y
//! una lista de todo lo que se puede hacer: las acciones de los atajos (con su atajo), los
//! perfiles ("New tab: WSL"), los esquemas de colores y las fuentes, los valores de las opciones de
//! eleccion ("Cursor shape: Bar") y saltar a cualquier opcion del cajon de settings.
//!
//! Recorrer esquemas o fuentes con las flechas los muestra en la terminal sin elegirlos; Enter se
//! queda con el que esta marcado (y se guarda como cualquier cambio de settings) y Esc vuelve a como
//! estaba. No cuesta nada hasta que se abre: el estado se crea al abrir.

use std::time::Instant;

use crate::config::schema::{Kind, Section, Value};
use crate::config::{self, Config};
use crate::input::{self, Mods};
use crate::keys::{self, Action};
use crate::settings::draw::{self as d, alpha, char_w, field, measure, swatch, Pen, Theme, FS, FS_SM, OPAQUE};
use crate::settings::rows::fuzzy;
use crate::settings::textfield::{Edit, TextField};
use crate::ui::{Face, Icon, Quad};
use crate::App;

#[derive(Clone, Debug)]
pub enum What {
    Run(Action),
    /// Abre settings en esa opcion.
    Jump(Section, &'static str),
    /// Elige este valor de una opcion (los esquemas y las fuentes se ven antes de elegirlos).
    Set(&'static str, Value),
    /// Lo mismo que un boton de settings (las opciones como JSON).
    Button(crate::settings::rows::Btn),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub what: What,
    pub label: String,
    /// A la derecha: el atajo o la seccion.
    pub hint: String,
    pub face: Face,
    pub swatch: Option<config::Palette>,
    /// Recorrerla la muestra.
    pub preview: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PHit {
    Panel,
    Item(usize),
}

pub struct CommandPalette {
    pub query: TextField,
    pub items: Vec<Item>,
    /// Las que deja ver la busqueda, en orden.
    pub shown: Vec<usize>,
    /// Posicion en `shown`.
    pub sel: usize,
    pub scroll: usize,
    pub before: Config,
    pub opened: Instant,
    pub anim: bool,
    pub hits: Vec<(PHit, [f32; 4])>,
    pub hover: Option<PHit>,
    pub pressed: Option<PHit>,
}

const VISIBLE: usize = 12;
const ITEM_H: f32 = 28.0;

/// Todas las opciones de la paleta para la config de ahora.
pub fn items(cfg: &Config, keymap: &keys::Keymap, fonts: Option<Vec<String>>) -> Vec<Item> {
    let mut out = Vec::new();
    let plain = |what: What, label: String, hint: String| Item { what, label, hint, face: Face::Regular, swatch: None, preview: false };
    for a in keys::actions() {
        if matches!(a, Action::Palette) {
            continue;
        }
        let hint = keymap.chords_of(&a).first().map(|c| c.label()).unwrap_or_default();
        out.push(plain(What::Run(a.clone()), a.label(), hint));
    }
    for p in crate::pty::profiles(cfg) {
        out.push(plain(What::Run(Action::NewTabProfile(p.id.clone())), format!("New tab: {}", p.name), "profile".into()));
    }
    for (id, name, pal) in config::schemes::catalog(config::config_dir().as_deref()) {
        out.push(Item { what: What::Set("appearance.scheme", Value::Str(id)), label: format!("Color scheme: {name}"), hint: String::new(), face: Face::Regular, swatch: Some(pal), preview: true });
    }
    if let Some(fonts) = fonts {
        for f in fonts {
            out.push(Item { what: What::Set("font.family", Value::Str(f.clone())), label: format!("Font: {f}"), hint: String::new(), face: Face::Family(f), swatch: None, preview: true });
        }
    }
    {
        use crate::settings::rows::Btn;
        for (b, label) in [(Btn::JsonEdit, "Settings: edit as JSON (etherm.json)"), (Btn::JsonCopy, "Settings: copy as JSON"), (Btn::JsonPaste, "Settings: paste from JSON")] {
            out.push(plain(What::Button(b), label.into(), Section::Advanced.title().into()));
        }
    }
    for s in config::sections::all() {
        match s.kind {
            Kind::Choice(c) => {
                for (v, l) in c {
                    out.push(plain(What::Set(s.key, Value::Str(v.to_string())), format!("{}: {l}", s.label), s.section.title().into()));
                }
            }
            Kind::Bool => {
                let on = (s.get)(cfg) == Value::Bool(true);
                out.push(plain(What::Set(s.key, Value::Bool(!on)), format!("{}: {}", s.label, if on { "Off" } else { "On" }), s.section.title().into()));
            }
            _ => {}
        }
        if s.key != "keys" && s.key != "profile" && !crate::settings::rows::hidden(s, cfg) {
            out.push(plain(What::Jump(s.section, s.key), format!("Settings: {}", s.label), s.section.title().into()));
        }
    }
    out
}

/// Las que coinciden con `q`, mejores primero (sin consulta, en orden).
pub fn filter(items: &[Item], q: &str) -> Vec<usize> {
    if q.trim().is_empty() {
        return (0..items.len()).collect();
    }
    let mut v: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let mut total = 0;
            for w in q.split_whitespace() {
                let (sc, _) = fuzzy(w, &it.label).or_else(|| fuzzy(w, &it.hint).map(|(s, p)| (s - 50, p)))?;
                total += sc;
            }
            Some((total, i))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().map(|(_, i)| i).collect()
}

impl App {
    pub(crate) fn palette_open(&mut self) {
        if self.palette.is_some() {
            self.palette_close(true);
            return;
        }
        let fonts = crate::settings::fontpick::families(self.hwnd, crate::WM_SETTINGS_WAKE);
        let cfg = self.edits().committed.clone();
        let items = items(&cfg, &self.keymap, fonts);
        let shown = filter(&items, "");
        self.palette = Some(Box::new(CommandPalette { query: TextField::default(), items, shown, sel: 0, scroll: 0, before: cfg, opened: Instant::now(), anim: crate::os_animations(), hits: Vec::new(), hover: None, pressed: None }));
        if self.drawer.is_none() {
            self.renderer.ui_grow(true);
        }
        self.update_focus();
        self.render();
    }

    /// Cierra la paleta; `revert`: lo que se estaba mostrando vuelve a como estaba.
    pub(crate) fn palette_close(&mut self, revert: bool) {
        let Some(p) = self.palette.take() else { return };
        if revert {
            let committed = self.edits.as_ref().map(|e| e.committed.clone()).unwrap_or(p.before);
            self.show_cfg(committed);
        }
        if self.drawer.is_none() {
            self.renderer.ui_grow(false);
        }
        self.update_focus();
        self.render();
    }

    /// Las fuentes llegaron (se buscan en otro hilo): se agregan a la paleta abierta.
    pub(crate) fn palette_fonts(&mut self) {
        let fonts = crate::settings::fontpick::families(self.hwnd, crate::WM_SETTINGS_WAKE);
        let cfg = self.edits().committed.clone();
        let km = self.keymap.clone();
        if let Some(p) = self.palette.as_mut() {
            p.items = items(&cfg, &km, fonts);
            p.shown = filter(&p.items, &p.query.text);
            p.sel = p.sel.min(p.shown.len().saturating_sub(1));
        }
    }

    fn palette_preview(&mut self) {
        let Some(p) = self.palette.as_ref() else { return };
        let item = p.shown.get(p.sel).map(|&i| p.items[i].clone());
        let mut cfg = self.edits().committed.clone();
        if let Some(Item { what: What::Set(key, v), preview: true, .. }) = item {
            if let Some(s) = config::file::lookup(key) {
                let _ = (s.set)(&mut cfg, &v);
            }
        }
        self.show_cfg(cfg);
    }

    fn palette_run(&mut self) {
        let Some(p) = self.palette.as_ref() else { return };
        let Some(item) = p.shown.get(p.sel).map(|&i| p.items[i].clone()) else { return };
        self.palette.take();
        if self.drawer.is_none() {
            self.renderer.ui_grow(false);
        }
        self.update_focus();
        match item.what {
            What::Run(a) => {
                self.run_action(&a);
            }
            What::Set(key, v) => {
                if let Some(s) = config::file::lookup(key) {
                    self.commit("", move |c| (s.set)(c, &v));
                }
            }
            What::Button(b) => {
                // Con el cajon abierto, para que se vea lo que paso.
                self.settings_open(Some(Section::Advanced));
                self.button(b);
            }
            What::Jump(sec, key) => {
                self.settings_open(Some(sec));
                if let Some(dr) = self.drawer.as_mut() {
                    if let Some(i) = dr.rows.iter().position(|r| r.id() == key) {
                        dr.sel = i;
                        dr.zone = crate::settings::Zone::Rows;
                    }
                }
                self.scroll_to_sel();
            }
        }
        self.render();
    }

    /// Una tecla con la paleta abierta (se la come toda).
    pub(crate) fn palette_key(&mut self, vk: u16, m: Mods) -> bool {
        let hwnd = self.hwnd;
        let Some(p) = self.palette.as_mut() else { return false };
        let n = p.shown.len();
        match vk {
            input::VK_ESCAPE => {
                if !p.query.text.is_empty() {
                    p.query.clear();
                    p.shown = filter(&p.items, "");
                    p.sel = 0;
                    p.scroll = 0;
                    self.palette_preview();
                    self.render();
                } else {
                    self.palette_close(true);
                }
                return true;
            }
            input::VK_RETURN => {
                self.palette_run();
                return true;
            }
            input::VK_UP | input::VK_DOWN | input::VK_PRIOR | input::VK_NEXT if n > 0 => {
                p.sel = match vk {
                    input::VK_UP => (p.sel + n - 1) % n,
                    input::VK_DOWN => (p.sel + 1) % n,
                    input::VK_PRIOR => p.sel.saturating_sub(VISIBLE - 1),
                    _ => (p.sel + VISIBLE - 1).min(n - 1),
                };
                if p.sel < p.scroll {
                    p.scroll = p.sel;
                } else if p.sel >= p.scroll + VISIBLE {
                    p.scroll = p.sel + 1 - VISIBLE;
                }
                self.palette_preview();
                self.render();
                return true;
            }
            _ => {}
        }
        // Ctrl+Shift+P otra vez cierra.
        if vk == 0x50 && m.ctrl && m.shift {
            self.palette_close(true);
            return true;
        }
        let r = p.query.key(vk, m, &mut |c| match c {
            Some(t) => {
                crate::os::copy(hwnd, t);
                None
            }
            None => crate::os::paste(hwnd),
        });
        if r == Edit::Changed {
            self.palette_requery();
        }
        if r != Edit::No {
            self.render();
        }
        true
    }

    fn palette_requery(&mut self) {
        let Some(p) = self.palette.as_mut() else { return };
        p.shown = filter(&p.items, &p.query.text);
        p.sel = 0;
        p.scroll = 0;
        self.palette_preview();
    }

    pub(crate) fn palette_char(&mut self, c: char) -> bool {
        let Some(p) = self.palette.as_mut() else { return false };
        if p.query.char(c) {
            self.palette_requery();
            self.render();
        }
        true
    }

    pub(crate) fn palette_button(&mut self, down: bool, x: i32, y: i32) -> bool {
        let Some(p) = self.palette.as_mut() else { return false };
        let hit = p.hits.iter().rev().find(|(_, r)| x as f32 + 0.5 >= r[0] && (x as f32 + 0.5) < r[2] && y as f32 + 0.5 >= r[1] && (y as f32 + 0.5) < r[3]).map(|(h, _)| *h);
        if down {
            p.pressed = hit;
            if hit.is_none() {
                // Afuera: se cierra sin elegir.
                self.palette_close(true);
            }
            return true;
        }
        if let (Some(PHit::Item(i)), true) = (hit, hit == p.pressed) {
            if let Some(pos) = p.shown.iter().position(|&k| k == i) {
                p.sel = pos;
                self.palette_run();
            }
        }
        if let Some(p) = self.palette.as_mut() {
            p.pressed = None;
        }
        true
    }

    pub(crate) fn palette_move(&mut self, x: i32, y: i32) -> bool {
        let Some(p) = self.palette.as_mut() else { return false };
        let hit = p.hits.iter().rev().find(|(_, r)| x as f32 + 0.5 >= r[0] && (x as f32 + 0.5) < r[2] && y as f32 + 0.5 >= r[1] && (y as f32 + 0.5) < r[3]).map(|(h, _)| *h);
        if hit != p.hover {
            p.hover = hit;
            self.render();
        }
        hit.is_some()
    }

    pub(crate) fn palette_wheel(&mut self, delta: i32) -> bool {
        let Some(p) = self.palette.as_mut() else { return false };
        let max = p.shown.len().saturating_sub(VISIBLE);
        p.scroll = (p.scroll as i32 - delta.signum() * 3).clamp(0, max as i32) as usize;
        self.render();
        true
    }
}

/// Arma la paleta en `q` (encima de todo).
pub fn draw(p: &mut CommandPalette, r: &mut crate::render::Renderer, q: &mut Vec<Quad>, g: crate::chrome::Geom, pal: &config::Palette, t: f32) {
    let s = g.s;
    let th = Theme::new(pal);
    let win_w = g.w as f32 / s;
    let top = g.bar_height() as f32 / s;
    let w = 600.0f32.min(win_w - 32.0);
    let x = (win_w - w) / 2.0;
    let y = top + 6.0 - (1.0 - t) * 6.0;
    let rows = p.shown.len().min(VISIBLE);
    let h = 44.0 + rows.max(1) as f32 * ITEM_H + 8.0 + 26.0;
    let mut pen = Pen { s, q, clip: [0.0, 0.0] };
    p.hits.clear();
    let rr = pen.framed(x, y, w, h, OPAQUE | th.float, OPAQUE | th.c.line_strong, 8.0);
    p.hits.push((PHit::Panel, rr));
    // Buscador.
    let fcopy = p.query.clone();
    field(&mut pen, r, &th, x + 8.0, y + 8.0, w - 16.0, 30.0, Some(&fcopy), "", "", true, false);
    if p.query.text.is_empty() {
        let cw = char_w(r, FS, s);
        pen.text(r, "Type a command, a setting, a color scheme or a font", FS, &Face::Regular, x + 16.0 + cw, y + 23.0, OPAQUE | th.c.text3);
    }
    let mut iy = y + 44.0;
    if p.shown.is_empty() {
        pen.text(r, "Nothing matches.", FS, &Face::Regular, x + 16.0, iy + ITEM_H / 2.0, OPAQUE | th.c.text3);
    }
    for (pos, &k) in p.shown.iter().enumerate().skip(p.scroll).take(VISIBLE) {
        let it = &p.items[k];
        let on = pos == p.sel;
        let hv = p.hover == Some(PHit::Item(k));
        let rr = pen.rect(x + 6.0, iy, w - 12.0, ITEM_H, if on { alpha(th.c.accent, 0.14) } else if hv { th.c.hover } else { 0 }, 4.0);
        p.hits.push((PHit::Item(k), rr));
        let cy = iy + ITEM_H / 2.0;
        let mut tx = x + 16.0;
        if let Some(sp) = &it.swatch {
            swatch(&mut pen, &th, tx, cy, sp);
            tx += 36.0;
        }
        let hw = if it.hint.is_empty() { 0.0 } else { measure(r, &it.hint, FS_SM, &Face::Regular, s) + 16.0 };
        let room = x + w - 16.0 - hw - tx;
        // Lo que coincide, subrayado.
        if !p.query.text.trim().is_empty() && it.face == Face::Regular {
            let cw = char_w(r, FS, s);
            for word in p.query.text.split_whitespace() {
                if let Some((_, ps)) = fuzzy(word, &it.label) {
                    for c in ps {
                        if (c as f32 + 1.0) * cw < room {
                            pen.rect(tx + c as f32 * cw, cy + 7.0, cw, 1.5, alpha(th.c.accent, 0.8), 0.0);
                        }
                    }
                }
            }
        }
        // Las fuentes: el nombre en la suya, despues de "Font: ".
        if let (Face::Family(_), Some(rest)) = (&it.face, it.label.strip_prefix("Font: ")) {
            let lw = pen.text(r, "Font: ", FS, &Face::Regular, tx, cy, OPAQUE | th.c.text2);
            pen.text_max(r, rest, FS, &it.face, tx + lw, cy, room - lw, OPAQUE | if on { th.c.text } else { th.c.text2 });
        } else {
            pen.text_max(r, &it.label, FS, &Face::Regular, tx, cy, room, OPAQUE | if on { th.c.text } else { th.c.text2 });
        }
        if hw > 0.0 {
            pen.text_right(r, &it.hint, FS_SM, &Face::Regular, x + w - 16.0, cy, OPAQUE | th.c.text3);
        }
        iy += ITEM_H;
    }
    if p.shown.len() > VISIBLE {
        let track = VISIBLE as f32 * ITEM_H - 4.0;
        let len = (VISIBLE as f32 / p.shown.len() as f32 * track).max(18.0);
        let ty = y + 46.0 + p.scroll as f32 / (p.shown.len() - VISIBLE) as f32 * (track - len);
        pen.rect(x + w - 6.0, ty, 2.5, len, alpha(th.c.text3, 0.6), 1.25);
    }
    // Pie: como se usa.
    let fy = y + h - 14.0;
    pen.icon(r, Icon::Keyboard, 13.0, x + 20.0, fy, OPAQUE | th.c.text3);
    pen.text(r, "Arrows preview schemes and fonts · Enter keeps · Esc goes back", FS_SM, &Face::Regular, x + 32.0, fy, OPAQUE | th.c.text3);
    let _ = d::LINE;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_lists_and_filters() {
        let cfg = Config::default();
        let km = keys::Keymap::new(&cfg);
        let all = items(&cfg, &km, Some(vec!["Consolas".into()]));
        assert!(all.iter().any(|i| i.label == "New tab: WSL"));
        assert!(all.iter().any(|i| i.label == "Font: Consolas" && i.preview));
        assert!(all.iter().any(|i| i.label.starts_with("Color scheme: ") && i.preview));
        let f = filter(&all, "new tab");
        assert_eq!(all[f[0]].label, "New tab");
        let f = filter(&all, "scheme dark+");
        assert_eq!(all[f[0]].label, "Color scheme: Dark+");
        assert!(filter(&all, "zzzzqqq").is_empty());
    }
}
