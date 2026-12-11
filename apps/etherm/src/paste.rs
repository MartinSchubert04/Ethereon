//! Pegar (Ctrl+V, Ctrl+Shift+V, clic derecho sin seleccion): el portapapeles va a la shell, entre
//! las marcas de pegado si la aplicacion las pidio (input.rs), o a la busqueda si esta abierta.

use alacritty_terminal::term::TermMode;

use crate::{input, os, App};

impl App {
    pub(crate) fn paste(&mut self) {
        let Some(text) = os::paste(self.hwnd) else { return };
        if self.search_paste(&text) {
            return;
        }
        let bracketed = self.tab().emu.lock().unwrap().term.mode().contains(TermMode::BRACKETED_PASTE);
        self.write(&input::paste(&text, bracketed));
    }
}
