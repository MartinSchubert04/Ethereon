//! Un campo de texto de una linea (el buscador de settings, los valores de texto, la paleta de
//! comandos): cursor, seleccion, Ctrl A/C/V/X, Ctrl Backspace, Home/End. Sin dibujo: draw.rs lo
//! dibuja con `text`, `caret` y `anchor` (en caracteres).

use crate::input::{self, Mods};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextField {
    pub text: String,
    /// Posicion del cursor, en caracteres.
    pub caret: usize,
    /// El otro extremo de la seleccion (igual a `caret`: nada seleccionado).
    pub anchor: usize,
}

/// Lo que paso con una tecla.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// No era para el campo (Enter, Esc, flechas arriba y abajo...).
    No,
    /// Movio el cursor o la seleccion.
    Moved,
    /// Cambio el texto.
    Changed,
}

fn byte(s: &str, ch: usize) -> usize {
    s.char_indices().nth(ch).map(|(i, _)| i).unwrap_or(s.len())
}

impl TextField {
    pub fn new(text: &str) -> Self {
        let n = text.chars().count();
        TextField { text: text.to_string(), caret: n, anchor: n }
    }

    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> String {
        let (a, b) = self.selection();
        self.text.chars().skip(a).take(b - a).collect()
    }

    fn delete_selection(&mut self) -> bool {
        let (a, b) = self.selection();
        if a == b {
            return false;
        }
        let (ba, bb) = (byte(&self.text, a), byte(&self.text, b));
        self.text.replace_range(ba..bb, "");
        self.caret = a;
        self.anchor = a;
        true
    }

    pub fn set(&mut self, text: &str) {
        *self = TextField::new(text);
        self.anchor = self.caret;
    }

    pub fn clear(&mut self) {
        *self = TextField::default();
    }

    /// Escribe (reemplaza lo seleccionado). Los saltos de linea se vuelven espacios.
    pub fn insert(&mut self, s: &str) {
        self.delete_selection();
        let clean: String = s.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
        let at = byte(&self.text, self.caret);
        self.text.insert_str(at, &clean);
        self.caret += clean.chars().count();
        self.anchor = self.caret;
    }

    /// Principio de la palabra antes de `from` (Ctrl Izquierda / Ctrl Backspace).
    fn word_left(&self, from: usize) -> usize {
        let c: Vec<char> = self.text.chars().collect();
        let mut i = from;
        while i > 0 && !c[i - 1].is_alphanumeric() {
            i -= 1;
        }
        while i > 0 && c[i - 1].is_alphanumeric() {
            i -= 1;
        }
        i
    }

    fn word_right(&self, from: usize) -> usize {
        let c: Vec<char> = self.text.chars().collect();
        let mut i = from;
        while i < c.len() && !c[i].is_alphanumeric() {
            i += 1;
        }
        while i < c.len() && c[i].is_alphanumeric() {
            i += 1;
        }
        i
    }

    /// Una tecla (WM_KEYDOWN). `clip`: copiar / pegar (los hace quien llama, con la ventana).
    pub fn key(&mut self, vk: u16, m: Mods, clip: &mut dyn FnMut(Option<&str>) -> Option<String>) -> Edit {
        let n = self.len();
        let moved = |f: &mut TextField, to: usize, shift: bool| {
            f.caret = to.min(n);
            if !shift {
                f.anchor = f.caret;
            }
            Edit::Moved
        };
        match vk {
            input::VK_LEFT => {
                let to = if m.ctrl { self.word_left(self.caret) } else if !m.shift && self.caret != self.anchor { self.selection().0 } else { self.caret.saturating_sub(1) };
                moved(self, to, m.shift)
            }
            input::VK_RIGHT => {
                let to = if m.ctrl { self.word_right(self.caret) } else if !m.shift && self.caret != self.anchor { self.selection().1 } else { self.caret + 1 };
                moved(self, to, m.shift)
            }
            input::VK_HOME => moved(self, 0, m.shift),
            input::VK_END => moved(self, n, m.shift),
            input::VK_BACK => {
                if !self.delete_selection() && self.caret > 0 {
                    self.anchor = if m.ctrl { self.word_left(self.caret) } else { self.caret - 1 };
                    self.delete_selection();
                }
                Edit::Changed
            }
            input::VK_DELETE => {
                if !self.delete_selection() && self.caret < n {
                    self.anchor = if m.ctrl { self.word_right(self.caret) } else { self.caret + 1 };
                    self.delete_selection();
                }
                Edit::Changed
            }
            0x41 if m.ctrl => {
                self.anchor = 0;
                self.caret = n;
                Edit::Moved
            }
            0x43 if m.ctrl => {
                let s = self.selected();
                if !s.is_empty() {
                    clip(Some(&s));
                }
                Edit::Moved
            }
            0x58 if m.ctrl => {
                let s = self.selected();
                if !s.is_empty() {
                    clip(Some(&s));
                    self.delete_selection();
                }
                Edit::Changed
            }
            0x56 if m.ctrl => {
                if let Some(t) = clip(None) {
                    self.insert(&t);
                }
                Edit::Changed
            }
            _ => Edit::No,
        }
    }

    /// Un caracter (WM_CHAR). `false`: no es para el campo (controles).
    pub fn char(&mut self, c: char) -> bool {
        if c.is_control() {
            return false;
        }
        let mut b = [0u8; 4];
        self.insert(c.encode_utf8(&mut b));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(ctrl: bool, shift: bool) -> Mods {
        Mods { ctrl, shift, alt: false }
    }

    #[test]
    fn editing() {
        let mut clip = |_: Option<&str>| Some("pegado".to_string());
        let mut f = TextField::new("font size");
        assert_eq!(f.caret, 9);
        f.key(input::VK_BACK, m(true, false), &mut clip);
        assert_eq!(f.text, "font ");
        f.char('ñ');
        f.key(input::VK_HOME, m(false, true), &mut clip);
        assert_eq!(f.selected(), "font ñ");
        f.char('x');
        assert_eq!((f.text.as_str(), f.caret), ("x", 1));
        f.key(0x56, m(true, false), &mut clip);
        assert_eq!(f.text, "xpegado");
        f.key(input::VK_LEFT, m(true, false), &mut clip);
        assert_eq!(f.caret, 0);
        f.key(input::VK_DELETE, m(false, false), &mut clip);
        assert_eq!(f.text, "pegado");
        assert_eq!(f.key(input::VK_RETURN, m(false, false), &mut clip), Edit::No);
        assert!(!f.char('\r'));
    }
}
