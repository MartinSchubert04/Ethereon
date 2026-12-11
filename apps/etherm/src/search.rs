//! Busqueda en la pestaña (Ctrl+Shift+F): la barra arriba a la derecha (overlay.rs la dibuja),
//! desde lo mas reciente hacia arriba; Enter la anterior, Shift+Enter la siguiente, Esc cierra.
//! Mientras esta abierta, el teclado escribe en ella.
//!
//! `[search]`: expresiones regulares (Alt+R las prende o apaga en la barra), mayusculas (Alt+C:
//! smart, sensible, sin distinguir) y marcar todas las coincidencias o solo la elegida. Por
//! defecto, como siempre: texto literal, smart (sin mayusculas no distingue) y todas marcadas.

use std::cell::Cell;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Direction, Point, Side};
use alacritty_terminal::term::search::RegexSearch;

use crate::config::sections::terminal::{has_capitals, SearchCase};
use crate::input::{self, Mods};
use crate::view::Search;
use crate::App;

/// Como busca la barra abierta (una ventana por proceso: una barra a la vez que importa).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub regex: bool,
    pub case: SearchCase,
    pub all: bool,
}

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode { regex: false, case: SearchCase::Smart, all: true }) };
}

/// El modo de la busqueda de ahora.
pub fn mode() -> Mode {
    MODE.with(|m| m.get())
}

/// La expresion para `RegexSearch` (que ya es "smart": sin mayusculas no distingue). Texto literal
/// y smart: lo de siempre, escapado y nada mas.
pub fn pattern(query: &str, m: Mode) -> String {
    let body = if m.regex { query.to_string() } else { regex::escape(query) };
    let ci = match m.case {
        SearchCase::Smart if !m.regex => return body,
        SearchCase::Smart => !has_capitals(query),
        SearchCase::Sensitive => false,
        SearchCase::Insensitive => true,
    };
    format!("{}{body}", if ci { "(?i)" } else { "(?-i)" })
}

impl App {
    pub(crate) fn search_open(&mut self) {
        let s = &self.cfg.search;
        let m = Mode { regex: s.regex, case: s.case, all: s.highlight_all };
        let t = self.tab_mut();
        if t.v.search.is_none() {
            MODE.with(|c| c.set(m));
            t.v.search = Some(Search { query: String::new(), regex: None, current: None, found: true });
            // La busqueda y las pistas no van juntas.
            if matches!(t.v.hints, Some(crate::hints::Hints::Labels { .. })) {
                t.v.hints = None;
            }
        }
        self.render();
    }

    pub(crate) fn search_close(&mut self) {
        self.tab_mut().v.search = None;
        self.render();
    }

    /// Texto nuevo: se busca desde abajo (lo mas reciente) hacia arriba.
    pub(crate) fn search_update(&mut self) {
        let t = self.tab_mut();
        let Some(s) = t.v.search.as_mut() else { return };
        s.current = None;
        s.regex = if s.query.is_empty() { None } else { RegexSearch::new(&pattern(&s.query, mode())).ok() };
        s.found = true;
        if s.regex.is_some() {
            let emu = t.emu.lock().unwrap();
            let origin = Point::new(emu.term.bottommost_line(), emu.term.last_column());
            drop(emu);
            self.search_step(origin, Direction::Left);
        }
        self.render();
    }

    pub(crate) fn search_next(&mut self, older: bool) {
        let t = self.tab();
        let Some(s) = t.v.search.as_ref() else { return };
        let Some((a, b)) = s.current else {
            self.search_update();
            return;
        };
        let emu = t.emu.lock().unwrap();
        let origin = if older { a.sub(&emu.term, Boundary::None, 1) } else { b.add(&emu.term, Boundary::None, 1) };
        drop(emu);
        self.search_step(origin, if older { Direction::Left } else { Direction::Right });
        self.render();
    }

    fn search_step(&mut self, origin: Point, dir: Direction) {
        let t = self.tab_mut();
        let Some(s) = t.v.search.as_mut() else { return };
        let Some(re) = s.regex.as_mut() else { return };
        let mut emu = t.emu.lock().unwrap();
        let side = if dir == Direction::Left { Side::Right } else { Side::Left };
        match emu.term.search_next(re, origin, dir, side, None) {
            Some(m) => {
                s.current = Some((*m.start(), *m.end()));
                s.found = true;
                emu.term.scroll_to_point(*m.start());
            }
            None => s.found = s.current.is_some(),
        }
    }

    /// Una tecla con la busqueda abierta. `true`: ya se atendio (no se traduce a caracter).
    pub(crate) fn search_key(&mut self, vk: u16, m: Mods) -> bool {
        match vk {
            input::VK_ESCAPE => self.search_close(),
            input::VK_RETURN => self.search_next(!m.shift),
            input::VK_BACK => {
                if let Some(s) = self.tab_mut().v.search.as_mut() {
                    s.query.pop();
                }
                self.search_update();
            }
            0x72 /* F3 */ => self.search_next(!m.shift),
            // Alt+R: expresiones regulares; Alt+C: mayusculas (smart, sensible, sin distinguir).
            0x52 if m.alt && !m.ctrl => {
                MODE.with(|c| c.set(Mode { regex: !mode().regex, ..mode() }));
                self.search_update();
            }
            0x43 if m.alt && !m.ctrl => {
                let case = match mode().case {
                    SearchCase::Smart => SearchCase::Sensitive,
                    SearchCase::Sensitive => SearchCase::Insensitive,
                    SearchCase::Insensitive => SearchCase::Smart,
                };
                MODE.with(|c| c.set(Mode { case, ..mode() }));
                self.search_update();
            }
            0x56 if m.ctrl => self.paste(),
            0x46 if m.ctrl && m.shift => self.search_close(),
            _ => return !(0x20..0x70).contains(&vk) || m.ctrl,
        }
        true
    }

    /// Un caracter escrito con la busqueda abierta. `false`: no esta abierta.
    pub(crate) fn search_char(&mut self, ch: char) -> bool {
        let Some(s) = self.tab_mut().v.search.as_mut() else { return false };
        if !ch.is_control() {
            s.query.push(ch);
            self.search_update();
        }
        true
    }

    /// Pegar con la busqueda abierta: la primera linea va a la busqueda. `false`: no esta abierta.
    pub(crate) fn search_paste(&mut self, text: &str) -> bool {
        let Some(s) = self.tab_mut().v.search.as_mut() else { return false };
        s.query.push_str(text.lines().next().unwrap_or(""));
        self.search_update();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        let m = Mode { regex: false, case: SearchCase::Smart, all: true };
        // Lo de siempre: escapado y nada mas.
        assert_eq!(pattern("a.b(", m), r"a\.b\(");
        assert_eq!(pattern("Err", Mode { case: SearchCase::Insensitive, ..m }), "(?i)Err");
        assert_eq!(pattern("err", Mode { case: SearchCase::Sensitive, ..m }), "(?-i)err");
        let r = Mode { regex: true, ..m };
        assert_eq!(pattern(r"\d+\S", r), r"(?i)\d+\S");
        assert_eq!(pattern(r"Fail\w*", r), r"(?-i)Fail\w*");
        assert!(RegexSearch::new(&pattern("(oops", r)).is_err());
    }
}
