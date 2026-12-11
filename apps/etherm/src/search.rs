//! Busqueda en la pestaña (Ctrl+Shift+F): la barra arriba a la derecha (overlay.rs la dibuja),
//! desde lo mas reciente hacia arriba; Enter la anterior, Shift+Enter la siguiente, Esc cierra.
//! Mientras esta abierta, el teclado escribe en ella.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Direction, Point, Side};
use alacritty_terminal::term::search::RegexSearch;

use crate::input::{self, Mods};
use crate::view::Search;
use crate::App;

impl App {
    pub(crate) fn search_open(&mut self) {
        let t = self.tab_mut();
        if t.v.search.is_none() {
            t.v.search = Some(Search { query: String::new(), regex: None, current: None, found: true });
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
        s.regex = if s.query.is_empty() { None } else { RegexSearch::new(&regex::escape(&s.query)).ok() };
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
