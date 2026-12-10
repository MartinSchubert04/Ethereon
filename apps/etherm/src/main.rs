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

mod config;
mod emu;
mod highlight;
mod input;
mod os;
mod pty;
mod render;
mod sixel;
mod splash;
mod sysinfo;
mod view;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::TermMode;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_MENU, VK_RMENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use config::Style;
use emu::{Emu, Listener, Shared, Size};
use render::{Consts, GpuCell, Renderer};
use view::{Link, Search, ViewState};

const WM_WAKE: u32 = WM_APP + 1;
const WM_EXIT: u32 = WM_APP + 2;
const WM_RESIZE_LATER: u32 = WM_APP + 3;
const TIMER_BLINK: usize = 1;
const TIMER_TICK: usize = 2;
const BLINK_MS: u32 = 530;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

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
    shell: pty::Shell,
    base: Style,
    style: Style,
    stamp: Vec<Option<SystemTime>>,
    zoom: i32,
    dpi: u32,
    renderer: Renderer,
    emu: Arc<Mutex<Emu>>,
    shared: Arc<Shared>,
    pty: pty::Pty,
    wake: Arc<AtomicBool>,
    cols: usize,
    rows: usize,
    pad: u32,
    cells: Vec<GpuCell>,
    v: ViewState,
    mouse: Mouse,
    hud: Hud,
    exited: Option<u32>,
    flash_until: Option<Instant>,
    scrollbar_until: Option<Instant>,
    high_surrogate: Option<u16>,
    /// Ritmo de cuadros: con salida continua se dibuja como mucho una vez por refresco del
    /// monitor (lo que llega entre medio se junta en el proximo cuadro); una tecla sola se
    /// dibuja enseguida porque el cuadro anterior ya quedo lejos.
    frame_timer: HANDLE,
    frame_pending: bool,
    last_frame: Instant,
    interval: Duration,
    /// Moviendo o cambiando el tamano: Windows corre su propio bucle y el timer no se atiende.
    in_modal: bool,
}

/// Duracion de un refresco del monitor (DWM); 60 Hz si no se puede saber.
fn refresh_interval() -> Duration {
    let mut info = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let hz = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }
        .ok()
        .filter(|_| info.rateRefresh.uiDenominator != 0)
        .map(|_| info.rateRefresh.uiNumerator as f64 / info.rateRefresh.uiDenominator as f64)
        .filter(|hz| *hz >= 24.0)
        .unwrap_or(60.0);
    Duration::from_secs_f64(1.0 / hz)
}

fn hwnd_of(h: isize) -> HWND {
    HWND(h as *mut _)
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

    /// Salida nueva: se dibuja ahora o en el proximo refresco.
    fn request_frame(&mut self) {
        if self.in_modal {
            self.render();
            return;
        }
        let since = self.last_frame.elapsed();
        if since >= self.interval {
            self.render();
        } else if !self.frame_pending {
            self.frame_pending = true;
            // En unidades de 100 ns, negativo = relativo a ahora.
            let due = -(((self.interval - since).as_nanos() / 100) as i64).max(1);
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
            let mut emu = self.emu.lock().unwrap();
            emu.tick();
            view::build(&mut emu, &mut self.renderer, &mut self.v, &pal, &mut self.cells);
            if self.renderer.atlas_full {
                // Mas glifos distintos de los que entran: se vacia el atlas y se arma de nuevo.
                self.renderer.clear_glyphs();
                view::build(&mut emu, &mut self.renderer, &mut self.v, &pal, &mut self.cells);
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
        let show_bar = offset > 0 || self.scrollbar_until.is_some_and(|t| t > now);
        let mut scroll = [0.0f32; 4];
        if show_bar && history > 0 {
            let h = self.renderer.height as f32;
            let total = (history + self.rows) as f32;
            let len = (self.rows as f32 / total * h).max(24.0);
            let top = (history - offset) as f32 / total * h;
            let top = top.min(h - len);
            let w = (4.0 * self.dpi as f32 / 96.0).round();
            scroll = [self.renderer.width as f32 - w - 2.0, top, top + len, 0.55];
        }
        let consts = Consts {
            cell: [m.cell_w, m.cell_h],
            origin: [self.pad, self.pad],
            grid: [self.cols as u32, self.rows as u32],
            atlas_cols: self.renderer.atlas_cols(),
            bg: pal.bg,
            img_cell: [emu::IMAGE_CELL.0, emu::IMAGE_CELL.1],
            underline: [m.underline_pos, m.underline_thick],
            cursor: pal.cursor,
            scroll_color: pal.dim,
            flash,
            _pad: 0,
            scroll,
        };
        if let Err(e) = self.renderer.draw(&self.cells, &consts) {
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

    /// Titulo, campana y portapapeles que dejo el parser.
    fn after_output(&mut self) {
        if self.shared.title_dirty.swap(false, Ordering::AcqRel) {
            let t = self.shared.title.lock().unwrap().clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Etherm".into());
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &HSTRING::from(t));
            }
        }
        if self.shared.bell.swap(false, Ordering::AcqRel) {
            self.flash_until = Some(Instant::now() + Duration::from_millis(120));
            unsafe {
                if !self.v.focused {
                    let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: self.hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                    let _ = FlashWindowEx(&info);
                }
                let _ = SetTimer(Some(self.hwnd), 3, 130, None);
            }
        }
        if let Some(text) = self.shared.clipboard.lock().unwrap().take() {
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

    /// Columnas y filas que entran en la ventana; si cambian, la grilla y la ConPTY tambien.
    fn fit_grid(&mut self) {
        let m = self.metrics();
        let cols = ((self.renderer.width.saturating_sub(2 * self.pad)) / m.cell_w).max(2) as usize;
        let rows = ((self.renderer.height.saturating_sub(2 * self.pad)) / m.cell_h).max(1) as usize;
        {
            let mut size = self.shared.size.lock().unwrap();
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
        self.emu.lock().unwrap().term.resize(Size { cols, rows });
        self.pty.resize(cols as u16, rows as u16);
    }

    fn set_font(&mut self) {
        let s = scaled(&self.style, self.zoom);
        if self.renderer.set_font(&s, self.dpi).is_ok() {
            self.pad = (s.padding * self.dpi as f32 / 96.0).round() as u32;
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
        let font_changed = s.fonts != self.base.fonts || s.size_pt != self.base.size_pt || s.aliased != self.base.aliased || s.padding != self.base.padding;
        self.base = s.clone();
        self.style = s;
        *self.shared.palette.lock().unwrap() = self.style.palette.clone();
        let p = &self.style.palette;
        os::caption(self.hwnd, p.bg, p.fg, p.light);
        if font_changed {
            self.set_font();
        } else {
            self.render();
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.exited.is_some() {
            return;
        }
        self.pty.write(bytes);
        let mut emu = self.emu.lock().unwrap();
        if emu.term.grid().display_offset() != 0 {
            emu.term.scroll_display(Scroll::Bottom);
        }
        emu.term.selection = None;
        drop(emu);
        self.restart_blink();
    }

    fn restart_blink(&mut self) {
        self.v.cursor_on = true;
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_BLINK, BLINK_MS, None);
        }
    }

    fn copy(&mut self) -> bool {
        let text = {
            let mut emu = self.emu.lock().unwrap();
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
        self.emu.lock().unwrap().term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    fn paste(&mut self) {
        let Some(text) = os::paste(self.hwnd) else { return };
        if let Some(s) = self.v.search.as_mut() {
            s.query.push_str(text.lines().next().unwrap_or(""));
            self.search_update();
            return;
        }
        let bracketed = self.emu.lock().unwrap().term.mode().contains(TermMode::BRACKETED_PASTE);
        self.write(&input::paste(&text, bracketed));
    }

    fn new_window(&self) {
        let Ok(exe) = std::env::current_exe() else { return };
        let mut cmd = std::process::Command::new(exe);
        cmd.args(&self.args);
        if let Some(cwd) = self.emu.lock().unwrap().cwd.clone() {
            cmd.arg("--cwd").arg(cwd);
        }
        let _ = cmd.spawn();
    }

    // --- Busqueda ---

    fn search_open(&mut self) {
        if self.v.search.is_none() {
            self.v.search = Some(Search { query: String::new(), regex: None, current: None, found: true });
        }
        self.render();
    }

    fn search_close(&mut self) {
        self.v.search = None;
        self.render();
    }

    /// Texto nuevo: se busca desde abajo (lo mas reciente) hacia arriba.
    fn search_update(&mut self) {
        let Some(s) = self.v.search.as_mut() else { return };
        s.current = None;
        s.regex = if s.query.is_empty() { None } else { RegexSearch::new(&regex::escape(&s.query)).ok() };
        s.found = true;
        if s.regex.is_some() {
            let emu = self.emu.lock().unwrap();
            let origin = Point::new(emu.term.bottommost_line(), emu.term.last_column());
            drop(emu);
            self.search_step(origin, Direction::Left);
        }
        self.render();
    }

    fn search_next(&mut self, older: bool) {
        let Some(s) = self.v.search.as_ref() else { return };
        let Some((a, b)) = s.current else {
            self.search_update();
            return;
        };
        let emu = self.emu.lock().unwrap();
        let origin = if older { a.sub(&emu.term, Boundary::None, 1) } else { b.add(&emu.term, Boundary::None, 1) };
        drop(emu);
        self.search_step(origin, if older { Direction::Left } else { Direction::Right });
        self.render();
    }

    fn search_step(&mut self, origin: Point, dir: Direction) {
        let Some(s) = self.v.search.as_mut() else { return };
        let Some(re) = s.regex.as_mut() else { return };
        let mut emu = self.emu.lock().unwrap();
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

    /// WM_KEYDOWN / WM_SYSKEYDOWN. Si devuelve true, la tecla ya se atendio y no se traduce a
    /// caracter.
    fn on_key(&mut self, vk: u16) -> bool {
        let m = mods();
        if self.exited.is_some() {
            if vk == input::VK_RETURN || vk == input::VK_ESCAPE {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            return true;
        }
        if self.v.search.is_some() {
            match vk {
                input::VK_ESCAPE => self.search_close(),
                input::VK_RETURN => self.search_next(!m.shift),
                input::VK_BACK => {
                    if let Some(s) = self.v.search.as_mut() {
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
                    self.v.highlighter = match self.v.highlighter {
                        Some(_) => None,
                        None => Some(highlight::Highlighter::new(profile(&self.shell))),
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
        let app_cursor = self.emu.lock().unwrap().term.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = input::key(vk, if altgr() { input::Mods::default() } else { m }, app_cursor) {
            self.write(&bytes);
            return true;
        }
        false
    }

    fn scroll(&mut self, s: Scroll) -> bool {
        self.emu.lock().unwrap().term.scroll_display(s);
        self.scrollbar_until = Some(Instant::now() + Duration::from_millis(900));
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
        if self.exited.is_some() {
            return;
        }
        if let Some(s) = self.v.search.as_mut() {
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
        let x = (x - self.pad as i32).max(0) as u32;
        let y = (y - self.pad as i32).max(0) as u32;
        let col = ((x / m.cell_w) as usize).min(self.cols - 1);
        let row = ((y / m.cell_h) as usize).min(self.rows - 1);
        let side = if x % m.cell_w < m.cell_w / 2 { Side::Left } else { Side::Right };
        (col, row, side)
    }

    fn reporting(&self) -> Option<TermMode> {
        let mode = *self.emu.lock().unwrap().term.mode();
        (mode.intersects(TermMode::MOUSE_MODE) && !mods().shift).then_some(mode)
    }

    fn report(&mut self, button: u8, col: usize, row: usize, press: bool, motion: bool, mode: TermMode) {
        let b = input::mouse(button, col, row, press, motion, mods(), mode.contains(TermMode::SGR_MOUSE));
        self.pty.write(&b);
    }

    fn on_button(&mut self, button: u8, down: bool, x: i32, y: i32) {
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
            (0, true) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.mouse.down = true;
                if mods().ctrl {
                    if let Some(l) = self.v.link.clone() {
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
                let mut emu = self.emu.lock().unwrap();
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
                let mut emu = self.emu.lock().unwrap();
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
            // Arrastrar fuera de la grilla desplaza.
            if y < self.pad as i32 {
                self.emu.lock().unwrap().term.scroll_display(Scroll::Delta(1));
            } else if y >= (self.pad + self.rows as u32 * m.cell_h) as i32 {
                self.emu.lock().unwrap().term.scroll_display(Scroll::Delta(-1));
            }
            let mut emu = self.emu.lock().unwrap();
            let point = Point::new(Line(row as i32 - emu.term.grid().display_offset() as i32), Column(col));
            if let Some(sel) = emu.term.selection.as_mut() {
                sel.update(point, side);
            }
            drop(emu);
            self.render();
            return;
        }
        let link = self.link_at(col, row);
        if link != self.v.link {
            self.v.link = link;
            self.render();
        }
    }

    /// Enlace bajo la celda: uno de OSC 8 o una URL escrita en el texto.
    fn link_at(&self, col: usize, row: usize) -> Option<Link> {
        let emu = self.emu.lock().unwrap();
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
        let mode = *self.emu.lock().unwrap().term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) && !m.shift {
            let seq: &[u8] = match (notches > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let bytes = seq.repeat(notches.unsigned_abs() as usize);
            self.pty.write(&bytes);
            return;
        }
        self.scroll(Scroll::Delta(notches));
    }

    // --- Timers ---

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_BLINK => {
                if self.v.focused {
                    self.v.cursor_on = !self.v.cursor_on;
                    self.render();
                }
            }
            TIMER_TICK => {
                if self.emu.lock().unwrap().tick() {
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
                if self.scrollbar_until.is_some_and(|t| t <= Instant::now()) {
                    self.scrollbar_until = None;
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

    fn toggle_hud(&mut self) {
        self.hud.on = !self.hud.on;
        self.hud.since = Some(Instant::now());
        self.hud.frames = 0;
        self.hud.frame_time = Duration::ZERO;
        self.hud.bytes = self.pty.received.load(Ordering::Relaxed);
        self.v.hud = self.hud.on.then(|| "measuring...".to_string());
    }

    fn update_hud(&mut self) {
        let Some(since) = self.hud.since else { return };
        let secs = since.elapsed().as_secs_f64();
        if secs < 1.0 {
            return;
        }
        let bytes = self.pty.received.load(Ordering::Relaxed);
        let mbps = (bytes - self.hud.bytes) as f64 / secs / 1_000_000.0;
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
        self.v.hud = Some(self.hud.text.clone());
        self.hud.frames = 0;
        self.hud.frame_time = Duration::ZERO;
        self.hud.bytes = bytes;
        self.hud.since = Some(Instant::now());
        self.render();
    }

    fn on_exit(&mut self, code: u32) {
        if code == 0 {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            return;
        }
        self.exited = Some(code);
        self.v.message = Some(format!("{} exited with code {}. Enter or Esc closes the window.", self.shell.name, code as i32));
        self.render();
    }

    fn on_focus(&mut self, focused: bool) {
        self.v.focused = focused;
        self.v.cursor_on = true;
        if self.emu.lock().unwrap().term.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.pty.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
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

fn profile(shell: &pty::Shell) -> highlight::Profile {
    match shell.name.as_str() {
        "bash" | "wsl" => highlight::Profile::Linux,
        _ => highlight::Profile::Windows,
    }
}

fn lparam_xy(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xFFFF) as i16 as i32, ((l.0 >> 16) & 0xFFFF) as i16 as i32)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match msg {
        WM_WAKE => with_app(|a| {
            a.wake.store(false, Ordering::Release);
            a.request_frame();
        }),
        WM_ENTERSIZEMOVE => with_app(|a| a.in_modal = true),
        WM_EXITSIZEMOVE => with_app(|a| {
            a.in_modal = false;
            a.interval = refresh_interval();
        }),
        WM_EXIT => with_app(|a| a.on_exit(wp.0 as u32)),
        WM_RESIZE_LATER => with_app(|a| a.on_size()),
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
            let hand = with_app(|a| a.v.link.is_some()).unwrap_or(false);
            unsafe {
                if let Ok(c) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_IBEAM }) {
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
            info.ptMinTrackSize = POINT { x: 240, y: 140 };
            Some(())
        }
        WM_CLOSE => {
            with_app(|a| a.pty.close());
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
fn test_mode() -> bool {
    std::env::var_os("ETHERM_TEST").is_some_and(|v| v == "1")
}

fn main() {
    if let Err(e) = run() {
        // En modo prueba, sin cuadro de dialogo (se activaria).
        if test_mode() {
            eprintln!("{e}");
        } else {
            os::error(&e);
        }
    }
    // Los hilos de la consola pueden estar bloqueados leyendo: se sale sin esperarlos.
    std::process::exit(0);
}

fn run() -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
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
    let shell = pty::resolve(&args)?;
    let style = config::load();
    // Splash de athanor: se arma en otro hilo mientras se crea la ventana (ver splash.rs).
    let cwd = splash::start_dir(&shell, cwd);
    let splash = splash::start(&shell, cwd.as_deref(), style.cols, style.rows);

    let hwnd = unsafe { create_window(&style)? };
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let renderer = Renderer::new(hwnd, &style, dpi).map_err(|e| format!("Could not start Direct3D: {e}"))?;
    let m = renderer.metrics();
    let pad = (style.padding * dpi as f32 / 96.0).round() as u32;
    let (cols, rows) = (style.cols as usize, style.rows as usize);

    // Ventana del tamano de la grilla inicial (como initialCols / initialRows de Windows Terminal).
    unsafe {
        let mut rc = RECT { left: 0, top: 0, right: (cols as u32 * m.cell_w + 2 * pad) as i32, bottom: (rows as u32 * m.cell_h + 2 * pad) as i32 };
        let _ = AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi);
        let _ = SetWindowPos(hwnd, None, 0, 0, rc.right - rc.left, rc.bottom - rc.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        os::caption(hwnd, style.palette.bg, style.palette.fg, style.palette.light);
    }

    let shared = Arc::new(Shared::new(style.palette.clone()));
    let (tx, rx) = std::sync::mpsc::channel();
    let emu = Arc::new(Mutex::new(Emu::new(cols, rows, Listener { tx: tx.clone(), shared: shared.clone() })));
    // El splash entra en la grilla antes que la shell: ConPTY hereda el cursor (debajo del grabado).
    if let Some(bytes) = splash.wait() {
        emu.lock().unwrap().feed(&bytes);
    }
    let wake = Arc::new(AtomicBool::new(false));
    let h = hwnd.0 as isize;
    let (w1, h1, h2) = (wake.clone(), h, h);
    let pty = pty::spawn(
        &shell,
        cwd.as_deref(),
        cols as u16,
        rows as u16,
        emu.clone(),
        tx,
        rx,
        pty::Wake {
            output: Box::new(move || {
                if !w1.swap(true, Ordering::AcqRel) {
                    unsafe {
                        let _ = PostMessageW(Some(hwnd_of(h1)), WM_WAKE, WPARAM(0), LPARAM(0));
                    }
                }
            }),
            exit: Box::new(move |code| unsafe {
                let _ = PostMessageW(Some(hwnd_of(h2)), WM_EXIT, WPARAM(code as usize), LPARAM(0));
            }),
        },
    )?;

    let app = App {
        hwnd,
        args,
        v: ViewState {
            focused: true,
            cursor_on: true,
            link: None,
            search: None,
            highlighter: Some(highlight::Highlighter::new(profile(&shell))),
            hud: None,
            message: None,
        },
        shell,
        base: style.clone(),
        stamp: config::stamp(),
        style,
        zoom: 0,
        dpi,
        renderer,
        emu,
        shared,
        pty,
        wake,
        cols,
        rows,
        pad,
        cells: Vec::new(),
        mouse: Mouse::default(),
        hud: Hud::default(),
        exited: None,
        flash_until: None,
        scrollbar_until: None,
        high_surrogate: None,
        frame_timer: unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.map_err(|e| e.to_string())?,
        frame_pending: false,
        last_frame: Instant::now(),
        interval: refresh_interval(),
        in_modal: false,
    };
    let frame_timer = app.frame_timer;
    APP.with(|a| *a.borrow_mut() = Some(app));

    unsafe {
        // ETHERM_TEST=1 (pruebas automaticas): la ventana aparece sin activarse y al fondo de todo,
        // asi no le saca el foco ni le tapa nada al usuario. Se captura con PrintWindow.
        if test_mode() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let fg = GetForegroundWindow() == hwnd;
        with_app(|a| {
            a.v.focused = fg;
            if hud {
                a.toggle_hud();
            }
            a.on_size()
        });
        let _ = SetTimer(Some(hwnd), TIMER_BLINK, BLINK_MS, None);
        let _ = SetTimer(Some(hwnd), TIMER_TICK, 250, None);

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
    CreateWindowExW(WINDOW_EX_STYLE(0), w!("EthermWindow"), w!("Etherm"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 800, 600, None, None, Some(hinst), None)
        .map_err(|e| format!("Could not create the window: {e}"))
}
