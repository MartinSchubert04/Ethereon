//! Modo embed: `etherm --embed <hwnd>`, Etherm adentro de Ethereon.
//!
//! Un proceso por Ethereon que tiene muchos paneles. Cada panel es una ventana `WS_CHILD` de una
//! ventana de Ethereon (de otro proceso: es legal en Win32) con una sola sesion, sin barra, sin
//! pestañas y sin marco (`App::embed`, `Geom::bare`). Lo demas es lo de una pestaña de Etherm:
//! renderer, ConPTY, config que se recarga sola, resaltado, busqueda, pistas, settings y la paleta.
//!
//! Ethereon manda ordenes por stdin y Etherm contesta con eventos por stdout, un JSON por linea
//! (`Op` y `Ev`; la tabla esta en docs/etherm-embed.md y en el README). Por stdout no sale
//! nada mas. Un hilo lee stdin y deja las ordenes en `QUEUE` (avisa a la ventana del host, una
//! ventana solo de mensajes); otro escribe los eventos, asi un Ethereon que no lee nunca traba la
//! ventana (que esta atada a la cola de entrada de la de Ethereon).
//!
//! Todos los paneles usan el mismo dispositivo de Direct3D (preparado al arrancar el host) y el
//! mismo atlas de glifos si tienen la misma fuente (`render::Prepared::attach_shared`): abrir un
//! panel es crear su ventana, su cadena de intercambio y su ConPTY.
//!
//! La sesion de un panel avisa a la ventana del host (no a la del panel, ver `host_proc`): si se
//! cierra la ventana de Ethereon donde estaba el panel, Windows destruye la ventana del panel pero
//! la shell sigue; el panel queda sin ventana (`Pane::orphan`) hasta `reparent` (otra ventana, la
//! misma historia) o `close`.
//!
//! Nunca se trae nada al frente: el foco del teclado solo con `SetFocus`, cuando Ethereon lo pide
//! (`focus`) o con un clic en el panel, y solo si la ventana de Ethereon es la activa. Un `focus`
//! para un panel oculto (Ethereon lo pide en cuanto cambia de pestaña, el panel se muestra un par de
//! cuadros despues) se cumple al mostrarlo: darle el foco oculto mandaria lo que se escribe a una
//! terminal que no se ve (ver `focus_plan`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Deserializer, Serialize};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, HRGN, RGN_DIFF};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateWaitableTimerExW, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, GetKeyState, SetFocus, VK_DOWN, VK_LEFT, VK_LWIN, VK_RIGHT, VK_RWIN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::chrome::{Chrome, Geom};
use crate::config;
use crate::input::Mods;
use crate::render::{self, Renderer};
use crate::session::{Session, Target};
use crate::view::ViewState;
use crate::{App, Hud, Mouse};

// --- Protocolo ---

/// Un rectangulo en pixeles fisicos, coordenadas de cliente de la ventana de Ethereon. Llega como
/// `[x, y, w, h]`; si vienen con decimales (`getBoundingClientRect() * devicePixelRatio`) se
/// redondean los bordes, asi dos paneles pegados siguen pegados.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn from_f64(v: [f64; 4]) -> Rect {
        let (x0, y0) = (v[0].round(), v[1].round());
        let (x1, y1) = ((v[0] + v[2]).round(), (v[1] + v[3]).round());
        Rect { x: x0 as i32, y: y0 as i32, w: (x1 - x0).max(0.0) as i32, h: (y1 - y0).max(0.0) as i32 }
    }
}

impl<'de> Deserialize<'de> for Rect {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = <[f64; 4]>::deserialize(d)?;
        if v.iter().any(|x| !x.is_finite() || x.abs() > 1e7) {
            return Err(serde::de::Error::custom("rect values must be numbers"));
        }
        Ok(Rect::from_f64(v))
    }
}

fn yes() -> bool {
    true
}

/// Una orden de Ethereon (stdin).
#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    /// Panel nuevo. `shell`: el id de la shell local de Ethereon (powershell, cmd, wsl, gitbash;
    /// pwsh o null = el perfil por defecto de Etherm) o un perfil de Etherm. `parent`: la ventana
    /// de Ethereon donde va (por defecto, la de `--embed`). `settings`: el panel es solo para
    /// configurar, como `etherm --settings` (settings abierto con la muestra; cerrarlo avisa `exit`).
    Open {
        id: u64,
        #[serde(default)]
        shell: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        rect: Rect,
        #[serde(default = "yes")]
        visible: bool,
        #[serde(default)]
        focus: bool,
        #[serde(default)]
        parent: Option<u64>,
        #[serde(default)]
        settings: bool,
    },
    Bounds {
        id: u64,
        rect: Rect,
    },
    Visible {
        id: u64,
        visible: bool,
    },
    /// Lo de Ethereon que tapa al panel (menus, dialogos): agujeros en la ventana del panel.
    Holes {
        id: u64,
        #[serde(default)]
        rects: Vec<Rect>,
    },
    Focus {
        id: u64,
    },
    Blur,
    Input {
        id: u64,
        text: String,
    },
    Keys {
        #[serde(default)]
        chords: Vec<String>,
    },
    Close {
        id: u64,
    },
    /// La pestaña se arrastro a otra ventana de Ethereon: el panel pasa a esa, con su sesion.
    Reparent {
        id: u64,
        parent: u64,
        rect: Rect,
        #[serde(default = "yes")]
        visible: bool,
    },
    /// Ethereon se va a actualizar: las shells siguen y la version nueva se conecta a los tubos
    /// `<pipe>.ops` / `<pipe>.ev` (solo si su exe es `owner`). Ver detach.rs.
    Detach {
        pipe: String,
        owner: String,
    },
    /// La actualizacion no se hizo: se vuelve a hablar solo por stdin.
    Attach,
    Quit,
}

/// Un evento para Ethereon (stdout).
#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "ev", rename_all = "lowercase")]
pub enum Ev {
    Hello {
        version: String,
    },
    Ready {
        id: u64,
        hwnd: u64,
    },
    Title {
        id: u64,
        title: String,
    },
    Cwd {
        id: u64,
        path: String,
    },
    Focus {
        id: u64,
    },
    Key {
        id: u64,
        chord: String,
    },
    Bell {
        id: u64,
    },
    Exit {
        id: u64,
        code: i64,
    },
    Error {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        message: String,
    },
    /// Contesta `detach`: los tubos ya existen. `pid`: el de este host, para que la version nueva
    /// sepa que se conecta a el y no a otro que haya tomado el nombre.
    Detached {
        pipe: String,
        pid: u32,
    },
    /// A la Ethereon que se conecto por los tubos: los paneles que siguen (despues de `hello`).
    Panes {
        panes: Vec<Alive>,
    },
}

/// Un panel que sobrevivio a la actualizacion de Ethereon.
#[derive(Serialize, Debug, PartialEq)]
pub struct Alive {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// La shell ya termino (con este codigo) mientras no habia Ethereon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exited: Option<i64>,
}

/// Una linea de stdin: la orden o el error (con el id del panel, si se pudo leer).
pub fn parse(line: &str) -> Result<Op, (Option<u64>, String)> {
    serde_json::from_str::<Op>(line).map_err(|e| {
        let id = serde_json::from_str::<serde_json::Value>(line).ok().and_then(|v| v.get("id").and_then(|i| i.as_u64()));
        (id, format!("bad message: {e}"))
    })
}

/// La linea de un evento (sin el fin de linea).
pub fn line(ev: &Ev) -> String {
    serde_json::to_string(ev).unwrap_or_default()
}

// --- Atajos de Ethereon ---

/// Una combinacion que es de Ethereon (`keys`): se le avisa con `key` en vez de atenderla.
/// Acepta el formato de Ethereon ("Ctrl+Shift+T", "Ctrl+,", "Ctrl+Shift+Arrows") y el de
/// `[keys]` de Etherm ("ctrl+shift+t", "ctrl+comma"). Exacta: Ctrl+T no es Ctrl+Shift+T.
#[derive(Clone, Debug, PartialEq)]
pub struct Chord {
    /// Como la mando Ethereon (se le devuelve igual en `key`).
    text: String,
    /// Las teclas virtuales que valen ("1" es la del teclado y la del teclado numerico).
    vks: Vec<u16>,
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
    /// "Arrows" de Ethereon (mover el panel): cualquier flecha; en `key` va cual fue.
    arrows: bool,
}

const ARROWS: [(u16, &str); 4] = [(VK_LEFT.0, "ArrowLeft"), (VK_UP.0, "ArrowUp"), (VK_RIGHT.0, "ArrowRight"), (VK_DOWN.0, "ArrowDown")];

fn chord_keys(k: &str) -> Option<Vec<u16>> {
    let v = match k {
        "arrowleft" | "left" => vec![VK_LEFT.0],
        "arrowup" | "up" => vec![VK_UP.0],
        "arrowright" | "right" => vec![VK_RIGHT.0],
        "arrowdown" | "down" => vec![VK_DOWN.0],
        "arrows" => ARROWS.iter().map(|a| a.0).collect(),
        // El + del teclado numerico (Ethereon escribe "=" para la tecla del =/+).
        "+" | "add" => vec![0x6B],
        "*" | "multiply" => vec![0x6A],
        // Ethereon no distingue la tecla del teclado numerico: valen las dos.
        "/" => vec![0xBF, 0x6F],
        "-" => vec![0xBD, 0x6D],
        "." => vec![0xBE, 0x6E],
        "'" => vec![0xDE],
        "[" => vec![0xDB],
        "]" => vec![0xDD],
        "\\" => vec![0xDC],
        ";" => vec![0xBA],
        "contextmenu" | "apps" => vec![0x5D],
        "del" | "delete" => vec![0x2E],
        d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
            let n = (d.as_bytes()[0] - b'0') as u16;
            vec![0x30 + n, 0x60 + n]
        }
        k => vec![crate::keys::key_from(k)?],
    };
    Some(v)
}

pub fn parse_chord(s: &str) -> Result<Chord, String> {
    let text = s.trim().to_string();
    let low = text.to_ascii_lowercase();
    // "Ctrl++": la tecla es el +.
    let parts: Vec<&str> = if let Some(rest) = low.strip_suffix("++") { rest.split('+').chain(["+"]).collect() } else { low.split('+').collect() };
    let mut c = Chord { text: text.clone(), vks: Vec::new(), ctrl: false, shift: false, alt: false, win: false, arrows: false };
    for p in parts.iter().map(|p| p.trim()) {
        match p {
            "" => return Err(format!("\"{text}\": empty key")),
            "ctrl" | "control" => c.ctrl = true,
            "shift" => c.shift = true,
            "alt" => c.alt = true,
            "win" | "meta" | "super" | "cmd" => c.win = true,
            k => {
                if !c.vks.is_empty() {
                    return Err(format!("\"{text}\": more than one key"));
                }
                c.vks = chord_keys(k).ok_or_else(|| format!("\"{text}\": unknown key \"{k}\""))?;
                c.arrows = k == "arrows";
            }
        }
    }
    if c.vks.is_empty() {
        return Err(format!("\"{text}\": no key"));
    }
    Ok(c)
}

impl Chord {
    fn matches(&self, vk: u16, m: Mods, win: bool) -> bool {
        self.vks.contains(&vk) && self.ctrl == m.ctrl && self.shift == m.shift && self.alt == m.alt && self.win == win
    }

    /// Lo que va en `key`: el texto que mando Ethereon; con "Arrows", la flecha apretada.
    fn report(&self, vk: u16) -> String {
        if !self.arrows {
            return self.text.clone();
        }
        let arrow = ARROWS.iter().find(|a| a.0 == vk).map(|a| a.1).unwrap_or("Arrows");
        match self.text.rfind('+') {
            Some(i) => format!("{}{arrow}", &self.text[..=i]),
            None => arrow.to_string(),
        }
    }
}

thread_local! {
    static CHORDS: RefCell<Vec<Chord>> = const { RefCell::new(Vec::new()) };
}

/// La combinacion apretada es de Ethereon: lo que va en `key`.
pub fn forwarded(vk: u16, m: Mods) -> Option<String> {
    let win = unsafe { GetKeyState(VK_LWIN.0 as i32) < 0 || GetKeyState(VK_RWIN.0 as i32) < 0 };
    CHORDS.with(|c| c.borrow().iter().find(|c| c.matches(vk, m, win)).map(|c| c.report(vk)))
}

// --- Entrada y salida ---

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// La ventana del host (solo mensajes): a ella avisan stdin y las sesiones.
static HOST_HWND: AtomicIsize = AtomicIsize::new(0);
static OUT: Mutex<Option<mpsc::Sender<String>>> = Mutex::new(None);
static QUEUE: Mutex<VecDeque<Result<Op, (Option<u64>, String)>>> = Mutex::new(VecDeque::new());
/// Por donde se habla ahora: 1 = stdin/stdout, despues uno mas por cada Ethereon que se conecto por
/// los tubos. Lo que avisa un lector o escritor viejo (fin de stdin de la Ethereon que se fue) no
/// cierra el host.
static IO_GEN: AtomicUsize = AtomicUsize::new(0);
/// Despues de `detach` y hasta que se conecta la Ethereon nueva (o `attach`): perder a Ethereon no
/// cierra el host.
static DETACHED: AtomicBool = AtomicBool::new(false);

/// Llegaron ordenes a `QUEUE`.
const WM_OPS: u32 = WM_APP + 40;
/// Ethereon ya no lee (se cerro por donde salen los eventos): el host termina. wParam: `IO_GEN`.
const WM_GONE: u32 = WM_APP + 41;
/// Se conecto la Ethereon nueva por los tubos (detach.rs).
const WM_ADOPTED: u32 = WM_APP + 42;
/// Paso `detach::WAIT` sin que nadie se conectara.
const TIMER_ADOPT: usize = 1;

/// Etherm corre como host de paneles.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn post_host(msg: u32, wp: usize) {
    let h = HOST_HWND.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(wp), LPARAM(0));
        }
    }
}

/// Manda un evento a Ethereon (por el hilo que escribe stdout).
pub fn emit(ev: Ev) {
    if let Some(tx) = OUT.lock().unwrap().as_ref() {
        let _ = tx.send(line(&ev));
    }
}

fn error(id: Option<u64>, message: impl Into<String>) {
    let message = message.into();
    if crate::test_mode() {
        eprintln!("embed: error {id:?}: {message}");
    }
    emit(Ev::Error { id, message });
}

/// Los eventos van a `out` desde ahora (el escritor anterior termina al quedarse sin emisor).
fn start_writer(gen: usize, mut out: impl Write + Send + 'static) {
    let (tx, rx) = mpsc::channel::<String>();
    *OUT.lock().unwrap() = Some(tx);
    let _ = std::thread::Builder::new().name("embed-out".into()).spawn(move || {
        for l in rx {
            if out.write_all(l.as_bytes()).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush()).is_err() {
                post_host(WM_GONE, gen);
                break;
            }
        }
    });
}

/// Lee ordenes de `input` hasta el final, que es "quit" si sigue siendo por donde se habla y no se
/// pidio `detach`.
fn start_reader(gen: usize, mut input: impl BufRead + Send + 'static) {
    let _ = std::thread::Builder::new().name("embed-in".into()).spawn(move || {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match input.read_until(b'\n', &mut buf) {
                // Fin (Ethereon cerro o murio) = quit.
                Ok(0) | Err(_) => {
                    if IO_GEN.load(Ordering::SeqCst) == gen && !DETACHED.load(Ordering::SeqCst) {
                        QUEUE.lock().unwrap().push_back(Ok(Op::Quit));
                        post_host(WM_OPS, 0);
                    }
                    return;
                }
                Ok(_) => {
                    let l = String::from_utf8_lossy(&buf);
                    let l = l.trim();
                    if l.is_empty() {
                        continue;
                    }
                    QUEUE.lock().unwrap().push_back(parse(l));
                    post_host(WM_OPS, 0);
                }
            }
        }
    });
}

fn start_io() {
    let gen = IO_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    start_writer(gen, std::io::stdout());
    start_reader(gen, std::io::BufReader::new(std::io::stdin()));
}

/// `detach`: crea los tubos y espera en otro hilo a la Ethereon nueva.
fn detach(pipe: String, owner: String) -> Result<(), String> {
    let l = crate::detach::create(&pipe, std::path::Path::new(&owner))?;
    DETACHED.store(true, Ordering::SeqCst);
    unsafe {
        let _ = SetTimer(Some(HWND(HOST_HWND.load(Ordering::Acquire) as *mut _)), TIMER_ADOPT, crate::detach::WAIT.as_millis() as u32, None);
    }
    std::thread::Builder::new()
        .name("embed-adopt".into())
        .spawn(move || match l.wait() {
            // Una conexion cuenta solo si todavia se esperaba (no llego `attach` ni se cerro).
            Ok((ops, ev)) if DETACHED.load(Ordering::SeqCst) => {
                let gen = IO_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                DETACHED.store(false, Ordering::SeqCst);
                start_writer(gen, ev);
                start_reader(gen, std::io::BufReader::new(ops));
                post_host(WM_ADOPTED, gen);
            }
            Ok(_) => {}
            Err(e) => eprintln!("embed: detach: {e}"),
        })
        .map_err(|e| e.to_string())?;
    emit(Ev::Detached { pipe, pid: std::process::id() });
    Ok(())
}

/// Lo que se le cuenta a la Ethereon nueva: `hello` y los paneles que siguen.
fn adopted() {
    unsafe {
        let _ = KillTimer(Some(HWND(HOST_HWND.load(Ordering::Acquire) as *mut _)), TIMER_ADOPT);
    }
    let apps: Vec<(u64, Rc<RefCell<App>>)> = with_host(|h| h.panes.iter().map(|(id, r)| (*id, r.app.clone())).collect()).unwrap_or_default();
    let mut panes: Vec<Alive> = apps
        .into_iter()
        .map(|(id, app)| match app.try_borrow() {
            Ok(a) => {
                let e = a.embed.as_ref();
                Alive { id, cwd: e.and_then(|e| e.cwd.clone()), title: e.and_then(|e| e.title.clone()), exited: a.tabs.first().and_then(|t| t.exited).map(|c| c as i32 as i64) }
            }
            Err(_) => Alive { id, cwd: None, title: None, exited: None },
        })
        .collect();
    panes.sort_by_key(|p| p.id);
    // Sus paneles siguen con el codigo de esta version aunque se haya instalado otra (events.rs).
    crate::events::note(&format!("embed host adopted by a new Ethereon, {} pane(s)", panes.len()));
    emit(Ev::Hello { version: env!("CARGO_PKG_VERSION").to_string() });
    emit(Ev::Panes { panes });
}

// --- Paneles ---

/// Lo de embed que sabe la app de un panel (`App::embed`).
pub struct Pane {
    pub id: u64,
    pub visible: bool,
    /// Ya se dibujo una vez (el primer cuadro sale aunque este oculto: `ready`).
    pub drawn: bool,
    /// Llego algo mientras estaba oculto: se dibuja al mostrarse.
    pub stale: bool,
    /// Su ventana se destruyo con la de Ethereon: espera `reparent` o `close`.
    pub orphan: bool,
    /// La ultima carpeta avisada (`cwd`) y el ultimo titulo (`title`).
    pub cwd: Option<String>,
    pub title: Option<String>,
    /// Ya se mostro alguna vez.
    pub shown: bool,
    /// Ethereon pidio mostrarlo por primera vez y espera (desde entonces) a que el overlay del diseño
    /// y el cover esten, para que el primer cuadro que se ve ya los tenga (`App::embed_reveal`).
    pub reveal_at: Option<Instant>,
}

/// Lo mas que un panel nuevo espera su overlay y su cover antes de mostrarse igual (lo que llegue
/// despues aparece de a poco). Mientras, se ve el fondo de la pestaña de Ethereon.
const REVEAL_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

/// Lo que el host recuerda de cada panel.
struct Rec {
    app: Rc<RefCell<App>>,
    /// La ventana del panel (nula si quedo huerfano).
    hwnd: HWND,
    rect: Rect,
    holes: Vec<Rect>,
}

struct Host {
    hwnd: HWND,
    /// La ventana de `--embed`: la de los paneles que no dicen `parent`.
    parent: HWND,
    /// El dispositivo y lo comun de los renderers (ver `base`).
    base: Option<render::Prepared>,
    prep: Option<std::thread::JoinHandle<Result<render::Prepared, String>>>,
    panes: HashMap<u64, Rec>,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    /// Ventanas de paneles destruidas mientras su app estaba ocupada (ver `on_destroy`).
    static DEAD: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.try_borrow_mut().ok().and_then(|mut h| h.as_mut().map(f)))
}

fn app_rc(id: u64) -> Option<Rc<RefCell<App>>> {
    with_host(|h| h.panes.get(&id).map(|r| r.app.clone())).flatten()
}

/// Corre `f` con la app del panel `id` (si existe y no esta ocupada).
fn with_pane<R>(id: u64, f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let app = app_rc(id)?;
    let mut a = app.try_borrow_mut().ok()?;
    Some(f(&mut a))
}

fn hwnd_of(id: u64) -> Option<HWND> {
    with_host(|h| h.panes.get(&id).map(|r| r.hwnd)).flatten().filter(|h| !h.0.is_null())
}

fn as_hwnd(v: u64) -> HWND {
    HWND(v as usize as *mut _)
}

/// El dispositivo de los paneles; el primer panel espera a que este (si el host recien arranco).
fn base_ready() -> Result<(), String> {
    let prep = with_host(|h| if h.base.is_none() { h.prep.take() } else { None }).flatten();
    if let Some(p) = prep {
        let b = p.join().map_err(|_| "Could not start Direct3D.".to_string())??;
        with_host(|h| h.base = Some(b));
    }
    // Sin dispositivo (se perdio y no se pudo rehacer): `open` prueba de nuevo.
    Ok(())
}

/// El dispositivo de los paneles, uno nuevo si no hay o si el que habia se perdio.
fn base_alive<'a>(h: &'a mut Host, style: &config::Style, dpi: u32, cfg: &config::Config) -> windows::core::Result<&'a mut render::Prepared> {
    if h.base.as_ref().is_none_or(|b| b.lost()) {
        h.base = None;
        h.base = Some(Renderer::prepare(style, dpi, gpu_kind(cfg))?);
    }
    h.base.as_mut().ok_or_else(windows::core::Error::empty)
}

fn gpu_kind(cfg: &config::Config) -> render::Kind {
    use config::sections::window::Gpu;
    if cfg.startup.gpu == Gpu::Warp { render::Kind::Warp } else { render::Kind::Gpu }
}

/// El panel de `hwnd` perdio la placa de video: el primero que se da cuenta rehace el dispositivo de
/// todos, los demas toman ese cuando les toca dibujar.
pub(crate) fn renew(r: &mut Renderer, hwnd: HWND, style: &config::Style, dpi: u32, cfg: &config::Config) -> windows::core::Result<()> {
    with_host(|h| r.renew(base_alive(h, style, dpi, cfg)?, hwnd, style, dpi)).unwrap_or_else(|| Err(windows::core::Error::empty()))
}

/// Mismo mapeo que `shell_args` de Ethereon (apps/ethereon/src-tauri/src/etherm.rs).
fn shell_args(shell: Option<&str>) -> Vec<String> {
    match shell {
        None | Some("") | Some("pwsh") | Some("default") => vec![],
        Some("gitbash") => vec!["bash".into()],
        Some(s) => vec![s.to_string()],
    }
}

/// La ventana de un panel, oculta (se muestra despues del primer cuadro).
unsafe fn pane_window(parent: HWND, r: Rect) -> Result<HWND, String> {
    let hinst = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).map_err(|e| e.to_string())?;
    CreateWindowExW(WINDOW_EX_STYLE(0), w!("EthermPane"), PCWSTR::null(), WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN, r.x, r.y, r.w.max(1), r.h.max(1), Some(parent), None, Some(hinst), None)
        .map_err(|e| format!("Could not create the pane window: {e}"))
}

/// Los agujeros de Ethereon (coordenadas de su ventana) como region de la ventana del panel.
fn apply_region(hwnd: HWND, rect: Rect, holes: &[Rect]) {
    unsafe {
        let cut: Vec<&Rect> = holes.iter().filter(|h| h.w > 0 && h.h > 0 && h.x < rect.x + rect.w && h.x + h.w > rect.x && h.y < rect.y + rect.h && h.y + h.h > rect.y).collect();
        if cut.is_empty() {
            SetWindowRgn(hwnd, None, true);
            return;
        }
        let rgn = CreateRectRgn(0, 0, rect.w.max(1), rect.h.max(1));
        for h in cut {
            let hole = CreateRectRgn(h.x - rect.x, h.y - rect.y, h.x - rect.x + h.w, h.y - rect.y + h.h);
            CombineRgn(Some(rgn), Some(rgn), Some(hole), RGN_DIFF);
            let _ = DeleteObject(hole.into());
        }
        // La region pasa a ser de Windows.
        if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
            let _ = DeleteObject(HRGN(rgn.0).into());
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn open(id: u64, shell: Option<String>, cwd: Option<String>, rect: Rect, visible: bool, focus: bool, parent: Option<u64>, settings: bool) -> Result<(), String> {
    // `[startup] load_time` cuenta desde que Ethereon pidio el panel.
    let asked = std::time::SystemTime::now();
    let t0 = Instant::now();
    if with_host(|h| h.panes.contains_key(&id)) == Some(true) {
        return Err(format!("pane {id} already exists"));
    }
    base_ready()?;
    let parent = match parent {
        Some(p) => as_hwnd(p),
        None => with_host(|h| h.parent).unwrap_or_default(),
    };
    if !unsafe { IsWindow(Some(parent)) }.as_bool() {
        return Err("The parent window does not exist.".into());
    }
    // La config: la de un panel abierto (que se recarga sola) o la del archivo.
    let first = with_host(|h| h.panes.values().next().map(|r| r.app.clone())).flatten();
    let snap = first.as_ref().and_then(|a| a.try_borrow().ok().map(|a| (a.cfg.clone(), a.base.clone(), a.watch.clone(), a.stamp.clone(), a.notice.clone())));
    let (cfg, base, watch, stamp, notice) = match snap {
        Some(s) => s,
        None => {
            let l = config::load_all(None);
            let n = l.message();
            let st = l.watch.stamp();
            (l.cfg, l.style, l.watch, st, n)
        }
    };
    let args = shell_args(shell.as_deref());
    let mut shell = crate::startup_shell(&args, &cfg)?;
    let own = config::has_overrides(&cfg, &shell.profile).then(|| config::effective(&cfg, &shell.profile));
    if own.as_ref().unwrap_or(&cfg).startup.load_time {
        crate::pty::timed(&mut shell, asked);
    }
    let style = match &own {
        Some(c) => config::resolve_with(&config::presets::Env::from_env(), c.clone()).style,
        None => base.clone(),
    };
    let dpi = unsafe { crate::window_dpi(parent) };
    let hwnd = unsafe { pane_window(parent, rect)? };
    let renderer = with_host(|h| {
        let style = crate::scaled(&style, 0);
        base_alive(h, &style, dpi, own.as_ref().unwrap_or(&cfg))?.attach_shared(hwnd, &style, dpi)
    });
    let mut renderer = match renderer {
        Some(Ok(r)) => r,
        other => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(match other {
                Some(Err(e)) => format!("Could not start Direct3D: {e}"),
                _ => "Could not start Direct3D.".into(),
            });
        }
    };
    let (w, h) = (rect.w.max(1) as u32, rect.h.max(1) as u32);
    let _ = renderer.resize(w, h);
    let m = renderer.metrics();
    let grid = Geom { s: dpi as f32 / 96.0, w, h, bare: true }.grid();
    let cols = ((grid[2] - grid[0]) / m.cell_w).max(2) as usize;
    let rows = ((grid[3] - grid[1]) / m.cell_h).max(1) as usize;
    let tab_cfg = own.clone().unwrap_or_else(|| cfg.clone());
    let v = ViewState { focused: false, cursor_on: true, link: None, search: None, highlighter: Some(crate::highlight::for_shell(&shell.name, &tab_cfg)), hud: None, message: None, notice: notice.clone(), hints: None };
    let dir = match cwd.filter(|c| !c.trim().is_empty()) {
        Some(c) => Some(PathBuf::from(c)),
        None => crate::start_dir(&cfg, &shell, None),
    };
    let host = with_host(|h| h.hwnd).unwrap_or_default();
    // El cover de athanor, como en la primera pestaña de una ventana suelta: el perfil no lo dibuja
    // dentro de Etherm (cuenta con que ya lo dibujo Etherm), asi que sin esto no sale nunca.
    // El panel de settings no lo tiene (como `etherm --settings`): la grilla muestra la muestra.
    let cover_on = tab_cfg.startup.cover != config::sections::window::Cover::Off && !settings;
    // La receta queda en el panel: un clear vuelve a dibujar el cover (`[cover] keep_on_clear`).
    let recipe = if cover_on { crate::cover::fetch::recipe(&tab_cfg, &style, &shell, dir.as_deref()) } else { None };
    let pre = recipe.as_ref().map(|r| crate::pty::Pre::new(r, r.start(cols.min(u16::MAX as usize) as u16, rows.min(u16::MAX as usize) as u16)));
    // La sesion avisa al host (por id), no a la ventana del panel: ver el comentario de arriba.
    let session = Session::spawn(id as usize, shell.clone(), dir.as_deref(), cols, rows, style.palette.clone(), v, Target::new(host), crate::WM_WAKE, crate::WM_EXIT, pre);
    let session = match session {
        Ok(s) => {
            s.emu.lock().unwrap().set_cover_recipe(recipe);
            s
        }
        Err(e) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(e);
        }
    };
    *session.shared.size.lock().unwrap() = alacritty_terminal::event::WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: m.cell_w as u16, cell_height: m.cell_h as u16 };
    let frame_timer = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.map_err(|e| e.to_string())?;
    let app = App {
        hwnd,
        args: Vec::new(),
        shell,
        keymap: crate::keys::Keymap::new(&cfg),
        cfg,
        base,
        stamp,
        watch,
        notice,
        style,
        zoom: 0,
        dpi,
        renderer,
        tabs: vec![session],
        active: 0,
        next_id: id as usize,
        cols,
        rows,
        grid: [0; 4],
        cells: Vec::new(),
        chrome: Chrome::default(),
        quads: Vec::new(),
        focused: false,
        mouse: Mouse::default(),
        hud: Hud::default(),
        flash_until: None,
        high_surrogate: None,
        frame_timer,
        spare: None,
        hotkey: None,
        hotkey_held: false,
        hotkey_tries: 0,
        next_spare: false,
        frame_pending: false,
        live_armed: false,
        covered: false,
        over_only: false,
        live_at: None,
        gpu_lost: false,
        gpu_back: None,
        over_notice: false,
        last_consts: None,
        last_frame: Instant::now(),
        interval: crate::refresh_interval(hwnd),
        in_modal: false,
        edits: None,
        drawer: None,
        palette: None,
        profile_styles: HashMap::new(),
        look_profile: None,
        dropdown: false,
        comparing: false,
        settings_only: settings,
        drag: None,
        embed: Some(Pane { id, visible, drawn: false, stale: false, orphan: false, cwd: None, title: None, shown: visible, reveal_at: None }),
    };
    let app = Rc::new(RefCell::new(app));
    crate::set_app(hwnd, Some(app.clone()));
    with_host(|h| h.panes.insert(id, Rec { app: app.clone(), hwnd, rect, holes: Vec::new() }));
    if let Ok(mut a) = app.try_borrow_mut() {
        // El aspecto del perfil (si tiene opciones propias) y el primer cuadro.
        a.publish_look(false);
        a.on_size();
        // El overlay del diseño: si `prewarm` u otro panel ya lo dejaron listo, entra ahora (el
        // panel todavia esta oculto); si no, se lee en un hilo que avisa al terminar (WM_OVERLAY).
        a.sync_overlay();
        // Panel de settings: abierto desde el primer cuadro, con la muestra en la grilla.
        if settings {
            a.settings_open(None);
            if let Some(d) = a.drawer.as_mut() {
                d.sample = true;
            }
            a.render();
        }
    }
    show(hwnd, visible);
    timers(hwnd);
    if focus {
        give_focus(id, hwnd);
    }
    emit(Ev::Ready { id, hwnd: hwnd.0 as usize as u64 });
    if crate::test_mode() {
        eprintln!("embed: open {id} {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(())
}

/// Muestra u oculta la ventana del panel, sin activar nada. Arriba de sus hermanas (el WebView de
/// Ethereon es otra ventana hija): solo cambia el orden entre hermanas, no trae nada al frente.
fn show(hwnd: HWND, visible: bool) {
    unsafe {
        if visible {
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
    if visible {
        focus_when_shown(hwnd);
    }
}

/// Se cerro settings en un panel de settings (`open.settings`): el panel se oculta y Ethereon cierra
/// la pestaña (`exit` 0, como una shell que termino bien).
pub fn settings_done(id: u64, hwnd: HWND) {
    show(hwnd, false);
    emit(Ev::Exit { id, code: 0 });
}

fn timers(hwnd: HWND) {
    unsafe {
        let _ = SetTimer(Some(hwnd), crate::TIMER_BLINK, crate::view::blink_ms(), None);
        let _ = SetTimer(Some(hwnd), crate::TIMER_TICK, 250, None);
    }
}

thread_local! {
    /// El panel al que Ethereon le pidio el foco cuando estaba oculto: lo toma al mostrarse, salvo
    /// que antes llegue otro `focus`, un `blur` o se oculte o cierre.
    static WANT_FOCUS: Cell<Option<u64>> = const { Cell::new(None) };
    /// La ventana del panel cuyo proximo WM_SETFOCUS lo pidio Ethereon: no se le avisa `focus`.
    /// Por hilo y no en la app del panel: el WM_SETFOCUS puede llegar con la app ocupada (al
    /// mostrarlo desde `embed_reveal`) y lo atiende despues `sync_focus`.
    static QUIET_FOCUS: Cell<isize> = const { Cell::new(0) };
}

/// Lo que se hace con un `focus` de Ethereon.
#[derive(Debug, PartialEq, Eq)]
enum FocusPlan {
    /// Oculto: al mostrarse (`show`).
    Later,
    /// La ventana de Ethereon no es la activa: nada. `SetFocus` la activaria (y le sacaria el
    /// teclado a la app de adelante).
    Skip,
    /// Ya lo tiene: nada (y nada que callar: no va a llegar WM_SETFOCUS).
    Has,
    /// `SetFocus` ya.
    Now,
}

/// `visible`: la ventana del panel se ve; `active`: la ventana de Ethereon es la activa de la cola
/// de entrada (que el panel comparte, por ser su hija); `has`: el panel ya tiene el foco.
fn focus_plan(visible: bool, active: bool, has: bool) -> FocusPlan {
    if !visible {
        FocusPlan::Later
    } else if !active {
        FocusPlan::Skip
    } else if has {
        FocusPlan::Has
    } else {
        FocusPlan::Now
    }
}

/// Si el proximo WM_SETFOCUS de `hwnd` lo pidio Ethereon (y ya no lo sera mas).
pub fn quiet_focus(hwnd: HWND) -> bool {
    QUIET_FOCUS.with(|q| q.get() == hwnd.0 as isize && q.replace(0) != 0)
}

fn give_focus(id: u64, hwnd: HWND) {
    let plan = unsafe {
        let active = GetActiveWindow();
        focus_plan(IsWindowVisible(hwnd).as_bool(), !active.is_invalid() && active == GetAncestor(hwnd, GA_ROOT), GetFocus() == hwnd)
    };
    WANT_FOCUS.with(|w| w.set((plan == FocusPlan::Later).then_some(id)));
    if crate::test_mode() {
        eprintln!("embed: focus {id}: {plan:?}");
    }
    if plan != FocusPlan::Now {
        return;
    }
    QUIET_FOCUS.with(|q| q.set(hwnd.0 as isize));
    unsafe {
        let _ = SetFocus(Some(hwnd));
        if GetFocus() != hwnd {
            QUIET_FOCUS.with(|q| q.set(0));
        }
    }
}

/// Un panel se mostro: si Ethereon le habia pedido el foco mientras estaba oculto, ahora.
fn focus_when_shown(hwnd: HWND) {
    let Some(id) = WANT_FOCUS.with(|w| w.get()) else { return };
    if hwnd_of(id) == Some(hwnd) {
        give_focus(id, hwnd);
    }
}

/// Ese panel ya no espera el foco (se oculto, se cerro, Ethereon lo tomo con `blur`).
fn forget_focus(id: Option<u64>) {
    WANT_FOCUS.with(|w| {
        if id.is_none() || w.get() == id {
            w.set(None);
        }
    });
}

fn bounds(id: u64, rect: Rect) -> Result<(), String> {
    let holes = with_host(|h| {
        h.panes.get_mut(&id).map(|r| {
            r.rect = rect;
            r.holes.clone()
        })
    })
    .flatten()
    .ok_or_else(|| format!("no pane {id}"))?;
    let Some(hwnd) = hwnd_of(id) else { return Ok(()) };
    // Los hijos no reciben WM_DPICHANGED: la escala se mira con cada cambio, antes de mover el panel,
    // asi la grilla se acomoda una vez, con la fuente y el tamaño nuevos.
    let scaled = with_pane(id, |a| a.embed_scale()) == Some(true);
    unsafe {
        let _ = SetWindowPos(hwnd, None, rect.x, rect.y, rect.w.max(1), rect.h.max(1), SWP_NOZORDER | SWP_NOACTIVATE);
    }
    apply_region(hwnd, rect, &holes);
    if scaled {
        // Con el mismo tamaño en pixeles no hubo WM_SIZE.
        with_pane(id, |a| a.on_size());
    }
    Ok(())
}

fn visible(id: u64, visible: bool) -> Result<(), String> {
    let app = app_rc(id).ok_or_else(|| format!("no pane {id}"))?;
    let hwnd = hwnd_of(id);
    if !visible {
        forget_focus(Some(id));
    }
    if let Ok(mut a) = app.try_borrow_mut() {
        // La primera vez, si falta el overlay o el cover, se espera un poco (`embed_reveal`).
        let wait = visible && a.embed.as_ref().is_some_and(|e| !e.shown) && !a.embed_complete();
        if let Some(e) = a.embed.as_mut() {
            e.visible = visible;
            e.reveal_at = (visible && wait).then(Instant::now);
            e.shown |= visible && !wait;
        }
        if let Some(hwnd) = hwnd {
            unsafe {
                if wait {
                    let _ = SetTimer(Some(hwnd), crate::TIMER_REVEAL, 15, None);
                } else {
                    let _ = KillTimer(Some(hwnd), crate::TIMER_REVEAL);
                }
            }
        }
        // El overlay al dia ya (un diseño que cambio mientras estaba oculto; uno que nunca lo pidio):
        // si otro panel ya lo tiene, entra en este mismo cuadro.
        if visible {
            a.sync_overlay();
        }
        if wait {
            return Ok(());
        }
        // Antes de mostrarla: la ventana aparece con el cuadro de ahora y no con el ultimo de antes.
        if visible && a.embed.as_ref().is_some_and(|e| e.stale) {
            a.render();
        }
    }
    if let Some(hwnd) = hwnd {
        show(hwnd, visible);
    }
    Ok(())
}

fn holes(id: u64, rects: Vec<Rect>) -> Result<(), String> {
    let rect = with_host(|h| {
        h.panes.get_mut(&id).map(|r| {
            r.holes = rects.clone();
            r.rect
        })
    })
    .flatten()
    .ok_or_else(|| format!("no pane {id}"))?;
    if let Some(hwnd) = hwnd_of(id) {
        apply_region(hwnd, rect, &rects);
    }
    Ok(())
}

fn close(id: u64) {
    forget_focus(Some(id));
    // Primero fuera del host: asi `on_destroy` sabe que lo cerro Ethereon.
    let Some(rec) = with_host(|h| h.panes.remove(&id)).flatten() else { return };
    if let Ok(mut a) = rec.app.try_borrow_mut() {
        a.save_pending();
        for t in &a.tabs {
            t.pty.close();
        }
    }
    if !rec.hwnd.0.is_null() {
        unsafe {
            let _ = DestroyWindow(rec.hwnd);
        }
        crate::set_app(rec.hwnd, None);
    }
    // Que no quede en APPS con el timer cerrado, con la ventana que sea: el bucle de mensajes lo
    // esperaria y la espera fallaria al instante.
    crate::APPS.with(|a| a.borrow_mut().retain(|(_, x)| !Rc::ptr_eq(x, &rec.app)));
    let timer = rec.app.try_borrow().ok().map(|a| a.frame_timer);
    if let Some(t) = timer {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(t);
        }
    }
}

fn reparent(id: u64, parent: u64, rect: Rect, visible: bool) -> Result<(), String> {
    let parent = as_hwnd(parent);
    if !unsafe { IsWindow(Some(parent)) }.as_bool() {
        return Err("The parent window does not exist.".into());
    }
    let app = app_rc(id).ok_or_else(|| format!("no pane {id}"))?;
    // Los agujeros eran de la otra ventana: Ethereon manda los de esta.
    with_host(|h| {
        if let Some(r) = h.panes.get_mut(&id) {
            r.rect = rect;
            r.holes.clear();
        }
    });
    let hwnd = match hwnd_of(id).filter(|h| unsafe { IsWindow(Some(*h)) }.as_bool()) {
        Some(hwnd) => {
            // La misma ventana, en la otra de Ethereon: la cadena de intercambio sigue valiendo.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
                SetParent(hwnd, Some(parent)).map_err(|e| format!("Could not move the pane: {e}"))?;
                let _ = SetWindowPos(hwnd, None, rect.x, rect.y, rect.w.max(1), rect.h.max(1), SWP_NOZORDER | SWP_NOACTIVATE);
                SetWindowRgn(hwnd, None, false);
            }
            let mut a = app.try_borrow_mut().map_err(|_| "pane busy".to_string())?;
            a.interval = crate::refresh_interval(hwnd);
            a.embed_dpi();
            a.on_size();
            hwnd
        }
        None => {
            // Su ventana murio con la de Ethereon: una nueva, con la misma sesion.
            let hwnd = unsafe { pane_window(parent, rect)? };
            let mut a = app.try_borrow_mut().map_err(|_| "pane busy".to_string())?;
            a.hwnd = hwnd;
            if let Err(e) = a.renderer.attach(hwnd) {
                drop(a);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Err(format!("Could not start Direct3D: {e}"));
            }
            if let Some(e) = a.embed.as_mut() {
                e.orphan = false;
                e.drawn = false;
            }
            a.interval = crate::refresh_interval(hwnd);
            // Si su ventana vieja murio sin WM_DESTROY (la de Ethereon se cerro con el proceso, al
            // actualizar), la app seguia anotada con ella: dos veces en APPS y, al cerrar el panel,
            // una con el timer ya cerrado, que hacia fallar la espera para siempre.
            crate::APPS.with(|a| a.borrow_mut().retain(|(_, x)| !Rc::ptr_eq(x, &app)));
            crate::set_app(hwnd, Some(app.clone()));
            with_host(|h| {
                if let Some(r) = h.panes.get_mut(&id) {
                    r.hwnd = hwnd;
                }
            });
            a.embed_dpi();
            a.on_size();
            timers(hwnd);
            hwnd
        }
    };
    if let Ok(mut a) = app.try_borrow_mut() {
        if let Some(e) = a.embed.as_mut() {
            e.visible = visible;
            e.shown |= visible;
            e.reveal_at = None;
        }
        // Por si el tamaño no cambio (WM_SIZE no dibuja) o estaba pendiente.
        a.render();
    }
    show(hwnd, visible);
    emit(Ev::Ready { id, hwnd: hwnd.0 as usize as u64 });
    Ok(())
}

/// WM_DESTROY de la ventana de un panel. Si no la cerro Ethereon (`close`), se cerro la ventana
/// de Ethereon donde estaba: el panel queda huerfano, con la sesion viva.
pub fn on_destroy(hwnd: HWND) {
    crate::set_app(hwnd, None);
    if !orphan(hwnd) {
        DEAD.with(|d| d.borrow_mut().push(hwnd.0 as isize));
    }
}

/// Deja huerfano al panel de esa ventana. `false`: estaba ocupado (se reintenta en `reap`).
fn orphan(hwnd: HWND) -> bool {
    let Some(found) = HOST.with(|h| h.try_borrow_mut().ok().map(|mut h| h.as_mut().and_then(|h| h.panes.values_mut().find(|r| r.hwnd == hwnd).map(|r| r.app.clone())))) else {
        return false;
    };
    let Some(app) = found else { return true };
    let Ok(mut a) = app.try_borrow_mut() else { return false };
    a.renderer.detach();
    if let Some(e) = a.embed.as_mut() {
        e.orphan = true;
    }
    a.focused = false;
    drop(a);
    with_host(|h| {
        if let Some(r) = h.panes.values_mut().find(|r| r.hwnd == hwnd) {
            r.hwnd = HWND::default();
            r.holes.clear();
        }
    });
    if crate::test_mode() {
        eprintln!("embed: pane window {:?} destroyed with its parent: orphan", hwnd.0);
    }
    true
}

fn reap() {
    let dead: Vec<isize> = DEAD.with(|d| std::mem::take(&mut *d.borrow_mut()));
    for h in dead {
        let hwnd = HWND(h as *mut _);
        if !orphan(hwnd) {
            DEAD.with(|d| d.borrow_mut().push(h));
        }
    }
}

fn handle(op: Op) {
    let r = match op {
        Op::Open { id, shell, cwd, rect, visible, focus, parent, settings } => open(id, shell, cwd, rect, visible, focus, parent, settings).map_err(|e| (Some(id), e)),
        Op::Bounds { id, rect } => bounds(id, rect).map_err(|e| (Some(id), e)),
        Op::Visible { id, visible: v } => visible(id, v).map_err(|e| (Some(id), e)),
        Op::Holes { id, rects } => holes(id, rects).map_err(|e| (Some(id), e)),
        Op::Focus { id } => match hwnd_of(id) {
            Some(h) => {
                give_focus(id, h);
                Ok(())
            }
            None => Err((Some(id), format!("no pane {id}"))),
        },
        Op::Blur => {
            // El teclado es de la interfaz: el panel oculto que esperaba el foco ya no lo toma.
            forget_focus(None);
            // Llega por el pipe, tarde: si el foco ya volvio a un panel (Alt+Tab a Ethereon se lo
            // devuelve, ver docs/etherm-embed.md), ese se queda con el.
            let apps: Vec<Rc<RefCell<App>>> = with_host(|h| h.panes.values().map(|r| r.app.clone()).collect()).unwrap_or_default();
            let has = unsafe { GetFocus() };
            for app in apps {
                if let Ok(mut a) = app.try_borrow_mut() {
                    if a.focused && a.hwnd != has {
                        a.on_focus(false);
                    }
                }
            }
            Ok(())
        }
        Op::Input { id, text } => with_pane(id, |a| a.write(text.as_bytes())).ok_or((Some(id), format!("no pane {id}"))),
        Op::Keys { chords } => {
            let mut ok = Vec::new();
            let mut bad = Vec::new();
            for c in &chords {
                match parse_chord(c) {
                    Ok(c) => ok.push(c),
                    Err(e) => bad.push(e),
                }
            }
            CHORDS.with(|c| *c.borrow_mut() = ok);
            if bad.is_empty() {
                Ok(())
            } else {
                Err((None, format!("keys: {}", bad.join("; "))))
            }
        }
        Op::Detach { pipe, owner } => detach(pipe, owner).map_err(|e| (None, format!("detach: {e}"))),
        Op::Attach => {
            // Si la Ethereon nueva ya se conecto, esta es la vieja que llego tarde: no cambia nada.
            DETACHED.store(false, Ordering::SeqCst);
            unsafe {
                let _ = KillTimer(Some(HWND(HOST_HWND.load(Ordering::Acquire) as *mut _)), TIMER_ADOPT);
            }
            Ok(())
        }
        Op::Close { id } => {
            close(id);
            Ok(())
        }
        Op::Reparent { id, parent, rect, visible } => reparent(id, parent, rect, visible).map_err(|e| (Some(id), e)),
        Op::Quit => {
            quit();
            Ok(())
        }
    };
    if let Err((id, e)) = r {
        error(id, e);
    }
}

fn quit() {
    let apps: Vec<Rc<RefCell<App>>> = with_host(|h| h.panes.values().map(|r| r.app.clone()).collect()).unwrap_or_default();
    for app in apps {
        if let Ok(mut a) = app.try_borrow_mut() {
            a.save_pending();
            for t in &a.tabs {
                t.pty.close();
            }
        }
    }
    unsafe { PostQuitMessage(0) };
}

/// Atiende lo que llego por stdin. De varios `bounds` seguidos del mismo panel vale el ultimo.
fn process() {
    let ops: Vec<Result<Op, (Option<u64>, String)>> = QUEUE.lock().unwrap().drain(..).collect();
    let mut skip = vec![false; ops.len()];
    for (i, op) in ops.iter().enumerate() {
        if let Ok(Op::Bounds { id, .. }) = op {
            skip[i] = ops[i + 1..].iter().any(|o| matches!(o, Ok(Op::Bounds { id: j, .. }) if j == id));
        }
    }
    for (op, skip) in ops.into_iter().zip(skip) {
        if skip {
            continue;
        }
        match op {
            Ok(Op::Quit) => {
                quit();
                return;
            }
            Ok(op) => handle(op),
            Err((id, e)) => error(id, e),
        }
    }
}

/// La ventana del host: ordenes de stdin y avisos de las sesiones (por id de panel).
extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_OPS => process(),
        // Solo si se fue la Ethereon de ahora y no se espera a otra (ver `detach`).
        WM_GONE if wp.0 == IO_GEN.load(Ordering::SeqCst) && !DETACHED.load(Ordering::SeqCst) => quit(),
        WM_GONE => {}
        WM_ADOPTED => adopted(),
        WM_TIMER if wp.0 == TIMER_ADOPT => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_ADOPT);
            }
            if DETACHED.load(Ordering::SeqCst) {
                eprintln!("embed: nobody came back after detach: quit");
                quit();
            }
        }
        crate::WM_WAKE | crate::WM_EXIT => {
            let id = if msg == crate::WM_WAKE { wp.0 } else { lp.0 as usize } as u64;
            let done = with_pane(id, |a| {
                if msg == crate::WM_WAKE {
                    a.on_wake(id as usize)
                } else {
                    a.on_exit(id as usize, wp.0 as u32)
                }
            });
            // Ocupado (un mensaje adentro de otro, un dialogo abierto): cuando se desocupe.
            if done.is_none() && app_rc(id).is_some() {
                crate::later(hwnd, msg, wp, lp);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// `etherm --embed <hwnd>`: el host. `loading`: la config que se lee en otro hilo desde el arranque.
pub fn run(parent: u64, loading: Option<std::thread::JoinHandle<config::Loaded>>) -> Result<(), String> {
    ACTIVE.store(true, Ordering::Release);
    render::EMBED.store(true, Ordering::Release);
    let parent = as_hwnd(parent);
    let loaded = loading.and_then(|h| h.join().ok()).unwrap_or_else(|| config::load_all(None));
    crate::view::set_look(&loaded.cfg);
    crate::emu::set_options(&loaded.cfg);
    // El dispositivo en otro hilo: el primer panel lo espera (con el host ya andando, no espera).
    let dpi = if unsafe { IsWindow(Some(parent)) }.as_bool() { unsafe { crate::window_dpi(parent) } } else { crate::primary_dpi() };
    let kind = gpu_kind(&loaded.cfg);
    let style = crate::scaled(&loaded.style, 0);
    // El overlay del diseño se empieza a preparar apenas esta el dispositivo, asi la primera pestaña
    // lo tiene en su primer cuadro (cover/overlay.rs).
    let early = (crate::cover::overlay::wanted(&loaded.cfg), loaded.style.palette.clone());
    let prep = std::thread::Builder::new()
        .name("renderer".into())
        .spawn(move || -> Result<render::Prepared, String> {
            let p = Renderer::prepare(&style, dpi, kind).map_err(|e| format!("Could not start Direct3D: {e}"))?;
            if let Some(dev) = p.gpu_device() {
                crate::cover::overlay::prewarm(dev, early.0, early.1);
            }
            Ok(p)
        })
        .map_err(|e| e.to_string())?;
    unsafe {
        let hinst = GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).map_err(|e| e.to_string())?;
        let pane = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(crate::wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
            lpszClassName: w!("EthermPane"),
            ..Default::default()
        };
        RegisterClassExW(&pane);
        let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(host_proc), hInstance: hinst, lpszClassName: w!("EthermEmbedHost"), ..Default::default() };
        RegisterClassExW(&class);
        let host = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EthermEmbedHost"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst), None).map_err(|e| format!("Could not create the host window: {e}"))?;
        HOST_HWND.store(host.0 as isize, Ordering::Release);
        HOST.with(|h| *h.borrow_mut() = Some(Host { hwnd: host, parent, base: None, prep: Some(prep), panes: HashMap::new() }));
    }
    start_io();
    crate::events::note("embed host started");
    emit(Ev::Hello { version: env!("CARGO_PKG_VERSION").to_string() });
    if !unsafe { IsWindow(Some(parent)) }.as_bool() {
        error(None, "The parent window does not exist.");
    }
    message_loop();
    // Lo que no se cerro (quit con paneles abiertos).
    quit_ptys();
    Ok(())
}

fn quit_ptys() {
    let apps: Vec<Rc<RefCell<App>>> = with_host(|h| h.panes.drain().map(|(_, r)| r.app).collect()).unwrap_or_default();
    for app in apps {
        if let Ok(mut a) = app.try_borrow_mut() {
            a.save_pending();
            for t in &a.tabs {
                t.pty.close();
            }
        }
    }
}

/// El bucle de mensajes, que tambien espera los timers de cuadros de los paneles (hasta 63: lo
/// que deja `MsgWaitForMultipleObjectsEx`; los demas se dibujan en el proximo mensaje).
fn message_loop() {
    let mut msg = MSG::default();
    loop {
        reap();
        let mut timers: Vec<(HANDLE, isize)> = crate::APPS.with(|a| a.borrow().iter().filter_map(|(h, app)| app.try_borrow().ok().map(|a| (a.frame_timer, *h))).collect());
        // Un handle repetido hace fallar la espera al instante (ERROR_INVALID_PARAMETER).
        let mut seen = std::collections::HashSet::new();
        timers.retain(|t| seen.insert(t.0 .0 as isize));
        timers.truncate(63);
        let handles: Vec<HANDLE> = timers.iter().map(|t| t.0).collect();
        let r = unsafe { MsgWaitForMultipleObjectsEx(if handles.is_empty() { None } else { Some(&handles) }, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if r == WAIT_FAILED {
            // Un timer cerrado o invalido: sin esperar, el bucle giraba sin parar (un nucleo entero).
            // Se espera un poco y se sigue; los mensajes se atienden igual.
            if crate::test_mode() {
                eprintln!("embed: wait failed: {}", std::io::Error::last_os_error());
            }
            // Lo que quedo anotado con una ventana que ya no existe (y quiza su timer cerrado) sale.
            crate::APPS.with(|a| a.borrow_mut().retain(|(h, _)| unsafe { IsWindow(Some(HWND(*h as *mut _))) }.as_bool()));
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if i < timers.len() {
            crate::with_app_for(HWND(timers[i].1 as *mut _), |a| a.on_frame());
        }
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return;
                }
                if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
                    let vk = msg.wParam.0 as u16;
                    // Alt+F4 sigue hasta la ventana de Ethereon (DefWindowProc se lo pasa).
                    let alt_f4 = msg.message == WM_SYSKEYDOWN && vk == 0x73;
                    if !alt_f4 && crate::with_app_for(msg.hwnd, |a| a.on_key(vk)).unwrap_or(false) {
                        continue;
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

impl App {
    /// Esta todo lo del primer cuadro: el overlay del diseño (o no hay, o no anda) y el cover.
    fn embed_complete(&self) -> bool {
        !self.renderer.over.loading() && self.tabs[self.active].pty.pre_ready()
    }

    /// Un panel que espera para mostrarse por primera vez (`visible`): se muestra cuando tiene su
    /// overlay y su cover, o pasado `REVEAL_WAIT` igual.
    pub(crate) fn embed_reveal(&mut self) {
        let Some(at) = self.embed.as_ref().and_then(|e| e.reveal_at) else { return };
        if !self.embed_complete() && at.elapsed() < REVEAL_WAIT {
            return;
        }
        if let Some(e) = self.embed.as_mut() {
            e.reveal_at = None;
            e.shown = true;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), crate::TIMER_REVEAL);
        }
        self.render();
        show(self.hwnd, true);
    }

    /// La escala del monitor de la ventana de Ethereon (un hijo no recibe WM_DPICHANGED).
    pub(crate) fn embed_dpi(&mut self) {
        if self.embed_scale() {
            self.on_size();
        }
    }

    /// Toma la escala de la ventana de arriba y su fuente, sin acomodar la grilla. Devuelve si cambio.
    fn embed_scale(&mut self) -> bool {
        if self.embed.as_ref().is_none_or(|e| e.orphan) {
            return false;
        }
        let d = unsafe { crate::window_dpi(self.hwnd) };
        if d == self.dpi {
            return false;
        }
        self.dpi = d;
        self.interval = crate::refresh_interval(self.hwnd);
        let s = crate::scaled(&self.style, self.zoom);
        self.renderer.set_font(&s, d).is_ok()
    }

    /// La carpeta de la shell cambio: `cwd`.
    pub(crate) fn embed_cwd(&mut self) {
        let Some(e) = self.embed.as_mut() else { return };
        let emu = self.tabs[self.active].emu.lock().unwrap();
        if emu.cwd != e.cwd {
            e.cwd = emu.cwd.clone();
            if let Some(p) = &e.cwd {
                emit(Ev::Cwd { id: e.id, path: p.clone() });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn parses_every_op() {
        let open = parse(r#"{"op":"open","id":7,"shell":"gitbash","cwd":"C:\\dev","rect":[10,20,300,200],"visible":false,"focus":true,"parent":1234}"#).unwrap();
        assert_eq!(open, Op::Open { id: 7, shell: Some("gitbash".into()), cwd: Some(r"C:\dev".into()), rect: r(10, 20, 300, 200), visible: false, focus: true, parent: Some(1234), settings: false });
        // Lo que falta, por defecto: visible, sin foco, shell y carpeta por defecto, la ventana de --embed.
        let open = parse(r#"{"op":"open","id":1,"shell":null,"cwd":null,"rect":[0,0,10,10]}"#).unwrap();
        assert_eq!(open, Op::Open { id: 1, shell: None, cwd: None, rect: r(0, 0, 10, 10), visible: true, focus: false, parent: None, settings: false });
        // El panel de settings (Settings → Etherm de Ethereon).
        let open = parse(r#"{"op":"open","id":2,"rect":[0,0,10,10],"settings":true}"#).unwrap();
        assert_eq!(open, Op::Open { id: 2, shell: None, cwd: None, rect: r(0, 0, 10, 10), visible: true, focus: false, parent: None, settings: true });
        assert_eq!(parse(r#"{"op":"bounds","id":2,"rect":[1,2,3,4]}"#).unwrap(), Op::Bounds { id: 2, rect: r(1, 2, 3, 4) });
        assert_eq!(parse(r#"{"op":"visible","id":2,"visible":false}"#).unwrap(), Op::Visible { id: 2, visible: false });
        assert_eq!(parse(r#"{"op":"holes","id":2,"rects":[[0,0,5,5],[10,10,1,1]]}"#).unwrap(), Op::Holes { id: 2, rects: vec![r(0, 0, 5, 5), r(10, 10, 1, 1)] });
        assert_eq!(parse(r#"{"op":"holes","id":2,"rects":[]}"#).unwrap(), Op::Holes { id: 2, rects: vec![] });
        assert_eq!(parse(r#"{"op":"focus","id":3}"#).unwrap(), Op::Focus { id: 3 });
        assert_eq!(parse(r#"{"op":"blur"}"#).unwrap(), Op::Blur);
        assert_eq!(parse(r#"{"op":"input","id":3,"text":"echo hi\r"}"#).unwrap(), Op::Input { id: 3, text: "echo hi\r".into() });
        assert_eq!(parse(r#"{"op":"keys","chords":["ctrl+t","Ctrl+Tab"]}"#).unwrap(), Op::Keys { chords: vec!["ctrl+t".into(), "Ctrl+Tab".into()] });
        assert_eq!(parse(r#"{"op":"close","id":3}"#).unwrap(), Op::Close { id: 3 });
        assert_eq!(parse(r#"{"op":"reparent","id":3,"parent":99,"rect":[0,0,100,50]}"#).unwrap(), Op::Reparent { id: 3, parent: 99, rect: r(0, 0, 100, 50), visible: true });
        assert_eq!(parse(r#"{"op":"quit"}"#).unwrap(), Op::Quit);
        // Campos de mas: se ignoran.
        assert_eq!(parse(r#"{"op":"focus","id":3,"extra":1}"#).unwrap(), Op::Focus { id: 3 });
    }

    #[test]
    fn rects_round_their_edges() {
        // getBoundingClientRect() * devicePixelRatio: con decimales, dos paneles pegados quedan pegados.
        assert_eq!(parse(r#"{"op":"bounds","id":1,"rect":[10.4,20.6,100.2,50.5]}"#).unwrap(), Op::Bounds { id: 1, rect: r(10, 21, 101, 50) });
        let a = Rect::from_f64([0.0, 0.0, 100.5, 10.0]);
        let b = Rect::from_f64([100.5, 0.0, 100.5, 10.0]);
        assert_eq!(a.x + a.w, b.x);
        assert!(parse(r#"{"op":"bounds","id":1,"rect":[1,2,3]}"#).is_err());
        assert!(parse(r#"{"op":"bounds","id":1,"rect":[1,2,3,"x"]}"#).is_err());
    }

    #[test]
    fn errors_keep_the_id() {
        assert_eq!(parse(r#"{"op":"nope","id":5}"#).unwrap_err().0, Some(5));
        assert_eq!(parse(r#"{"op":"bounds","id":6}"#).unwrap_err().0, Some(6));
        assert_eq!(parse("not json").unwrap_err().0, None);
        assert!(parse(r#"{"id":1}"#).is_err());
    }

    #[test]
    fn events_are_one_json_line() {
        assert_eq!(line(&Ev::Hello { version: "0.4.0".into() }), r#"{"ev":"hello","version":"0.4.0"}"#);
        assert_eq!(line(&Ev::Ready { id: 1, hwnd: 0x1234 }), r#"{"ev":"ready","id":1,"hwnd":4660}"#);
        assert_eq!(line(&Ev::Title { id: 1, title: "a\nb \"c\"".into() }), r#"{"ev":"title","id":1,"title":"a\nb \"c\""}"#);
        assert_eq!(line(&Ev::Cwd { id: 1, path: r"C:\dev".into() }), r#"{"ev":"cwd","id":1,"path":"C:\\dev"}"#);
        assert_eq!(line(&Ev::Focus { id: 2 }), r#"{"ev":"focus","id":2}"#);
        assert_eq!(line(&Ev::Key { id: 2, chord: "Ctrl+T".into() }), r#"{"ev":"key","id":2,"chord":"Ctrl+T"}"#);
        assert_eq!(line(&Ev::Bell { id: 2 }), r#"{"ev":"bell","id":2}"#);
        assert_eq!(line(&Ev::Exit { id: 2, code: -1073741510 }), r#"{"ev":"exit","id":2,"code":-1073741510}"#);
        assert_eq!(line(&Ev::Error { id: None, message: "x".into() }), r#"{"ev":"error","message":"x"}"#);
        assert_eq!(line(&Ev::Error { id: Some(3), message: "x".into() }), r#"{"ev":"error","id":3,"message":"x"}"#);
    }

    fn m(ctrl: bool, shift: bool, alt: bool) -> Mods {
        Mods { ctrl, shift, alt }
    }

    #[test]
    fn focus_waits_for_the_pane_to_show() {
        // Ethereon pide el foco en cuanto cambia de pestaña, antes de mostrar el panel: se guarda.
        assert_eq!(focus_plan(false, true, false), FocusPlan::Later);
        // Tambien con la ventana inactiva: al mostrarse se vuelve a mirar.
        assert_eq!(focus_plan(false, false, false), FocusPlan::Later);
        // Con la ventana de Ethereon atras, nada: SetFocus la activaria.
        assert_eq!(focus_plan(true, false, false), FocusPlan::Skip);
        // Ya lo tiene: no se anota un WM_SETFOCUS que no va a llegar (callaria el proximo clic).
        assert_eq!(focus_plan(true, true, true), FocusPlan::Has);
        assert_eq!(focus_plan(true, true, false), FocusPlan::Now);
    }

    #[test]
    fn quiet_focus_is_used_once_and_only_by_its_pane() {
        let (a, b) = (HWND(0x10 as *mut _), HWND(0x20 as *mut _));
        QUIET_FOCUS.with(|q| q.set(a.0 as isize));
        assert!(!quiet_focus(b));
        assert!(quiet_focus(a));
        assert!(!quiet_focus(a));
    }

    #[test]
    fn a_hidden_or_closed_pane_stops_waiting_for_focus() {
        WANT_FOCUS.with(|w| w.set(Some(4)));
        forget_focus(Some(5));
        assert_eq!(WANT_FOCUS.with(|w| w.get()), Some(4));
        forget_focus(Some(4));
        assert_eq!(WANT_FOCUS.with(|w| w.get()), None);
        // `blur`: el teclado es de la interfaz, nadie espera.
        WANT_FOCUS.with(|w| w.set(Some(4)));
        forget_focus(None);
        assert_eq!(WANT_FOCUS.with(|w| w.get()), None);
    }

    #[test]
    fn chords_in_both_formats() {
        let c = parse_chord("ctrl+t").unwrap();
        assert!(c.matches(0x54, m(true, false, false), false));
        assert!(!c.matches(0x54, m(true, true, false), false));
        assert_eq!(c.report(0x54), "ctrl+t");
        let c = parse_chord("Ctrl+Shift+Tab").unwrap();
        assert!(c.matches(0x09, m(true, true, false), false));
        let c = parse_chord("Ctrl+,").unwrap();
        assert!(c.matches(0xBC, m(true, false, false), false));
        let c = parse_chord("Ctrl+=").unwrap();
        assert!(c.matches(0xBB, m(true, false, false), false));
        let c = parse_chord("Ctrl+-").unwrap();
        assert!(c.matches(0xBD, m(true, false, false), false) && c.matches(0x6D, m(true, false, false), false));
        let c = parse_chord("Ctrl+1").unwrap();
        assert!(c.matches(0x31, m(true, false, false), false) && c.matches(0x61, m(true, false, false), false));
        let c = parse_chord("Ctrl++").unwrap();
        assert!(c.matches(0x6B, m(true, false, false), false));
        let c = parse_chord("Ctrl+PageDown").unwrap();
        assert!(c.matches(0x22, m(true, false, false), false));
        let c = parse_chord("Win+Alt+F5").unwrap();
        assert!(c.matches(0x74, m(false, false, true), true) && !c.matches(0x74, m(false, false, true), false));
        let c = parse_chord("Ctrl+Shift+ArrowLeft").unwrap();
        assert!(c.matches(0x25, m(true, true, false), false));
        assert!(parse_chord("Ctrl+Shift").is_err());
        assert!(parse_chord("Ctrl+T+U").is_err());
        assert!(parse_chord("Ctrl+Nope").is_err());
    }

    #[test]
    fn arrows_report_the_arrow() {
        let c = parse_chord("Ctrl+Shift+Arrows").unwrap();
        assert!(c.matches(0x27, m(true, true, false), false));
        assert!(!c.matches(0x27, m(true, false, false), false));
        assert_eq!(c.report(0x27), "Ctrl+Shift+ArrowRight");
        assert_eq!(c.report(0x26), "Ctrl+Shift+ArrowUp");
    }

    #[test]
    fn shell_ids_like_ethereon() {
        assert!(shell_args(None).is_empty());
        assert!(shell_args(Some("pwsh")).is_empty());
        assert_eq!(shell_args(Some("gitbash")), ["bash"]);
        assert_eq!(shell_args(Some("powershell")), ["powershell"]);
        assert_eq!(shell_args(Some("wsl")), ["wsl"]);
        assert_eq!(shell_args(Some("cmd")), ["cmd"]);
    }
}
