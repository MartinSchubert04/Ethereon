//! Emulacion: la grilla de `alacritty_terminal` mas lo que esa libreria no hace y Etherm si.
//!
//! Los bytes de la shell pasan por `feed`, que los manda al parser tal cual salvo dos cosas:
//! - **Sixel** (`ESC P ... q ... ESC \`): se decodifica aca y la imagen se escribe en la grilla
//!   como celdas del plano 16 de uso privado (U+100000 + fila*256 + columna; el 15 lo usan los
//!   iconos de Material Design de Nerd Font) con el numero de
//!   imagen en el color de letra. Asi la imagen vive en la grilla igual que el texto: se desplaza,
//!   pasa al historial y se borra con `Clear-Host` sin seguimiento aparte. El renderer reconoce
//!   esas celdas y dibuja el pedazo de imagen que les toca (10x20 pixeles por celda, la escala
//!   de Windows Terminal, para que los splash de athanor midan lo mismo).
//! - **OSC 7 y OSC 9;9** (directorio actual): se leen para abrir ventanas nuevas en la misma carpeta.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color, Handler, NamedColor, Processor, Rgb, StdSyncHandler};
use alacritty_terminal::grid::Dimensions;

use crate::config::Palette;
use crate::sixel;

/// Primer caracter de las celdas de imagen (plano 16, uso privado: ninguna fuente lo usa).
pub const IMAGE_BASE: u32 = 0x100000;
/// Pixeles de la imagen que ocupa cada celda (como Windows Terminal).
pub const IMAGE_CELL: (u32, u32) = (10, 20);
/// Tope de memoria para imagenes: pasado esto se descartan las mas viejas.
const IMAGE_BUDGET: usize = 256 << 20;

/// Lo que el parser le avisa a la ventana (titulo, campana, portapapeles) y lo que necesita
/// para responder consultas (colores y tamano).
pub struct Shared {
    pub title: Mutex<Option<String>>,
    pub title_dirty: AtomicBool,
    pub bell: AtomicBool,
    pub clipboard: Mutex<Option<String>>,
    pub palette: Mutex<Palette>,
    pub size: Mutex<WindowSize>,
}

impl Shared {
    pub fn new(palette: Palette) -> Self {
        Self {
            title: Mutex::new(None),
            title_dirty: AtomicBool::new(false),
            bell: AtomicBool::new(false),
            clipboard: Mutex::new(None),
            palette: Mutex::new(palette),
            size: Mutex::new(WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 }),
        }
    }
}

#[derive(Clone)]
pub struct Listener {
    /// Lo que hay que escribirle a la shell (respuestas a consultas como la posicion del cursor).
    pub tx: Sender<Vec<u8>>,
    pub shared: Arc<Shared>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            // A "que terminal sos" (DA1) alacritty contesta VT102 sin nada mas, y ConPTY entonces le
            // saca el color a todo. Se contesta como Windows Terminal: nivel 1 con Sixel (4) y color (22).
            Event::PtyWrite(s) if s.starts_with("\x1b[?") && s.ends_with('c') => {
                let _ = self.tx.send(b"\x1b[?61;4;22c".to_vec());
            }
            Event::PtyWrite(s) => {
                let _ = self.tx.send(s.into_bytes());
            }
            Event::Title(t) => {
                *self.shared.title.lock().unwrap() = Some(t);
                self.shared.title_dirty.store(true, Ordering::Release);
            }
            Event::ResetTitle => {
                *self.shared.title.lock().unwrap() = None;
                self.shared.title_dirty.store(true, Ordering::Release);
            }
            Event::Bell => self.shared.bell.store(true, Ordering::Release),
            // Solo copiar (OSC 52): pegar desde una secuencia dejaria que un programa lea el portapapeles.
            Event::ClipboardStore(_, s) => *self.shared.clipboard.lock().unwrap() = Some(s),
            Event::ColorRequest(i, fmt) => {
                let p = self.shared.palette.lock().unwrap().clone();
                let c = match i {
                    0..=15 => p.ansi[i],
                    16..=255 => xterm256(i as u8),
                    256 => p.fg,
                    257 => p.bg,
                    _ => p.cursor,
                };
                let _ = self.tx.send(fmt(Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }).into_bytes());
            }
            Event::TextAreaSizeRequest(fmt) => {
                let s = *self.shared.size.lock().unwrap();
                let _ = self.tx.send(fmt(s).into_bytes());
            }
            _ => {}
        }
    }
}

/// Colores 16-255 del xterm: cubo de 6x6x6 y grises.
pub fn xterm256(i: u8) -> u32 {
    if i >= 232 {
        let v = 8 + 10 * (i as u32 - 232);
        return (v << 16) | (v << 8) | v;
    }
    let i = i as u32 - 16;
    let lv = |n: u32| if n == 0 { 0 } else { 55 + 40 * n };
    (lv(i / 36) << 16) | (lv((i / 6) % 6) << 8) | lv(i % 6)
}

pub struct Images {
    pub map: HashMap<u32, Arc<sixel::Image>>,
    next: u32,
    bytes: usize,
}

impl Images {
    fn add(&mut self, img: sixel::Image) -> u32 {
        self.next = if self.next >= 0xFF_FFFF { 1 } else { self.next + 1 };
        self.bytes += img.px.len() * 4;
        self.map.insert(self.next, Arc::new(img));
        while self.bytes > IMAGE_BUDGET && self.map.len() > 1 {
            let Some(old) = self.map.keys().copied().filter(|k| *k != self.next).min() else { break };
            if let Some(i) = self.map.remove(&old) {
                self.bytes -= i.px.len() * 4;
            }
        }
        self.next
    }
}

#[derive(Clone, Copy, PartialEq)]
enum St {
    Ground,
    Esc,
    DcsHead,
    Sixel,
    SixelEsc,
    Osc,
    OscEsc,
}

struct Scan {
    st: St,
    held: Vec<u8>,
    six: Vec<u8>,
    osc: Vec<u8>,
}

pub struct Emu {
    pub term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    scan: Scan,
    pub images: Images,
    /// Carpeta actual de la shell (OSC 7 u OSC 9;9), para abrir otra ventana ahi.
    pub cwd: Option<String>,
}

/// Tamano de la grilla para `Term::new` y `resize`.
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

const SIXEL_MAX: usize = 64 << 20;

impl Emu {
    pub fn new(cols: usize, rows: usize, listener: Listener) -> Self {
        let config = Config { scrolling_history: 10_000, ..Config::default() };
        Self {
            term: Term::new(config, &Size { cols, rows }, listener),
            parser: Processor::new(),
            scan: Scan { st: St::Ground, held: Vec::new(), six: Vec::new(), osc: Vec::new() },
            images: Images { map: HashMap::new(), next: 0, bytes: 0 },
            cwd: None,
        }
    }

    /// Termina una actualizacion sincronizada (DECSET 2026) que vencio sin su cierre.
    pub fn tick(&mut self) -> bool {
        if let Some(t) = self.parser.sync_timeout().sync_timeout() {
            if Instant::now() >= t {
                self.parser.stop_sync(&mut self.term);
                return true;
            }
        }
        false
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let Emu { term, parser, scan, images, cwd } = self;
        let n = bytes.len();
        let mut start = 0usize; // comienzo de lo que todavia no se le paso al parser
        let mut i = 0usize;
        while i < n {
            match scan.st {
                St::Ground => {
                    // Lo comun: texto y secuencias que no interesan van directo, sin cortar.
                    let mut j = i;
                    loop {
                        let Some(off) = bytes[j..].iter().position(|&b| b == 0x1b) else {
                            i = n;
                            break;
                        };
                        let p = j + off;
                        if p + 1 >= n {
                            parser.advance(term, &bytes[start..p]);
                            scan.held.clear();
                            scan.held.push(0x1b);
                            scan.st = St::Esc;
                            i = p + 1;
                            start = i;
                            break;
                        }
                        match bytes[p + 1] {
                            b']' => {
                                scan.osc.clear();
                                scan.st = St::Osc;
                                i = p + 2;
                                break;
                            }
                            b'P' => {
                                parser.advance(term, &bytes[start..p]);
                                scan.held.clear();
                                scan.held.extend_from_slice(b"\x1bP");
                                scan.st = St::DcsHead;
                                i = p + 2;
                                start = i;
                                break;
                            }
                            _ => j = p + 1,
                        }
                    }
                }
                St::Esc => match bytes[i] {
                    b']' => {
                        parser.advance(term, &scan.held);
                        scan.held.clear();
                        scan.osc.clear();
                        scan.st = St::Osc;
                        start = i;
                        i += 1;
                    }
                    b'P' => {
                        scan.held.push(b'P');
                        scan.st = St::DcsHead;
                        i += 1;
                        start = i;
                    }
                    _ => {
                        parser.advance(term, &scan.held);
                        scan.held.clear();
                        scan.st = St::Ground;
                        start = i;
                    }
                },
                St::DcsHead => match bytes[i] {
                    b'0'..=b'9' | b';' if scan.held.len() < 32 => {
                        scan.held.push(bytes[i]);
                        i += 1;
                        start = i;
                    }
                    b'q' => {
                        scan.held.clear();
                        scan.six.clear();
                        scan.st = St::Sixel;
                        i += 1;
                        start = i;
                    }
                    _ => {
                        parser.advance(term, &scan.held);
                        scan.held.clear();
                        scan.st = St::Ground;
                        start = i;
                    }
                },
                St::Sixel => {
                    let rest = &bytes[i..];
                    match rest.iter().position(|&c| c == 0x1b || c == 0x18 || c == 0x1a) {
                        None => {
                            if scan.six.len() + rest.len() <= SIXEL_MAX {
                                scan.six.extend_from_slice(rest);
                            }
                            i = n;
                            start = n;
                        }
                        Some(off) => {
                            if scan.six.len() + off <= SIXEL_MAX {
                                scan.six.extend_from_slice(&rest[..off]);
                            }
                            let c = rest[off];
                            i += off + 1;
                            start = i;
                            if c == 0x1b {
                                scan.st = St::SixelEsc;
                            } else {
                                scan.six.clear();
                                scan.st = St::Ground;
                            }
                        }
                    }
                }
                St::SixelEsc => {
                    if let Some(img) = sixel::decode(&scan.six) {
                        place_image(term, images, img);
                    }
                    scan.six.clear();
                    if bytes[i] == b'\\' {
                        scan.st = St::Ground;
                        i += 1;
                        start = i;
                    } else {
                        scan.held.clear();
                        scan.held.push(0x1b);
                        scan.st = St::Esc;
                        start = i;
                    }
                }
                St::Osc => {
                    let rest = &bytes[i..];
                    match rest.iter().position(|&c| c == 0x07 || c == 0x1b) {
                        None => {
                            if scan.osc.len() < 4096 {
                                scan.osc.extend_from_slice(&rest[..rest.len().min(4096)]);
                            }
                            i = n;
                        }
                        Some(off) => {
                            if scan.osc.len() < 4096 {
                                scan.osc.extend_from_slice(&rest[..off.min(4096)]);
                            }
                            i += off + 1;
                            if rest[off] == 0x07 {
                                parser.advance(term, &bytes[start..i]);
                                start = i;
                                osc(cwd, &scan.osc);
                                scan.st = St::Ground;
                            } else {
                                scan.st = St::OscEsc;
                            }
                        }
                    }
                }
                St::OscEsc => {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    parser.advance(term, &bytes[start..i]);
                    start = i;
                    osc(cwd, &scan.osc);
                    scan.st = St::Ground;
                }
            }
        }
        if matches!(scan.st, St::Ground | St::Osc | St::OscEsc) && start < n {
            parser.advance(term, &bytes[start..n]);
        }
    }
}

/// OSC 7 (`file://host/C:/ruta`) y OSC 9;9 (`"C:\ruta"`): la carpeta actual de la shell.
fn osc(cwd: &mut Option<String>, body: &[u8]) {
    let s = String::from_utf8_lossy(body);
    if let Some(url) = s.strip_prefix("7;") {
        let path = url.strip_prefix("file://").unwrap_or(url);
        let path = path.find('/').map(|i| &path[i..]).unwrap_or(path);
        let mut p = percent_decode(path);
        // /C:/Users -> C:\Users
        if p.len() > 2 && p.as_bytes()[0] == b'/' && p.as_bytes()[2] == b':' {
            p = p[1..].replace('/', "\\");
        }
        if !p.is_empty() {
            *cwd = Some(p);
        }
    } else if let Some(p) = s.strip_prefix("9;9;") {
        let p = p.trim_matches('"');
        if !p.is_empty() {
            *cwd = Some(p.to_string());
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Escribe la imagen en la grilla como celdas de imagen desde el cursor. Si llega abajo, la
/// pantalla se desplaza como con texto. El cursor queda en la ultima fila de la imagen, en la
/// columna donde empezo (como el VT340 y Windows Terminal).
fn place_image(term: &mut Term<Listener>, images: &mut Images, img: sixel::Image) {
    let (cw, ch) = IMAGE_CELL;
    let cols_img = img.w.div_ceil(cw) as usize;
    let rows_img = img.h.div_ceil(ch) as usize;
    let col0 = term.grid().cursor.point.column.0;
    let cols = cols_img.min(term.columns().saturating_sub(col0)).min(256);
    let rows = rows_img.min(256);
    if cols == 0 || rows == 0 {
        return;
    }
    let id = images.add(img);
    let saved = term.grid().cursor.template.clone();
    {
        let t = &mut term.grid_mut().cursor.template;
        t.fg = Color::Spec(Rgb { r: (id >> 16) as u8, g: (id >> 8) as u8, b: id as u8 });
        t.bg = Color::Named(NamedColor::Background);
        t.flags = Flags::empty();
        t.extra = None;
    }
    for r in 0..rows {
        for c in 0..cols {
            if let Some(ch) = char::from_u32(IMAGE_BASE + ((r as u32) << 8) + c as u32) {
                term.input(ch);
            }
        }
        term.carriage_return();
        if r + 1 < rows {
            term.linefeed();
        }
        if col0 > 0 {
            term.goto_col(col0);
        }
    }
    term.grid_mut().cursor.template = saved;
}

/// Si la celda es de imagen: (numero de imagen, fila y columna del pedazo).
pub fn image_cell(c: char, fg: &Color) -> Option<(u32, u32, u32)> {
    let v = c as u32;
    if !(IMAGE_BASE..IMAGE_BASE + 0x10000).contains(&v) {
        return None;
    }
    let Color::Spec(rgb) = fg else { return None };
    let id = ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | rgb.b as u32;
    let t = v - IMAGE_BASE;
    Some((id, t >> 8, t & 0xFF))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line, Point};

    fn emu() -> (Emu, std::sync::mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::new(crate::config::load().palette));
        (Emu::new(80, 24, Listener { tx, shared }), rx)
    }

    fn text(e: &Emu, line: i32) -> String {
        let row = &e.term.grid()[Line(line)];
        (0..e.term.columns()).map(|c| row[Column(c)].c).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn plain_and_split_escapes() {
        let (mut e, _rx) = emu();
        e.feed(b"hola \x1b[31mrojo\x1b");
        e.feed(b"[0m fin");
        assert_eq!(text(&e, 0), "hola rojo fin");
    }

    #[test]
    fn osc7_sets_cwd_and_passes_through() {
        let (mut e, _rx) = emu();
        e.feed(b"a\x1b]7;file://pc/C:/Users/Mart%C3%ADn\x1b\\b\x1b]0;titulo\x07c");
        assert_eq!(e.cwd.as_deref(), Some("C:\\Users\\Martín"));
        assert_eq!(text(&e, 0), "abc");
    }

    #[test]
    fn sixel_becomes_image_cells() {
        let (mut e, _rx) = emu();
        // 25x45 px -> 3 columnas x 3 filas de celdas.
        let mut s = b"xy\x1bP0;1;0q\"1;1;25;45#1;2;100;0;0".to_vec();
        for _ in 0..8 {
            s.extend_from_slice(b"!25~-");
        }
        s.extend_from_slice(b"\x1b\\z");
        // Partido en dos lecturas a mitad del DCS.
        let (a, b) = s.split_at(9);
        e.feed(a);
        e.feed(b);
        let cell = &e.term.grid()[Point::new(Line(0), Column(2))];
        let (id, r, c) = image_cell(cell.c, &cell.fg).unwrap();
        assert_eq!((id, r, c), (1, 0, 0));
        let cell = &e.term.grid()[Point::new(Line(2), Column(4))];
        assert_eq!(image_cell(cell.c, &cell.fg).unwrap(), (1, 2, 2));
        // El cursor queda en la ultima fila, en la columna donde empezo la imagen: la z va ahi.
        assert_eq!(e.term.grid()[Point::new(Line(2), Column(2))].c, 'z');
        assert_eq!(e.images.map[&1].w, 25);
    }

    #[test]
    fn non_sixel_dcs_is_forwarded() {
        let (mut e, _rx) = emu();
        e.feed(b"a\x1bP$qm\x1b\\b");
        assert_eq!(text(&e, 0), "ab");
    }

    #[test]
    fn answers_cursor_position() {
        let (mut e, rx) = emu();
        e.feed(b"abc\x1b[6n\x1b[c");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;4R");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[?61;4;22c");
    }
}
