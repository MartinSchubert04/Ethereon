//! Enlaces en la grilla: los de OSC 8 y las URLs escritas en el texto. Bajo el mouse se subrayan
//! (overlay.rs) y Ctrl+clic los abre (`os::open`).

use std::sync::OnceLock;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;

use crate::emu::Listener;

/// Enlace bajo el mouse: fila visible, columnas [desde, hasta] y destino.
#[derive(Clone, PartialEq)]
pub struct Link {
    pub row: usize,
    pub from: usize,
    pub to: usize,
    pub url: String,
}

pub fn url_regex() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r#"(?i)\b(?:https?|ftp|file)://[^\s"'<>`]+"#).unwrap())
}

/// Enlace bajo la celda (`row` es la fila visible): uno de OSC 8 o una URL escrita en el texto.
pub fn link_at(term: &Term<Listener>, col: usize, row: usize) -> Option<Link> {
    let cols = term.columns();
    let line = Line(row as i32 - term.grid().display_offset() as i32);
    let r = &term.grid()[line];
    if let Some(h) = r[Column(col)].hyperlink() {
        let same = |c: usize| r[Column(c)].hyperlink().is_some_and(|o| o == h);
        let mut from = col;
        while from > 0 && same(from - 1) {
            from -= 1;
        }
        let mut to = col;
        while to + 1 < cols && same(to + 1) {
            to += 1;
        }
        return Some(Link { row, from, to, url: h.uri().to_string() });
    }
    let mut text = String::new();
    let mut starts = Vec::with_capacity(cols);
    for c in 0..cols {
        starts.push(text.len());
        let cell = &r[Column(c)];
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            text.push(if cell.c == '\0' { ' ' } else { cell.c });
        }
    }
    for m in url_regex().find_iter(&text) {
        let url = m.as_str().trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '\'', '"']);
        let (s, e) = (m.start(), m.start() + url.len());
        let from = starts.iter().position(|&b| b >= s)?;
        let to = starts.iter().rposition(|&b| b < e)?;
        if (from..=to).contains(&col) {
            return Some(Link { row, from, to, url: url.to_string() });
        }
    }
    None
}

/// Abre el enlace (Ctrl+clic).
pub fn open(l: &Link) {
    crate::os::open(&l.url);
}
