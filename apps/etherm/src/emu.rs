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
//!   mal) a la marca del prompt anterior. Con `C` antes de `D` (oh-my-posh lo manda al apretar
//!   Enter) tambien se sabe cuanto tardo: la duracion y el codigo van en una tabla y la marca lleva
//!   otro caracter de ancho cero con su numero (`STAMP_BASE`), asi la duracion viaja con el prompt
//!   (overlay.rs la muestra al costado si `[commands] show_time` lo pide).
//! - **El splash despues de un clear** (`[splash] keep_on_clear`, ver `Lift`): `CSI 2 J` en la
//!   pantalla principal (`clear`, `cls`, Ctrl+L) vuelve a dibujar el splash arriba y la shell sigue
//!   debajo. ConPTY no se entera: cree que su fila 1 es la primera de la pantalla, asi que hasta que
//!   la salida empuja el splash al historial las secuencias que ubican el cursor se corren abajo.
//!
//! Lo que dice la config (`Options`: historial, separadores de palabras, OSC 52, disparadores)
//! esta en una copia global que lee cada `Emu` nueva; `App::output_apply` la cambia y se la pasa a
//! las abiertas. Los disparadores (`[[triggers.rule]]`) miran las lineas nuevas en el hilo que lee la
//! shell y avisan a la ventana por `Shared::events`: nunca ejecutan nada.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color, Handler, NamedColor, Processor, Rgb, StdSyncHandler};
use alacritty_terminal::grid::Dimensions;

use crate::config::sections::terminal::{has_capitals, Case, CmdInfo, HintAction, Osc52};
use crate::config::Palette;
use crate::sixel;

/// Lo de la config que usa la emulacion. Se arma una vez por cambio (`set_options`).
#[derive(Debug)]
pub struct Options {
    pub scrollback: usize,
    pub delimiters: String,
    pub osc52: bool,
    pub show_time: CmdInfo,
    pub min_time: Duration,
    /// Disparadores prendidos: expresion y acciones (`trig::*`), y todas juntas.
    pub triggers: Vec<(regex::Regex, u8)>,
    pub trigger_set: Option<regex::RegexSet>,
    /// `[links]` (links.rs los lee al pasar el mouse, sin la config a mano).
    pub links: bool,
    pub link_paths: bool,
    pub link_rules: Vec<(regex::Regex, String)>,
    pub editor: String,
    /// `[hints] action` (para la barra del modo pistas).
    pub hint_action: HintAction,
    /// `[splash] keep_on_clear`: un clear deja el splash (ver `Lift`).
    pub keep_splash: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            scrollback: 10_000,
            delimiters: alacritty_terminal::term::SEMANTIC_ESCAPE_CHARS.to_string(),
            osc52: true,
            show_time: CmdInfo::Off,
            min_time: Duration::ZERO,
            triggers: Vec::new(),
            trigger_set: None,
            links: true,
            link_paths: false,
            link_rules: Vec::new(),
            editor: String::new(),
            hint_action: HintAction::Copy,
            keep_splash: true,
        }
    }
}

impl Options {
    pub fn from_config(cfg: &crate::config::Config) -> Options {
        let list: Vec<&crate::config::sections::terminal::Trigger> = cfg.triggers.rule.0.iter().filter(|t| t.enabled).collect();
        // El conjunto no ve el caso con que se compilo cada una: va en la fuente.
        let srcs: Vec<String> = list
            .iter()
            .map(|t| {
                let ci = match t.case {
                    Case::Smart => !has_capitals(&t.regex),
                    Case::Sensitive => false,
                    Case::Insensitive => true,
                };
                if ci { format!("(?i:{})", t.regex) } else { t.regex.clone() }
            })
            .collect();
        Options {
            scrollback: cfg.terminal.scrollback,
            delimiters: cfg.selection.word_delimiters.clone(),
            osc52: cfg.terminal.osc52 == Osc52::Write,
            show_time: cfg.commands.show_time,
            min_time: Duration::from_secs_f32(cfg.commands.min_time_s.clamp(0.0, 1e6)),
            triggers: list.iter().map(|t| (t.re.clone(), t.action)).collect(),
            trigger_set: if srcs.is_empty() { None } else { regex::RegexSet::new(&srcs).ok() },
            links: cfg.links.enabled,
            link_paths: cfg.links.paths,
            link_rules: cfg.links.rule.0.iter().filter(|r| r.enabled).map(|r| (r.re.clone(), r.url.clone())).collect(),
            editor: cfg.links.editor.clone(),
            hint_action: cfg.hints.action,
            keep_splash: cfg.splash.keep_on_clear,
        }
    }
}

static OPTIONS: Mutex<Option<Arc<Options>>> = Mutex::new(None);

/// Las opciones de ahora (las que toma cada `Emu` nueva).
pub fn options() -> Arc<Options> {
    OPTIONS.lock().unwrap().get_or_insert_with(Default::default).clone()
}

/// Cambia las opciones (al arrancar y al recargar la config).
pub fn set_options(cfg: &crate::config::Config) -> Arc<Options> {
    let o = Arc::new(Options::from_config(cfg));
    *OPTIONS.lock().unwrap() = Some(o.clone());
    o
}

/// Avisos del hilo de la shell a la ventana, en `Shared::events`.
pub mod ev {
    /// Termino un comando con duracion conocida (`Shared::done`).
    pub const DONE: u8 = 16;
    // 1..8: acciones de disparadores (`config::sections::terminal::trig`).
}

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
    /// Disparadores que coincidieron y comandos terminados (`ev::*` y `trig::*`).
    pub events: AtomicU8,
    /// El ultimo comando terminado: codigo y duracion.
    pub done: Mutex<Option<(i64, Duration)>>,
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
            events: AtomicU8::new(0),
            done: Mutex::new(None),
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
            // `[terminal] osc52 = "off"` tampoco deja copiar.
            Event::ClipboardStore(_, s) if options().osc52 => *self.shared.clipboard.lock().unwrap() = Some(s),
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
    /// Imagenes vivas (splash/live.rs) que estan en esta grilla, por numero.
    pub live: HashMap<u32, Arc<crate::splash::live::Live>>,
    next: u32,
    bytes: usize,
}

impl Images {
    fn add(&mut self, img: sixel::Image) -> u32 {
        self.next = if self.next + 1 >= crate::splash::live::LIVE_BASE { 1 } else { self.next + 1 };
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
    /// Una secuencia CSI partida entre dos lecturas (solo con `Lift::watch`): se junta en `held`.
    Csi,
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
/// Numero de la duracion de un comando (`Emu::timing`), otro caracter de ancho cero en la celda de
/// la marca. 4096 numeros que se reusan: los mas viejos ya salieron del historial.
const STAMP_BASE: u32 = 0x10E000;
const STAMPS: u32 = 4096;
/// En la primera celda de la ultima fila del splash que volvio despues de un clear (`Lift`): la fila 1
/// de ConPTY es la de abajo. Se mueve con la grilla (salida, cambio de tamaño) sin seguimiento aparte.
const LIFT_MARK: char = '\u{10FFF8}';

/// El splash de la pestaña para volver a dibujarlo despues de un clear: los bytes que entraron antes
/// que la shell y el tamaño para el que se armaron.
struct Kept {
    bytes: Vec<u8>,
    cols: usize,
    rows: usize,
    /// Sube con cada cambio de tamaño: un splash rehecho para un tamaño viejo no se guarda
    /// (`refit_splash`).
    gen: u64,
}

/// `[splash] keep_on_clear`: un clear (`CSI 2 J` en la pantalla principal) borra lo de la shell y el
/// splash vuelve arriba, con el cursor debajo como en una pestaña nueva.
///
/// En una pestaña nueva ConPTY hereda el cursor (pregunta donde esta) y las filas del splash son
/// para ella filas vacias de arriba. Despues de un clear eso no se puede repetir: ConPTY ya puso su
/// cursor en la fila 1 y ahi dibuja el prompt. Entonces Etherm corre lo de ConPTY: su fila `r` es la
/// fila `r + off` de la grilla, con `off` las filas del splash (la linea de `LIFT_MARK` + 1). Las
/// secuencias que ubican el cursor (CUP, VPA, CUU/CUD, la respuesta a DSR 6) se traducen; cuando
/// ConPTY va mas abajo de lo que entra, la grilla sube (el splash pasa al historial, como lo empuja la
/// salida en una pestaña nueva) y `off` baja solo, porque la marca subio. Con la marca en el historial
/// todo vuelve a ser 1:1. Lo raro (regiones de scroll, SU/SD, borrar arriba) primero sube la grilla
/// hasta quedar 1:1 (`collapse`). La pantalla alternativa (vim, htop) no se toca.
struct Lift {
    keep: bool,
    kept: Option<Kept>,
    /// Como rehacer el splash para otro tamaño (`refit_splash`).
    recipe: Option<Arc<crate::splash::fetch::Recipe>>,
    /// Hay una `LIFT_MARK` en pantalla.
    on: bool,
    /// Volviendo a dibujar el splash: sus bytes pasan tal cual.
    busy: bool,
    /// El cursor de ConPTY (fila, columna, desde 1) cuando llego el clear, para despues del splash.
    pending: Option<(usize, usize)>,
    /// Para contestar DSR 6 con la fila de ConPTY.
    reply: Sender<Vec<u8>>,
}

impl Lift {
    /// Hay que mirar las secuencias CSI (si no, pasan sin cortar).
    fn watch(&self) -> bool {
        !self.busy && (self.on || (self.keep && self.kept.is_some()))
    }

    /// Las filas que ConPTY no ve arriba de su fila 1 (0: 1:1). Sin la marca en pantalla, se apaga.
    fn off(&mut self, term: &Term<Listener>) -> usize {
        if !self.on {
            return 0;
        }
        let g = term.grid();
        match (0..g.screen_lines()).rev().find(|&l| has_lift(&g[Line(l as i32)][Column(0)])) {
            Some(l) => l + 1,
            None => {
                self.on = false;
                0
            }
        }
    }
}

fn has_lift(cell: &Cell) -> bool {
    cell.zerowidth().is_some_and(|z| z.contains(&LIFT_MARK))
}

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

/// Si el caracter es una marca de prompt o su numero de duracion (para sacarlos del texto que se
/// dibuja).
pub fn is_mark_char(c: char) -> bool {
    let c = c as u32;
    (MARK_BASE..=MARK_FRESH as u32).contains(&c) || (STAMP_BASE..STAMP_BASE + STAMPS).contains(&c) || c == LIFT_MARK as u32
}

/// El numero de duracion de la celda (si su comando termino con `C` y `D`).
pub fn cell_stamp(cell: &Cell) -> Option<u16> {
    cell.extra.as_ref()?;
    cell.zerowidth()?.iter().find_map(|&c| (c as u32).checked_sub(STAMP_BASE).filter(|n| *n < STAMPS).map(|n| n as u16))
}

/// Cuanto tardo un comando y su codigo de salida.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub took: Duration,
    pub code: i64,
}

/// Duracion corta para mostrar: 340 ms, 2.3 s, 4m 05s, 1h 02m.
pub fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", d.as_secs_f64())
    } else if ms < 3_600_000 {
        let s = d.as_secs();
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        let m = d.as_secs() / 60;
        format!("{}h {:02}m", m / 60, m % 60)
    }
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
/// ancho cero, color de subrayado, enlace). `stamp`: el numero de duracion que va con la marca.
fn set_cell_mark(cell: &mut Cell, mark: Option<char>, stamp: Option<u16>) {
    let zw: Vec<char> = cell.zerowidth().unwrap_or(&[]).iter().copied().filter(|c| !is_mark_char(*c)).collect();
    let (ul, link) = (cell.underline_color(), cell.hyperlink());
    cell.extra = None;
    cell.set_underline_color(ul);
    cell.set_hyperlink(link);
    let stamp = stamp.and_then(|n| char::from_u32(STAMP_BASE + n as u32));
    for c in zw.into_iter().chain(mark).chain(stamp) {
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
    /// grilla se calcularon (`feeds`, columnas, filas, historial, pantalla alternativa).
    marks: (MarksKey, Vec<(i32, Mark)>),
    /// Las marcas de las filas que se ven en el ultimo cuadro (fila, marca); las anota view.rs.
    pub visible_marks: Vec<(usize, Mark)>,
    /// Paquete B: las opciones con que se creo `term` (para cambiar una sin pisar las demas).
    term_opts: Config,
    /// Lo que dice la config (ver `Options`).
    pub opts: Arc<Options>,
    shared: Arc<Shared>,
    /// Comandos: cuando empezo el que corre (OSC 133;C), las duraciones por numero y el ultimo.
    cmd_start: Option<Instant>,
    timings: Vec<Option<Timing>>,
    next_stamp: u16,
    pub last_stamp: Option<u16>,
    /// Disparadores: lineas ya vistas (por su texto) y cuando sono cada uno.
    seen: Vec<u64>,
    seen_at: usize,
    fired: Vec<Option<Instant>>,
    /// Paquete D (`shell::reapply`): PowerShell espera un comando (llego OSC 133;B y despues ni A, C
    /// ni D; `App::write` lo baja al mandar Enter).
    pub at_prompt: bool,
    /// Cuantas columnas se corrio el ultimo splash de un diseño para quedar centrado (OSC
    /// 9271;shift, ver splash/design.rs): el overlay del diseño corre `Grid.x` lo mismo.
    pub splash_shift: u16,
    /// `[splash] keep_on_clear` (ver `Lift`).
    lift: Lift,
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
        let opts = options();
        let config = Config { scrolling_history: opts.scrollback, semantic_escape_chars: opts.delimiters.clone(), ..Config::default() };
        let shared = listener.shared.clone();
        let reply = listener.tx.clone();
        let keep = opts.keep_splash;
        Self {
            term: Term::new(config.clone(), &Size { cols, rows }, listener),
            term_opts: config,
            parser: Processor::new(),
            scan: Scan { st: St::Ground, held: Vec::new(), six: Vec::new(), osc: Vec::new() },
            images: Images { map: HashMap::new(), live: HashMap::new(), next: 0, bytes: 0 },
            cwd: None,
            marking: false,
            feeds: 0,
            marks: (MARKS_STALE, Vec::new()),
            visible_marks: Vec::new(),
            opts,
            shared,
            cmd_start: None,
            timings: vec![None; STAMPS as usize],
            next_stamp: 0,
            last_stamp: None,
            seen: vec![0; 256],
            seen_at: 0,
            fired: Vec::new(),
            at_prompt: false,
            splash_shift: 0,
            lift: Lift { keep, kept: None, recipe: None, on: false, busy: false, pending: None, reply },
        }
    }

    /// El splash que entro antes que la shell (pty.rs) o lo puso al dia (el repuesto), armado para
    /// `cols` x `rows`: lo que vuelve a dibujar un clear.
    pub fn keep_splash(&mut self, bytes: Vec<u8>, cols: usize, rows: usize) {
        let gen = self.lift.kept.as_ref().map_or(0, |k| k.gen);
        self.lift.kept = Some(Kept { bytes, cols, rows, gen });
    }

    /// Como rehacer el splash de esta pestaña con otro tamaño (`refit_splash`).
    pub fn set_splash_recipe(&mut self, r: Option<Arc<crate::splash::fetch::Recipe>>) {
        self.lift.recipe = r;
    }

    /// Paquete B: el cursor al que vuelve DECSCUSR 0 y el que se ve si la aplicacion no pidio otro
    /// (`cursor.shape`). Solo toca `Term` si cambia.
    pub fn set_cursor_default(&mut self, style: alacritty_terminal::vte::ansi::CursorStyle) {
        if self.term_opts.default_cursor_style != style {
            self.term_opts.default_cursor_style = style;
            self.term.set_options(self.term_opts.clone());
        }
    }

    /// Opciones nuevas: el historial y los separadores de palabras van a la grilla si cambiaron.
    pub fn configure(&mut self, o: Arc<Options>) {
        // Sobre `term_opts`: no se pierde el cursor que puso el paquete B (`set_cursor_default`).
        if o.scrollback != self.opts.scrollback || o.delimiters != self.opts.delimiters {
            self.term_opts.scrolling_history = o.scrollback;
            self.term_opts.semantic_escape_chars = o.delimiters.clone();
            self.term.set_options(self.term_opts.clone());
        }
        self.fired.clear();
        self.lift.keep = o.keep_splash;
        self.opts = o;
    }

    /// La duracion de un comando por su numero (`cell_stamp`).
    pub fn timing(&self, stamp: u16) -> Option<Timing> {
        self.timings.get(stamp as usize).copied().flatten()
    }

    /// Las marcas de prompt de toda la grilla (historial incluido), de arriba hacia abajo: (linea,
    /// marca), con las lineas como las de `Term` (negativas en el historial).
    ///
    /// Sin recorrer el historial en cada salida: las marcas solo aparecen o cambian con OSC 133
    /// (entonces `feed` invalida la lista y se recorre todo, una vez por comando); entre medio la
    /// salida solo las corre hacia arriba (`shift_marks`) o las borra (se nota y se recorre todo).
    pub fn marks(&mut self) -> &[(i32, Mark)] {
        let g = self.term.grid();
        let alt = self.term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
        let key = (self.feeds, g.columns(), g.screen_lines(), g.history_size(), alt);
        let old = self.marks.0;
        if old != key {
            // Mismo tamaño, misma pantalla y el historial no se borro: alcanza con correrlas.
            let same = old.1 == key.1 && old.2 == key.2 && old.4 == key.4 && key.3 >= old.3;
            let list = same.then(|| shift_marks(g, &self.marks.1)).flatten().unwrap_or_else(|| scan_marks(g));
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
        let mut cmd = Cmd { start: self.cmd_start, next: self.next_stamp, done: Vec::new(), marked: self.marking };
        // Un clear que deja el splash corta la lectura ahi: el splash vuelve y sigue lo demas.
        let mut rest = bytes;
        while let Some(at) = self.feed_inner(rest, &mut cmd) {
            self.resplash(&mut cmd);
            rest = &rest[at..];
        }
        // Una marca nueva o cambiada (OSC 133, o la que esperaba ubicarse): la lista se recorre entera.
        if cmd.marked || self.marking {
            self.marks.0 = MARKS_STALE;
        }
        self.cmd_start = cmd.start;
        self.next_stamp = cmd.next;
        // Comandos que terminaron: su duracion (la marca ya lleva el numero) y el aviso.
        for (code, took, stamp) in cmd.done {
            if let Some(n) = stamp {
                self.timings[n as usize] = Some(Timing { took, code });
                self.last_stamp = Some(n);
            }
            *self.shared.done.lock().unwrap() = Some((code, took));
            self.shared.events.fetch_or(ev::DONE, Ordering::AcqRel);
        }
        if self.opts.trigger_set.is_some() {
            self.check_triggers(bytes);
        }
    }

    /// Las lineas que se completaron con estos bytes contra los disparadores. Solo con alguno
    /// configurado; la pantalla alternativa (htop, vim) no cuenta.
    fn check_triggers(&mut self, bytes: &[u8]) {
        let Some(set) = self.opts.trigger_set.as_ref() else { return };
        if self.term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN) {
            return;
        }
        let n = bytes.iter().filter(|&&b| b == b'\n').count() as i32;
        if n == 0 {
            return;
        }
        let g = self.term.grid();
        let cur = g.cursor.point.line.0;
        let top = (cur - n).max(g.topmost_line().0);
        let cols = g.columns();
        let mut bits = 0u8;
        let mut text = String::new();
        let now = Instant::now();
        if self.fired.len() != self.opts.triggers.len() {
            self.fired = vec![None; self.opts.triggers.len()];
        }
        for l in top..cur {
            let row = &g[Line(l)];
            text.clear();
            for c in 0..cols {
                let cell = &row[Column(c)];
                if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    text.push(if cell.c == '\0' { ' ' } else { cell.c });
                }
            }
            let t = text.trim_end();
            if t.is_empty() {
                continue;
            }
            // Una linea igual a una reciente (ConPTY redibuja) no vuelve a disparar.
            let h = {
                use std::hash::{Hash, Hasher};
                let mut s = std::collections::hash_map::DefaultHasher::new();
                t.hash(&mut s);
                s.finish() | 1
            };
            if self.seen.contains(&h) {
                continue;
            }
            self.seen[self.seen_at] = h;
            self.seen_at = (self.seen_at + 1) % self.seen.len();
            for i in set.matches(t).iter() {
                // Cada disparador, como mucho uno cada 2 s.
                if self.fired[i].is_some_and(|f| now - f < Duration::from_secs(2)) {
                    continue;
                }
                self.fired[i] = Some(now);
                bits |= self.opts.triggers[i].1;
            }
        }
        if bits != 0 {
            self.shared.events.fetch_or(bits, Ordering::AcqRel);
        }
    }

    /// `Some(i)`: llego un clear que deja el splash (`Lift`) y lo que sigue desde `i` todavia no se
    /// leyo.
    fn feed_inner(&mut self, bytes: &[u8], cmd: &mut Cmd) -> Option<usize> {
        let Emu { term, parser, scan, images, cwd, marking, feeds, at_prompt, splash_shift, lift, .. } = self;
        *feeds += 1;
        let n = bytes.len();
        let mut start = 0usize; // comienzo de lo que todavia no se le paso al parser
        let mut i = 0usize;
        // Sin splash guardado (lo comun) las secuencias CSI ni se miran.
        let watch = lift.watch();
        let mut stop = None;
        while i < n && stop.is_none() {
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
                            b'[' if watch => {
                                let mut k = p + 2;
                                while k < n && (0x20..=0x3F).contains(&bytes[k]) {
                                    k += 1;
                                }
                                if k >= n {
                                    // Partida: sigue en la proxima lectura.
                                    parser.advance(term, &bytes[start..p]);
                                    scan.held.clear();
                                    scan.held.extend_from_slice(&bytes[p..n]);
                                    scan.st = St::Csi;
                                    i = n;
                                    start = n;
                                    break;
                                }
                                if !lift_wants(lift, &bytes[p..=k]) {
                                    j = k;
                                    continue;
                                }
                                parser.advance(term, &bytes[start..p]);
                                if lift_csi(term, parser, lift, &bytes[p..=k]) {
                                    stop = Some(k + 1);
                                }
                                i = k + 1;
                                start = i;
                                break;
                            }
                            b'M' if watch && lift.on => {
                                parser.advance(term, &bytes[start..p]);
                                lift_ri(term, parser, lift);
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
                    b'[' if watch => {
                        scan.held.push(b'[');
                        scan.st = St::Csi;
                        i += 1;
                        start = i;
                    }
                    b'M' if watch && lift.on => {
                        scan.held.clear();
                        scan.st = St::Ground;
                        lift_ri(term, parser, lift);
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
                St::Csi => {
                    let b = bytes[i];
                    i += 1;
                    start = i;
                    scan.held.push(b);
                    if (0x20..=0x3F).contains(&b) && scan.held.len() < 64 {
                        continue;
                    }
                    let seq = std::mem::take(&mut scan.held);
                    scan.st = St::Ground;
                    if (0x40..=0x7E).contains(&b) && lift_wants(lift, &seq) {
                        if lift_csi(term, parser, lift, &seq) {
                            stop = Some(i);
                        }
                    } else {
                        parser.advance(term, &seq);
                    }
                }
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
                                osc(term, cwd, marking, cmd, &scan.osc);
                                live_osc(term, images, &scan.osc);
                                prompt_state(at_prompt, &scan.osc);
                                if let Some(n) = crate::splash::live::parse_shift(&scan.osc) {
                                    *splash_shift = n;
                                }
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
                    osc(term, cwd, marking, cmd, &scan.osc);
                    live_osc(term, images, &scan.osc);
                    prompt_state(at_prompt, &scan.osc);
                    if let Some(n) = crate::splash::live::parse_shift(&scan.osc) {
                        *splash_shift = n;
                    }
                    scan.st = St::Ground;
                }
            }
        }
        if stop.is_none() && matches!(scan.st, St::Ground | St::Osc | St::OscEsc) && start < n {
            parser.advance(term, &bytes[start..n]);
        }
        // La marca de un prompt queda en la primera celda que se escribio desde OSC 133;A.
        if *marking {
            settle(term, marking, false);
        }
        stop
    }

    /// Despues del clear que corto `feed_inner`: el splash otra vez arriba (con su plantilla, como en
    /// una pestaña nueva), la marca debajo y el cursor donde lo tiene ConPTY, corrido.
    fn resplash(&mut self, cmd: &mut Cmd) {
        let Some((r, c)) = self.lift.pending.take() else { return };
        let (cols, rows) = (self.term.columns(), self.term.screen_lines());
        // Armado para una grilla mas grande (todavia no se rehizo, `refit_splash`, o el diseño no
        // entra): clear comun, 1:1 con el cursor donde lo tiene ConPTY (lo de antes del clear pudo
        // haberlo corrido).
        let Some(bytes) = self.lift.kept.as_ref().filter(|k| k.cols <= cols && k.rows <= rows).map(|k| k.bytes.clone()) else {
            self.lift.on = false;
            let to = format!("\x1b[{};{c}H", r.min(rows));
            self.parser.advance(&mut self.term, to.as_bytes());
            return;
        };
        let g = self.term.grid();
        let (tpl, saved) = (g.cursor.template.clone(), g.saved_cursor.clone());
        self.lift.busy = true;
        self.feed_inner(b"\x1b[0m\x1b[H", cmd);
        self.feed_inner(&bytes, cmd);
        self.lift.busy = false;
        flush(&mut self.parser, &mut self.term);
        let g = self.term.grid_mut();
        g.cursor.template = tpl;
        g.saved_cursor = saved;
        let end = g.cursor.point.line.0.max(0) as usize;
        for l in 0..rows {
            let cell = &mut g[Line(l as i32)][Column(0)];
            if has_lift(cell) {
                let zw: Vec<char> = cell.zerowidth().unwrap_or(&[]).iter().copied().filter(|&z| z != LIFT_MARK).collect();
                let (ul, link) = (cell.underline_color(), cell.hyperlink());
                cell.extra = None;
                cell.set_underline_color(ul);
                cell.set_hyperlink(link);
                for z in zw {
                    cell.push_zerowidth(z);
                }
            }
        }
        if end > 0 {
            g[Line(end as i32 - 1)][Column(0)].push_zerowidth(LIFT_MARK);
        }
        self.lift.on = end > 0;
        let to = format!("\x1b[{};{c}H", (r + end).min(rows));
        self.parser.advance(&mut self.term, to.as_bytes());
    }
}

/// Termina una actualizacion sincronizada (DECSET 2026) pendiente: lo que sigue mira la grilla.
fn flush(parser: &mut Processor<StdSyncHandler>, term: &mut Term<Listener>) {
    if parser.sync_timeout().sync_timeout().is_some() {
        parser.stop_sync(term);
    }
}

/// Si la secuencia CSI (`ESC [` ... final) le importa a `Lift`: el clear, y con la shell corrida las
/// que ubican el cursor, la que lo pregunta y las que mueven la pantalla. Las demas (colores, borrar
/// la linea) pasan sin cortar la lectura.
fn lift_wants(lift: &Lift, seq: &[u8]) -> bool {
    let (body, fin) = (&seq[2..seq.len() - 1], seq[seq.len() - 1]);
    if !body.iter().all(|b| b.is_ascii_digit() || *b == b';') {
        return false;
    }
    if fin == b'J' && body == b"2" && lift.keep && lift.kept.is_some() {
        return true;
    }
    lift.on && b"HfdABEFeJnrST".contains(&fin)
}

/// Una secuencia que `lift_wants`: la pasa al parser, traducida si hace falta. `true`: era un clear
/// que deja el splash (lo dibuja `Emu::resplash`, cortando la lectura ahi).
fn lift_csi(term: &mut Term<Listener>, parser: &mut Processor<StdSyncHandler>, lift: &mut Lift, seq: &[u8]) -> bool {
    use std::fmt::Write as _;
    flush(parser, term);
    if term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN) {
        parser.advance(term, seq);
        return false;
    }
    let (body, fin) = (&seq[2..seq.len() - 1], seq[seq.len() - 1]);
    let ps: Vec<usize> = body.split(|b| *b == b';').map(|p| std::str::from_utf8(p).ok().and_then(|p| p.parse().ok()).unwrap_or(0)).collect();
    let p = |i: usize| ps.get(i).copied().unwrap_or(0);
    let rows = term.screen_lines();
    let off = lift.off(term);
    let cur = term.grid().cursor.point;
    let (g, col) = (cur.line.0.max(0) as usize + 1, cur.column.0 + 1);
    // La fila del cursor para ConPTY.
    let r = g.saturating_sub(off).max(1);
    if fin == b'J' && p(0) == 2 && lift.keep && lift.kept.is_some() {
        lift.pending = Some((r, col));
        parser.advance(term, seq);
        return true;
    }
    if off == 0 {
        parser.advance(term, seq);
        return false;
    }
    let n = p(0).max(1);
    // La fila `row` de ConPTY (desde 1), columna `col`: si no entra abajo, la grilla sube.
    let mut to = |row: usize, col: usize| {
        let at = row.min(rows) + off;
        let mut s = String::new();
        if at > rows {
            let _ = write!(s, "\x1b[{rows};1H{}", "\n".repeat(at - rows));
        }
        let _ = write!(s, "\x1b[{};{col}H", at.min(rows));
        parser.advance(term, s.as_bytes());
    };
    match fin {
        b'H' | b'f' => to(p(0).max(1), p(1).max(1)),
        b'd' => to(p(0).max(1), col),
        b'A' => to(r.saturating_sub(n).max(1), col),
        b'F' => to(r.saturating_sub(n).max(1), 1),
        b'B' | b'e' => to(r + n, col),
        b'E' => to(r + n, 1),
        b'n' if p(0) == 6 => {
            let _ = lift.reply.send(format!("\x1b[{r};{col}R").into_bytes());
        }
        b'r' | b'S' | b'T' => {
            collapse(term, parser, lift, off);
            parser.advance(term, seq);
        }
        b'J' if p(0) == 1 => {
            collapse(term, parser, lift, off);
            parser.advance(term, seq);
        }
        _ => parser.advance(term, seq),
    }
    false
}

/// ESC M (subir una fila) con la shell corrida: en la fila 1 de ConPTY la pantalla de ConPTY baja,
/// la grilla no (el splash queda): se inserta una fila ahi.
fn lift_ri(term: &mut Term<Listener>, parser: &mut Processor<StdSyncHandler>, lift: &mut Lift) {
    flush(parser, term);
    let alt = term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
    let off = if alt { 0 } else { lift.off(term) };
    let top = off > 0 && term.grid().cursor.point.line.0 as usize == off;
    parser.advance(term, if top { b"\x1b[L" } else { b"\x1bM" });
}

/// Sube la grilla `off` filas (el splash al historial) para que ConPTY y la grilla vuelvan a ser 1:1.
fn collapse(term: &mut Term<Listener>, parser: &mut Processor<StdSyncHandler>, lift: &mut Lift, off: usize) {
    let rows = term.screen_lines();
    let cur = term.grid().cursor.point;
    let back = (cur.line.0.max(0) as usize + 1).saturating_sub(off).max(1);
    let s = format!("\x1b[{rows};1H{}\x1b[{back};{}H", "\n".repeat(off), cur.column.0 + 1);
    parser.advance(term, s.as_bytes());
    lift.on = false;
}

/// La grilla cambio de tamaño: el splash guardado de la pestaña se rehace para el tamaño nuevo en otro
/// hilo, medio segundo despues del ultimo cambio, asi el proximo clear lo dibuja entero y centrado
/// (splash/design.rs centra segun el ancho). Lo que ya esta en pantalla no se toca.
pub fn refit_splash(emu: &Arc<Mutex<Emu>>, cols: usize, rows: usize) {
    let (recipe, gen) = {
        let mut e = emu.lock().unwrap();
        let l = &mut e.lift;
        let (Some(recipe), Some(k)) = (l.recipe.clone(), l.kept.as_mut()) else { return };
        // Tambien al volver al tamaño de antes: lo que se estaba rehaciendo para otro ya no sirve.
        k.gen += 1;
        if !l.keep || (k.cols == cols && k.rows == rows) {
            return;
        }
        (recipe, k.gen)
    };
    let emu = emu.clone();
    let _ = std::thread::Builder::new().name("splash-refit".into()).spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        if emu.lock().unwrap().lift.kept.as_ref().map(|k| k.gen) != Some(gen) {
            return;
        }
        let Some(bytes) = recipe.build(cols.min(u16::MAX as usize) as u16, rows.min(u16::MAX as usize) as u16) else { return };
        let mut e = emu.lock().unwrap();
        if let Some(k) = e.lift.kept.as_mut().filter(|k| k.gen == gen) {
            k.bytes = bytes;
            k.cols = cols;
            k.rows = rows;
        }
    });
}

/// `Emu::marks`: (`feeds`, columnas, filas, historial, pantalla alternativa).
type MarksKey = (u64, usize, usize, usize, bool);
/// Una clave que no coincide con ninguna: la lista se vuelve a armar recorriendo todo.
const MARKS_STALE: MarksKey = (u64::MAX, 0, 0, 0, false);

/// La marca de prompt de una linea de la grilla.
fn row_mark(g: &alacritty_terminal::grid::Grid<Cell>, l: i32) -> Option<Mark> {
    let row = &g[Line(l)];
    (0..g.columns()).find_map(|c| cell_mark(&row[Column(c)]))
}

/// Todas las marcas, recorriendo la grilla entera (historial incluido).
fn scan_marks(g: &alacritty_terminal::grid::Grid<Cell>) -> Vec<(i32, Mark)> {
    (g.topmost_line().0..=g.bottommost_line().0).filter_map(|l| row_mark(g, l).map(|m| (l, m))).collect()
}

/// Las marcas de antes, corridas por lo que subio la grilla desde entonces, sin recorrer el
/// historial: la de mas abajo se busca hacia arriba desde donde estaba (cuesta lo que subio) y las
/// demas se comprueban en su lugar nuevo. Sin OSC 133 entre medio no aparecen marcas nuevas, asi
/// que la primera que se encuentra es esa. `None`: alguna se borro o se piso (hay que recorrer todo).
fn shift_marks(g: &alacritty_terminal::grid::Grid<Cell>, old: &[(i32, Mark)]) -> Option<Vec<(i32, Mark)>> {
    let Some(&(last, _)) = old.last() else { return Some(Vec::new()) };
    let top = g.topmost_line().0;
    let mut l = last.min(g.bottommost_line().0);
    while l >= top && row_mark(g, l).is_none() {
        l -= 1;
    }
    if l < top {
        return None;
    }
    let s = last - l;
    let mut out = Vec::with_capacity(old.len());
    for &(line, m) in old {
        let n = line - s;
        if n < top {
            // Salio del historial.
            continue;
        }
        if row_mark(g, n) != Some(m) {
            return None;
        }
        out.push((n, m));
    }
    Some(out)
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
                set_cell_mark(cell, first.then_some(Mark::Prompt.char()), None);
                first = false;
            }
        }
    }
    if first && !force {
        return;
    }
    set_cell_mark(&mut g.cursor.template, None, None);
    // Un ESC 7 en medio del prompt tambien guardo la plantilla con la marca.
    if has_fresh(&g.saved_cursor.template) {
        set_cell_mark(&mut g.saved_cursor.template, None, None);
    }
    *marking = false;
}

/// OSC 133;D con codigo: el resultado (y el numero de su duracion) va en la marca del prompt
/// anterior (la ultima de la grilla). Si esa ya tiene resultado (por ejemplo, `Clear-Host` borro el
/// prompt de este comando), nada. `true` si la puso.
fn finish(term: &mut Term<Listener>, ok: bool, stamp: Option<u16>) -> bool {
    let g = term.grid_mut();
    let cols = g.columns();
    let mut l = g.cursor.point.line.0;
    while l >= g.topmost_line().0 {
        for c in 0..cols {
            let cell = &mut g[Line(l)][Column(c)];
            if let Some(m) = cell_mark(cell) {
                if m == Mark::Prompt {
                    set_cell_mark(cell, Some(if ok { Mark::Ok } else { Mark::Err }.char()), stamp);
                    return true;
                }
                return false;
            }
        }
        l -= 1;
    }
    false
}

/// El comando que corre (de `C` a `D`), mientras se procesan unos bytes.
struct Cmd {
    start: Option<Instant>,
    /// El numero de duracion que sigue.
    next: u16,
    /// Los que terminaron: codigo, duracion y el numero que quedo en su marca.
    done: Vec<(i64, Duration, Option<u16>)>,
    /// Llego OSC 133 (las marcas pueden haber cambiado).
    marked: bool,
}

/// OSC 133: marcas de la shell (ver el comentario de arriba). Otros campos (`133;A;cl=m`,
/// `133;D;0;aid=...`) se ignoran.
fn osc133(term: &mut Term<Listener>, marking: &mut bool, cmd: &mut Cmd, rest: &str) {
    let mut parts = rest.split(';');
    let kind = parts.next().unwrap_or("");
    cmd.marked = true;
    if *marking {
        settle(term, marking, true);
    }
    match kind {
        "A" => {
            set_cell_mark(&mut term.grid_mut().cursor.template, Some(MARK_FRESH), None);
            *marking = true;
            cmd.start = None;
        }
        "C" => cmd.start = Some(Instant::now()),
        "D" => {
            let took = cmd.start.take().map(|s| s.elapsed());
            if let Some(code) = parts.next().and_then(|c| c.trim().parse::<i64>().ok()) {
                let stamp = took.map(|_| cmd.next);
                let placed = finish(term, code == 0, stamp);
                let stamp = stamp.filter(|_| placed);
                if stamp.is_some() {
                    cmd.next = ((cmd.next as u32 + 1) % STAMPS) as u16;
                }
                // Sin `C` (un prompt que solo manda `D`) no se sabe cuanto tardo, pero si como termino.
                cmd.done.push((code, took.unwrap_or_default(), stamp));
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
fn osc(term: &mut Term<Listener>, cwd: &mut Option<String>, marking: &mut bool, cmd: &mut Cmd, body: &[u8]) {
    let s = String::from_utf8_lossy(body);
    if let Some(rest) = s.strip_prefix("133;") {
        osc133(term, marking, cmd, rest);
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

pub fn percent_decode(s: &str) -> String {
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
    if cols_img.min(term.columns().saturating_sub(col0)) == 0 || rows_img == 0 {
        return;
    }
    let id = images.add(img);
    place_cells(term, id, cols_img, rows_img);
}

/// Una imagen viva (OSC 9271;live;numero, ver splash/live.rs) desde el cursor, como un Sixel.
fn live_osc(term: &mut Term<Listener>, images: &mut Images, osc: &[u8]) {
    let Some(id) = crate::splash::live::parse_osc(osc) else { return };
    let Some(live) = crate::splash::live::get(id) else { return };
    let (cols, rows) = (live.cols as usize, live.rows as usize);
    images.live.insert(id, live);
    place_cells(term, id, cols, rows);
}

/// Escribe las celdas de la imagen `id` (cols x rows) desde el cursor.
fn place_cells(term: &mut Term<Listener>, id: u32, cols_img: usize, rows_img: usize) {
    let col0 = term.grid().cursor.point.column.0;
    let cols = cols_img.min(term.columns().saturating_sub(col0)).min(256);
    let rows = rows_img.min(256);
    if cols == 0 || rows == 0 {
        return;
    }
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

impl crate::App {
    /// La config cambio: las opciones nuevas para las pestañas que estan y las que vengan (hook de
    /// main.rs, `App::apply`).
    pub(crate) fn output_apply(&mut self) {
        let o = set_options(&self.cfg);
        for t in &self.tabs {
            t.emu.lock().unwrap().configure(o.clone());
        }
    }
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

    /// La lista de marcas se corre con la salida sin recorrer todo, y da lo mismo que recorrerlo.
    /// Un prompt que manda `D` con el codigo pero no `C`: no se sabe cuanto tardo, pero si que termino
    /// (los overlays reaccionan). `D` sin codigo es un Enter vacio.
    #[test]
    fn a_command_ends_without_a_start_mark() {
        let (mut e, _rx) = emu();
        e.feed(b"\x1b]133;D\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!(e.shared.events.swap(0, Ordering::AcqRel) & ev::DONE, 0);
        e.feed(b"false\r\n\x1b]133;D;3\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!(e.shared.events.swap(0, Ordering::AcqRel) & ev::DONE, ev::DONE);
        assert_eq!(*e.shared.done.lock().unwrap(), Some((3, Duration::ZERO)));
        assert!(e.last_stamp.is_none());
    }

    #[test]
    fn marks_follow_output_incrementally() {
        let (mut e, _rx) = emu();
        e.term.set_options(Config { scrolling_history: 50, ..Config::default() });
        for i in 0..6 {
            e.feed(format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd {i}\r\n\x1b]133;C\x07").as_bytes());
            for j in 0..7 {
                e.feed(format!("out {i} {j}\r\n").as_bytes());
            }
            e.feed(format!("\x1b]133;D;{}\x07", i % 2).as_bytes());
            assert_eq!(e.marks().to_vec(), scan_marks(e.term.grid()), "{i}");
        }
        // Salida sin marcas: con el historial lleno (50) las primeras se van por arriba.
        for k in 0..40 {
            e.feed(format!("more {k}\r\n").as_bytes());
            assert_eq!(e.marks().to_vec(), scan_marks(e.term.grid()), "{k}");
        }
        assert!(!e.marks().is_empty());
        // Borrar la linea de un prompt (sin OSC 133) se lleva su marca: se nota.
        let (mut e, _rx) = emu();
        e.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\nfile\r\n");
        assert_eq!(e.marks(), &[(0, Mark::Prompt)]);
        e.feed(b"\x1b[H\x1b[2K\x1b[3B");
        assert!(e.marks().is_empty());
    }

    /// Una pestaña de 40x10 con un splash de dos filas y la shell en la fila 4 (como la arma pty.rs).
    fn with_splash() -> (Emu, std::sync::mpsc::Receiver<Vec<u8>>) {
        let (mut e, rx) = emu();
        e.term.resize(Size { cols: 40, rows: 10 });
        let splash = b"\x1b[1;1HSPLASH-A\x1b[2;1HSPLASH-B\x1b[4;1H".to_vec();
        e.feed(&splash);
        e.keep_splash(splash, 40, 10);
        e.feed(b"$ ls\r\nfile\r\n$ ");
        (e, rx)
    }

    fn cursor(e: &Emu) -> (i32, usize) {
        let p = e.term.grid().cursor.point;
        (p.line.0, p.column.0)
    }

    /// `clear` / `cls` / Clear-Host (`ESC[H ESC[2J ESC[3J`): se va lo de la shell, el splash vuelve
    /// arriba y la fila 1 de ConPTY es la de abajo del splash hasta que la salida lo empuja.
    #[test]
    fn clear_keeps_the_splash() {
        let (mut e, rx) = with_splash();
        e.feed(b"\x1b[1;1H\x1b[H\x1b[2J\x1b[3J$ ");
        assert_eq!((text(&e, 0), text(&e, 1), text(&e, 2), text(&e, 3)), ("SPLASH-A".into(), "SPLASH-B".into(), String::new(), "$".into()));
        assert_eq!(e.term.grid().history_size(), 0);
        // PSReadLine escribe con la fila de ConPTY.
        e.feed(b"\x1b[1;3Hx");
        assert_eq!(text(&e, 3), "$ x");
        // La posicion que pregunta ConPTY (al cambiar el tamaño) es la suya, no la de la grilla.
        while rx.try_recv().is_ok() {}
        e.feed(b"\x1b[6n");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;4R");
        assert!(rx.try_recv().is_err());
        // Siete lineas: ConPTY va por su fila 8, la grilla por la 11 -> subio una (el splash tambien).
        for i in 0..7 {
            e.feed(format!("\r\nl{i}").as_bytes());
        }
        assert_eq!(text(&e, 0), "SPLASH-B");
        assert_eq!(cursor(&e), (9, 2));
        // Lo que vuelve a la fila 1 de ConPTY cae donde quedo esa fila.
        e.feed(b"\x1b[1;1HZ");
        assert_eq!(text(&e, 2), "Z x");
        // Un CUP mas abajo de lo que entra sube la grilla lo que falta.
        e.feed(b"\x1b[9;1HY");
        assert_eq!((text(&e, 9), text(&e, 0), text(&e, 1)), ("Y".into(), String::new(), "Z x".into()));
        // Queda la fila de la marca: la fila 1 de ConPTY es la 2. Una linea mas y el splash entero esta
        // en el historial: todo 1:1.
        e.feed(b"\x1b[1;1HV");
        assert_eq!(text(&e, 1), "V x");
        e.feed(b"\x1b[10;1H\x1b[1;1HW");
        assert_eq!(text(&e, 0), "W x");
        assert_eq!(e.lift.on, false);
    }

    /// Ctrl+L de PSReadLine (`ESC[2J` con el cursor abajo y despues `ESC[1;1H`), partido entre dos
    /// lecturas; y cmd (`ESC[H ESC[2J ESC[3J ESC[1;1H` y una linea vacia antes del prompt).
    #[test]
    fn ctrl_l_and_cmd_keep_the_splash() {
        let (mut e, _rx) = with_splash();
        for i in 0..12 {
            e.feed(format!("out {i}\r\n").as_bytes());
        }
        e.feed(b"$ ");
        e.feed(b"\x1b[2");
        e.feed(b"J\x1b[?25l\x1b[1;1H$ ");
        assert_eq!((text(&e, 0), text(&e, 1), text(&e, 3)), ("SPLASH-A".into(), "SPLASH-B".into(), "$".into()));
        assert_eq!(cursor(&e), (3, 2));
        let (mut e, _rx) = with_splash();
        e.feed(b"\x1b[H\x1b[2J\x1b[3J\x1b[1;1H\r\nC:\\>");
        assert_eq!((text(&e, 0), text(&e, 3), text(&e, 4)), ("SPLASH-A".into(), String::new(), "C:\\>".into()));
    }

    /// Sin la opcion, el clear de siempre; en la pantalla alternativa (vim) `ESC[2J` no es un clear.
    #[test]
    fn plain_clear_without_the_option_or_in_vim() {
        let (mut e, _rx) = with_splash();
        e.configure(Arc::new(Options { keep_splash: false, ..Options::default() }));
        e.feed(b"\x1b[H\x1b[2J\x1b[3J$ ");
        assert_eq!((text(&e, 0), text(&e, 1)), ("$".into(), String::new()));
        let (mut e, _rx) = with_splash();
        e.feed(b"\x1b[?1049h\x1b[2J\x1b[1;1Hvim");
        assert_eq!(text(&e, 0), "vim");
        e.feed(b"\x1b[?1049l");
        assert_eq!((text(&e, 0), text(&e, 3)), ("SPLASH-A".into(), "$ ls".into()));
    }

    /// Una grilla mas chica que la del splash guardado: clear comun. Mas grande: entra.
    #[test]
    fn a_splash_that_does_not_fit_is_not_redrawn() {
        let (mut e, _rx) = with_splash();
        e.term.resize(Size { cols: 30, rows: 10 });
        e.feed(b"\x1b[H\x1b[2J$ ");
        assert_eq!(text(&e, 0), "$");
        // Ya corrida por un clear anterior: el `ESC[1;1H` de antes del clear fue a la fila de abajo
        // del splash, pero el prompt va en la fila 1, como la de ConPTY.
        let (mut e, _rx) = with_splash();
        e.feed(b"\x1b[H\x1b[2J$ ");
        e.term.resize(Size { cols: 30, rows: 10 });
        e.feed(b"\x1b[1;1H\x1b[H\x1b[2J\x1b[3J$ ");
        assert_eq!((text(&e, 0), cursor(&e)), ("$".into(), (0, 2)));
        e.feed(b"\x1b[1;3Hx");
        assert_eq!(text(&e, 0), "$ x");
        let (mut e, _rx) = with_splash();
        e.term.resize(Size { cols: 60, rows: 12 });
        e.feed(b"\x1b[H\x1b[2J$ ");
        assert_eq!((text(&e, 0), text(&e, 3)), ("SPLASH-A".into(), "$".into()));
    }

    /// Lo raro (SU, regiones) sube la grilla hasta quedar 1:1; ESC M en la fila 1 de ConPTY inserta una
    /// fila sin tocar el splash; la marca no se dibuja.
    #[test]
    fn odd_sequences_after_a_clear() {
        let (mut e, _rx) = with_splash();
        e.feed(b"\x1b[H\x1b[2J$ a\r\nb\x1b[1;1H\x1bM");
        assert_eq!((text(&e, 1), text(&e, 3), text(&e, 4), text(&e, 5)), ("SPLASH-B".into(), String::new(), "$ a".into(), "b".into()));
        assert!(is_mark_char(LIFT_MARK));
        e.feed(b"\x1b[1S");
        assert!(!e.lift.on);
        // ConPTY: su fila 1 (vacia por ESC M) se fue con SU, queda "$ a".
        e.feed(b"\x1b[1;1HQ");
        assert_eq!(text(&e, 0), "Q a");
    }

    /// Al cambiar el tamaño la marca se mueve con la grilla: lo de ConPTY sigue en su lugar.
    #[test]
    fn resize_after_a_clear() {
        let (mut e, rx) = with_splash();
        e.feed(b"\x1b[H\x1b[2J\x1b[3J$ ");
        // Mas chica: el cursor (fila 4) no entra en 3, la grilla sube 1.
        e.term.resize(Size { cols: 40, rows: 3 });
        while rx.try_recv().is_ok() {}
        e.feed(b"\x1b[6n");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;3R");
        e.feed(b"\x1b[1;3Hy");
        assert_eq!((text(&e, 0), text(&e, 2)), ("SPLASH-B".into(), "$ y".into()));
        // Mas grande: la fila que habia subido vuelve del historial.
        e.term.resize(Size { cols: 40, rows: 10 });
        e.feed(b"\x1b[1;4Hz");
        assert_eq!((text(&e, 0), text(&e, 3)), ("SPLASH-A".into(), "$ yz".into()));
    }

    /// `cargo test --release -p etherm bench_marks -- --ignored --nocapture`: la lista de marcas
    /// con 10000 lineas de historial y 200 prompts, recorriendo todo contra corriendola.
    #[test]
    #[ignore]
    fn bench_marks() {
        let (mut e, _rx) = emu();
        e.term.resize(alacritty_terminal::term::test::TermSize::new(200, 50));
        for i in 0..200 {
            e.feed(format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd {i}\r\n\x1b]133;C\x07").as_bytes());
            for j in 0..50 {
                e.feed(format!("out {i} {j} {}\r\n", "x".repeat(120)).as_bytes());
            }
            e.feed(b"\x1b]133;D;0\x07");
        }
        e.marks();
        let n = 200;
        let t = Instant::now();
        for _ in 0..n {
            std::hint::black_box(scan_marks(e.term.grid()));
        }
        let full = t.elapsed() / n;
        let t = Instant::now();
        for k in 0..n {
            e.feed(format!("line {k}\r\n").as_bytes());
            std::hint::black_box(e.marks());
        }
        let inc = t.elapsed() / n;
        println!("marcas: {} en {} lineas; recorrer todo {full:?}, con una linea nueva (feed incluido) {inc:?}", e.marks().len(), e.term.grid().history_size());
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

    /// OSC 133;C y D: la duracion y el codigo quedan en la marca del prompt, viajan con ella y la
    /// ventana se entera.
    #[test]
    fn command_timings() {
        let (mut e, _rx) = emu();
        e.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07sleep 1\r\n\x1b]133;C\x07");
        std::thread::sleep(Duration::from_millis(20));
        // D y el prompt nuevo en la misma lectura.
        e.feed(b"done\r\n\x1b]133;D;3\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        let cell = e.term.grid()[Line(0)][Column(0)].clone();
        assert_eq!(cell_mark(&cell), Some(Mark::Err));
        let n = cell_stamp(&cell).expect("numero de duracion");
        let t = e.timing(n).unwrap();
        assert_eq!(t.code, 3);
        assert!(t.took >= Duration::from_millis(20));
        assert_eq!(e.last_stamp, Some(n));
        assert_eq!(e.shared.events.swap(0, Ordering::AcqRel), ev::DONE);
        assert_eq!(e.shared.done.lock().unwrap().unwrap().0, 3);
        // El prompt nuevo no tiene numero, y el texto no cambia.
        assert!(cell_stamp(&e.term.grid()[Line(2)][Column(0)]).is_none());
        assert_eq!(text(&e, 0), "$ sleep 1");
        // Sin C (Enter en una linea vacia): resultado sin duracion.
        e.feed(b"\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
        let cell = e.term.grid()[Line(2)][Column(0)].clone();
        assert_eq!(cell_mark(&cell), Some(Mark::Ok));
        assert!(cell_stamp(&cell).is_none());
        assert_eq!(format_duration(Duration::from_millis(340)), "340 ms");
        assert_eq!(format_duration(Duration::from_millis(2340)), "2.3 s");
        assert_eq!(format_duration(Duration::from_secs(245)), "4m 05s");
        assert_eq!(format_duration(Duration::from_secs(3720)), "1h 02m");
    }

    #[test]
    fn triggers_fire_once_per_line() {
        let (mut e, _rx) = emu();
        let (cfg, issues) = crate::config::file::parse("[[triggers.rule]]\nregex = 'BUILD FAILED'\naction = ['taskbar', 'sound']\n[terminal]\nscrollback = 50\n");
        assert!(issues.is_empty(), "{issues:?}");
        e.configure(Arc::new(Options::from_config(&cfg)));
        e.feed(b"compiling\r\nBUILD FA");
        assert_eq!(e.shared.events.swap(0, Ordering::AcqRel), 0);
        // La linea se completa en la lectura siguiente.
        e.feed(b"ILED\r\nmore\r\n");
        use crate::config::sections::terminal::trig;
        assert_eq!(e.shared.events.swap(0, Ordering::AcqRel), trig::TASKBAR | trig::SOUND);
        // Otra igual enseguida: no (2 s entre avisos).
        e.feed(b"x\r\nBUILD FAILED again\r\n");
        assert_eq!(e.shared.events.swap(0, Ordering::AcqRel), 0);
        // El historial nuevo vale para la grilla.
        for i in 0..200 {
            e.feed(format!("line {i}\r\n").as_bytes());
        }
        assert_eq!(e.term.grid().history_size(), 50);
    }

    #[test]
    fn answers_cursor_position() {
        let (mut e, rx) = emu();
        e.feed(b"abc\x1b[6n\x1b[c");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;4R");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[?61;4;22c");
    }
}
