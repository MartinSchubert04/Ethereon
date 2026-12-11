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
//! - **OSC 133** (marcas de la shell, como Windows Terminal, VS Code, WezTerm y Ghostty): `A` empieza
//!   el prompt, `B` lo termina, `C` arranca el comando y `D;codigo` lo termina. La marca vive en la
//!   grilla, igual que las imagenes: un caracter de ancho cero (plano 16, privado) en la primera
//!   celda que se escribe despues de `A`. Asi se desplaza, pasa al historial, se acomoda al cambiar
//!   el ancho y se borra con `Clear-Host` sin seguimiento aparte. `D` le pone el resultado (bien o
//!   mal) a la marca del prompt anterior.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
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

/// Marcas de prompt (OSC 133) como caracteres de ancho cero. Van al final del plano 16: las celdas
/// de imagen tambien usan ese plano, pero como caracter de la celda, y el copiado ya lo saca entero.
const MARK_BASE: u32 = 0x10FFF0;
/// La que `A` deja en la plantilla del cursor hasta que se escribe la primera celda del prompt.
const MARK_FRESH: char = '\u{10FFF3}';

/// Una marca de prompt y como termino su comando.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Sin resultado: el prompt actual, un comando que sigue corriendo o uno que no se corrio.
    Prompt,
    Ok,
    Err,
}

impl Mark {
    fn char(self) -> char {
        char::from_u32(MARK_BASE + self as u32).unwrap_or(MARK_FRESH)
    }
}

/// Si el caracter es una marca de prompt (para sacarlas del texto que se dibuja).
pub fn is_mark_char(c: char) -> bool {
    (MARK_BASE..=MARK_FRESH as u32).contains(&(c as u32))
}

/// La marca de prompt de la celda, si tiene.
pub fn cell_mark(cell: &Cell) -> Option<Mark> {
    cell.extra.as_ref()?;
    cell.zerowidth()?.iter().find_map(|&c| match (c as u32).wrapping_sub(MARK_BASE) {
        0 => Some(Mark::Prompt),
        1 => Some(Mark::Ok),
        2 => Some(Mark::Err),
        _ => None,
    })
}

fn has_fresh(cell: &Cell) -> bool {
    cell.extra.is_some() && cell.zerowidth().is_some_and(|z| z.contains(&MARK_FRESH))
}

/// Cambia la marca de la celda (None la saca) y deja el resto de lo que tenia (otros caracteres de
/// ancho cero, color de subrayado, enlace).
fn set_cell_mark(cell: &mut Cell, mark: Option<char>) {
    let zw: Vec<char> = cell.zerowidth().unwrap_or(&[]).iter().copied().filter(|c| !is_mark_char(*c)).collect();
    let (ul, link) = (cell.underline_color(), cell.hyperlink());
    cell.extra = None;
    cell.set_underline_color(ul);
    cell.set_hyperlink(link);
    for c in zw.into_iter().chain(mark) {
        cell.push_zerowidth(c);
    }
}

pub struct Emu {
    pub term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    scan: Scan,
    pub images: Images,
    /// Carpeta actual de la shell (OSC 7 u OSC 9;9), para abrir otra ventana ahi.
    pub cwd: Option<String>,
    /// Llego OSC 133;A y la marca espera en la plantilla del cursor (ver `settle`).
    marking: bool,
    /// Cuantas veces se llamo `feed` (para saber si la lista de marcas sigue valiendo).
    feeds: u64,
    /// Todas las marcas (linea de la grilla, marca), de arriba hacia abajo, y para que estado de la
    /// grilla se calcularon (`feeds`, columnas, filas, historial).
    marks: ((u64, usize, usize, usize), Vec<(i32, Mark)>),
    /// Las marcas de las filas que se ven en el ultimo cuadro (fila, marca); las anota view.rs.
    pub visible_marks: Vec<(usize, Mark)>,
    /// Paquete D (`shell::reapply`): PowerShell espera un comando (llego OSC 133;B y despues ni A, C
    /// ni D; `App::write` lo baja al mandar Enter).
    pub at_prompt: bool,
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
            marking: false,
            feeds: 0,
            marks: ((u64::MAX, 0, 0, 0), Vec::new()),
            visible_marks: Vec::new(),
            at_prompt: false,
        }
    }

    /// Las marcas de prompt de toda la grilla (historial incluido), de arriba hacia abajo: (linea,
    /// marca), con las lineas como las de `Term` (negativas en el historial). Se recorre la grilla
    /// solo si cambio desde la ultima vez.
    pub fn marks(&mut self) -> &[(i32, Mark)] {
        let g = self.term.grid();
        let key = (self.feeds, g.columns(), g.screen_lines(), g.history_size());
        if self.marks.0 != key {
            let mut list = Vec::new();
            let cols = g.columns();
            for l in g.topmost_line().0..=g.bottommost_line().0 {
                let row = &g[Line(l)];
                if let Some(m) = (0..cols).find_map(|c| cell_mark(&row[Column(c)])) {
                    list.push((l, m));
                }
            }
            self.marks = (key, list);
        }
        &self.marks.1
    }

    /// La salida del comando del prompt de la linea `line`: desde la linea que sigue al comando
    /// (que puede ocupar varias lineas partidas) hasta antes del prompt siguiente (o del cursor),
    /// sin las lineas vacias del final.
    pub fn output_of(&mut self, line: i32) -> Option<(i32, i32)> {
        let next = self.marks().iter().map(|m| m.0).find(|&l| l > line);
        let term = &self.term;
        let g = term.grid();
        let last = term.last_column();
        let mut start = line;
        while start < g.bottommost_line().0 && g[Line(start)][last].flags.contains(Flags::WRAPLINE) {
            start += 1;
        }
        start += 1;
        let mut end = match next {
            Some(n) => n - 1,
            None => g.cursor.point.line.0,
        };
        let empty = |l: i32| (0..term.columns()).all(|c| {
            let cell = &g[Line(l)][Column(c)];
            (cell.c == ' ' || cell.c == '\0') && cell.extra.is_none()
        });
        while end >= start && empty(end) {
            end -= 1;
        }
        (end >= start).then_some((start, end))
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
        let Emu { term, parser, scan, images, cwd, marking, feeds, at_prompt, .. } = self;
        *feeds += 1;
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
                                osc(term, cwd, marking, &scan.osc);
                                prompt_state(at_prompt, &scan.osc);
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
                    osc(term, cwd, marking, &scan.osc);
                    prompt_state(at_prompt, &scan.osc);
                    scan.st = St::Ground;
                }
            }
        }
        if matches!(scan.st, St::Ground | St::Osc | St::OscEsc) && start < n {
            parser.advance(term, &bytes[start..n]);
        }
        // La marca de un prompt queda en la primera celda que se escribio desde OSC 133;A.
        if *marking {
            settle(term, marking, false);
        }
    }
}

/// Ubica la marca que dejo OSC 133;A: la primera celda escrita con ella en la plantilla queda como
/// marca del prompt y las demas (el resto del prompt) se limpian. Si todavia no se escribio nada,
/// sigue esperando salvo con `force` (llego otra marca: un prompt vacio no lleva marca).
fn settle(term: &mut Term<Listener>, marking: &mut bool, force: bool) {
    let g = term.grid_mut();
    let cur = g.cursor.point.line.0;
    let (top, cols) = (g.topmost_line().0.max(cur - 20), g.columns());
    let mut first = true;
    for l in top..=cur {
        for c in 0..cols {
            let cell = &mut g[Line(l)][Column(c)];
            if has_fresh(cell) {
                set_cell_mark(cell, first.then_some(Mark::Prompt.char()));
                first = false;
            }
        }
    }
    if first && !force {
        return;
    }
    set_cell_mark(&mut g.cursor.template, None);
    // Un ESC 7 en medio del prompt tambien guardo la plantilla con la marca.
    if has_fresh(&g.saved_cursor.template) {
        set_cell_mark(&mut g.saved_cursor.template, None);
    }
    *marking = false;
}

/// OSC 133;D con codigo: el resultado va en la marca del prompt anterior (la ultima de la grilla).
/// Si esa ya tiene resultado (por ejemplo, `Clear-Host` borro el prompt de este comando), nada.
fn finish(term: &mut Term<Listener>, ok: bool) {
    let g = term.grid_mut();
    let cols = g.columns();
    let mut l = g.cursor.point.line.0;
    while l >= g.topmost_line().0 {
        for c in 0..cols {
            let cell = &mut g[Line(l)][Column(c)];
            if let Some(m) = cell_mark(cell) {
                if m == Mark::Prompt {
                    set_cell_mark(cell, Some(if ok { Mark::Ok } else { Mark::Err }.char()));
                }
                return;
            }
        }
        l -= 1;
    }
}

/// OSC 133: marcas de la shell (ver el comentario de arriba). Otros campos (`133;A;cl=m`,
/// `133;D;0;aid=...`) se ignoran.
fn osc133(term: &mut Term<Listener>, marking: &mut bool, rest: &str) {
    let mut parts = rest.split(';');
    let kind = parts.next().unwrap_or("");
    if *marking {
        settle(term, marking, true);
    }
    match kind {
        "A" => {
            set_cell_mark(&mut term.grid_mut().cursor.template, Some(MARK_FRESH));
            *marking = true;
        }
        "D" => {
            if let Some(code) = parts.next().and_then(|c| c.trim().parse::<i64>().ok()) {
                finish(term, code == 0);
            }
        }
        _ => {}
    }
}

/// Paquete D: si la shell quedo esperando un comando (ver `Emu::at_prompt`).
fn prompt_state(at: &mut bool, body: &[u8]) {
    match body.strip_prefix(b"133;").and_then(|r| r.first()) {
        Some(b'B') => *at = true,
        Some(b'A' | b'C' | b'D') => *at = false,
        _ => {}
    }
}

/// OSC 7 (`file://host/C:/ruta`) y OSC 9;9 (`"C:\ruta"`): la carpeta actual de la shell. OSC 133:
/// marcas de prompt.
fn osc(term: &mut Term<Listener>, cwd: &mut Option<String>, marking: &mut bool, body: &[u8]) {
    let s = String::from_utf8_lossy(body);
    if let Some(rest) = s.strip_prefix("133;") {
        osc133(term, marking, rest);
    } else if let Some(url) = s.strip_prefix("7;") {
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
        let shared = Arc::new(Shared::new(crate::config::load().1.palette));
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

    fn mark_at(e: &Emu, line: i32, col: usize) -> Option<Mark> {
        cell_mark(&e.term.grid()[Line(line)][Column(col)])
    }

    /// Las marcas de las celdas de las lineas 0..n (para ver que haya una sola por prompt).
    fn all_marks(e: &Emu, n: i32) -> Vec<(i32, usize, Mark)> {
        let mut v = vec![];
        for l in 0..n {
            for c in 0..e.term.columns() {
                if let Some(m) = mark_at(e, l, c) {
                    v.push((l, c, m));
                }
            }
        }
        v
    }

    #[test]
    fn prompt_marks_osc133() {
        let (mut e, _rx) = emu();
        // Como oh-my-posh: D (sin codigo en el primero), A, el prompt con colores, B y un prompt a
        // la derecha guardando el cursor.
        e.feed(b"\x1b]133;D\x07\x1b]133;A\x07\x1b[33m@ \x1b[0mMartin \x1b[31m> \x1b[0m\x1b]133;B\x07\x1b7\x1b[1;70Hright\x1b8");
        assert_eq!(all_marks(&e, 3), vec![(0, 0, Mark::Prompt)]);
        assert_eq!(text(&e, 0).split_whitespace().next(), Some("@"));
        assert!(!has_fresh(&e.term.grid().cursor.template));
        // El comando falla: la marca del prompt queda en rojo y el nuevo prompt lleva la suya.
        e.feed(b"dir nada\r\nerror\r\n\x1b]133;D;1\x07\x1b]133;A\x07@ Martin > \x1b]133;B\x07");
        assert_eq!(all_marks(&e, 4), vec![(0, 0, Mark::Err), (2, 0, Mark::Prompt)]);
        // Bien, con la A partida en dos lecturas y otros campos despues del codigo.
        e.feed(b"echo hola\r\nhola\r\nhola\r\n\r\n\x1b]133;D;0;aid=7\x07\x1b]133;A\x07");
        e.feed(b"@ Martin > ");
        assert_eq!(all_marks(&e, 8), vec![(0, 0, Mark::Err), (2, 0, Mark::Ok), (6, 0, Mark::Prompt)]);
        assert_eq!(e.marks(), &[(0, Mark::Err), (2, Mark::Ok), (6, Mark::Prompt)]);
        // La salida de cada comando: sin la linea del comando ni las vacias del final.
        assert_eq!(e.output_of(0), Some((1, 1)));
        assert_eq!(e.output_of(2), Some((3, 4)));
        assert_eq!(e.output_of(6), None);
        // La marca no cambia el texto (el renderer y el copiado la sacan).
        assert_eq!(text(&e, 2), "@ Martin > echo hola");
    }

    #[test]
    fn prompt_marks_move_with_the_grid() {
        let (mut e, _rx) = emu();
        e.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n");
        for i in 0..30 {
            e.feed(format!("line {i}\r\n").as_bytes());
        }
        e.feed(b"\x1b]133;D;0\x07");
        // El prompt paso al historial (24 filas) y su marca con el.
        let marks = e.marks().to_vec();
        assert_eq!(marks, vec![(-8, Mark::Ok)]);
        // Clear-Host (pantalla e historial) las borra.
        e.feed(b"\x1b[2J\x1b[3J\x1b[H");
        assert!(e.marks().is_empty());
        // Un prompt vacio (A y B sin nada entre medio) no deja marca colgada en la plantilla.
        e.feed(b"\x1b]133;A\x07\x1b]133;B\x07texto");
        assert!(e.marks().is_empty());
        assert!(!has_fresh(&e.term.grid().cursor.template));
    }

    /// Lo que view.rs le pasa al shader: estilo de subrayado (SGR 4:x) y su color (SGR 58 / 59).
    #[test]
    fn underline_styles_and_colors() {
        let (mut e, _rx) = emu();
        e.feed(b"\x1b[4:1ma\x1b[4:2mb\x1b[4:3mc\x1b[4:4md\x1b[4:5me\x1b[4:0mf");
        e.feed(b"\x1b[58;2;255;80;80;4:3mg\x1b[58:5:33mh\x1b[59mi\x1b[0m");
        let cell = |c: usize| e.term.grid()[Line(0)][Column(c)].clone();
        let styles = [Flags::UNDERLINE, Flags::DOUBLE_UNDERLINE, Flags::UNDERCURL, Flags::DOTTED_UNDERLINE, Flags::DASHED_UNDERLINE];
        for (i, f) in styles.iter().enumerate() {
            assert!(cell(i).flags.contains(*f), "celda {i}");
        }
        assert!(!cell(5).flags.intersects(Flags::ALL_UNDERLINES));
        assert_eq!(cell(6).underline_color(), Some(Color::Spec(Rgb { r: 255, g: 80, b: 80 })));
        assert!(cell(6).flags.contains(Flags::UNDERCURL));
        assert_eq!(cell(7).underline_color(), Some(Color::Indexed(33)));
        assert_eq!(cell(8).underline_color(), None);
    }

    #[test]
    fn answers_cursor_position() {
        let (mut e, rx) = emu();
        e.feed(b"abc\x1b[6n\x1b[c");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;4R");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[?61;4;22c");
    }
}
