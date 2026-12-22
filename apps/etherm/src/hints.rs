//! Modo pistas (plan S1, como Quick Select de WezTerm o el kitten hints de Kitty): Ctrl+Shift+Space
//! pone etiquetas encima de URLs, rutas, IPs, MACs, interfaces, UUIDs, hashes y numeros de la
//! pantalla; tipear la etiqueta copia (o pega en la shell con Shift, o abre con Alt). Las mas
//! cercanas al cursor llevan las etiquetas mas cortas y ninguna es el comienzo de otra.
//! overlay.rs las dibuja.
//!
//! Tambien es la capa modal del paquete C sobre la grilla: el pegado que espera confirmacion
//! (paste.rs) vive aca, asi el teclado tiene un solo lugar donde preguntar (`App::modal_key`).
//!
//! Los patrones (`patterns`) los usa tambien el doble clic "smart" (select.rs).

use std::sync::OnceLock;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use regex::Regex;

use crate::config::sections::terminal::HintAction;
use crate::config::Config;
use crate::emu::Listener;
use crate::input::{self, Mods};
use crate::App;

/// La capa modal de una pestaña mientras esta abierta.
#[derive(Clone, Debug)]
pub enum Hints {
    /// Etiquetas sobre lo que se puede elegir y lo que se lleva tipeado.
    Labels { hits: Vec<Hit>, typed: String },
    /// Un pegado que espera Enter (o Esc): el texto y por que se pregunta.
    Paste { text: String, why: String },
}

/// Algo elegible en la pantalla: celdas visibles (fila, columna) de inicio y fin, su texto, que es
/// y su etiqueta.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub text: String,
    pub kind: &'static str,
    pub label: String,
}

/// Un patron incorporado: nombre (el de `[hints]`), expresion y grupo a tomar.
pub struct Pattern {
    pub name: &'static str,
    pub re: Regex,
    pub group: usize,
}

/// Los incorporados, en orden de prioridad (uno que se pisa con uno anterior no cuenta).
pub fn patterns() -> &'static [Pattern] {
    static P: OnceLock<Vec<Pattern>> = OnceLock::new();
    P.get_or_init(|| {
        let p = |name, src: &str, group| Pattern { name, re: Regex::new(src).expect("patron de pistas"), group };
        vec![
            p("url", crate::links::url_regex().as_str(), 0),
            // Windows: C:\..., \\server\share\...; Linux: /..., ~/..., ./... (despues de un espacio,
            // comilla o parentesis, asi "10/12" no es una ruta); relativas con :linea.
            p("path", r#"(?:^|[\s"'(=\[])((?:[A-Za-z]:\\|\\\\[\w.$-]+\\)[^\s"'<>|*?:]*(?::\d+(?::\d+)?)?|(?:~|\.{1,2})?/[\w.\-@+~/]*[\w\-@+~](?::\d+(?::\d+)?)?|[\w.\-]+(?:[/\\][\w.\-@+]+)+:\d+(?::\d+)?)"#, 1),
            p("email", r"\b[\w.+-]+@[\w-]+(?:\.[\w-]+)+\b", 0),
            p("uuid", r"\b[0-9a-fA-F]{8}-(?:[0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}\b", 0),
            p("mac", r"(?i)\b[0-9a-f]{2}(?:[:-][0-9a-f]{2}){5}\b|\b[0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4}\b", 0),
            // IPv4 con mascara o puerto, IPv6 (con un digito: "Bad::" no).
            p("ip", r"(?i)\b(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3}(?:/\d{1,2}|:\d{1,5})?\b|\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b|\b(?:[0-9a-f]{1,4}:){1,6}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*)?(?:/\d{1,3})?", 0),
            p("iface", r"(?i)\b(?:(?:Gi(?:gabitEthernet)?|Fa(?:stEthernet)?|Te(?:nGigabitEthernet)?|Twe(?:ntyFiveGigE)?|Fo(?:rtyGigabitEthernet)?|Hu(?:ndredGigE)?|Eth(?:ernet)?|Po(?:rt-channel)?|Vl(?:an)?|Lo(?:opback)?|Tu(?:nnel)?|Se(?:rial)?)\s?\d+(?:[/:.]\d+)*|(?:ge|xe|et|ae)-\d+(?:/\d+)*(?:\.\d+)?|(?:ether|sfp-sfpplus|bridge|wlan|eth|ens|eno|enp\w*|wlp\w*|docker|veth\w*|bond|tun|tap|wg)\d+)\b", 0),
            p("hash", r"\b[0-9a-f]{7,64}\b", 0),
            // Numeros sueltos (PIDs, puertos, contadores): no los de una fecha, hora o version.
            p("number", r"(?:^|[\s(\[=,])(\d{3,})(?:$|[\s)\],;]|\.(?:$|\s))", 1),
        ]
    })
}

/// El patron esta prendido en `[hints]`.
fn wanted(cfg: &Config, name: &str) -> bool {
    let h = &cfg.hints;
    match name {
        "url" => h.url,
        "path" => h.path,
        "email" => h.email,
        "uuid" => h.uuid,
        "mac" => h.mac,
        "ip" => h.ip,
        "iface" => h.iface,
        "hash" => h.hash,
        "number" => h.number,
        _ => false,
    }
}

/// Un hash de verdad tiene letras y numeros (si no, es una palabra o un numero).
fn plausible(kind: &str, s: &str) -> bool {
    match kind {
        "hash" => s.bytes().any(|b| b.is_ascii_digit()) && s.bytes().any(|b| b.is_ascii_alphabetic()),
        "ip" => s.bytes().any(|b| b.is_ascii_digit()) && s.len() > 3,
        _ => true,
    }
}

/// Lo que sobra al final de un enlace o ruta escrito en una oracion.
fn trim_end(kind: &str, s: &str) -> usize {
    match kind {
        "url" | "path" => s.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '\'', '"']).len(),
        _ => s.len(),
    }
}

/// Lineas logicas de la pantalla (las filas partidas por el ancho van juntas): el texto y, por
/// cada byte, su celda visible.
pub fn screen_lines(term: &Term<Listener>) -> Vec<(String, Vec<(usize, usize)>)> {
    let rows = term.screen_lines();
    let cols = term.columns();
    let offset = term.grid().display_offset() as i32;
    let mut out: Vec<(String, Vec<(usize, usize)>)> = Vec::new();
    let mut cur: Option<(String, Vec<(usize, usize)>)> = None;
    for row in 0..rows {
        let r = &term.grid()[Line(row as i32 - offset)];
        let (text, at) = cur.get_or_insert_with(Default::default);
        for c in 0..cols {
            let cell = &r[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            // Celdas de imagen y caracteres de control: espacio.
            let ch = if cell.c == '\0' || (cell.c as u32) >= crate::emu::IMAGE_BASE { ' ' } else { cell.c };
            for _ in 0..ch.len_utf8() {
                at.push((row, c));
            }
            text.push(ch);
        }
        if !r[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            out.extend(cur.take());
        }
    }
    out.extend(cur.take());
    out
}

/// Las coincidencias de la pantalla con los patrones (los del usuario primero), sin pisarse.
/// `only`: solo los patrones con estos nombres (el doble clic "smart"); `None`: los de `[hints]`.
pub fn find(term: &Term<Listener>, cfg: &Config, only: Option<&[&str]>) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (text, at) in screen_lines(term) {
        if text.trim().is_empty() {
            continue;
        }
        let mut taken: Vec<(usize, usize)> = Vec::new();
        let mut add = |s: usize, e: usize, kind: &'static str| {
            let e = s + trim_end(kind, &text[s..e]);
            if e <= s || taken.iter().any(|&(a, b)| s < b && a < e) || !plausible(kind, &text[s..e]) {
                return;
            }
            taken.push((s, e));
            hits.push(Hit { start: at[s], end: at[e - 1], text: text[s..e].to_string(), kind, label: String::new() });
        };
        if only.is_none() {
            for p in cfg.hints.pattern.0.iter().filter(|p| p.enabled) {
                for c in p.re.captures_iter(&text) {
                    if let Some(m) = c.get(p.group) {
                        add(m.start(), m.end(), "pattern");
                    }
                }
            }
        }
        for p in patterns().iter().filter(|p| only.map_or_else(|| wanted(cfg, p.name), |o| o.contains(&p.name))) {
            for c in p.re.captures_iter(&text) {
                if let Some(m) = c.get(p.group) {
                    add(m.start(), m.end(), p.name);
                }
            }
        }
    }
    hits
}

/// `n` etiquetas con las letras de `alphabet`, las mas cortas primero, y ninguna es el comienzo de
/// otra (como Vimium: se abre la primera hoja hasta que alcanzan).
pub fn labels(n: usize, alphabet: &[char]) -> Vec<String> {
    if n == 0 || alphabet.len() < 2 {
        return Vec::new();
    }
    let mut v: Vec<String> = vec![String::new()];
    let mut at = 0;
    while v.len() - at < n || v.len() == 1 {
        let base = v[at].clone();
        at += 1;
        for c in alphabet {
            v.push(format!("{base}{c}"));
        }
    }
    v.drain(..at);
    v.truncate(n);
    v
}

/// Ordena de la mas cercana al cursor a la mas lejana y les pone etiqueta.
pub fn assign(hits: &mut [Hit], cursor: (usize, usize), alphabet: &[char]) {
    let d = |h: &Hit| (h.start.0.abs_diff(cursor.0), h.start.1.abs_diff(cursor.1));
    hits.sort_by_key(|h| (d(h), h.start));
    let names = labels(hits.len(), alphabet);
    for (h, l) in hits.iter_mut().zip(names) {
        h.label = l;
    }
}

/// La letra de una tecla (para tipear etiquetas sin WM_CHAR).
fn key_char(vk: u16) -> Option<char> {
    match vk {
        0x41..=0x5A => Some((b'a' + (vk - 0x41) as u8) as char),
        0x30..=0x39 => Some((b'0' + (vk - 0x30) as u8) as char),
        0x60..=0x69 => Some((b'0' + (vk - 0x60) as u8) as char),
        _ => None,
    }
}

impl App {
    /// Ctrl+Shift+Space: abre el modo pistas (o lo cierra si ya esta).
    pub(crate) fn hints_open(&mut self) {
        if matches!(self.tab().v.hints, Some(Hints::Labels { .. })) {
            self.tab_mut().v.hints = None;
            self.render();
            return;
        }
        let alphabet = crate::config::sections::terminal::alphabet(&self.cfg);
        let hits = {
            let emu = self.tab().emu.lock().unwrap();
            let mut hits = find(&emu.term, &self.cfg, None);
            let c = emu.term.grid().cursor.point;
            let row = (c.line.0 + emu.term.grid().display_offset() as i32).max(0) as usize;
            assign(&mut hits, (row, c.column.0), &alphabet);
            hits
        };
        let t = self.tab_mut();
        t.v.search = None;
        t.v.hints = Some(Hints::Labels { hits, typed: String::new() });
        self.render();
    }

    /// Una tecla con la capa modal abierta (pistas o pegado por confirmar). `true`: ya se atendio
    /// (la capa se queda con todo el teclado mientras esta abierta). Hook de main.rs (`on_key`).
    pub(crate) fn modal_key(&mut self, vk: u16, m: Mods) -> bool {
        // Solo para las capturas de prueba (compilacion de depuracion con ETHERM_TEST=1): Ctrl no se
        // puede mandar con mensajes, asi que F24 abre las pistas y F23 un pegado de ejemplo.
        #[cfg(debug_assertions)]
        if crate::test_mode() && self.tab().v.hints.is_none() {
            if vk == 0x87 {
                self.hints_open();
                return true;
            }
            if vk == 0x86 {
                self.paste_text("sudo reload\r\nshow running-config\r\n".into());
                return true;
            }
        }
        let Some(h) = self.tab().v.hints.clone() else { return false };
        match h {
            Hints::Paste { text, .. } => {
                match vk {
                    input::VK_RETURN => {
                        self.tab_mut().v.hints = None;
                        self.paste_now(&text);
                        self.render();
                    }
                    input::VK_ESCAPE => {
                        self.tab_mut().v.hints = None;
                        self.render();
                    }
                    _ => {}
                }
                true
            }
            Hints::Labels { hits, mut typed } => {
                if vk == input::VK_ESCAPE || (vk == input::VK_SPACE && m.ctrl) {
                    self.tab_mut().v.hints = None;
                    self.render();
                    return true;
                }
                if vk == input::VK_BACK {
                    typed.pop();
                } else if let Some(c) = key_char(vk).filter(|_| !m.ctrl) {
                    let next = format!("{typed}{c}");
                    if let Some(hit) = hits.iter().find(|h| h.label == next) {
                        let action = if m.shift {
                            HintAction::Paste
                        } else if m.alt {
                            HintAction::Open
                        } else {
                            self.cfg.hints.action
                        };
                        let hit = hit.clone();
                        self.tab_mut().v.hints = None;
                        self.hint_act(&hit, action);
                        self.render();
                        return true;
                    }
                    if hits.iter().any(|h| h.label.starts_with(&next)) {
                        typed = next;
                    }
                } else if hits.is_empty() {
                    // Nada que elegir: cualquier tecla cierra.
                    self.tab_mut().v.hints = None;
                    self.render();
                    return true;
                }
                self.tab_mut().v.hints = Some(Hints::Labels { hits, typed });
                self.render();
                true
            }
        }
    }

    fn hint_act(&mut self, hit: &Hit, action: HintAction) {
        match action {
            HintAction::Copy => crate::os::copy(self.hwnd, &hit.text),
            HintAction::Paste => {
                let bracketed = self.cfg.paste.bracketed && self.tab().emu.lock().unwrap().term.mode().contains(TermMode::BRACKETED_PASTE);
                let b = input::paste(&hit.text, bracketed);
                self.write(&b);
            }
            HintAction::Open => match hit.kind {
                "url" => self.link_opened(crate::links::open_url(&hit.text)),
                "path" => crate::links::open_path(&self.cfg.links.editor, &hit.text),
                // Lo que no se abre se copia.
                _ => crate::os::copy(self.hwnd, &hit.text),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn term_with(text: &str, cols: usize) -> crate::emu::Emu {
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = Arc::new(crate::emu::Shared::new(crate::config::load().1.palette));
        let mut e = crate::emu::Emu::new(cols, 10, Listener { tx, shared });
        e.feed(text.as_bytes());
        e
    }

    #[test]
    fn labels_are_prefix_free_and_short_first() {
        let a: Vec<char> = "asdf".chars().collect();
        assert_eq!(labels(3, &a), ["a", "s", "d"]);
        assert_eq!(labels(4, &a), ["a", "s", "d", "f"]);
        let l = labels(10, &a);
        assert_eq!(l.len(), 10);
        for x in &l {
            for y in &l {
                assert!(x == y || !y.starts_with(x.as_str()), "{x} es comienzo de {y}");
            }
        }
        // Las de una letra primero: con 10 y 4 letras quedan 2 de una y 8 de dos.
        assert_eq!(l.iter().filter(|x| x.len() == 1).count(), 2);
        assert!(l.windows(2).all(|w| w[0].len() <= w[1].len()));
        let l = labels(500, &a);
        assert_eq!(l.len(), 500);
        assert!(labels(0, &a).is_empty());
    }

    #[test]
    fn finds_and_labels_nearest_first() {
        let cfg = Config::default();
        let e = term_with("ping 10.0.0.1/24 from aa:bb:cc:dd:ee:ff\r\nsee https://example.com/x. and C:\\Users\\me\\a.log:12\r\ncommit 3f2a9c1d pid 4242 on Gi1/0/24\r\n", 80);
        let mut hits = find(&e.term, &cfg, None);
        let texts: Vec<(&str, &str)> = hits.iter().map(|h| (h.kind, h.text.as_str())).collect();
        assert!(texts.contains(&("ip", "10.0.0.1/24")), "{texts:?}");
        assert!(texts.contains(&("mac", "aa:bb:cc:dd:ee:ff")), "{texts:?}");
        assert!(texts.contains(&("url", "https://example.com/x")), "{texts:?}");
        assert!(texts.contains(&("path", "C:\\Users\\me\\a.log:12")), "{texts:?}");
        assert!(texts.contains(&("hash", "3f2a9c1d")), "{texts:?}");
        assert!(texts.contains(&("number", "4242")), "{texts:?}");
        assert!(texts.contains(&("iface", "Gi1/0/24")), "{texts:?}");
        // "10/12" no es una ruta, "deadbeef" sin digitos no es un hash.
        let e2 = term_with("on 10/12 the deadbeef at 2026-12-11 10:41:02 v1.234.5", 80);
        assert!(find(&e2.term, &cfg, None).is_empty());
        // El cursor esta en la fila 3: las de la fila 2 llevan las etiquetas de una letra.
        let alphabet: Vec<char> = "asdfghjkl".chars().collect();
        assign(&mut hits, (3, 0), &alphabet);
        assert_eq!(hits[0].start.0, 2);
        assert_eq!(hits[0].label.len(), 1);
        assert_eq!(hits[0].text, "3f2a9c1d");
    }

    #[test]
    fn wrapped_lines_are_one() {
        let cfg = Config::default();
        // 20 columnas: la URL ocupa dos filas.
        let e = term_with("go https://example.com/a/very/long/path now", 20);
        let hits = find(&e.term, &cfg, Some(&["url"]));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].text, "https://example.com/a/very/long/path");
        assert_eq!(hits[0].start, (0, 3));
        assert_eq!(hits[0].end, (1, 18));
    }

    #[test]
    fn user_patterns_and_switches() {
        let (cfg, issues) = crate::config::file::parse("[hints]\nnumber = false\n[[hints.pattern]]\nregex = 'pod/([a-z0-9-]+)'\ngroup = 1\n");
        assert!(issues.is_empty(), "{issues:?}");
        let e = term_with("pod/web-7d9f-abc12 restarted 1234 times", 80);
        let hits = find(&e.term, &cfg, None);
        assert_eq!(hits.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(), ["web-7d9f-abc12"]);
    }
}
