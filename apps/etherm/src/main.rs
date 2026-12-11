#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Etherm: terminal nativa de Windows para PowerShell, bash, WSL y cmd.
//!
//! Una ventana Win32 sin frameworks, la shell en una ConPTY, la emulacion de `alacritty_terminal` y
//! un renderer propio de Direct3D 11 (ver render.rs). Se ve como el PowerShell del usuario (la
//! config de athanor, ver config.rs) y suma resaltado de la salida, enlaces, busqueda, Sixel y un
//! panel de rendimiento.
//!
//! Hilos: el de la ventana (todo lo de esta archivo) y los de pty.rs. La emulacion esta detras de
//! un Mutex: el lector la actualiza con cada lectura y avisa con `WM_WAKE`; la ventana la lee solo
//! para armar el cuadro y la suelta antes de dibujar.
//!
//! La ventana no tiene marco de Windows: la barra de titulo con las pestañas la dibuja Etherm
//! (chrome.rs) y cada pestaña es una shell con su emulacion (session.rs). Windows sigue moviendo,
//! ajustando (snap) y cambiando el tamaño: `WM_NCHITTEST` le dice donde esta cada cosa.

mod chrome;
mod config;
mod emu;
mod glyphs;
mod highlight;
mod hotkey;
mod input;
mod marks;
mod os;
mod pty;
mod render;
mod session;
mod sixel;
mod spare;
mod splash;
mod sysinfo;
mod tabdrag;
mod trace;
mod view;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::TermMode;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, VK_CONTROL, VK_MENU, VK_RMENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use chrome::{Chrome, Geom, Hit};
use config::Style;
use emu::Size;
use render::{Consts, GpuCell, Quad, Renderer};
use session::{Session, Target};
use view::{Link, Search, ViewState};

/// Salida nueva de una pestaña (wparam = su id).
const WM_WAKE: u32 = WM_APP + 1;
/// Termino la shell de una pestaña (wparam = codigo, lparam = id).
const WM_EXIT: u32 = WM_APP + 2;
const WM_RESIZE_LATER: u32 = WM_APP + 3;
/// Abrir el menu del boton de la izquierda (fuera de `with_app`: el menu corre su propio bucle).
const WM_SHOW_MENU: u32 = WM_APP + 4;
/// Alguien pidio una ventana y esta es el repuesto (ver spare.rs).
const WM_SPARE: u32 = WM_APP + 5;
/// Un repuesto nuevo pide el atajo global (wparam = su ventana): quien lo tenga lo suelta y le
/// contesta con `WM_TAKE_HOTKEY` (ver hotkey.rs).
const WM_GIVE_HOTKEY: u32 = WM_APP + 6;
const WM_TAKE_HOTKEY: u32 = WM_APP + 7;
/// El renderer de la placa de video esta listo (ver `switch_gpu`).
const WM_GPU_READY: u32 = WM_APP + 8;
/// WM_MOUSELEAVE (no esta en el crate de windows).
const WM_MOUSELEAVE_: u32 = 0x02A3;
const TIMER_BLINK: usize = 1;
const TIMER_TICK: usize = 2;
/// El repuesto oculto pone al dia el reloj del splash y del prompt cada minuto.
const TIMER_SPARE: usize = 4;
/// El repuesto vuelve a probar de registrar el atajo global (lo tenia otro).
const TIMER_HOTKEY: usize = 5;
const BLINK_MS: u32 = 530;
/// Lo maximo que se espera a que ConPTY termine un cuadro suyo antes de dibujar (ver
/// `request_frame`); sus cuadros tardan hasta ~3.5 ms en llegar enteros aca.
const PAINT_WAIT: Duration = Duration::from_millis(6);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// El renderer de la placa de video, cuando termina de prepararse (ver `run` y `switch_gpu`).
static GPU: std::sync::Mutex<Option<render::Prepared>> = std::sync::Mutex::new(None);

/// Corre `f` con la app si no esta ocupada (un mensaje que llega mientras la app atiende otro,
/// por ejemplo WM_SIZE adentro de SetWindowPos, se atiende con el comportamiento por defecto).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

#[derive(Default)]
struct Mouse {
    down: bool,
    /// Boton reportado a la aplicacion (cuando pidio el mouse).
    reported: Option<u8>,
    clicks: u32,
    last_click: Option<Instant>,
    last_cell: (usize, usize),
    wheel: i32,
    pos: (i32, i32),
}

#[derive(Default)]
struct Hud {
    on: bool,
    frames: u32,
    frame_time: Duration,
    since: Option<Instant>,
    bytes: u64,
    text: String,
}

struct App {
    hwnd: HWND,
    args: Vec<String>,
    /// La shell que pidio la linea de comandos: la de las pestañas nuevas.
    shell: pty::Shell,
    base: Style,
    style: Style,
    stamp: Vec<Option<SystemTime>>,
    zoom: i32,
    dpi: u32,
    renderer: Renderer,
    /// Las pestañas, en el orden de la barra, y cual se ve.
    tabs: Vec<Session>,
    active: usize,
    next_id: usize,
    cols: usize,
    rows: usize,
    /// Donde van las celdas: x0, y0, x1, y1 (adentro del panel).
    grid: [u32; 4],
    cells: Vec<GpuCell>,
    chrome: Chrome,
    quads: Vec<Quad>,
    focused: bool,
    mouse: Mouse,
    hud: Hud,
    flash_until: Option<Instant>,
    high_surrogate: Option<u16>,
    /// Ritmo de cuadros: con salida continua se dibuja como mucho una vez por refresco del
    /// monitor (lo que llega entre medio se junta en el proximo cuadro); una tecla sola se
    /// dibuja enseguida porque el cuadro anterior ya quedo lejos.
    frame_timer: HANDLE,
    /// Es el repuesto oculto (spare.rs): el minuto que muestran su splash y su prompt.
    spare: Option<u64>,
    /// El atajo global configurado (solo en el repuesto y en la ventana que fue repuesto), si esta
    /// ventana lo tiene registrado y cuantas veces se probo sin poder.
    hotkey: Option<hotkey::Combo>,
    hotkey_held: bool,
    hotkey_tries: u32,
    /// Es un repuesto lanzado por otro (`--resident=next`): si el atajo esta ocupado no avisa.
    next_spare: bool,
    frame_pending: bool,
    /// Las constantes del ultimo cuadro: con `cells` y `quads` alcanzan para volver a presentarlo
    /// sin armarlo (el repuesto al mostrarse, ver `show_frame`).
    last_consts: Option<Consts>,
    last_frame: Instant,
    interval: Duration,
    /// Moviendo o cambiando el tamano: Windows corre su propio bucle y el timer no se atiende.
    in_modal: bool,
}

/// Duracion de un refresco del monitor de la ventana, segun su modo de video; 60 Hz si no se puede
/// saber. No se usa la frecuencia que informa DWM: en una de las mediciones informaba 32 Hz con un
/// monitor mas rapido y cada cuadro esperaba hasta 31 ms (docs/etherm-perf.md). Por escritorio
/// remoto las dos dicen lo mismo (32 Hz).
fn refresh_interval(hwnd: HWND) -> Duration {
    use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromWindow, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY};
    let hz = unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFOEXW { monitorInfo: MONITORINFO { cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32, ..Default::default() }, ..Default::default() };
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = GetMonitorInfoW(mon, &mut mi.monitorInfo).as_bool() && EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool();
        if ok && dm.dmDisplayFrequency >= 24 {
            dm.dmDisplayFrequency as f64
        } else {
            60.0
        }
    };
    Duration::from_secs_f64(1.0 / hz)
}

fn mods() -> input::Mods {
    unsafe {
        input::Mods {
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

fn altgr() -> bool {
    unsafe { GetKeyState(VK_RMENU.0 as i32) < 0 && GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

fn url_regex() -> &'static regex::Regex {
    static R: OnceLock<regex::Regex> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r#"(?i)\b(?:https?|ftp|file)://[^\s"'<>`]+"#).unwrap())
}

fn scaled(style: &Style, zoom: i32) -> Style {
    let mut s = style.clone();
    s.size_pt = (style.size_pt + zoom as f32 * 1.5).clamp(5.0, 72.0);
    s
}

impl App {
    fn metrics(&self) -> render::Metrics {
        self.renderer.metrics()
    }

    fn tab(&self) -> &Session {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Session {
        &mut self.tabs[self.active]
    }

    fn geom(&self) -> Geom {
        Geom { s: self.dpi as f32 / 96.0, w: self.renderer.width, h: self.renderer.height }
    }

    /// Salida nueva: se dibuja ahora o en el proximo refresco. Si ConPTY esta a mitad de un cuadro
    /// suyo (ver `pty::paint_edge`), se espera el resto, hasta `PAINT_WAIT`: el pedazo que lo
    /// cierra llega en unos ms y se dibuja apenas llega.
    fn request_frame(&mut self) {
        if self.in_modal {
            self.render();
            return;
        }
        let since = self.last_frame.elapsed();
        let began = self.tab().pty.painting.load(Ordering::Acquire);
        let open = (began != 0).then(|| Duration::from_micros((pty::now_us() - began).max(0) as u64)).filter(|d| *d < PAINT_WAIT);
        if since >= self.interval && open.is_none() {
            self.render();
        } else if !self.frame_pending {
            self.frame_pending = true;
            let wait = match open {
                Some(d) if since >= self.interval => PAINT_WAIT - d,
                _ => self.interval.saturating_sub(since),
            };
            // En unidades de 100 ns, negativo = relativo a ahora.
            let due = -((wait.as_nanos() / 100) as i64).max(1);
            unsafe {
                let _ = SetWaitableTimer(self.frame_timer, &due, 0, None, None, false);
            }
        }
    }

    fn render(&mut self) {
        let t0 = Instant::now();
        self.last_frame = t0;
        self.frame_pending = false;
        if unsafe { IsIconic(self.hwnd) }.as_bool() {
            return;
        }
        let pal = self.style.palette.clone();
        let (history, offset) = {
            let t = &mut self.tabs[self.active];
            let mut emu = t.emu.lock().unwrap();
            emu.tick();
            trace::mark_once("build-start");
            view::build(&mut emu, &mut self.renderer, &mut t.v, &pal, &mut self.cells);
            trace::frame_built();
            if self.renderer.atlas_full {
                // Mas glifos distintos de los que entran: se vacia el atlas y se arma de nuevo.
                self.renderer.clear_glyphs();
                view::build(&mut emu, &mut self.renderer, &mut t.v, &pal, &mut self.cells);
            }
            (emu.term.grid().history_size(), emu.term.grid().display_offset())
        };
        self.after_output();

        let m = self.metrics();
        let now = Instant::now();
        let flash = match self.flash_until {
            Some(t) if t > now => 0.12,
            _ => 0.0,
        };
        let consts = Consts {
            cell: [m.cell_w, m.cell_h],
            origin: [self.grid[0], self.grid[1]],
            grid: [self.cols as u32, self.rows as u32],
            atlas_cols: self.renderer.atlas_cols(),
            bg: pal.bg,
            img_cell: [emu::IMAGE_CELL.0, emu::IMAGE_CELL.1],
            underline: [m.underline_pos, m.underline_thick],
            cursor: pal.cursor,
            scroll_color: pal.dim,
            flash,
            scroll: [0.0; 4],
            ..Default::default()
        };

        // Barra de titulo, pestañas y panel.
        let g = self.geom();
        let colors = chrome::Colors::new(&pal);
        let maximized = unsafe { IsZoomed(self.hwnd) }.as_bool();
        let tabs: Vec<chrome::Tab> = self.tabs.iter().map(|t| chrome::Tab { label: &t.label, alive: t.exited.is_none() }).collect();
        self.chrome.build(&mut self.renderer, &colors, g, &tabs, self.active, maximized, &mut self.quads);

        // Barra de desplazamiento, adentro del panel; antes, las marcas de prompt (marks.rs).
        let show_bar = offset > 0 || self.tab().scrollbar_until.is_some_and(|t| t > now);
        self.mark_quads(show_bar, history);
        if show_bar && history > 0 {
            let top0 = self.grid[1] as f32;
            let h = (self.rows as u32 * m.cell_h) as f32;
            let total = (history + self.rows) as f32;
            let len = (self.rows as f32 / total * h).max(24.0);
            let top = ((history - offset) as f32 / total * h).min(h - len) + top0;
            let w = (4.0 * self.dpi as f32 / 96.0).round();
            let x = g.panel()[2] - (self.dpi as f32 / 96.0).floor().max(1.0) - w - 2.0;
            let fill = (140 << 24) | pal.dim;
            self.quads.push(Quad { rect: [x, top, x + w, top + len], fill, radius: w / 2.0, ..Default::default() });
        }

        self.last_consts = Some(consts);
        let drawn = self.renderer.draw(&self.cells, &consts, &self.quads);
        if drawn.is_ok() {
            trace::frame_presented();
        }
        if let Err(e) = drawn {
            // La GPU se reinicio (driver actualizado, escritorio remoto): renderer nuevo.
            if let Ok(r) = Renderer::new(self.hwnd, &scaled(&self.style, self.zoom), self.dpi) {
                self.renderer = r;
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(self.hwnd, &mut rc);
                }
                let _ = self.renderer.resize((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);
            } else {
                eprintln!("render: {e}");
            }
        }
        self.hud.frames += 1;
        self.hud.frame_time += t0.elapsed();
    }

    /// Titulo, campana y portapapeles que dejo el parser (de la pestaña activa).
    fn after_output(&mut self) {
        let t = &self.tabs[self.active];
        if t.shared.title_dirty.swap(false, Ordering::AcqRel) {
            let title = t.shared.title.lock().unwrap().clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Etherm".into());
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &HSTRING::from(title));
            }
        }
        if t.shared.bell.swap(false, Ordering::AcqRel) {
            self.flash_until = Some(Instant::now() + Duration::from_millis(120));
            unsafe {
                if !self.focused {
                    let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: self.hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                    let _ = FlashWindowEx(&info);
                }
                let _ = SetTimer(Some(self.hwnd), 3, 130, None);
            }
        }
        if let Some(text) = t.shared.clipboard.lock().unwrap().take() {
            os::copy(self.hwnd, &text);
        }
    }

    /// Salida de una pestaña: la activa se dibuja; las de atras solo se atienden.
    fn on_wake(&mut self, id: usize) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        self.tabs[i].wake.store(false, Ordering::Release);
        if i == self.active {
            self.request_frame();
            return;
        }
        let t = &self.tabs[i];
        // La campana de una pestaña de atras no destella la ventana.
        t.shared.bell.store(false, Ordering::Release);
        if let Some(text) = t.shared.clipboard.lock().unwrap().take() {
            os::copy(self.hwnd, &text);
        }
    }

    fn on_size(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
        if self.renderer.resize(w, h).is_err() {
            return;
        }
        self.fit_grid();
        self.render();
    }

    /// Columnas y filas que entran en el panel; si cambian, las grillas y las ConPTY de todas las
    /// pestañas tambien.
    fn fit_grid(&mut self) {
        let m = self.metrics();
        self.grid = self.geom().grid();
        let cols = ((self.grid[2] - self.grid[0]) / m.cell_w).max(2) as usize;
        let rows = ((self.grid[3] - self.grid[1]) / m.cell_h).max(1) as usize;
        for t in &self.tabs {
            let mut size = t.shared.size.lock().unwrap();
            size.num_cols = cols as u16;
            size.num_lines = rows as u16;
            size.cell_width = m.cell_w as u16;
            size.cell_height = m.cell_h as u16;
        }
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        for t in &self.tabs {
            t.emu.lock().unwrap().term.resize(Size { cols, rows });
            t.pty.resize(cols as u16, rows as u16);
        }
    }

    fn set_font(&mut self) {
        let s = scaled(&self.style, self.zoom);
        if self.renderer.set_font(&s, self.dpi).is_ok() {
            self.fit_grid();
            self.render();
        }
    }

    /// `theme` cambio la paleta o el tema: se recarga como Windows Terminal.
    fn reload_style(&mut self) {
        let s = config::load();
        if s == self.base {
            return;
        }
        let font_changed = s.fonts != self.base.fonts || s.size_pt != self.base.size_pt || s.aliased != self.base.aliased || s.xterm != self.base.xterm;
        self.base = s.clone();
        self.style = s;
        for t in &self.tabs {
            *t.shared.palette.lock().unwrap() = self.style.palette.clone();
        }
        let p = &self.style.palette;
        os::caption(self.hwnd, p.bg, p.fg, p.light);
        os::dark_menus(!p.light);
        if font_changed {
            self.set_font();
        } else {
            self.render();
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        let t = self.tab();
        if t.exited.is_some() {
            return;
        }
        t.pty.write(bytes);
        let mut emu = t.emu.lock().unwrap();
        if emu.term.grid().display_offset() != 0 {
            emu.term.scroll_display(Scroll::Bottom);
        }
        emu.term.selection = None;
        drop(emu);
        self.restart_blink();
    }

    fn restart_blink(&mut self) {
        self.tab_mut().v.cursor_on = true;
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_BLINK, BLINK_MS, None);
        }
    }

    fn copy(&mut self) -> bool {
        let text = {
            let mut emu = self.tab().emu.lock().unwrap();
            let t = emu.term.selection_to_string();
            emu.term.selection = None;
            t
        };
        match text {
            Some(t) if !t.is_empty() => {
                // Sin las celdas de imagen (caracteres privados).
                let t: String = t.chars().filter(|c| !(emu::IMAGE_BASE..emu::IMAGE_BASE + 0x10000).contains(&(*c as u32))).collect();
                os::copy(self.hwnd, &t);
                self.render();
                true
            }
            _ => false,
        }
    }

    fn has_selection(&self) -> bool {
        self.tab().emu.lock().unwrap().term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    fn paste(&mut self) {
        let Some(text) = os::paste(self.hwnd) else { return };
        if let Some(s) = self.tab_mut().v.search.as_mut() {
            s.query.push_str(text.lines().next().unwrap_or(""));
            self.search_update();
            return;
        }
        let bracketed = self.tab().emu.lock().unwrap().term.mode().contains(TermMode::BRACKETED_PASTE);
        self.write(&input::paste(&text, bracketed));
    }

    fn new_window(&self) {
        let Ok(exe) = std::env::current_exe() else { return };
        let mut cmd = std::process::Command::new(exe);
        cmd.args(&self.args);
        if let Some(cwd) = self.tab().cwd() {
            cmd.arg("--cwd").arg(cwd);
        }
        let _ = cmd.spawn();
    }

    // --- Pestañas ---

    fn view_state(&self, shell: &pty::Shell) -> ViewState {
        ViewState {
            focused: self.focused,
            cursor_on: true,
            link: None,
            search: None,
            highlighter: Some(highlight::Highlighter::new(profile(shell))),
            hud: None,
            message: None,
        }
    }

    /// Pestaña nueva a la derecha de la activa, con `shell` (la de la linea de comandos si no se
    /// dice) en la carpeta de la activa.
    fn new_tab(&mut self, shell: Option<pty::Shell>) {
        let shell = shell.unwrap_or_else(|| self.shell.clone());
        let cwd = self.tabs.get(self.active).and_then(|t| t.cwd()).map(PathBuf::from);
        let v = self.view_state(&shell);
        self.next_id += 1;
        match Session::spawn(self.next_id, shell, cwd.as_deref(), self.cols, self.rows, self.style.palette.clone(), v, Target::new(self.hwnd), WM_WAKE, WM_EXIT, None) {
            Ok(t) => {
                let m = self.metrics();
                *t.shared.size.lock().unwrap() = alacritty_terminal::event::WindowSize { num_lines: self.rows as u16, num_cols: self.cols as u16, cell_width: m.cell_w as u16, cell_height: m.cell_h as u16 };
                let at = (self.active + 1).min(self.tabs.len());
                self.tabs.insert(at, t);
                self.activate(at);
            }
            Err(e) => os::error(&e),
        }
    }

    fn activate(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let hud = self.tabs.get(self.active).and_then(|t| t.v.hud.clone());
        if i != self.active {
            if let Some(old) = self.tabs.get_mut(self.active) {
                old.v.link = None;
                old.v.hud = None;
                if old.emu.lock().unwrap().term.mode().contains(TermMode::FOCUS_IN_OUT) {
                    old.pty.write(b"\x1b[O");
                }
            }
        }
        let changed = i != self.active;
        self.active = i;
        self.mouse.down = false;
        self.mouse.reported = None;
        let focused = self.focused;
        let t = self.tab_mut();
        t.v.focused = focused;
        t.v.cursor_on = true;
        t.v.hud = hud;
        // El titulo de la ventana es el de la pestaña que se ve.
        t.shared.title_dirty.store(true, Ordering::Release);
        if changed && focused && t.emu.lock().unwrap().term.mode().contains(TermMode::FOCUS_IN_OUT) {
            t.pty.write(b"\x1b[I");
        }
        if self.hud.on {
            self.hud.bytes = self.tab().pty.received.load(Ordering::Relaxed);
        }
        self.restart_blink();
        self.render();
    }

    /// Cierra la pestaña `i` (y su shell); la ultima cierra la ventana.
    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let t = self.tabs.remove(i);
        t.pty.close();
        if self.tabs.is_empty() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            return;
        }
        // Como un navegador: queda la de la derecha (o la nueva ultima).
        let next = if i < self.active || self.active >= self.tabs.len() { self.active.saturating_sub(1) } else { self.active };
        self.active = usize::MAX;
        self.activate(next.min(self.tabs.len() - 1));
    }

    fn cycle(&mut self, back: bool) {
        let n = self.tabs.len();
        self.activate(if back { (self.active + n - 1) % n } else { (self.active + 1) % n });
    }

    /// Lo que hace un clic en la barra (al soltar, sobre lo mismo que se apreto).
    fn chrome_action(&mut self, hit: Hit) {
        let cmd = |c: u32| unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(c as usize), LPARAM(0));
        };
        match hit {
            Hit::Menu => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_SHOW_MENU, WPARAM(0), LPARAM(0));
            },
            Hit::Tab(i) => self.activate(i),
            Hit::TabClose(i) => self.close_tab(i),
            Hit::NewTab => self.new_tab(None),
            Hit::Min => cmd(SC_MINIMIZE),
            Hit::Max => {
                if unsafe { IsZoomed(self.hwnd) }.as_bool() {
                    cmd(SC_RESTORE)
                } else {
                    cmd(SC_MAXIMIZE)
                }
            }
            Hit::Close => unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
        }
    }

    /// Lo eligido en el menu del boton de la izquierda.
    fn menu_command(&mut self, id: usize) {
        let pick = |name: &str| pty::resolve(&[name.to_string()]);
        let shell = match id {
            MENU_NEW_TAB => {
                self.new_tab(None);
                return;
            }
            MENU_NEW_WINDOW => {
                self.new_window();
                return;
            }
            MENU_PWSH => pick("pwsh"),
            MENU_POWERSHELL => pick("powershell"),
            MENU_BASH => pick("bash"),
            MENU_WSL => pick("wsl"),
            MENU_CMD => pick("cmd"),
            _ => return,
        };
        match shell {
            Ok(s) => self.new_tab(Some(s)),
            Err(e) => os::error(&e),
        }
    }

    /// Hover de la barra: si cambio lo que esta bajo el mouse, se dibuja de nuevo.
    fn set_hover(&mut self, h: Option<Hit>) {
        if self.chrome.hover != h {
            self.chrome.hover = h;
            self.render();
        }
    }

    fn in_bar(&self, y: i32) -> bool {
        y < self.geom().bar_height() as i32
    }

    // --- Busqueda ---

    fn search_open(&mut self) {
        let t = self.tab_mut();
        if t.v.search.is_none() {
            t.v.search = Some(Search { query: String::new(), regex: None, current: None, found: true });
        }
        self.render();
    }

    fn search_close(&mut self) {
        self.tab_mut().v.search = None;
        self.render();
    }

    /// Texto nuevo: se busca desde abajo (lo mas reciente) hacia arriba.
    fn search_update(&mut self) {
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

    fn search_next(&mut self, older: bool) {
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

    // --- Teclado ---

    /// Teclas de las pestañas (valen aunque la shell haya terminado o la busqueda este abierta).
    fn tab_key(&mut self, vk: u16, m: input::Mods) -> bool {
        if !m.ctrl || m.alt {
            return false;
        }
        match (vk, m.shift) {
            (0x54, true) => self.new_tab(None),                 // Ctrl Shift T
            (0x57, true) => self.close_tab(self.active),        // Ctrl Shift W
            (input::VK_TAB, back) => self.cycle(back),          // Ctrl Tab, Ctrl Shift Tab
            (0x31..=0x38, false) => self.activate((vk - 0x31) as usize),
            (0x39, false) => self.activate(self.tabs.len() - 1), // Ctrl 9: la ultima
            _ => return false,
        }
        true
    }

    /// WM_KEYDOWN / WM_SYSKEYDOWN. Si devuelve true, la tecla ya se atendio y no se traduce a
    /// caracter.
    fn on_key(&mut self, vk: u16) -> bool {
        let m = mods();
        if !altgr() && self.tab_key(vk, m) {
            return true;
        }
        if self.tab().exited.is_some() {
            if vk == input::VK_RETURN || vk == input::VK_ESCAPE {
                self.close_tab(self.active);
            }
            return true;
        }
        if self.tab().v.search.is_some() {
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
            return true;
        }
        if m.ctrl && !altgr() {
            let handled = match (vk, m.shift) {
                (0x43, true) => {
                    self.copy();
                    true
                }
                // Ctrl+C copia si hay algo seleccionado; si no, va a la shell (cortar el comando).
                (0x43, false) => self.has_selection() && self.copy(),
                (0x56, _) => {
                    self.paste();
                    true
                }
                (0x46, true) => {
                    self.search_open();
                    true
                }
                (0x4E, true) => {
                    self.new_window();
                    true
                }
                (0x48, true) => {
                    let p = profile(&self.tab().shell);
                    let t = self.tab_mut();
                    t.v.highlighter = match t.v.highlighter {
                        Some(_) => None,
                        None => Some(highlight::Highlighter::new(p)),
                    };
                    self.render();
                    true
                }
                (0x7B, true) => {
                    self.toggle_hud();
                    self.render();
                    true
                }
                // Zoom: Ctrl + / Ctrl - / Ctrl 0 (los del teclado numerico tambien).
                (0xBB | 0x6B, _) => {
                    self.zoom += 1;
                    self.set_font();
                    true
                }
                (0xBD | 0x6D, _) => {
                    self.zoom -= 1;
                    self.set_font();
                    true
                }
                (0x30 | 0x60, false) => {
                    self.zoom = 0;
                    self.set_font();
                    true
                }
                // Prompt anterior / siguiente (marcas OSC 133, ver marks.rs); sin marcas va a la shell.
                (input::VK_UP, false) => self.jump_prompt(true),
                (input::VK_DOWN, false) => self.jump_prompt(false),
                (input::VK_UP, true) => self.scroll(Scroll::Delta(1)),
                (input::VK_DOWN, true) => self.scroll(Scroll::Delta(-1)),
                (input::VK_HOME, true) => self.scroll(Scroll::Top),
                (input::VK_END, true) => self.scroll(Scroll::Bottom),
                _ => false,
            };
            if handled {
                return true;
            }
        }
        if m.shift && !m.ctrl && (vk == input::VK_PRIOR || vk == input::VK_NEXT) {
            let page = self.rows as i32 - 1;
            return self.scroll(Scroll::Delta(if vk == input::VK_PRIOR { page } else { -page }));
        }
        let app_cursor = self.tab().emu.lock().unwrap().term.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = input::key(vk, if altgr() { input::Mods::default() } else { m }, app_cursor) {
            self.write(&bytes);
            return true;
        }
        false
    }

    fn scroll(&mut self, s: Scroll) -> bool {
        let t = self.tab_mut();
        t.emu.lock().unwrap().term.scroll_display(s);
        t.scrollbar_until = Some(Instant::now() + Duration::from_millis(900));
        self.render();
        true
    }

    /// WM_CHAR / WM_SYSCHAR (con Alt).
    fn on_char(&mut self, unit: u16, alt: bool) {
        let ch = if (0xD800..0xDC00).contains(&unit) {
            self.high_surrogate = Some(unit);
            return;
        } else if (0xDC00..0xE000).contains(&unit) {
            let Some(hi) = self.high_surrogate.take() else { return };
            char::decode_utf16([hi, unit]).next().and_then(|r| r.ok())
        } else {
            char::from_u32(unit as u32)
        };
        let Some(ch) = ch else { return };
        if self.tab().exited.is_some() {
            return;
        }
        if let Some(s) = self.tab_mut().v.search.as_mut() {
            if !ch.is_control() {
                s.query.push(ch);
                self.search_update();
            }
            return;
        }
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        if alt {
            let mut v = vec![0x1b];
            v.extend_from_slice(s.as_bytes());
            self.write(&v);
        } else {
            let b = s.as_bytes().to_vec();
            self.write(&b);
        }
    }

    // --- Mouse ---

    fn cell_at(&self, x: i32, y: i32) -> (usize, usize, Side) {
        let m = self.metrics();
        let x = (x - self.grid[0] as i32).max(0) as u32;
        let y = (y - self.grid[1] as i32).max(0) as u32;
        let col = ((x / m.cell_w) as usize).min(self.cols - 1);
        let row = ((y / m.cell_h) as usize).min(self.rows - 1);
        let side = if x % m.cell_w < m.cell_w / 2 { Side::Left } else { Side::Right };
        (col, row, side)
    }

    fn reporting(&self) -> Option<TermMode> {
        let mode = *self.tab().emu.lock().unwrap().term.mode();
        (mode.intersects(TermMode::MOUSE_MODE) && !mods().shift).then_some(mode)
    }

    fn report(&mut self, button: u8, col: usize, row: usize, press: bool, motion: bool, mode: TermMode) {
        let b = input::mouse(button, col, row, press, motion, mods(), mode.contains(TermMode::SGR_MOUSE));
        self.tab().pty.write(&b);
    }

    /// Botones sobre la barra: se actua al soltar sobre lo mismo; la pestaña se elige al apretar
    /// y el boton del medio la cierra.
    fn on_bar_button(&mut self, button: u8, down: bool, x: i32, y: i32) {
        let hit = self.chrome.hit(x, y);
        match (button, down, hit) {
            (0, true, Some(Hit::Tab(i))) => {
                self.chrome.pressed = None;
                self.activate(i);
                self.tab_drag_start(i);
            }
            (0, true, h) => self.chrome.pressed = h,
            (0, false, Some(h)) if self.chrome.pressed == Some(h) => {
                self.chrome.pressed = None;
                self.chrome_action(h);
            }
            (0, false, _) => self.chrome.pressed = None,
            (1, false, Some(Hit::Tab(i) | Hit::TabClose(i))) => self.close_tab(i),
            _ => {}
        }
    }

    fn on_button(&mut self, button: u8, down: bool, x: i32, y: i32) {
        // Se solto una pestaña que se estaba arrastrando (tabdrag.rs), donde sea.
        if button == 0 && !down && self.tab_drag_end() {
            self.render();
            return;
        }
        // En la barra, salvo que se este soltando algo que empezo en la terminal.
        let from_grid = !down && (self.mouse.down || self.mouse.reported.is_some());
        if self.in_bar(y) && !from_grid {
            self.on_bar_button(button, down, x, y);
            return;
        }
        let (col, row, side) = self.cell_at(x, y);
        if let Some(mode) = self.reporting() {
            if down {
                self.mouse.reported = Some(button);
                unsafe {
                    SetCapture(self.hwnd);
                }
            } else {
                self.mouse.reported = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            self.report(button, col, row, down, false, mode);
            return;
        }
        match (button, down) {
            // Clic en la marca de un prompt (en el margen): selecciona la salida de ese comando.
            (0, true) if self.mark_click(x, y) => {}
            (0, true) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.mouse.down = true;
                if mods().ctrl {
                    if let Some(l) = self.tab().v.link.clone() {
                        os::open(&l.url);
                        self.mouse.down = false;
                        return;
                    }
                }
                let now = Instant::now();
                let dbl = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
                let same = self.mouse.last_click.is_some_and(|t| now - t < dbl) && self.mouse.last_cell == (col, row);
                self.mouse.clicks = if same { self.mouse.clicks % 3 + 1 } else { 1 };
                self.mouse.last_click = Some(now);
                self.mouse.last_cell = (col, row);
                let mut emu = self.tab().emu.lock().unwrap();
                let point = Point::new(Line(row as i32 - emu.term.grid().display_offset() as i32), Column(col));
                if mods().shift && self.mouse.clicks == 1 {
                    if let Some(sel) = emu.term.selection.as_mut() {
                        sel.update(point, side);
                        drop(emu);
                        self.render();
                        return;
                    }
                }
                let ty = match self.mouse.clicks {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                emu.term.selection = Some(Selection::new(ty, point, side));
                drop(emu);
                self.render();
            }
            (0, false) => {
                self.mouse.down = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                let mut emu = self.tab().emu.lock().unwrap();
                if emu.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                    emu.term.selection = None;
                }
                drop(emu);
                self.render();
            }
            // Derecho como en Windows Terminal: copia si hay seleccion, si no pega.
            (2, true) => {
                if !(self.has_selection() && self.copy()) {
                    self.paste();
                }
            }
            _ => {}
        }
    }

    fn on_move(&mut self, x: i32, y: i32) {
        self.mouse.pos = (x, y);
        if self.tab_drag_move(x) {
            return;
        }
        // En las pruebas el mouse es de mentira (mensajes): Windows avisaria enseguida que se fue.
        if !test_mode() {
            unsafe {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut tme);
            }
        }
        let dragging = self.mouse.down || self.mouse.reported.is_some();
        if self.in_bar(y) && !dragging {
            let h = self.chrome.hit(x, y);
            if self.tab().v.link.is_some() {
                self.tab_mut().v.link = None;
                self.chrome.hover = h;
                self.render();
            } else {
                self.set_hover(h);
            }
            return;
        }
        self.set_hover(None);
        let (col, row, side) = self.cell_at(x, y);
        if let Some(mode) = self.reporting() {
            let motion = mode.contains(TermMode::MOUSE_MOTION) || (mode.contains(TermMode::MOUSE_DRAG) && self.mouse.reported.is_some());
            if motion && (col, row) != self.mouse.last_cell {
                self.mouse.last_cell = (col, row);
                let b = self.mouse.reported.unwrap_or(3);
                self.report(b, col, row, true, true, mode);
            }
            return;
        }
        if self.mouse.down {
            let m = self.metrics();
            let emu_ref = self.tab().emu.clone();
            // Arrastrar fuera de la grilla desplaza.
            if y < self.grid[1] as i32 {
                emu_ref.lock().unwrap().term.scroll_display(Scroll::Delta(1));
            } else if y >= (self.grid[1] + self.rows as u32 * m.cell_h) as i32 {
                emu_ref.lock().unwrap().term.scroll_display(Scroll::Delta(-1));
            }
            let mut emu = emu_ref.lock().unwrap();
            let point = Point::new(Line(row as i32 - emu.term.grid().display_offset() as i32), Column(col));
            if let Some(sel) = emu.term.selection.as_mut() {
                sel.update(point, side);
            }
            drop(emu);
            self.render();
            return;
        }
        let link = self.link_at(col, row);
        if link != self.tab().v.link {
            self.tab_mut().v.link = link;
            self.render();
        }
    }

    /// Enlace bajo la celda: uno de OSC 8 o una URL escrita en el texto.
    fn link_at(&self, col: usize, row: usize) -> Option<Link> {
        let emu = self.tab().emu.lock().unwrap();
        let line = Line(row as i32 - emu.term.grid().display_offset() as i32);
        let r = &emu.term.grid()[line];
        if let Some(h) = r[Column(col)].hyperlink() {
            let same = |c: usize| r[Column(c)].hyperlink().is_some_and(|o| o == h);
            let mut from = col;
            while from > 0 && same(from - 1) {
                from -= 1;
            }
            let mut to = col;
            while to + 1 < self.cols && same(to + 1) {
                to += 1;
            }
            return Some(Link { row, from, to, url: h.uri().to_string() });
        }
        let mut text = String::new();
        let mut starts = Vec::with_capacity(self.cols);
        for c in 0..self.cols {
            starts.push(text.len());
            let cell = &r[Column(c)];
            if !cell.flags.contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER) {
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

    fn on_wheel(&mut self, delta: i32, x: i32, y: i32) {
        let m = mods();
        if m.ctrl {
            self.zoom += delta.signum();
            self.set_font();
            return;
        }
        if self.in_bar(y) {
            return;
        }
        self.mouse.wheel += delta;
        let notches = self.mouse.wheel / 40; // 120 = una muesca = 3 lineas
        if notches == 0 {
            return;
        }
        self.mouse.wheel -= notches * 40;
        let (col, row, _) = self.cell_at(x, y);
        if let Some(mode) = self.reporting() {
            for _ in 0..notches.unsigned_abs().div_ceil(3) {
                self.report(if notches > 0 { 64 } else { 65 }, col, row, true, false, mode);
            }
            return;
        }
        let mode = *self.tab().emu.lock().unwrap().term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) && !m.shift {
            let seq: &[u8] = match (notches > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let bytes = seq.repeat(notches.unsigned_abs() as usize);
            self.tab().pty.write(&bytes);
            return;
        }
        self.scroll(Scroll::Delta(notches));
    }

    // --- Timers ---

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_SPARE => {
                if self.spare.is_some_and(|m| m != spare_minute()) {
                    self.refresh_spare();
                }
                spare_timer(self.hwnd);
            }
            TIMER_HOTKEY => self.take_hotkey(),
            TIMER_BLINK => {
                // El repuesto oculto no parpadea (se muestra con el cursor prendido).
                if self.focused && self.spare.is_none() {
                    let t = self.tab_mut();
                    t.v.cursor_on = !t.v.cursor_on;
                    self.render();
                }
            }
            TIMER_TICK => {
                // Si avisaron durante un movimiento o cambio de tamaño (WM_GPU_READY lo deja).
                self.try_gpu();
                let mut dirty = self.tab().emu.lock().unwrap().tick();
                // Las pestañas siguen la carpeta de su shell.
                for t in &mut self.tabs {
                    dirty |= t.update_label();
                }
                if dirty {
                    self.render();
                }
                let st = config::stamp();
                if st != self.stamp {
                    self.stamp = st;
                    self.reload_style();
                }
                if self.hud.on {
                    self.update_hud();
                }
                if self.tab().scrollbar_until.is_some_and(|t| t <= Instant::now()) {
                    self.tab_mut().scrollbar_until = None;
                    self.render();
                }
            }
            3 => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), 3);
                }
                self.render();
            }
            _ => {}
        }
    }

    /// De WARP a la placa de video (ver `run`): mismo cuadro, otro dispositivo. Si no se puede, se
    /// sigue con WARP.
    fn try_gpu(&mut self) {
        if self.renderer.warp && !self.in_modal {
            let ready = GPU.lock().unwrap().take();
            if let Some(p) = ready {
                self.switch_gpu(p);
            }
        }
    }

    fn switch_gpu(&mut self, p: render::Prepared) {
        trace::mark("gpu-switch");
        if self.renderer.adopt(p, self.hwnd).is_err() {
            return;
        }
        // Preparado con el estilo y la escala del arranque: los de ahora (zoom, otro monitor, tema).
        let _ = self.renderer.set_font(&scaled(&self.style, self.zoom), self.dpi);
        self.render();
        trace::mark("gpu-switched");
    }

    fn toggle_hud(&mut self) {
        self.hud.on = !self.hud.on;
        self.hud.since = Some(Instant::now());
        self.hud.frames = 0;
        self.hud.frame_time = Duration::ZERO;
        self.hud.bytes = self.tab().pty.received.load(Ordering::Relaxed);
        let on = self.hud.on;
        self.tab_mut().v.hud = on.then(|| "measuring...".to_string());
    }

    fn update_hud(&mut self) {
        let Some(since) = self.hud.since else { return };
        let secs = since.elapsed().as_secs_f64();
        if secs < 1.0 {
            return;
        }
        let bytes = self.tab().pty.received.load(Ordering::Relaxed);
        let mbps = bytes.saturating_sub(self.hud.bytes) as f64 / secs / 1_000_000.0;
        let frames = self.hud.frames.max(1);
        let ms = self.hud.frame_time.as_secs_f64() * 1000.0 / frames as f64;
        let m = self.metrics();
        self.hud.text = format!(
            "{:.0} fps  {:.2} ms/frame  {:.2} MB/s in  {} glyphs  {}x{}  {}x{} px",
            self.hud.frames as f64 / secs,
            ms,
            mbps,
            self.renderer.glyph_count(),
            self.cols,
            self.rows,
            m.cell_w,
            m.cell_h
        );
        let text = self.hud.text.clone();
        self.tab_mut().v.hud = Some(text);
        self.hud.frames = 0;
        self.hud.frame_time = Duration::ZERO;
        self.hud.bytes = bytes;
        self.hud.since = Some(Instant::now());
        self.render();
    }

    /// Este es el repuesto y alguien pidio una ventana por el pipe (un `etherm` sin argumentos).
    fn on_spare(&mut self) {
        let Some(req) = spare::take() else { return };
        if req.quit {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            return;
        }
        self.go(req.test, req.trace.as_deref(), "spare-go");
    }

    /// El atajo global. Si esta es el repuesto, se muestra. Si ya se mostro (y todavia tiene el
    /// atajo porque el repuesto siguiente esta arrancando), abre un `etherm` comun: ese usa el
    /// repuesto nuevo apenas este listo. Cada vez que se aprieta, una ventana nueva.
    fn on_hotkey(&mut self) {
        if self.spare.is_some() {
            // ETHERM_HOTKEY_TRACE: donde anota la traza el banco (examples/startbench.rs --hotkey).
            let trace = std::env::var_os("ETHERM_HOTKEY_TRACE");
            self.go(test_mode(), trace.as_deref(), "hotkey");
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        unsafe {
            // Este hilo recibio la tecla y puede pasar al frente; el `etherm` nuevo tambien.
            if !test_mode() {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
            }
        }
        let _ = std::process::Command::new(exe).env_remove("ETHERM_STARTUP_TRACE").spawn();
    }

    /// El repuesto se muestra: con el splash al dia (el reloj y la carta), le pide a la shell que
    /// vuelva a dibujar el prompt (su hora) si cambio el minuto y lanza el repuesto siguiente.
    fn go(&mut self, test: bool, trace: Option<&std::ffi::OsStr>, mark: &str) {
        if let Some(path) = trace {
            trace::restart(path, &self.tab().emu.lock().unwrap().term);
        }
        trace::mark(mark);
        TEST.store(if test { 2 } else { 1 }, Ordering::Release);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_SPARE);
            let _ = KillTimer(Some(self.hwnd), TIMER_HOTKEY);
            show_spare(self.hwnd);
        }
        self.show_frame();
        // Oculto se dibujo como va a quedar (con foco salvo en modo prueba); si no, otra vez.
        let fg = unsafe { GetForegroundWindow() } == self.hwnd;
        if fg != self.focused {
            self.focused = fg;
            self.tab_mut().v.focused = fg;
            self.render();
        }
        // Normalmente ya esta al dia (el timer); si no (la maquina estuvo suspendida), ahora.
        if self.spare.take().is_some_and(|m| m != spare_minute()) {
            self.refresh_spare();
        }
        // El siguiente (esta ya dibujo su primer cuadro), cuando esta solto el pipe. El atajo lo
        // sigue teniendo esta ventana hasta que el nuevo lo pida (WM_GIVE_HOTKEY).
        std::thread::spawn(|| {
            spare::retire();
            // El siguiente arranca 400 ms despues: su proceso, su ConPTY y su pwsh compitiendo con
            // la primera tecla demoraban el eco (atajo + tecla: 20 -> 16 ms de mediana).
            std::thread::sleep(Duration::from_millis(400));
            spare::spawn_next();
        });
    }

    /// El primer cuadro del repuesto al mostrarse: el que ya armo oculto, sin volver a armarlo
    /// (`view::build` y la barra cuestan ~3 ms y la grilla no cambio). Si llego salida que todavia
    /// no se dibujo, uno nuevo.
    fn show_frame(&mut self) {
        let Some(consts) = self.last_consts.filter(|_| !self.frame_pending) else {
            self.render();
            return;
        };
        self.last_frame = Instant::now();
        trace::frame_built();
        if self.renderer.draw(&self.cells, &consts, &self.quads).is_ok() {
            trace::frame_presented();
        } else {
            self.render();
        }
    }

    /// El repuesto (ya listo) registra el atajo. Si lo tiene otro Etherm (la ventana que fue el
    /// repuesto anterior), se lo pide y vuelve a probar en un rato; si lo tiene otro programa,
    /// avisa una vez (solo el primer repuesto, el que se lanzo a mano o al iniciar Windows).
    fn take_hotkey(&mut self) {
        let Some(combo) = self.hotkey.filter(|_| self.spare.is_some() && !self.hotkey_held) else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HOTKEY);
            }
            return;
        };
        if hotkey::register(self.hwnd, combo) {
            self.hotkey_held = true;
            trace::mark("hotkey-registered");
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_HOTKEY);
            }
            return;
        }
        if self.hotkey_tries == 0 {
            ask_hotkey(self.hwnd);
        }
        self.hotkey_tries += 1;
        if self.hotkey_tries == 8 && !self.next_spare && !test_mode() {
            let msg = "Etherm is waiting in the background, but its shortcut is taken by another program.\n\nWrite another one (for example Ctrl+Alt+Y) in %USERPROFILE%\\.config\\etherm\\hotkey, then run etherm --resident=off and etherm --resident.".to_string();
            std::thread::spawn(move || os::error(&msg));
        }
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_HOTKEY, if self.hotkey_tries < 8 { 250 } else { 5000 }, None);
        }
    }

    /// Otro repuesto pide el atajo: si esta ventana lo tiene, lo suelta y se lo da.
    fn give_hotkey(&mut self, to: HWND) {
        if self.hotkey_held {
            hotkey::unregister(self.hwnd);
            self.hotkey_held = false;
        }
        unsafe {
            let _ = PostMessageW(Some(to), WM_TAKE_HOTKEY, WPARAM(0), LPARAM(0));
        }
    }

    /// Pone al dia el splash (reloj, barras, carta) y el prompt del repuesto.
    fn refresh_spare(&mut self) {
        if self.spare.is_some() {
            self.spare = Some(spare_minute());
        }
        let t = self.tab();
        if !splash::is_powershell(&t.shell.name) || t.exited.is_some() {
            return;
        }
        // PSReadLine vuelve a dibujar el prompt con esta tecla (Ctrl+Alt+Shift+F12, ver el
        // bloque etherm-perf del perfil); sin ese bloque la tecla no hace nada.
        t.pty.write(b"\x1b[24;8~");
        let (emu, id, shell, cwd) = (t.emu.clone(), t.id, t.shell.clone(), splash::start_dir(&t.shell, None));
        let (cols, rows) = (self.style.cols, self.style.rows);
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            if let Some(bytes) = splash::start(&shell, cwd.as_deref(), cols, rows).wait() {
                // En el mismo lugar, sin mover el cursor de la shell.
                let mut wrapped = b"\x1b7".to_vec();
                wrapped.extend_from_slice(&bytes);
                wrapped.extend_from_slice(b"\x1b8");
                emu.lock().unwrap().feed(&wrapped);
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_WAKE, WPARAM(id), LPARAM(0));
                }
            }
        });
    }

    /// Termino la shell de una pestaña: con codigo 0 se cierra la pestaña; con otro queda el
    /// aviso hasta Enter o Esc.
    fn on_exit(&mut self, id: usize, code: u32) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        if code == 0 {
            self.close_tab(i);
            return;
        }
        let t = &mut self.tabs[i];
        t.exited = Some(code);
        t.v.message = Some(if code == pty::SPAWN_FAILED {
            let e = pty::ERROR.lock().unwrap().clone().unwrap_or_default();
            format!("{e} Enter or Esc closes the tab.")
        } else {
            format!("{} exited with code {}. Enter or Esc closes the tab.", t.shell.name, code as i32)
        });
        self.render();
    }

    fn on_focus(&mut self, focused: bool) {
        self.focused = focused;
        let t = self.tab_mut();
        t.v.focused = focused;
        t.v.cursor_on = true;
        if t.emu.lock().unwrap().term.mode().contains(TermMode::FOCUS_IN_OUT) {
            t.pty.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
        if focused {
            self.restart_blink();
        }
        self.render();
    }

    fn on_dpi(&mut self, dpi: u32, suggested: &RECT) {
        self.dpi = dpi;
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, suggested.left, suggested.top, suggested.right - suggested.left, suggested.bottom - suggested.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.set_font();
        self.on_size();
    }
}

const MENU_NEW_TAB: usize = 1;
const MENU_PWSH: usize = 2;
const MENU_POWERSHELL: usize = 3;
const MENU_BASH: usize = 4;
const MENU_WSL: usize = 5;
const MENU_CMD: usize = 6;
const MENU_NEW_WINDOW: usize = 7;

/// El menu del boton de la izquierda, debajo del boton. Devuelve lo elegido (0: nada).
unsafe fn show_menu(hwnd: HWND, x: i32, y: i32) -> usize {
    let Ok(menu) = CreatePopupMenu() else { return 0 };
    let items: [(usize, &str); 9] = [
        (MENU_NEW_TAB, "New tab\tCtrl+Shift+T"),
        (0, ""),
        (MENU_PWSH, "PowerShell"),
        (MENU_POWERSHELL, "Windows PowerShell"),
        (MENU_BASH, "Git Bash"),
        (MENU_WSL, "WSL"),
        (MENU_CMD, "Command Prompt"),
        (0, ""),
        (MENU_NEW_WINDOW, "New window\tCtrl+Shift+N"),
    ];
    for (id, text) in items {
        if id == 0 {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        } else {
            let _ = AppendMenuW(menu, MF_STRING, id, &HSTRING::from(text));
        }
    }
    let mut p = POINT { x, y };
    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut p);
    let r = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
    let _ = DestroyMenu(menu);
    r.0 as usize
}

fn profile(shell: &pty::Shell) -> highlight::Profile {
    match shell.name.as_str() {
        "bash" | "wsl" => highlight::Profile::Linux,
        _ => highlight::Profile::Windows,
    }
}

fn lparam_xy(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xFFFF) as i16 as i32, ((l.0 >> 16) & 0xFFFF) as i16 as i32)
}

/// Grosor del borde de Windows (el que queda afuera de la pantalla al maximizar).
unsafe fn frame_size(dpi: u32) -> (i32, i32) {
    let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
    (GetSystemMetricsForDpi(SM_CXFRAME, dpi) + pad, GetSystemMetricsForDpi(SM_CYFRAME, dpi) + pad)
}

/// Que hay en un punto de la ventana (coordenadas de pantalla), para Windows: bordes para
/// cambiar el tamaño, la barra para moverla (doble clic maximiza) y el boton de maximizar
/// (Windows 11 muestra ahi las distribuciones de snap).
unsafe fn hit_test(hwnd: HWND, sx: i32, sy: i32) -> u32 {
    let mut p = POINT { x: sx, y: sy };
    let _ = ScreenToClient(hwnd, &mut p);
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let dpi = window_dpi(hwnd);
    let s = dpi as f32 / 96.0;
    if !IsZoomed(hwnd).as_bool() {
        let (fx, fy) = frame_size(dpi);
        let top = (4.0 * s).round() as i32;
        let (l, r, t, b) = (p.x < fx, p.x >= rc.right - fx, p.y < top, p.y >= rc.bottom - fy);
        // Las esquinas, un poco mas generosas.
        let (lc, rc2) = (p.x < fx * 2, p.x >= rc.right - fx * 2);
        let (tc, bc) = (p.y < fy, p.y >= rc.bottom - fy * 2);
        match () {
            _ if (t && lc) || (l && tc) => return HTTOPLEFT,
            _ if (t && rc2) || (r && tc) => return HTTOPRIGHT,
            _ if (b && lc) || (l && bc) => return HTBOTTOMLEFT,
            _ if (b && rc2) || (r && bc) => return HTBOTTOMRIGHT,
            _ if l => return HTLEFT,
            _ if r => return HTRIGHT,
            _ if t => return HTTOP,
            _ if b => return HTBOTTOM,
            _ => {}
        }
    }
    let bar = Geom { s, w: rc.right as u32, h: rc.bottom as u32 }.bar_height() as i32;
    if p.y >= bar {
        return HTCLIENT;
    }
    match with_app(|a| a.chrome.hit(p.x, p.y)) {
        Some(Some(Hit::Max)) => HTMAXBUTTON,
        Some(Some(_)) => HTCLIENT,
        _ => HTCAPTION,
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_WAKE => with_app(|a| a.on_wake(wp.0)),
        WM_ENTERSIZEMOVE => with_app(|a| a.in_modal = true),
        WM_EXITSIZEMOVE => with_app(|a| {
            a.in_modal = false;
            a.interval = refresh_interval(hwnd);
        }),
        WM_EXIT => with_app(|a| a.on_exit(lp.0 as usize, wp.0 as u32)),
        WM_RESIZE_LATER => with_app(|a| a.on_size()),
        WM_SPARE => with_app(|a| a.on_spare()),
        WM_HOTKEY if wp.0 == hotkey::ID as usize => with_app(|a| a.on_hotkey()),
        WM_GIVE_HOTKEY => with_app(|a| a.give_hotkey(HWND(wp.0 as *mut _))),
        WM_GPU_READY => with_app(|a| a.try_gpu()),
        WM_TAKE_HOTKEY => with_app(|a| a.take_hotkey()),
        WM_SHOW_MENU => {
            // Debajo del boton, alineado con su borde izquierdo.
            let at = with_app(|a| {
                let s = a.dpi as f32 / 96.0;
                ((6.0 * s).round() as i32, a.geom().bar_height() as i32)
            });
            if let Some((x, y)) = at {
                let id = unsafe { show_menu(hwnd, x, y) };
                with_app(|a| {
                    a.chrome.hover = None;
                    a.menu_command(id);
                    a.render();
                });
            }
            Some(())
        }
        // Sin marco: el area de cliente es toda la ventana. Maximizada, Windows la agranda el
        // grosor del borde de cada lado (queda fuera de la pantalla): se descuenta.
        WM_NCCALCSIZE => {
            if wp.0 != 0 && unsafe { IsZoomed(hwnd) }.as_bool() {
                let params = unsafe { &mut *(lp.0 as *mut NCCALCSIZE_PARAMS) };
                let (fx, fy) = unsafe { frame_size(window_dpi(hwnd)) };
                let r = &mut params.rgrc[0];
                r.left += fx;
                r.right -= fx;
                r.top += fy;
                r.bottom -= fy;
            }
            return LRESULT(0);
        }
        WM_NCHITTEST => {
            let (x, y) = lparam_xy(lp);
            return LRESULT(unsafe { hit_test(hwnd, x, y) } as isize);
        }
        // Que Windows no pinte su barra vieja al activar o desactivar la ventana.
        WM_NCACTIVATE => return unsafe { DefWindowProcW(hwnd, msg, wp, LPARAM(-1)) },
        // El boton de maximizar es de Windows (por las distribuciones de snap), pero lo dibuja
        // Etherm: se atienden sus mensajes aca para que Windows no pinte el suyo.
        WM_NCMOUSEMOVE => {
            let on_max = wp.0 as u32 == HTMAXBUTTON;
            with_app(|a| a.set_hover(on_max.then_some(Hit::Max)));
            if !test_mode() {
                unsafe {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            if on_max {
                return LRESULT(0);
            }
            None
        }
        WM_NCMOUSELEAVE | WM_MOUSELEAVE_ => with_app(|a| {
            a.chrome.pressed = None;
            a.set_hover(None);
        }),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTMAXBUTTON => with_app(|a| a.chrome.pressed = Some(Hit::Max)),
        WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => with_app(|a| {
            if a.chrome.pressed.take() == Some(Hit::Max) {
                a.chrome_action(Hit::Max);
            }
        }),
        WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => Some(()),
        WM_SIZE => {
            if with_app(|a| a.on_size()).is_none() {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_RESIZE_LATER, WPARAM(0), LPARAM(0));
                }
            }
            Some(())
        }
        WM_PAINT => {
            with_app(|a| a.render());
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            Some(())
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER => with_app(|a| a.on_timer(wp.0)),
        WM_CHAR => with_app(|a| a.on_char(wp.0 as u16, false)),
        WM_SYSCHAR => with_app(|a| a.on_char(wp.0 as u16, true)),
        // Alt solo no activa el menu de la ventana (se comeria la tecla siguiente); Alt+F4 si cierra.
        WM_SYSKEYDOWN | WM_SYSKEYUP if wp.0 as u16 != 0x73 => Some(()),
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            let (b, down) = match msg {
                WM_LBUTTONDOWN => (0, true),
                WM_LBUTTONUP => (0, false),
                WM_MBUTTONDOWN => (1, true),
                WM_MBUTTONUP => (1, false),
                WM_RBUTTONDOWN => (2, true),
                _ => (2, false),
            };
            with_app(|a| a.on_button(b, down, x, y))
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lp);
            with_app(|a| a.on_move(x, y))
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            let (sx, sy) = lparam_xy(lp);
            let mut p = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
            }
            with_app(|a| a.on_wheel(delta, p.x, p.y))
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(hwnd, &mut p);
            }
            // En la barra, la flecha; en la terminal, la I (o la mano sobre un enlace).
            let cursor = with_app(|a| if a.in_bar(p.y) { IDC_ARROW } else if a.tab().v.link.is_some() { IDC_HAND } else { IDC_IBEAM }).unwrap_or(IDC_IBEAM);
            unsafe {
                if let Ok(c) = LoadCursorW(None, cursor) {
                    SetCursor(Some(c));
                }
            }
            return LRESULT(1);
        }
        WM_SETFOCUS => with_app(|a| a.on_focus(true)),
        WM_KILLFOCUS => with_app(|a| a.on_focus(false)),
        WM_DPICHANGED => {
            let rc = unsafe { *(lp.0 as *const RECT) };
            with_app(|a| a.on_dpi((wp.0 & 0xFFFF) as u32, &rc))
        }
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: 360, y: 180 };
            Some(())
        }
        WM_CLOSE => {
            trace::mark("close");
            with_app(|a| {
                for t in &a.tabs {
                    t.pty.close();
                }
            });
            trace::mark("closed-ptys");
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            Some(())
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            Some(())
        }
        _ => None,
    };
    if handled.is_some() {
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
}

/// ETHERM_TEST=1: ventana de prueba, nunca toma el foco (ver `run`).
/// Minutos desde 1970 (lo que cambia el reloj del splash y del prompt).
fn spare_minute() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0)
}

/// El timer del repuesto, para apenas empezado el minuto que viene (250 ms: lo que puede quedar
/// viejo el reloj si se muestra justo en el cambio de minuto; al mostrarse tambien se revisa).
fn spare_timer(hwnd: HWND) {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() % 60_000).unwrap_or(0) as u32;
    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_SPARE, 60_250 - ms, None);
    }
}

/// Pide el atajo a las otras ventanas de Etherm de este usuario (la que lo tenga lo suelta).
fn ask_hotkey(me: HWND) {
    let mut prev: Option<HWND> = None;
    unsafe {
        while let Ok(h) = FindWindowExW(None, prev, w!("EthermWindow"), PCWSTR::null()) {
            if h.0.is_null() {
                break;
            }
            prev = Some(h);
            if h != me {
                let _ = PostMessageW(Some(h), WM_GIVE_HOTKEY, WPARAM(me.0 as usize), LPARAM(0));
            }
        }
    }
}

/// 0 = segun ETHERM_TEST, 1 = no, 2 = si (lo fija el pedido al repuesto).
static TEST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn test_mode() -> bool {
    match TEST.load(Ordering::Acquire) {
        0 => std::env::var_os("ETHERM_TEST").is_some_and(|v| v == "1"),
        t => t == 2,
    }
}

/// Muestra la ventana. ETHERM_TEST=1 (pruebas automaticas): aparece sin activarse y al fondo de
/// todo, asi no le saca el foco ni le tapa nada al usuario. Se captura con PrintWindow.
unsafe fn show_window(hwnd: HWND) {
    if test_mode() {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    } else {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    trace::mark("window-shown");
}

/// Muestra el repuesto: una sola llamada (ShowWindow + SetWindowPos costaban 2-4 ms). En modo
/// prueba sin activarse y al fondo; si no, arriba y al frente (el hilo que recibio el atajo o al
/// que el `etherm` que pidio le dio permiso puede pasar al frente).
unsafe fn show_spare(hwnd: HWND) {
    if test_mode() {
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    } else {
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hwnd);
    }
    trace::mark("window-shown");
}

/// Puntos por pulgada de la ventana. En modo prueba, `ETHERM_DPI` los fija (120 = 125 %), para
/// comparar capturas con las de otra pantalla.
unsafe fn window_dpi(hwnd: HWND) -> u32 {
    if let Some(d) = test_mode().then(|| std::env::var("ETHERM_DPI").ok()).flatten().and_then(|v| v.parse::<u32>().ok()) {
        return d.max(96);
    }
    GetDpiForWindow(hwnd).max(96)
}

fn main() {
    trace::mark("main");
    if let Err(e) = run() {
        // En modo prueba, sin cuadro de dialogo (se activaria).
        if test_mode() {
            eprintln!("{e}");
        } else {
            os::error(&e);
        }
    }
    // Los hilos de la consola pueden estar bloqueados leyendo: se sale sin esperarlos. Y sin
    // ExitProcess: alguna DLL se quedaba esperando al descargarse y el proceso quedaba colgado para
    // siempre, sin ventana y sin poder matarlo (con el exe bloqueado). No hay nada que guardar.
    trace::mark("exit");
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
    }
    std::process::exit(0);
}

fn run() -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    // Etherm tampoco: en bateria Windows le baja la velocidad a lo que no esta en primer plano.
    pty::full_speed(std::process::id());
    // etherm [shell] [--cwd carpeta]
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut cwd: Option<PathBuf> = None;
    if let Some(i) = args.iter().position(|a| a == "--cwd") {
        if i + 1 < args.len() {
            cwd = Some(PathBuf::from(args.remove(i + 1)));
        }
        args.remove(i);
    }
    // --hud: arranca con el panel de rendimiento (Ctrl+Shift+F12 lo prende y apaga).
    let hud = args.iter().position(|a| a == "--hud").map(|i| args.remove(i)).is_some();
    // --autostart=on / off: el repuesto al iniciar Windows (hotkey.rs); no hace nada mas.
    if let Some(on) = args.iter().find_map(|a| a.strip_prefix("--autostart=")) {
        return match on {
            "on" => hotkey::set_autostart(true),
            "off" => hotkey::set_autostart(false),
            _ => Err("Use --autostart=on or --autostart=off.".into()),
        };
    }
    // --resident: queda un Etherm de repuesto oculto (spare.rs); --resident=off cierra el que haya.
    // --resident=next: lo lanzo el repuesto anterior al mostrarse (spare::spawn_next).
    let next_spare = args.iter().position(|a| a == "--resident=next").map(|i| args.remove(i)).is_some();
    let resident = args.iter().position(|a| a == "--resident").map(|i| args.remove(i)).is_some() || next_spare;
    if let Some(i) = args.iter().position(|a| a == "--resident=off") {
        spare::hand_off(&spare::Request { quit: true, test: test_mode(), ..Default::default() });
        args.remove(i);
        if args.is_empty() {
            return Ok(());
        }
    }
    if resident {
        if !spare::serve(WM_SPARE, test_mode()) {
            return Ok(()); // ya hay uno
        }
    } else if args.is_empty() && cwd.is_none() && !hud && std::env::var_os("ETHERM_NO_SPARE").is_none() {
        let req = spare::Request { test: test_mode(), trace: std::env::var_os("ETHERM_STARTUP_TRACE"), quit: false };
        if spare::hand_off(&req) {
            trace::mark("handed-off");
            return Ok(());
        }
    }
    let shell = pty::resolve(&args)?;
    let style = config::load();
    trace::mark("config");
    let (cols, rows) = (style.cols as usize, style.rows as usize);

    // El arranque en paralelo (docs/etherm-perf.md): lo mas lento es la shell (PowerShell tarda
    // en tener prompt) y despues Direct3D, asi que van primero y en otros hilos; la ventana se
    // crea mientras tanto y el primer cuadro sale apenas esta el renderer.
    // 1. Splash de athanor en otro hilo (ver splash.rs); la shell lo espera para abrir debajo.
    let cwd = splash::start_dir(&shell, cwd);
    let splash = splash::start(&shell, cwd.as_deref(), style.cols, style.rows);
    // 2. La shell de la primera pestaña: avisa a la ventana cuando exista (Target).
    let target = Target::later();
    let v = ViewState { focused: true, cursor_on: true, link: None, search: None, highlighter: None, hud: None, message: None };
    let mut first = Session::spawn(0, shell.clone(), cwd.as_deref(), cols, rows, style.palette.clone(), v, target.clone(), WM_WAKE, WM_EXIT, Some(Box::new(move || splash.wait())))?;
    trace::mark("shell-started");
    // 3. Direct3D, DirectWrite y los atlas, con la escala del monitor principal (donde abre la ventana).
    let dpi0 = primary_dpi();
    let style2 = style.clone();
    // Arranque comun: el primer cuadro con WARP (el dispositivo se crea en ~12 ms) y la placa de
    // video, que con el driver de NVIDIA tarda ~160 ms, se prepara al lado; la ventana pasa a ella en
    // el primer tick despues de que este lista (`switch_gpu`). El repuesto no apura: placa de video.
    // ETHERM_WARP=1: WARP siempre. ETHERM_WARP=0: la placa de video desde el principio.
    let warp_env = std::env::var("ETHERM_WARP").ok();
    let kind = if resident || warp_env.is_some() { render::Kind::Gpu } else { render::Kind::Warp };
    let gpu_target = target.clone();
    let prep = std::thread::Builder::new()
        .name("renderer".into())
        .spawn(move || {
            let p = Renderer::prepare(&style2, dpi0, kind);
            // Despues de WARP, no al mismo tiempo: crear los dos dispositivos a la vez los pone en
            // fila (un lock del runtime) y el primer cuadro esperaba al de la placa de video.
            if kind == render::Kind::Warp {
                let _ = std::thread::Builder::new().name("renderer-gpu".into()).spawn(move || {
                    if let Ok(p) = Renderer::prepare(&style2, dpi0, render::Kind::Gpu) {
                        trace::mark("gpu-prepared");
                        *GPU.lock().unwrap() = Some(p);
                        gpu_target.post(WM_GPU_READY, WPARAM(0), LPARAM(0));
                    }
                });
            }
            p
        })
        .map_err(|e| e.to_string())?;
    // 4. El resaltado compila sus expresiones regulares en otro hilo.
    let prof = profile(&shell);
    let hl = std::thread::spawn(move || highlight::Highlighter::new(prof));

    let hwnd = unsafe { create_window(&style)? };
    trace::mark("window-created");
    let dpi = unsafe { window_dpi(hwnd) };
    let mut renderer = prep.join().map_err(|_| "Could not start Direct3D.".to_string())?.and_then(|p| p.attach(hwnd)).map_err(|e| format!("Could not start Direct3D: {e}"))?;
    if dpi != dpi0 {
        let _ = renderer.set_font(&style, dpi);
    }
    trace::mark("renderer");
    let m = renderer.metrics();

    // Ventana del tamano de la grilla inicial (como initialCols / initialRows de Windows
    // Terminal), con la barra y el panel alrededor. Sin marco: el tamaño de la ventana es el del
    // area de cliente.
    unsafe {
        let (w, h) = Geom { s: dpi as f32 / 96.0, w: 0, h: 0 }.window_for(cols as u32, rows as u32, m.cell_w, m.cell_h);
        let _ = SetWindowPos(hwnd, None, 0, 0, w as i32, h as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        // La sombra de Windows alrededor de la ventana sin marco.
        let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        os::caption(hwnd, style.palette.bg, style.palette.fg, style.palette.light);
        os::dark_menus(!style.palette.light);
    }
    first.v.highlighter = hl.join().ok();
    // El primer cuadro ya con el splash adentro.
    first.pty.wait_pre(1000);
    target.set(hwnd);

    let app = App {
        hwnd,
        args,
        shell,
        base: style.clone(),
        stamp: config::stamp(),
        style,
        zoom: 0,
        dpi,
        renderer,
        tabs: vec![first],
        active: 0,
        next_id: 0,
        cols,
        rows,
        grid: [0; 4],
        cells: Vec::new(),
        chrome: Chrome::default(),
        quads: Vec::new(),
        focused: true,
        mouse: Mouse::default(),
        hud: Hud::default(),
        flash_until: None,
        high_surrogate: None,
        frame_timer: unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.map_err(|e| e.to_string())?,
        spare: resident.then(spare_minute),
        hotkey: if resident { hotkey::configured(test_mode()).unwrap_or_else(|e| {
            if !test_mode() && !next_spare {
                let msg = format!("Etherm's shortcut {e}. Etherm is waiting in the background without one.");
                std::thread::spawn(move || os::error(&msg));
            }
            None
        }) } else { None },
        hotkey_held: false,
        hotkey_tries: 0,
        next_spare,
        frame_pending: false,
        last_consts: None,
        last_frame: Instant::now(),
        interval: refresh_interval(hwnd),
        in_modal: false,
    };
    let frame_timer = app.frame_timer;
    trace::mark("app-ready");
    APP.with(|a| *a.borrow_mut() = Some(app));

    unsafe {
        // El repuesto queda oculto (pero dibujado) hasta que alguien lo pida.
        if resident {
            spare::set_window(hwnd);
            spare_timer(hwnd);
        } else {
            show_window(hwnd);
        }
        // El repuesto oculto se dibuja como va a quedar al mostrarse: con foco (salvo en modo prueba,
        // que se muestra sin activarse).
        let fg = if resident { !test_mode() } else { GetForegroundWindow() == hwnd };
        with_app(|a| {
            a.focused = fg;
            a.tab_mut().v.focused = fg;
            if hud {
                a.toggle_hud();
            }
            a.on_size()
        });
        let _ = SetTimer(Some(hwnd), TIMER_BLINK, BLINK_MS, None);
        let _ = SetTimer(Some(hwnd), TIMER_TICK, 250, None);
        // El repuesto ya esta dibujado: recien ahora toma el atajo global, asi una tecla que le
        // llega se contesta en un cuadro. Hasta aca lo atiende la ventana del repuesto anterior.
        if resident {
            with_app(|a| a.take_hotkey());
        }

        // Bucle de mensajes que ademas espera el timer de cuadros.
        let mut msg = MSG::default();
        loop {
            let r = MsgWaitForMultipleObjectsEx(Some(&[frame_timer]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if r == WAIT_OBJECT_0 {
                with_app(|a| {
                    if a.frame_pending {
                        a.render();
                    }
                });
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    trace::mark("quit");
                    return Ok(());
                }
                if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
                    let vk = msg.wParam.0 as u16;
                    // Alt+F4 sigue cerrando la ventana.
                    let alt_f4 = msg.message == WM_SYSKEYDOWN && vk == 0x73;
                    if !alt_f4 && with_app(|a| a.on_key(vk)).unwrap_or(false) {
                        continue;
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Escala del monitor principal, donde Windows abre la ventana (CW_USEDEFAULT).
fn primary_dpi() -> u32 {
    if let Some(d) = test_mode().then(|| std::env::var("ETHERM_DPI").ok()).flatten().and_then(|v| v.parse::<u32>().ok()) {
        return d.max(96);
    }
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let (mut x, mut y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        x.max(96)
    }
}

unsafe fn create_window(style: &Style) -> Result<HWND, String> {
    let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
    let hinst = HINSTANCE(module.0);
    let icon = LoadIconW(Some(hinst), PCWSTR(1 as *const u16)).ok();
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: WNDCLASS_STYLES(0),
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hIcon: icon.unwrap_or_default(),
        hIconSm: icon.unwrap_or_default(),
        hCursor: LoadCursorW(None, IDC_IBEAM).unwrap_or_default(),
        lpszClassName: w!("EthermWindow"),
        ..Default::default()
    };
    RegisterClassExW(&class);
    let _ = style;
    // WS_OVERLAPPEDWINDOW aunque no se vea el marco: con el Windows anima, ajusta (snap) y
    // maximiza como a cualquier ventana. El marco lo saca WM_NCCALCSIZE.
    CreateWindowExW(WINDOW_EX_STYLE(0), w!("EthermWindow"), w!("Etherm"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 800, 600, None, None, Some(hinst), None)
        .map_err(|e| format!("Could not create the window: {e}"))
}
