#![cfg_attr(not(test), windows_subsystem = "windows")]
//! Etherm: terminal nativa de Windows para PowerShell, bash, WSL y cmd.
//!
//! Una ventana Win32 sin frameworks, la shell en una ConPTY, la emulacion de `alacritty_terminal` y
//! un renderer propio de Direct3D 11 (ver render.rs). Se ve como la terminal de Ethereon o el
//! PowerShell del usuario (config/: `etherm.toml` encima de un preset que sigue a athanor) y suma
//! resaltado de la salida, enlaces, busqueda, Sixel y un panel de rendimiento.
//!
//! Hilos: el de la ventana (todo lo de esta archivo) y los de pty.rs. La emulacion esta detras de
//! un Mutex: el lector la actualiza con cada lectura y avisa con `WM_WAKE`; la ventana la lee solo
//! para armar el cuadro y la suelta antes de dibujar.
//!
//! La ventana no tiene marco de Windows: la barra de titulo con las pestañas la dibuja Etherm
//! (chrome.rs) y cada pestaña es una shell con su emulacion (session.rs). Windows sigue moviendo,
//! ajustando (snap) y cambiando el tamaño: `WM_NCHITTEST` le dice donde esta cada cosa.
//!
//! Lo que hace la ventana esta repartido en archivos con `impl App`: atajos (keys.rs), busqueda
//! (search.rs), seleccion y copiar (select.rs), pegar (paste.rs), campana (bell.rs), marcas de
//! prompt (marks.rs), arrastrar pestañas (tabdrag.rs), el cajon de settings (settings/) y la paleta
//! de comandos (palette.rs).

mod bell;
mod chrome;
mod config;
mod detach;
mod dragdrop;
mod embed;
mod emu;
mod events;
mod glyphs;
mod highlight;
mod hints;
mod hotkey;
mod input;
mod keys;
mod links;
mod marks;
mod online;
mod os;
mod overlay;
mod palette;
mod paste;
mod pty;
mod render;
mod search;
mod select;
mod session;
mod settings;
mod shell;
mod sixel;
mod spare;
mod cover;
mod sysinfo;
mod tabdrag;
mod trace;
mod ui;
mod view;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::Side;
use alacritty_terminal::term::TermMode;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
use windows::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, VK_CONTROL, VK_MENU, VK_RMENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use chrome::{Chrome, Geom, Hit};
use config::{Apply, Config, Style};
use render::{Consts, GpuCell, Renderer};
use session::{Session, Target};
use ui::Quad;
use view::ViewState;

/// Como empieza el aviso de un enlace que no se abre.
const LINK_NOTICE: &str = "Link not opened";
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
/// Settings: termino algo de otro hilo (la lista de fuentes).
const WM_SETTINGS_WAKE: u32 = WM_APP + 9;
/// El hilo que leia el overlay de un diseño termino (cover/overlay.rs): ponerlo ya, sin esperar al tick.
const WM_OVERLAY: u32 = WM_APP + 10;
/// Solo con ETHERM_TEST=1: las pruebas abren settings y la paleta y mandan teclas con sus
/// modificadores (los atajos con Ctrl no se pueden probar con mensajes: miran GetKeyState).
/// wparam: 1 settings (lparam = seccion + 1, 0 = la primera), 2 paleta, 3 tecla (lparam = vk |
/// mods << 16, mods: 1 Shift, 2 Ctrl, 4 Alt), 4 cerrar, 5 Sample, 6 comparar (lparam 1 / 0).
const WM_TEST: u32 = WM_APP + 20;
/// WM_MOUSELEAVE (no esta en el crate de windows).
const WM_MOUSELEAVE_: u32 = 0x02A3;
/// WM_DPICHANGED_AFTERPARENT: a las ventanas hijas, cuando su ventana de arriba cambio de escala.
const WM_DPICHANGED_AFTERPARENT_: u32 = 0x02E3;
const TIMER_BLINK: usize = 1;
const TIMER_TICK: usize = 2;
/// Fin del destello de la campana (bell.rs).
const TIMER_FLASH: usize = 3;
/// El repuesto oculto pone al dia el reloj del cover y del prompt cada minuto.
const TIMER_SPARE: usize = 4;
/// El repuesto vuelve a probar de registrar el atajo global (lo tenia otro).
const TIMER_HOTKEY: usize = 5;
/// Guardar los cambios de settings (medio segundo despues del ultimo).
const TIMER_SAVE: usize = 6;
/// Animacion de settings o de la paleta al abrirse.
const TIMER_ANIM: usize = 7;
/// La muestra de settings pide el prompt a oh-my-posh (150 ms despues del ultimo cambio).
const TIMER_PREVIEW: usize = 8;
/// Un panel de embed que espera su overlay y su cover para mostrarse (`App::embed_reveal`).
const TIMER_REVEAL: usize = 9;
/// Un panel de embed toma el foco despues de que se solto algo en el (dragdrop.rs).
const TIMER_DROP_FOCUS: usize = 40;
/// Registrar la ventana para soltar archivos, despues de crearla (dragdrop.rs): fuera del arranque.
const WM_DROP_REGISTER: u32 = WM_APP + 40;
/// Un arrastre salio de la ventana mientras la app estaba ocupada: sacar el borde (dragdrop.rs).
const WM_DRAG_END: u32 = WM_APP + 41;
/// Lo maximo que se espera a que ConPTY termine un cuadro suyo antes de dibujar (ver
/// `request_frame`); sus cuadros tardan hasta ~3.5 ms en llegar enteros aca.
const PAINT_WAIT: Duration = Duration::from_millis(6);

thread_local! {
    /// Las ventanas de este hilo y su app: una en una ventana comun, una por panel en modo embed
    /// (embed.rs). Cada app en su RefCell: un mensaje para un panel mientras otro esta ocupado se
    /// atiende igual.
    static APPS: RefCell<Vec<(isize, std::rc::Rc<RefCell<App>>)>> = const { RefCell::new(Vec::new()) };
}

/// El renderer de la placa de video, cuando termina de prepararse (ver `run` y `switch_gpu`).
static GPU: std::sync::Mutex<Option<render::Prepared>> = std::sync::Mutex::new(None);

/// La app de la ventana `hwnd`.
fn app_of(hwnd: HWND) -> Option<std::rc::Rc<RefCell<App>>> {
    APPS.with(|a| a.borrow().iter().find(|(h, _)| *h == hwnd.0 as isize).map(|(_, a)| a.clone()))
}

/// Anota la app de una ventana (o la saca, con `None`).
fn set_app(hwnd: HWND, app: Option<std::rc::Rc<RefCell<App>>>) {
    APPS.with(|a| {
        let mut a = a.borrow_mut();
        a.retain(|(h, _)| *h != hwnd.0 as isize);
        if let Some(app) = app {
            a.push((hwnd.0 as isize, app));
        }
    });
}

/// Corre `f` con la app de la ventana si no esta ocupada (un mensaje que llega mientras la app
/// atiende otro, por ejemplo WM_SIZE adentro de SetWindowPos, se atiende con el comportamiento
/// por defecto).
fn with_app_for<R>(hwnd: HWND, f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let app = app_of(hwnd)?;
    let r = f(&mut *app.try_borrow_mut().ok()?);
    for (h, msg, wp, lp) in LATE.with(|l| std::mem::take(&mut *l.borrow_mut())) {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(wp), LPARAM(lp));
        }
    }
    Some(r)
}

thread_local! {
    /// Avisos que no se pueden perder y llegaron con la app ocupada (ver `later`).
    static LATE: RefCell<Vec<(isize, u32, usize, isize)>> = const { RefCell::new(Vec::new()) };
}

/// Un aviso para una app ocupada: un dialogo de Windows (elegir un archivo, una pregunta) atiende los
/// mensajes mientras esta abierto. Vuelve a la cola cuando alguna se desocupa: sin esto la salida de la
/// shell quedaba sin dibujar, o la pestaña abierta con la shell ya cerrada.
fn later(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) {
    LATE.with(|l| {
        let mut l = l.borrow_mut();
        let m = (hwnd.0 as isize, msg, wp.0, lp.0);
        if !l.contains(&m) {
            l.push(m);
        }
    });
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
    /// La config (`etherm.toml`), la ultima buena.
    cfg: Config,
    /// El estilo que sale de la config (sin el zoom, ver `scaled`).
    base: Style,
    style: Style,
    /// Los archivos de los que depende la config y sus fechas (el timer los mira, ver `reload_config`).
    watch: config::Watch,
    stamp: Vec<Option<SystemTime>>,
    /// Un problema de la config, para mostrar en la grilla (overlay.rs) hasta que se arregle.
    notice: Option<String>,
    keymap: keys::Keymap,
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
    /// Es el repuesto oculto (spare.rs): el minuto que muestran su cover y su prompt.
    spare: Option<u64>,
    /// El atajo global configurado (solo en el repuesto y en la ventana que fue repuesto), si esta
    /// ventana lo tiene registrado y cuantas veces se probo sin poder.
    hotkey: Option<hotkey::Combo>,
    hotkey_held: bool,
    hotkey_tries: u32,
    /// Es un repuesto lanzado por otro (`--resident=next`): si el atajo esta ocupado no avisa.
    next_spare: bool,
    frame_pending: bool,
    /// El timer de cuadros espera el proximo cuadro de una imagen viva (la salida nueva lo adelanta).
    live_armed: bool,
    /// El proximo cuadro es solo del overlay (cover/overlay.rs): la terminal no se arma de nuevo.
    over_only: bool,
    /// Una ventana de otro programa en pantalla completa la tapa entera (`os::covered`,
    /// mirado cada 250 ms): el overlay y las imagenes vivas no dibujan cuadros que nadie ve.
    covered: bool,
    /// Cuando le toca cambiar a la imagen viva que se vio en el ultimo cuadro.
    live_at: Option<Instant>,
    /// La placa de video se perdio: el proximo cuadro la rehace (`recover_gpu`).
    gpu_lost: bool,
    /// Cuando se rehizo la ultima vez.
    gpu_back: Option<Instant>,
    /// El aviso que se muestra es de un overlay que no anda.
    over_notice: bool,
    /// Las constantes del ultimo cuadro: con `cells` y `quads` alcanzan para volver a presentarlo
    /// sin armarlo (el repuesto al mostrarse, ver `show_frame`).
    last_consts: Option<Consts>,
    last_frame: Instant,
    interval: Duration,
    /// Moviendo o cambiando el tamano: Windows corre su propio bucle y el timer no se atiende.
    in_modal: bool,
    /// Settings (settings/): los cambios de la sesion, el cajon abierto y la paleta de comandos.
    /// Nada de esto existe hasta que se usa.
    edits: Option<Box<settings::Edits>>,
    drawer: Option<Box<settings::Drawer>>,
    palette: Option<Box<palette::CommandPalette>>,
    /// El estilo de los perfiles con opciones propias (`[profile.lab.appearance]`), por id.
    profile_styles: std::collections::HashMap<String, Style>,
    /// El perfil cuya apariencia (`[appearance]`, `[cursor]`) esta publicada en view.rs; `None`,
    /// la de la ventana.
    look_profile: Option<String>,
    /// Es la ventana desplegable del atajo global (`[hotkey] mode = "toggle"`).
    dropdown: bool,
    /// Manteniendo F2 (o el boton) en settings: se ve como antes de abrirlo.
    comparing: bool,
    /// Es un panel de modo embed (embed.rs): una sola pestaña, sin barra ni marco, adentro de una
    /// ventana de Ethereon.
    embed: Option<embed::Pane>,
    /// `etherm --settings`: la ventana es solo para configurar (Ethereon, Settings → Etherm);
    /// cerrar settings la cierra.
    settings_only: bool,
    /// Algo arrastrado encima de la ventana (dragdrop.rs): el borde y la barra de lo que pasaria.
    drag: Option<dragdrop::Drag>,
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
        Geom { s: self.dpi as f32 / 96.0, w: self.renderer.width, h: self.renderer.height, bare: self.embed.is_some() }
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
        } else if !self.frame_pending || self.live_armed {
            self.live_armed = false;
            self.over_only = false;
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

    /// Una imagen viva (cover/live.rs) se vio en este cuadro, o hay un overlay: el proximo cuadro
    /// cuando le toque cambiar al primero. Solo con la ventana visible (el repuesto oculto no anima).
    fn arm_live(&mut self) {
        // Tapada: sigue cuando se destape (TIMER_TICK).
        if self.covered {
            return;
        }
        self.renderer.over.focused = self.focused;
        let live = self.live_at.map(|t| t.saturating_duration_since(Instant::now()));
        let over = self.renderer.over.due();
        let Some(due) = [live, over].into_iter().flatten().min() else { return };
        self.over_only = live.is_none_or(|l| l > due);
        if self.frame_pending || !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            return;
        }
        self.frame_pending = true;
        self.live_armed = true;
        // En unidades de 100 ns, negativo = relativo a ahora.
        let due = -((due.as_nanos() / 100) as i64).max(1);
        unsafe {
            let _ = SetWaitableTimer(self.frame_timer, &due, 0, None, None, false);
        }
    }

    /// El timer de cuadros.
    pub(crate) fn on_frame(&mut self) {
        if !self.frame_pending {
            return;
        }
        if self.live_armed && self.covered {
            self.frame_pending = false;
            self.live_armed = false;
            return;
        }
        if self.live_armed && self.over_only {
            if let Some(e) = self.embed.as_mut().filter(|e| e.orphan || !e.visible) {
                // Sigue cuando se vea.
                e.stale = true;
                self.frame_pending = false;
                return;
            }
            if unsafe { IsIconic(self.hwnd) }.as_bool() {
                self.frame_pending = false;
                return;
            }
            // Sin tocar `last_frame`: el eco de una tecla no espera por esto.
            if self.renderer.draw_over(&self.quads).is_ok_and(|done| done) {
                self.frame_pending = false;
                self.live_armed = false;
                self.arm_live();
                return;
            }
        }
        self.render();
    }

    /// Que el overlay sea el que pide la config, con los archivos como estan ahora.
    pub(crate) fn sync_overlay(&mut self) {
        // Por software (WARP, los primeros cuadros o una PC sin placa) no: cada cuadro es caro.
        // Un panel oculto solo el primero (recien abierto, se muestra en unos cuadros: que ya lo
        // tenga) y lo que ya se estaba leyendo; los cambios de despues, cuando se vea.
        let hidden = self.embed.as_ref().is_some_and(|e| !e.visible);
        self.renderer.over.art = cover::overlay::with_cover(&self.cfg);
        if self.renderer.warp || self.embed.as_ref().is_some_and(|e| e.orphan) || (hidden && self.renderer.over.settled()) {
            return;
        }
        // Lo que se dibujo con la ventana oculta nadie lo vio: el overlay que llegue no aparece de a poco.
        if !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            self.renderer.over.unseen();
        }
        let dev = self.renderer.device.clone();
        let h = self.hwnd.0 as isize;
        let wake = move || unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_OVERLAY, WPARAM(0), LPARAM(0));
        };
        // El del diseño del cover y el vivo (`[live] overlay`), cada uno con lo suyo. Lo que se
        // dice es lo del primero que tenga algo que decir (un error gana).
        use cover::overlay::Which;
        let mut r = None;
        for (w, pick) in [(Which::Cover, cover::overlay::chosen(&self.cfg)), (Which::Live, cover::overlay::live(&self.cfg))] {
            let wake = wake.clone();
            let this = match pick.and_then(cover::overlay::allowed) {
                Ok(p) => self.renderer.over.sync(&dev, w, p, &self.style.palette, wake),
                Err(e) => {
                    let off = self.renderer.over.sync(&dev, w, None, &self.style.palette, wake);
                    (off.is_some() || !self.over_notice).then_some(Err(e))
                }
            };
            r = match (r, this) {
                (Some(Err(e)), _) | (_, Some(Err(e))) => Some(Err(e)),
                (a, b) => a.or(b),
            };
        }
        match r {
            None => return,
            Some(Err(e)) => {
                self.set_notice(Some(e.lines().next().unwrap_or("Overlay").to_string()));
                self.over_notice = true;
            }
            Some(Ok(())) if self.over_notice => {
                self.set_notice(None);
                self.over_notice = false;
            }
            Some(Ok(())) => {}
        }
        self.render();
        // Un panel que esperaba esto para mostrarse (embed.rs).
        self.embed_reveal();
    }

    fn render(&mut self) {
        let t0 = Instant::now();
        self.last_frame = t0;
        self.frame_pending = false;
        self.live_armed = false;
        if unsafe { IsIconic(self.hwnd) }.as_bool() {
            return;
        }
        // Un panel oculto (otra pestaña de Ethereon) o sin ventana no se dibuja: queda pendiente
        // para cuando se vea. El primer cuadro si (`ready` es "abierto y dibujado").
        if let Some(e) = self.embed.as_mut() {
            if e.orphan || (!e.visible && e.drawn) {
                e.stale = true;
                // Titulo y campana igual le llegan a Ethereon.
                self.after_output();
                return;
            }
            e.drawn = true;
            e.stale = false;
        }
        if self.gpu_lost && !self.recover_gpu() {
            // Todavia no se puede (el driver se esta instalando): otra vez en un rato.
            self.live_at = Some(Instant::now() + Duration::from_secs(1));
            self.arm_live();
            return;
        }
        let pal = self.style.palette.clone();
        // "Sample" o la vista previa del cover de settings en vez de la pestaña.
        let shown = self.sample_view();
        // `shift`: cuanto se corrio el cover del diseño para quedar centrado (para su overlay);
        // `placed`: donde quedo el cover (cover/place.rs, se calcula una vez por cambio de la grilla).
        let (history, offset, shift, placed) = if let (Some(_), Some((emu, v))) = (&shown, self.drawer.as_mut().and_then(|d| d.grid_shown())) {
            view::build(emu, &mut self.renderer, v, &pal, &mut self.cells);
            if self.renderer.atlas_full {
                self.renderer.clear_glyphs();
                view::build(emu, &mut self.renderer, v, &pal, &mut self.cells);
            }
            (0, 0, emu.cover_shift, emu.cover_place())
        } else {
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
            // Algo arrastrado encima: lo que pasaria al soltarlo, arriba a la derecha.
            if let Some((label, ok)) = self.drag.as_ref().filter(|_| self.drawer.is_none()).and_then(|d| d.bar()) {
                overlay::drop_bar(&mut self.cells, emu.term.columns(), label, ok, &pal, &mut self.renderer);
            }
            self.renderer.over.prompt(emu.at_prompt);
            (emu.term.grid().history_size(), emu.term.grid().display_offset(), emu.cover_shift, emu.cover_place())
        };
        self.after_output();
        self.live_at = self.renderer.live_due.map(|d| Instant::now() + d);

        let m = self.metrics();
        let now = Instant::now();
        let flash = match self.flash_until {
            Some(t) if t > now => 0.12,
            _ => 0.0,
        };
        let consts = Consts {
            cell: [m.cell_w, m.cell_h],
            origin: shown.as_ref().map(|s| s.origin).unwrap_or([self.grid[0], self.grid[1]]),
            grid: shown.as_ref().map(|s| s.grid).unwrap_or([self.cols as u32, self.rows as u32]),
            zoom: shown.as_ref().map(|s| s.zoom).unwrap_or(1.0),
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

        // Barra de titulo, pestañas y panel; encima, settings y la paleta. Si el atlas de la
        // interfaz se llena (muchos textos de settings), se vacia y se arma todo de nuevo.
        let g = self.geom();
        let colors = chrome::Colors::new(&pal);
        let maximized = unsafe { IsZoomed(self.hwnd) }.as_bool();
        for attempt in 0..2 {
            // Paquete B: la pestaña con lo que usan sus extras (titulo, logo, puntos).
            if self.embed.is_some() {
                // Panel de embed: sin barra ni panel, la barra y las pestañas son las de Ethereon.
                self.quads.clear();
            } else {
                let tabs: Vec<chrome::Tab> = self.tabs.iter().map(|t| chrome::Tab::of(t, &self.cfg)).collect();
                self.chrome.build(&mut self.renderer, &colors, g, &tabs, self.active, maximized, &self.cfg, &mut self.quads);
            }

            // Barra de desplazamiento, adentro del panel; antes, las marcas de prompt (marks.rs).
            // Paquete B: `window.scrollbar` (auto: esto). Las marcas van en la barra siempre que se
            // vea: `Emu::marks()` ya no recorre el historial en cada salida (paquete C).
            let show_bar = view::scrollbar(offset > 0 || self.tab().scrollbar_until.is_some_and(|t| t > now));
            self.mark_quads(show_bar, history);
            // Algo arrastrado encima (dragdrop.rs): un borde con el color del tema.
            if let Some(q) = self.drag_quad(g.panel(), &pal) {
                self.quads.push(q);
            }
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
            if self.drawer.is_none() && self.palette.is_none() {
                break;
            }
            self.ui_overlays(g);
            if !self.renderer.ui_full() || attempt == 1 {
                break;
            }
            self.renderer.ui_clear();
        }

        self.last_consts = Some(consts);
        let mine = cover::overlay::with_cover(&self.cfg);
        let shift = if mine { shift } else { 0 };
        self.renderer.place_over(&consts, self.dpi as f32 / 96.0, shift);
        self.renderer.place_cover(&consts, placed, mine);
        let drawn = self.renderer.draw(&self.cells, &consts, &self.quads);
        if drawn.is_ok() {
            trace::frame_presented();
        }
        if let Err(e) = drawn {
            eprintln!("render: {e}");
            // La GPU se reinicio (driver actualizado, escritorio remoto): todo nuevo, y el cuadro otra vez
            // (las letras de este estaban en el atlas de antes).
            if self.embed.is_none() || self.renderer.lost() {
                self.gpu_lost = true;
                // Si se acaba de rehacer y volvio a fallar, sin apuro: rehacerlo es caro.
                let again = self.gpu_back.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
                self.live_at = Some(Instant::now() + Duration::from_millis(if again { 2000 } else { 20 }));
            }
        }
        self.arm_live();
        self.hud.frames += 1;
        self.hud.frame_time += t0.elapsed();
    }

    /// Renderer nuevo despues de perder la placa de video. `false`: todavia no hay con que.
    fn recover_gpu(&mut self) -> bool {
        let style = scaled(&self.style, self.zoom);
        let r = if self.embed.is_some() {
            embed::renew(&mut self.renderer, self.hwnd, &style, self.dpi, &self.cfg)
        } else {
            Renderer::prepare(&style, self.dpi, render::Kind::Gpu).and_then(|p| self.renderer.adopt(p, self.hwnd))
        };
        if let Err(e) = r {
            eprintln!("render: {e}");
            return false;
        }
        self.gpu_lost = false;
        self.gpu_back = Some(Instant::now());
        events::note("graphics device back: the window draws again");
        // Los overlays van de nuevo, despues de este cuadro.
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_OVERLAY, WPARAM(0), LPARAM(0));
        }
        true
    }

    /// Titulo, campana y portapapeles que dejo el parser (de la pestaña activa).
    fn after_output(&mut self) {
        let t = &self.tabs[self.active];
        if t.shared.title_dirty.swap(false, Ordering::AcqRel) {
            let raw = t.shared.title.lock().unwrap().clone();
            if let (Some(e), Some(title)) = (self.embed.as_mut(), raw.as_ref()) {
                if e.title.as_ref() != Some(title) {
                    e.title = Some(title.clone());
                    embed::emit(embed::Ev::Title { id: e.id, title: title.clone() });
                }
            }
            let title = raw.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Etherm".into());
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &HSTRING::from(title));
            }
        }
        if let Some(text) = t.shared.clipboard.lock().unwrap().take() {
            os::copy(self.hwnd, &text);
        }
        // Paquete C: campana, disparadores y comandos terminados (bell.rs).
        self.output_events(self.active);
    }

    /// Salida de una pestaña: la activa se dibuja; las de atras solo se atienden.
    fn on_wake(&mut self, id: usize) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        self.tabs[i].wake.store(false, Ordering::Release);
        // Paquete D: la recarga de la shell que esperaba a que la pestaña vuelva al prompt.
        shell::poll(&self.tabs[i]);
        if i == self.active {
            self.request_frame();
            self.embed_cwd();
            return;
        }
        let t = &self.tabs[i];
        if let Some(text) = t.shared.clipboard.lock().unwrap().take() {
            os::copy(self.hwnd, &text);
        }
        // Paquete C: la campana de una pestaña de atras no destella la ventana (bell.rs).
        self.output_events(i);
    }

    fn on_size(&mut self) {
        if self.take_size() {
            self.fit_grid();
            self.render();
        }
    }

    /// El renderer al tamaño que tiene la ventana ahora.
    fn take_size(&mut self) -> bool {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
        self.renderer.resize(w, h).is_ok()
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
        for (i, t) in self.tabs.iter().enumerate() {
            t.emu.lock().unwrap().resize(cols, rows);
            t.pty.resize(cols as u16, rows as u16);
            // El cover, rehecho para este tamaño: el de la pestaña que se ve, antes de dibujarla si es
            // rapido de armar; los de atras, cuando la ventana se queda quieta.
            let Some(r) = emu::refit_cover(&t.emu, cols, rows) else { continue };
            if i == self.active && r.quick() {
                r.run();
            } else {
                let wait = if i == self.active { 0 } else { 200 };
                r.later(Duration::from_millis(wait), t.waker(WM_WAKE));
            }
        }
    }

    fn set_font(&mut self) {
        let s = scaled(&self.style, self.zoom);
        if self.renderer.set_font(&s, self.dpi).is_ok() {
            self.fit_grid();
            self.render();
        }
    }

    /// Cambio `etherm.toml`, un archivo de athanor (`theme`) o el esquema del usuario: se recarga
    /// como Windows Terminal. `stamp`: las fechas de antes de leer. Con errores en el archivo
    /// queda la config de antes y el aviso.
    fn reload_config(&mut self, stamp: Vec<Option<SystemTime>>) {
        let l = config::load_all(Some(&self.cfg));
        self.stamp = if l.watch == self.watch { stamp } else { l.watch.stamp() };
        self.watch = l.watch.clone();
        let notice = l.message();
        // Claves que esta version no conoce: las escribio un Etherm mas nuevo (este es un host de embed
        // que siguio andando despues de una actualizacion) o es un error de tipeo. Lo de esas tablas
        // queda de fabrica (en 0.13–0.15, `[cover]` apagaba el diseño): al registro, una vez por
        // proceso cada lista distinta (todos los paneles de un host leen el mismo archivo).
        let unknown: Vec<&str> = l.issues.iter().filter_map(|i| i.message.strip_prefix("unknown key ")).collect();
        if !unknown.is_empty() {
            static TOLD: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
            let what = format!("config: {} key(s) this version does not know: {}", unknown.len(), unknown.iter().take(5).copied().collect::<Vec<_>>().join(", "));
            let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
            if *told != what {
                events::note(&what);
                *told = what;
            }
        }
        let old = std::mem::replace(&mut self.cfg, l.cfg);
        self.apply(&old, l.style);
        // Con `[prompt] engine = "file"` lo que cambio puede ser ese archivo: si el prompt que sale
        // es otro, las pestañas lo vuelven a cargar.
        if self.cfg.prompt.engine == config::sections::shell::Engine::File {
            match shell::write(&self.cfg) {
                Ok(true) => {
                    for t in &self.tabs {
                        shell::reapply(t);
                    }
                }
                Ok(false) => {}
                Err(e) => self.set_notice(Some(format!("Could not write the shell settings: {e}"))),
            }
        }
        if notice != self.notice {
            self.set_notice(notice);
            self.render();
        }
        self.edits_reloaded();
    }

    /// Aplica la config de ahora (`self.cfg`, la anterior era `old`) y su estilo: junta lo que pide
    /// cada opcion que cambio (`Apply`) y hace cada paso una vez. El estilo puede cambiar sin que
    /// cambie la config (`theme` de athanor con el preset `auto`).
    fn apply(&mut self, old: &Config, style: Style) {
        let (mut bits, _keys) = config::diff(old, &self.cfg);
        // Paquete D: lo de la shell que sigue al esquema o al tema de athanor se regenera si cambian.
        if style != self.base && shell::depends_on_style(&self.cfg) {
            bits |= Apply::SHELL;
        }
        // Paquete C: historial, separadores, OSC 52, disparadores, enlaces (emu.rs).
        self.output_apply();
        // Paquete B: la apariencia que leen view.rs, chrome.rs y render.rs (la del perfil de la
        // pestaña que se ve, si tiene opciones propias).
        self.publish_look(true);
        // Los perfiles con opciones propias se resuelven de nuevo si cambio algo de lo que usan.
        let profiles_changed = old.profile_defs != self.cfg.profile_defs;
        if style != self.base || (profiles_changed && !self.profile_styles.is_empty()) || (profiles_changed && self.tabs.iter().any(|t| config::has_overrides(&self.cfg, &t.shell.profile))) {
            self.base = style;
            self.profile_styles.clear();
            self.sync_style(true);
        }
        if let Some(d) = self.drawer.as_mut() {
            d.sample_emu = None;
        }
        if bits.is_empty() {
            return;
        }
        if bits.has(Apply::KEYS) {
            self.keymap = keys::Keymap::new(&self.cfg);
        }
        if bits.has(Apply::HIGHLIGHT) || profiles_changed {
            // Las pestañas con resaltado prendido lo arman de nuevo con la config nueva (la de su
            // perfil).
            for i in 0..self.tabs.len() {
                if self.tabs[i].v.highlighter.is_some() {
                    let h = highlight::for_shell(&self.tabs[i].shell.name, &self.tab_cfg(&self.tabs[i].shell.profile));
                    self.tabs[i].v.highlighter = Some(h);
                }
            }
            self.render();
        }
        if bits.has(Apply::SHELL) {
            if let Err(e) = shell::write(&self.cfg) {
                self.set_notice(Some(format!("Could not write the shell settings: {e}")));
            }
            for t in &self.tabs {
                shell::reapply(t);
            }
        }
        if bits.has(Apply::HOTKEY) {
            self.apply_hotkey(old);
        }
        // NEW_TABS y RESTART: valen para lo que se abra despues (settings lo dice en la fila).
        // Paquete B: opacidad y fondo de la ventana (otra cadena de intercambio si hace falta) y el
        // parpadeo del cursor.
        if bits.has(Apply::WINDOW) && self.embed.is_none() {
            let _ = self.renderer.set_translucent(self.hwnd);
            os::backdrop(self.hwnd, false);
        }
        if bits.has(Apply::CHROME) {
            self.restart_blink();
        }
        if bits.has(Apply::GRID) {
            self.fit_grid();
        }
        if bits.has(Apply::GRID) || bits.has(Apply::CHROME) || bits.has(Apply::HIGHLIGHT) {
            self.render();
        }
    }

    /// La config de las pestañas de un perfil: la de la ventana con las opciones propias del perfil
    /// encima (`[profile.lab.highlight]`), o la de la ventana tal cual.
    fn tab_cfg(&self, profile: &str) -> std::borrow::Cow<'_, Config> {
        if config::has_overrides(&self.cfg, profile) {
            std::borrow::Cow::Owned(config::effective(&self.cfg, profile))
        } else {
            std::borrow::Cow::Borrowed(&self.cfg)
        }
    }

    /// Publica en view.rs la apariencia de la pestaña que se ve: `[appearance]` y `[cursor]` de su
    /// perfil, `[window]` de la ventana. `force`: cambio la config (si no, solo si cambio el perfil).
    fn publish_look(&mut self, force: bool) {
        let p = self.tabs[self.active].shell.profile.clone();
        let own = config::has_overrides(&self.cfg, &p).then_some(p);
        if !force && own == self.look_profile {
            return;
        }
        match &own {
            Some(p) => view::set_look_for(&self.cfg, &config::effective(&self.cfg, p)),
            None => view::set_look(&self.cfg),
        }
        self.look_profile = own;
    }

    /// El estilo de un perfil: el de la ventana, o el suyo si tiene opciones propias
    /// (`[profile.lab.appearance] scheme = ...`).
    fn style_for(&mut self, profile: &str) -> Style {
        if !config::has_overrides(&self.cfg, profile) {
            return self.base.clone();
        }
        if let Some(s) = self.profile_styles.get(profile) {
            return s.clone();
        }
        let l = config::resolve_with(&config::presets::Env::from_env(), config::effective(&self.cfg, profile));
        self.profile_styles.insert(profile.to_string(), l.style.clone());
        l.style
    }

    /// Pone el estilo de la pestaña que se ve (y la paleta de cada pestaña). `force`: cambio la
    /// config (aunque el estilo sea el mismo, se redibuja).
    fn sync_style(&mut self, force: bool) {
        self.publish_look(false);
        let profiles: Vec<String> = self.tabs.iter().map(|t| t.shell.profile.clone()).collect();
        for (i, p) in profiles.iter().enumerate() {
            let pal = self.style_for(p).palette;
            *self.tabs[i].shared.palette.lock().unwrap() = pal;
        }
        let want = self.style_for(&profiles[self.active]);
        if want == self.style {
            if force {
                self.render();
            }
            return;
        }
        let font_changed = want.font_differs(&self.style);
        self.style = want;
        let p = &self.style.palette;
        if self.embed.is_none() {
            os::caption(self.hwnd, p.bg, p.fg, p.light);
        }
        os::dark_menus(!p.light);
        if font_changed {
            self.set_font();
        } else {
            self.render();
        }
    }

    /// Cambio algo de `[hotkey]`: el atajo de esta ventana (si lo tiene o es el repuesto) y el
    /// arranque con Windows (nunca en modo prueba: no se toca el registro).
    fn apply_hotkey(&mut self, old: &Config) {
        if old.hotkey.autostart != self.cfg.hotkey.autostart && !test_mode() {
            if let Err(e) = hotkey::set_autostart(self.cfg.hotkey.autostart) {
                self.set_notice(Some(e));
            }
        }
        if old.hotkey.combo != self.cfg.hotkey.combo && (self.hotkey_held || self.spare.is_some() || self.dropdown) {
            let combo = hotkey::configured(test_mode(), &self.cfg.hotkey.combo).unwrap_or(None);
            if self.hotkey_held {
                hotkey::unregister(self.hwnd);
                self.hotkey_held = false;
            }
            self.hotkey = combo;
            if let Some(c) = combo {
                if hotkey::register(self.hwnd, c) {
                    self.hotkey_held = true;
                } else if self.spare.is_some() {
                    self.hotkey_tries = 0;
                    self.take_hotkey();
                }
            }
        }
        // Dejo de ser desplegable: vuelve a ser una ventana comun.
        if self.dropdown && self.cfg.hotkey.mode != config::sections::window::HotkeyMode::Toggle {
            self.dropdown = false;
        }
    }

    /// El aviso de la config, en todas las pestañas.
    fn set_notice(&mut self, notice: Option<String>) {
        for t in &mut self.tabs {
            t.v.notice = notice.clone();
        }
        self.notice = notice;
    }

    fn write(&mut self, bytes: &[u8]) {
        let t = self.tab();
        if t.exited.is_some() {
            return;
        }
        t.pty.write(bytes);
        let mut emu = t.emu.lock().unwrap();
        // Paquete D: con Enter la shell deja de esperar un comando (shell::reapply).
        if bytes.contains(&b'\r') {
            emu.at_prompt = false;
        }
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
            // Paquete B: `cursor.blink_ms` (sin parpadeo, un periodo de 24 dias).
            let _ = SetTimer(Some(self.hwnd), TIMER_BLINK, view::blink_ms(), None);
        }
    }

    fn new_window(&self) {
        // Un panel de embed no abre ventanas ni pestañas: eso es de Ethereon.
        if self.embed.is_some() {
            return;
        }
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
            highlighter: Some(highlight::for_shell(&shell.name, &self.tab_cfg(&shell.profile))),
            hud: None,
            message: None,
            notice: self.notice.clone(),
            hints: None,
        }
    }

    /// Pestaña nueva a la derecha de la activa, con `shell` (la de la linea de comandos si no se
    /// dice) en la carpeta de la activa.
    fn new_tab(&mut self, shell: Option<pty::Shell>) {
        if self.embed.is_some() {
            return;
        }
        let mut shell = shell.unwrap_or_else(|| self.shell.clone());
        shell.load_from = None;
        if self.tab_cfg(&shell.profile).startup.load_time {
            pty::timed(&mut shell, std::time::SystemTime::now());
        }
        // La carpeta del perfil, o la de la pestaña de la que se abre.
        let cwd = shell.cwd.clone().or_else(|| self.tabs.get(self.active).and_then(|t| t.cwd()).map(PathBuf::from));
        let v = self.view_state(&shell);
        self.next_id += 1;
        let look = self.style_for(&shell.profile);
        // `[cover] tabs = "all"`: tambien en las pestañas nuevas.
        let tab_cfg = self.tab_cfg(&shell.profile).into_owned();
        let recipe = if tab_cfg.cover.tabs == config::sections::cover::Tabs::All {
            cover::fetch::recipe(&tab_cfg, &look, &shell, cwd.as_deref().or(start_dir(&tab_cfg, &shell, None).as_deref()))
        } else {
            None
        };
        let pre = recipe.as_ref().map(|r| pty::Pre::new(r, r.start(self.cols as u16, self.rows as u16)));
        let pal = look.palette;
        match Session::spawn(self.next_id, shell, cwd.as_deref(), self.cols, self.rows, pal, v, Target::new(self.hwnd), WM_WAKE, WM_EXIT, pre) {
            Ok(t) => {
                t.emu.lock().unwrap().set_cover_recipe(recipe);
                let m = self.metrics();
                *t.shared.size.lock().unwrap() = alacritty_terminal::event::WindowSize { num_lines: self.rows as u16, num_cols: self.cols as u16, cell_width: m.cell_w as u16, cell_height: m.cell_h as u16 };
                let at = (self.active + 1).min(self.tabs.len());
                self.tabs.insert(at, t);
                self.activate(at);
            }
            Err(e) => os::error(&e),
        }
    }

    /// Pestaña nueva con un perfil (el menu, la paleta, `new_tab:<id>` en `[keys]`).
    pub(crate) fn new_tab_profile(&mut self, id: &str) {
        match pty::for_profile(&self.cfg, id) {
            Ok(s) => self.new_tab(Some(s)),
            Err(e) => {
                self.set_notice(Some(e));
                self.render();
            }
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
        // Un perfil con su esquema o su fuente.
        if changed {
            self.sync_style(false);
        }
        self.update_focus();
        self.restart_blink();
        self.render();
    }

    /// Cierra la pestaña `i` (y su shell); la ultima cierra la ventana.
    fn close_tab(&mut self, i: usize) {
        // El panel lo cierra Ethereon (`close`).
        if i >= self.tabs.len() || self.embed.is_some() {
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
        match id {
            MENU_NEW_TAB => self.new_tab(None),
            MENU_NEW_WINDOW => self.new_window(),
            MENU_SETTINGS => self.settings_toggle(None),
            MENU_PALETTE => self.palette_open(),
            _ if id >= MENU_PROFILE => {
                let profiles = pty::profiles(&self.cfg);
                if let Some(p) = profiles.get(id - MENU_PROFILE) {
                    let id = p.id.clone();
                    self.new_tab_profile(&id);
                }
            }
            _ => {}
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

    // --- Teclado ---

    /// WM_KEYDOWN / WM_SYSKEYDOWN. Si devuelve true, la tecla ya se atendio y no se traduce a
    /// caracter. Primero los atajos de las pestañas (valen aunque la shell haya terminado o la
    /// busqueda este abierta), despues la busqueda, despues el resto de los atajos (keys.rs) y lo
    /// que queda va a la shell.
    fn on_key(&mut self, vk: u16) -> bool {
        self.renderer.over.typed();
        if !self.focused {
            self.sync_focus();
        }
        self.on_key_with(vk, mods(), altgr())
    }

    /// Settings o la paleta abiertos (y con el foco): la tecla es de ellos. Las que escriben un
    /// caracter vuelven sin atender, asi Windows manda el WM_CHAR. `None`: no estan abiertos.
    fn ui_key(&mut self, vk: u16, m: input::Mods) -> Option<bool> {
        let chary = !m.ctrl && !m.alt && (vk == input::VK_SPACE || (0x30..=0x5A).contains(&vk) || (0x60..=0x6F).contains(&vk) || (0xBA..=0xE2).contains(&vk));
        if self.palette.is_some() {
            return Some(!chary && self.palette_key(vk, m));
        }
        let d = self.drawer.as_ref().filter(|d| d.focused)?;
        // Los atajos de settings y de la paleta valen igual (Ctrl+, y Ctrl+Shift+S cierran).
        if let Some(a @ (keys::Action::Settings | keys::Action::SettingsLive | keys::Action::Palette)) = self.keymap.find(vk, m, true).cloned() {
            if d.record.is_none() {
                return Some(self.run_action(&a));
            }
        }
        let space_on_row = vk == input::VK_SPACE && d.zone == settings::Zone::Rows && d.popup.is_none() && d.edit.is_none();
        if chary && d.record.is_none() && !space_on_row {
            return Some(false);
        }
        Some(self.drawer_key(vk, m))
    }

    /// `on_key` con los modificadores dados (las pruebas los mandan en `WM_TEST`).
    fn on_key_with(&mut self, vk: u16, m: input::Mods, ag: bool) -> bool {
        // Panel de embed: los atajos de Ethereon (`keys`) son de Ethereon, salvo que settings este
        // grabando un atajo.
        if let Some(id) = self.embed.as_ref().map(|e| e.id) {
            if !ag && !self.drawer.as_ref().is_some_and(|d| d.record.is_some()) {
                if let Some(chord) = embed::forwarded(vk, m) {
                    embed::emit(embed::Ev::Key { id, chord });
                    return true;
                }
            }
        }
        // F2 apretada en settings: como estaba antes de abrirlo (hasta soltarla).
        if vk == input::VK_F1 + 1 && self.drawer.as_ref().is_some_and(|d| d.focused) && !m.ctrl && !m.alt {
            self.compare(true);
            return true;
        }
        if let Some(r) = self.ui_key(vk, m) {
            return r;
        }
        if !ag {
            if let Some(a) = self.keymap.find(vk, m, true).cloned() {
                if self.run_action(&a) {
                    return true;
                }
            }
        }
        if self.tab().exited.is_some() {
            if (vk == input::VK_RETURN || vk == input::VK_ESCAPE) && self.embed.is_none() {
                self.close_tab(self.active);
            }
            return true;
        }
        // Paquete C: modo pistas y pegado por confirmar (hints.rs).
        if self.modal_key(vk, m) {
            return true;
        }
        if self.tab().v.search.is_some() {
            return self.search_key(vk, m);
        }
        if !ag {
            if let Some(a) = self.keymap.find(vk, m, false).cloned() {
                if self.run_action(&a) {
                    return true;
                }
            }
        }
        let app_cursor = self.tab().emu.lock().unwrap().term.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = input::key(vk, if ag { input::Mods::default() } else { m }, app_cursor) {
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
        if !self.focused {
            self.sync_focus();
        }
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
        if self.palette.is_some() {
            if !alt {
                self.palette_char(ch);
            }
            return;
        }
        if self.drawer.as_ref().is_some_and(|d| d.focused) {
            if !alt {
                self.drawer_char(ch);
            }
            return;
        }
        if self.tab().exited.is_some() {
            return;
        }
        if self.search_char(ch) {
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
        self.renderer.over.mouse(x, y, (button == 0).then_some(down));
        // Se solto una pestaña que se estaba arrastrando (tabdrag.rs), donde sea.
        if button == 0 && !down && self.tab_drag_end() {
            self.render();
            return;
        }
        // La paleta y settings, encima de todo.
        if button == 0 && self.palette.is_some() && self.palette_button(down, x, y) {
            return;
        }
        if button == 0 && self.drawer.is_some() {
            if self.drawer_button(down, x, y) {
                return;
            }
        } else if self.drawer_contains(x, y) {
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
                        self.link_opened(links::open(&l));
                        self.mouse.down = false;
                        return;
                    }
                }
                self.select_press(col, row, side);
            }
            (0, false) => {
                self.mouse.down = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.select_release();
            }
            (2, true) => self.right_click(),
            _ => {}
        }
    }

    fn on_move(&mut self, x: i32, y: i32) {
        self.mouse.pos = (x, y);
        self.renderer.over.mouse(x, y, None);
        if self.tab_drag_move(x) {
            return;
        }
        if self.palette.is_some() && self.palette_move(x, y) {
            return;
        }
        if self.drawer.is_some() && !self.mouse.down && self.drawer_move(x, y) {
            if self.tab().v.link.is_some() {
                self.tab_mut().v.link = None;
            }
            self.set_hover(None);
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
            self.select_drag(y, col, row, side);
            return;
        }
        let link = links::link_at(&self.tab().emu.lock().unwrap().term, col, row);
        if link != self.tab().v.link {
            self.tab_mut().v.link = link;
            if self.notice.as_deref().is_some_and(|n| n.starts_with(LINK_NOTICE)) {
                self.set_notice(None);
            }
            self.render();
        }
    }

    /// Si un enlace no se abrio, dice por que (hasta que el mouse sale del enlace).
    fn link_opened(&mut self, r: Result<(), String>) {
        if let Err(why) = r {
            self.set_notice(Some(format!("{LINK_NOTICE}: {why}")));
            self.render();
        }
    }

    fn on_wheel(&mut self, delta: i32, x: i32, y: i32) {
        if self.palette.is_some() {
            self.palette_wheel(delta);
            return;
        }
        if self.drawer.is_some() && self.drawer_wheel(delta, x, y) {
            return;
        }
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
        // 120 = una muesca = `[terminal] wheel_lines` lineas (3; paquete C).
        let per = self.cfg.terminal.wheel_lines.max(1) as i32;
        let step = (120 / per).max(1);
        let notches = self.mouse.wheel / step;
        if notches == 0 {
            return;
        }
        self.mouse.wheel -= notches * step;
        let (col, row, _) = self.cell_at(x, y);
        if let Some(mode) = self.reporting() {
            for _ in 0..notches.unsigned_abs().div_ceil(per as u32) {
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
            TIMER_REVEAL => self.embed_reveal(),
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
                self.sync_focus();
                self.sync_covered();
                self.sync_online();
                // Si avisaron durante un movimiento o cambio de tamaño (WM_GPU_READY lo deja).
                self.try_gpu();
                // Un panel no recibe WM_DPICHANGED: se mira aca (y con cada `bounds`).
                self.embed_dpi();
                let mut dirty = self.tab().emu.lock().unwrap().tick();
                // Las pestañas siguen la carpeta de su shell.
                for t in &mut self.tabs {
                    dirty |= t.update_label();
                }
                if dirty {
                    self.render();
                }
                self.sync_overlay();
                // Un overlay que se quedo sin su proximo cuadro (cuando tocaba armarlo la ventana no
                // se veia: Ethereon minimizado o en la bandeja) sigue andando.
                if !self.frame_pending {
                    self.arm_live();
                }
                // etherm.toml y lo que nombra (athanor, un esquema): ~15 µs por archivo.
                let st = self.watch.stamp();
                if st != self.stamp {
                    self.reload_config(st);
                }
                if self.hud.on {
                    self.update_hud();
                }
                if self.tab().scrollbar_until.is_some_and(|t| t <= Instant::now()) {
                    self.tab_mut().scrollbar_until = None;
                    self.render();
                }
            }
            TIMER_FLASH => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_FLASH);
                }
                self.render();
            }
            TIMER_SAVE => {
                if self.edits.as_ref().and_then(|e| e.save_due).is_some_and(|t| t <= Instant::now() + Duration::from_millis(20)) {
                    self.save_now();
                    self.render();
                }
            }
            TIMER_ANIM => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                }
                self.render();
            }
            TIMER_PREVIEW => self.prompt_preview(),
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
        // El overlay va solo con la placa de video: ya, sin esperar al tick (lo preparo `prewarm`).
        self.sync_overlay();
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
        let toggle = self.cfg.hotkey.mode == config::sections::window::HotkeyMode::Toggle;
        if self.dropdown || (toggle && self.spare.is_some()) {
            self.dropdown_toggle();
            return;
        }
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

    /// `[hotkey] mode = "toggle"`: la primera vez el repuesto se vuelve la ventana desplegable (deja
    /// el pipe, no lanza otro repuesto y se queda con el atajo); despues cada pulsacion la baja o la
    /// esconde.
    fn dropdown_toggle(&mut self) {
        if !self.dropdown {
            self.dropdown = true;
            trace::mark("dropdown");
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_SPARE);
                let _ = KillTimer(Some(self.hwnd), TIMER_HOTKEY);
            }
            if self.spare.take().is_some_and(|m| m != spare_minute()) {
                self.refresh_spare();
            }
            std::thread::spawn(spare::retire);
            self.dropdown_show();
            return;
        }
        let visible = unsafe { IsWindowVisible(self.hwnd) }.as_bool();
        let front = unsafe { GetForegroundWindow() } == self.hwnd;
        if visible && (front || test_mode()) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        } else {
            self.dropdown_show();
        }
    }

    /// Arriba de todo en el monitor del mouse, del ancho del area de trabajo y `toggle_height` de
    /// alto. En modo prueba, sin activarse y al fondo.
    fn dropdown_show(&mut self) {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return;
            }
            let wa = mi.rcWork;
            let h = ((wa.bottom - wa.top) as f32 * self.cfg.hotkey.toggle_height.clamp(0.2, 1.0)) as i32;
            if IsZoomed(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            if test_mode() {
                let _ = SetWindowPos(self.hwnd, Some(HWND_BOTTOM), wa.left, wa.top, wa.right - wa.left, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), wa.left, wa.top, wa.right - wa.left, h, SWP_SHOWWINDOW);
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
        trace::mark("window-shown");
        self.render();
    }

    /// El repuesto se muestra: con el cover al dia (el reloj y la carta), le pide a la shell que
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
            self.arm_live();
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
            let msg = "Etherm is waiting in the background, but its shortcut is taken by another program.\n\nChoose another one in Settings (Ctrl+,) > Startup & hotkey.".to_string();
            std::thread::spawn(move || os::error(&msg));
        }
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_HOTKEY, if self.hotkey_tries < 8 { 250 } else { 5000 }, None);
        }
    }

    /// Otro repuesto pide el atajo: si esta ventana lo tiene, lo suelta y se lo da.
    fn give_hotkey(&mut self, to: HWND) {
        // La desplegable se queda con su atajo.
        if self.dropdown {
            return;
        }
        if self.hotkey_held {
            hotkey::unregister(self.hwnd);
            self.hotkey_held = false;
        }
        unsafe {
            let _ = PostMessageW(Some(to), WM_TAKE_HOTKEY, WPARAM(0), LPARAM(0));
        }
    }

    /// Pone al dia el cover (reloj, barras, carta) y el prompt del repuesto.
    fn refresh_spare(&mut self) {
        if self.spare.is_some() {
            self.spare = Some(spare_minute());
        }
        let t = self.tab();
        if !cover::is_powershell(&t.shell.name) || t.exited.is_some() {
            return;
        }
        // PSReadLine vuelve a dibujar el prompt con esta tecla (Ctrl+Alt+Shift+F12, ver el
        // bloque etherm-perf del perfil); sin ese bloque la tecla no hace nada.
        t.pty.write(b"\x1b[24;8~");
        let (emu, id, shell, cwd) = (t.emu.clone(), t.id, t.shell.clone(), start_dir(&self.cfg, &t.shell, None));
        // Para la grilla como esta (la del cover que ya esta en pantalla), no la de la config.
        let (cols, rows) = (self.cols.min(u16::MAX as usize) as u16, self.rows.min(u16::MAX as usize) as u16);
        let hwnd = self.hwnd.0 as isize;
        let cfg = self.tab_cfg(&shell.profile).into_owned();
        let look = self.style_for(&shell.profile);
        std::thread::spawn(move || {
            if let Some(bytes) = cover::start(&cfg, &look, &shell, cwd.as_deref(), cols, rows).wait() {
                // En el mismo lugar, sin mover el cursor de la shell. Las filas que vuelve a escribir
                // pierden su numero de fila del cover (`Emu::resize`): se lo vuelve a poner.
                let mut e = emu.lock().unwrap();
                e.feed(b"\x1b7");
                e.feed(&bytes);
                e.mark_cover();
                e.feed(b"\x1b8");
                e.keep_cover(bytes, cols as usize, rows as usize);
                drop(e);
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
        if let Some(e) = self.embed.as_ref() {
            // Ethereon decide (como con sus pestañas locales); el panel queda con el aviso.
            let pid = e.id;
            if code == pty::SPAWN_FAILED {
                let msg = pty::ERROR.lock().unwrap().clone().unwrap_or_else(|| "Could not start the shell.".into());
                embed::emit(embed::Ev::Error { id: Some(pid), message: msg.clone() });
                self.tabs[i].v.message = Some(msg);
            } else {
                self.tabs[i].v.message = Some(format!("{} exited with code {}.", self.tabs[i].shell.name, code as i32));
            }
            self.tabs[i].exited = Some(code);
            embed::emit(embed::Ev::Exit { id: pid, code: code as i32 as i64 });
            self.render();
            return;
        }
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
        // Con el foco esta adelante: el overlay sigue ya, sin esperar a TIMER_TICK (el render de
        // abajo lo vuelve a armar).
        if focused {
            self.covered = false;
        }
        if let Some(e) = self.embed.as_mut() {
            // Lo pidio Ethereon (`focus`): no hace falta avisarle. Al perderlo, lo que quedo
            // anotado se descarta (un WM_SETFOCUS que no se llego a atender).
            let quiet = embed::quiet_focus(self.hwnd);
            if focused && !quiet {
                embed::emit(embed::Ev::Focus { id: e.id });
            }
        }
        // La desplegable se esconde cuando se va el foco (como la consola de un juego).
        if !focused && self.dropdown && !test_mode() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        let f = focused && !self.drawer.as_ref().is_some_and(|d| d.focused) && self.palette.is_none();
        let t = self.tab_mut();
        t.v.focused = f;
        t.v.cursor_on = true;
        if t.emu.lock().unwrap().term.mode().contains(TermMode::FOCUS_IN_OUT) {
            t.pty.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
        if focused {
            self.restart_blink();
        }
        self.render();
    }

    /// Los covers online: la config y si aca corre algo (online/link.rs). El repuesto oculto y un panel sin
    /// ventana no cuentan: ahi no hay nadie.
    fn sync_online(&mut self) {
        if self.spare.is_some() || self.embed.as_ref().is_some_and(|e| e.orphan) {
            return;
        }
        online::link::sync(&self.cfg.online, self.renderer.over.busy());
        self.online_status();
    }

    /// Si la tapa entera otra ventana (un juego en pantalla completa): el overlay para y, al
    /// destaparse, sigue desde donde va su reloj.
    fn sync_covered(&mut self) {
        self.renderer.over.resting = os::resting();
        let covered = self.embed.as_ref().is_none_or(|e| !e.orphan) && os::covered(self.hwnd);
        if covered != self.covered {
            self.covered = covered;
            if !covered {
                self.arm_live();
            }
        }
    }

    /// Si lo que cree tener no es lo que tiene: un WM_SETFOCUS que llego con la app ocupada se
    /// pierde, y el `blur` de Ethereon puede llegar despues de que el foco volvio al panel. Sin
    /// esto el cursor quedaba hueco mientras se escribia, hasta cambiar de pestaña.
    fn sync_focus(&mut self) {
        if self.embed.as_ref().is_some_and(|e| e.orphan) || !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            return;
        }
        let has = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() } == self.hwnd;
        if has != self.focused {
            self.on_focus(has);
        }
    }

    fn on_dpi(&mut self, dpi: u32, suggested: &RECT) {
        self.dpi = dpi;
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, suggested.left, suggested.top, suggested.right - suggested.left, suggested.bottom - suggested.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        // Primero el tamaño y despues la fuente: al reves la grilla se acomoda dos veces (la fuente nueva
        // en el tamaño viejo), y con cada una la shell y lo que corre adentro vuelven a dibujar todo.
        self.take_size();
        self.set_font();
        self.on_size();
    }
}

/// Settings y la paleta de comandos: dibujo, comparar y el acceso de las pruebas.
impl App {
    /// Settings y la paleta encima de la barra y la terminal (aparecen en 180 / 160 ms).
    fn ui_overlays(&mut self, g: Geom) {
        let ease = |t: f32| 1.0 - (1.0 - t).powi(3);
        let mut again = false;
        if let Some(mut d) = self.drawer.take() {
            let t = if d.anim { (d.opened.elapsed().as_secs_f32() / settings::draw::ANIM.as_secs_f32()).min(1.0) } else { 1.0 };
            again |= t < 1.0;
            let start = self.quads.len();
            let cx = settings::draw::Ctx { cfg: &self.cfg, base: &self.base, edits: self.edits.as_deref(), keymap: &self.keymap, pal: &self.style.palette };
            settings::draw::draw(&mut d, &mut self.renderer, &mut self.quads, g, &cx, ease(t));
            fade(&mut self.quads[start..], ease(t));
            self.drawer = Some(d);
        }
        if let Some(mut p) = self.palette.take() {
            let t = if p.anim { (p.opened.elapsed().as_secs_f32() / 0.16).min(1.0) } else { 1.0 };
            again |= t < 1.0;
            let start = self.quads.len();
            palette::draw(&mut p, &mut self.renderer, &mut self.quads, g, &self.style.palette, ease(t));
            fade(&mut self.quads[start..], ease(t));
            self.palette = Some(p);
        }
        if again {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_ANIM, 8, None);
            }
        }
    }

    /// "Hold to compare": mientras se mantiene F2 (o el boton Compare), la ventana se ve como
    /// antes de abrir settings.
    pub(crate) fn compare(&mut self, on: bool) {
        if on == self.comparing || (on && self.drawer.is_none()) {
            return;
        }
        let Some((start, committed)) = self.edits.as_ref().map(|e| (e.start.clone(), e.committed.clone())) else { return };
        self.comparing = on;
        if let Some(d) = self.drawer.as_mut() {
            d.comparing = on;
        }
        self.show_cfg(if on { start } else { committed });
        self.render();
    }

    /// `WM_TEST` (solo con ETHERM_TEST=1, ver su definicion).
    fn on_test(&mut self, cmd: usize, arg: isize) {
        match cmd {
            1 => {
                let sec = (arg > 0).then(|| config::Section::ALL.get(arg as usize - 1).copied()).flatten();
                self.settings_open(sec);
            }
            2 => self.palette_open(),
            3 => {
                let (vk, mm) = ((arg & 0xFFFF) as u16, (arg >> 16) as u32);
                let m = input::Mods { shift: mm & 1 != 0, ctrl: mm & 2 != 0, alt: mm & 4 != 0 };
                let _ = self.on_key_with(vk, m, false);
            }
            4 => {
                self.palette_close(true);
                self.settings_close();
            }
            5 => {
                if let Some(d) = self.drawer.as_mut() {
                    d.set_mode(!d.mode());
                }
                self.render();
            }
            6 => self.compare(arg != 0),
            // Como soltar ese archivo en la ventana.
            7 => {
                if let Some(p) = std::env::var_os("ETHERM_TEST_DROP") {
                    self.import_files(&[PathBuf::from(p)]);
                }
            }
            _ => {}
        }
    }
}

/// Multiplica el alfa de lo que se esta mostrando (aparecer de a poco).
fn fade(q: &mut [Quad], t: f32) {
    if t >= 1.0 {
        return;
    }
    let f = |c: u32| ((((c >> 24) as f32 * t).round() as u32) << 24) | (c & 0xFF_FFFF);
    for x in q {
        x.fill = f(x.fill);
        x.border = f(x.border);
        x.tint = f(x.tint);
        x.fill2 = f(x.fill2);
    }
}

const MENU_NEW_TAB: usize = 1;
const MENU_NEW_WINDOW: usize = 2;
const MENU_SETTINGS: usize = 3;
const MENU_PALETTE: usize = 4;
/// Los perfiles: este mas su lugar en `pty::profiles`.
const MENU_PROFILE: usize = 100;

/// El menu del boton de la izquierda, debajo del boton: pestaña nueva, un item por perfil (los de
/// siempre y los de `[profile.*]`), ventana nueva, settings y la paleta. Devuelve lo elegido (0:
/// nada). Cada item muestra su atajo de ahora.
unsafe fn show_menu(hwnd: HWND, x: i32, y: i32, profiles: &[(String, String)], keys: &keys::Keymap) -> usize {
    let Ok(menu) = CreatePopupMenu() else { return 0 };
    let key = |a: keys::Action| keys.chords_of(&a).first().map(|c| format!("\t{}", c.label())).unwrap_or_default();
    let mut items: Vec<(usize, String)> = vec![(MENU_NEW_TAB, format!("New tab{}", key(keys::Action::NewTab))), (0, String::new())];
    for (i, (id, name)) in profiles.iter().enumerate() {
        items.push((MENU_PROFILE + i, format!("{name}{}", key(keys::Action::NewTabProfile(id.clone())))));
    }
    items.push((0, String::new()));
    items.push((MENU_NEW_WINDOW, format!("New window{}", key(keys::Action::NewWindow))));
    items.push((0, String::new()));
    items.push((MENU_SETTINGS, format!("Settings{}", key(keys::Action::Settings))));
    items.push((MENU_PALETTE, format!("Command palette{}", key(keys::Action::Palette))));
    for (id, text) in items {
        if id == 0 {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        } else {
            let _ = AppendMenuW(menu, MF_STRING, id, &HSTRING::from(text.as_str()));
        }
    }
    let mut p = POINT { x, y };
    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut p);
    let r = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
    let _ = DestroyMenu(menu);
    r.0 as usize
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
    let bar = Geom { s, w: rc.right as u32, h: rc.bottom as u32, bare: false }.bar_height() as i32;
    if p.y >= bar {
        return HTCLIENT;
    }
    match with_app_for(hwnd, |a| a.chrome.hit(p.x, p.y)) {
        Some(Some(Hit::Max)) => HTMAXBUTTON,
        Some(Some(_)) => HTCLIENT,
        _ => HTCAPTION,
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        dragdrop::revoke(hwnd);
    }
    let handled = match msg {
        // Soltar archivos (dragdrop.rs): se registra con la ventana ya creada y se saca antes de
        // destruirla. Sus avisos no pasan por la app: llaman ellos a `with_app_for`.
        WM_CREATE => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_DROP_REGISTER, WPARAM(0), LPARAM(0));
            }
            None
        }
        WM_DROP_REGISTER => {
            dragdrop::register(hwnd);
            Some(())
        }
        WM_DRAG_END => with_app_for(hwnd, |a| a.drag_leave()),
        WM_TIMER if wp.0 == TIMER_DROP_FOCUS => {
            dragdrop::focus_after_drop(hwnd);
            Some(())
        }
        WM_TEST if test_mode() && wp.0 == 8 => {
            dragdrop::test(hwnd, lp.0);
            Some(())
        }
        WM_WAKE | WM_EXIT | WM_OVERLAY | WM_SETTINGS_WAKE | WM_GPU_READY | WM_RESIZE_LATER | WM_SPARE if app_of(hwnd).is_some_and(|a| a.try_borrow_mut().is_err()) => {
            later(hwnd, msg, wp, lp);
            Some(())
        }
        WM_WAKE => with_app_for(hwnd, |a| a.on_wake(wp.0)),
        WM_ENTERSIZEMOVE => with_app_for(hwnd, |a| a.in_modal = true),
        WM_EXITSIZEMOVE => with_app_for(hwnd, |a| {
            a.in_modal = false;
            a.interval = refresh_interval(hwnd);
            // La de `--settings` abre la proxima vez como quedo.
            if a.settings_only {
                settings::winplace::remember(hwnd);
            }
        }),
        WM_EXIT => with_app_for(hwnd, |a| a.on_exit(lp.0 as usize, wp.0 as u32)),
        WM_RESIZE_LATER => with_app_for(hwnd, |a| a.on_size()),
        WM_SPARE => with_app_for(hwnd, |a| a.on_spare()),
        WM_HOTKEY if wp.0 == hotkey::ID as usize => with_app_for(hwnd, |a| a.on_hotkey()),
        WM_GIVE_HOTKEY => with_app_for(hwnd, |a| a.give_hotkey(HWND(wp.0 as *mut _))),
        WM_GPU_READY => with_app_for(hwnd, |a| a.try_gpu()),
        WM_OVERLAY => with_app_for(hwnd, |a| a.sync_overlay()),
        WM_TAKE_HOTKEY => with_app_for(hwnd, |a| a.take_hotkey()),
        WM_SETTINGS_WAKE => with_app_for(hwnd, |a| {
            a.palette_fonts();
            a.settings_fonts();
            a.prompt_arrived();
            a.cover_arrived();
            a.render();
        }),
        WM_TEST if test_mode() => with_app_for(hwnd, |a| a.on_test(wp.0, lp.0)),
        // F2 suelta: termina la comparacion.
        WM_KEYUP if wp.0 == 0x71 => with_app_for(hwnd, |a| a.compare(false)),
        WM_DROPFILES => {
            let files = unsafe { dropped(windows::Win32::UI::Shell::HDROP(wp.0 as *mut _)) };
            with_app_for(hwnd, |a| a.import_files(&files))
        }
        WM_SHOW_MENU => {
            // Debajo del boton, alineado con su borde izquierdo.
            let at = with_app_for(hwnd, |a| {
                let s = a.dpi as f32 / 96.0;
                let profiles: Vec<(String, String)> = pty::profiles(&a.cfg).into_iter().map(|p| (p.id, p.name)).collect();
                ((6.0 * s).round() as i32, a.geom().bar_height() as i32, profiles, a.keymap.clone())
            });
            if let Some((x, y, profiles, keymap)) = at {
                let id = unsafe { show_menu(hwnd, x, y, &profiles, &keymap) };
                with_app_for(hwnd, |a| {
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
        // Un panel de embed es todo terminal (nada de mover ni cambiar el tamaño desde aca).
        WM_NCHITTEST if embed::active() => return LRESULT(HTCLIENT as isize),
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
            with_app_for(hwnd, |a| a.set_hover(on_max.then_some(Hit::Max)));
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
        WM_NCMOUSELEAVE | WM_MOUSELEAVE_ => with_app_for(hwnd, |a| {
            a.chrome.pressed = None;
            if msg == WM_MOUSELEAVE_ {
                // Para el overlay el mouse ya no esta: si no, un diseño seguia mirando el ultimo lugar.
                a.renderer.over.mouse_left();
            }
            a.set_hover(None);
        }),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTMAXBUTTON => with_app_for(hwnd, |a| a.chrome.pressed = Some(Hit::Max)),
        WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => with_app_for(hwnd, |a| {
            if a.chrome.pressed.take() == Some(Hit::Max) {
                a.chrome_action(Hit::Max);
            }
        }),
        WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => Some(()),
        WM_SIZE => {
            if with_app_for(hwnd, |a| a.on_size()).is_none() {
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_RESIZE_LATER, WPARAM(0), LPARAM(0));
                }
            }
            Some(())
        }
        WM_PAINT => {
            with_app_for(hwnd, |a| a.render());
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            Some(())
        }
        WM_ERASEBKGND => return LRESULT(1),
        // Paquete B: Windows paso a modo claro u oscuro: `appearance.scheme_light`.
        WM_SETTINGCHANGE => {
            with_app_for(hwnd, |a| {
                if !a.cfg.appearance.scheme_light.is_empty() {
                    let st = a.watch.stamp();
                    a.reload_config(st);
                }
            });
            None
        }
        WM_TIMER => with_app_for(hwnd, |a| a.on_timer(wp.0)),
        WM_CHAR => with_app_for(hwnd, |a| a.on_char(wp.0 as u16, false)),
        WM_SYSCHAR => with_app_for(hwnd, |a| a.on_char(wp.0 as u16, true)),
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
            // Un clic en un panel de embed le da el foco del teclado (Windows no lo hace solo).
            if down && embed::active() && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() } != hwnd {
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd));
                }
            }
            with_app_for(hwnd, |a| a.on_button(b, down, x, y))
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lp);
            with_app_for(hwnd, |a| a.on_move(x, y))
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            let (sx, sy) = lparam_xy(lp);
            let mut p = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut p);
            }
            with_app_for(hwnd, |a| a.on_wheel(delta, p.x, p.y))
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(hwnd, &mut p);
            }
            // En la barra, settings y la paleta, la flecha; en la terminal, la I (o la mano sobre un enlace).
            let cursor = with_app_for(hwnd, |a| if a.in_bar(p.y) || a.drawer_contains(p.x, p.y) || a.palette.as_ref().is_some_and(|q| !q.hits.is_empty() && q.hits[0].1[0] <= p.x as f32 && p.x as f32 <= q.hits[0].1[2] && q.hits[0].1[1] <= p.y as f32 && p.y as f32 <= q.hits[0].1[3]) { IDC_ARROW } else if a.tab().v.link.is_some() { IDC_HAND } else { IDC_IBEAM }).unwrap_or(IDC_IBEAM);
            unsafe {
                if let Ok(c) = LoadCursorW(None, cursor) {
                    SetCursor(Some(c));
                }
            }
            return LRESULT(1);
        }
        WM_SETFOCUS => with_app_for(hwnd, |a| a.on_focus(true)),
        WM_KILLFOCUS => with_app_for(hwnd, |a| a.on_focus(false)),
        WM_DPICHANGED => {
            let rc = unsafe { *(lp.0 as *const RECT) };
            with_app_for(hwnd, |a| a.on_dpi((wp.0 & 0xFFFF) as u32, &rc))
        }
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: 360, y: 180 };
            // La de `--settings`: que entre el cajon entero.
            if SETTINGS_ONLY.load(Ordering::Relaxed) {
                let s = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
                info.ptMinTrackSize = POINT { x: (settings::winplace::MIN_W * s).round() as i32, y: (settings::winplace::MIN_H * s).round() as i32 };
            }
            Some(())
        }
        WM_CLOSE => {
            trace::mark("close");
            if SETTINGS_ONLY.load(Ordering::Relaxed) {
                settings::winplace::remember(hwnd);
            }
            with_app_for(hwnd, |a| {
                a.save_pending();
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
        WM_DESTROY if embed::active() => {
            embed::on_destroy(hwnd);
            Some(())
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            Some(())
        }
        // Un panel de embed: la ventana de Ethereon cambio de monitor.
        // El `bounds` con el tamaño nuevo esta por llegar: la escala se toma con el, y la grilla se acomoda
        // una vez sola. Si no llega, la toma TIMER_TICK (250 ms).
        WM_DPICHANGED_AFTERPARENT_ => Some(()),
        _ => None,
    };
    if handled.is_some() {
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
}

/// ETHERM_TEST=1: ventana de prueba, nunca toma el foco (ver `run`).
/// Minutos desde 1970 (lo que cambia el reloj del cover y del prompt).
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

/// La ventana es la de `etherm --settings` (para lo que se mira antes de que exista `App`).
static SETTINGS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// La config que se leyo en otro hilo (o, si no se pudo crear el hilo, ahora).
fn loaded(h: &mut Option<std::thread::JoinHandle<config::Loaded>>) -> config::Loaded {
    h.take().and_then(|h| h.join().ok()).unwrap_or_else(|| config::load_all(None))
}

fn run() -> Result<(), String> {
    // La config se lee en otro hilo mientras arranca el resto (~0.5 ms de archivos: etherm.toml y
    // los de athanor); la ventana la espera recien al usarla. Si el arranque termina antes (el
    // repuesto toma el pedido, --print-config), el hilo se descarta con el proceso.
    // Paquete D: shell::sync deja shell/etherm.ps1 al dia antes de que la shell lo lea (sin opciones de
    // shell, un `metadata`).
    let mut loading = std::thread::Builder::new()
        .name("config".into())
        .spawn(|| {
            let l = config::load_all(None);
            shell::sync(&l.cfg, &l.style.palette);
            l
        })
        .ok();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    // Etherm tampoco: en bateria Windows le baja la velocidad a lo que no esta en primer plano.
    pty::full_speed(std::process::id());
    // Ctrl+C prendido para las shells: si quien abrio Etherm lo tenia apagado (un proceso de otro
    // grupo, un script, Claude Code), las shells lo heredaban y Ctrl+C no cortaba lo que corria (`ping -t`).
    unsafe {
        let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(None, false);
    }
    // etherm [shell] [--cwd carpeta]
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // --online: el proceso que tiene la conexion con los demas (online/host.rs), sin ventana. Antes que
    // todo lo demas: no abre shells ni la placa de video.
    if args.first().is_some_and(|a| a == "--online") {
        online::run();
        return Ok(());
    }
    // --embed <hwnd>: paneles adentro de Ethereon, manejados por stdin / stdout (embed.rs).
    if let Some(i) = args.iter().position(|a| a == "--embed") {
        let parent = args.get(i + 1).and_then(|h| h.parse::<u64>().ok()).ok_or("--embed needs the parent window (a number).")?;
        return embed::run(parent, loading.take());
    }
    let mut cwd: Option<PathBuf> = None;
    if let Some(i) = args.iter().position(|a| a == "--cwd") {
        if i + 1 < args.len() {
            cwd = Some(PathBuf::from(args.remove(i + 1)));
        }
        args.remove(i);
    }
    // --hud: arranca con el panel de rendimiento (Ctrl+Shift+F12 lo prende y apaga).
    let hud = args.iter().position(|a| a == "--hud").map(|i| args.remove(i)).is_some();
    // --settings: una ventana con settings abierto y la muestra fija en la grilla; cerrar settings
    // la cierra (el boton de Settings → Etherm de Ethereon). Lo que se cambia se guarda en
    // etherm.toml y lo toman tambien las pestañas de Etherm abiertas en Ethereon.
    let settings_only = args.iter().position(|a| a == "--settings").map(|i| args.remove(i)).is_some();
    // --print-config [--defaults] [archivo]: la referencia comentada de etherm.toml (con los valores
    // de ahora o los por defecto) al archivo o a la salida; no hace nada mas. PowerShell no redirige
    // la salida de una app de ventana (`> archivo` queda vacio): por eso el archivo.
    if let Some(i) = args.iter().position(|a| a == "--print-config") {
        let defaults = args.iter().any(|a| a == "--defaults");
        let cfg = if defaults { Config::default() } else { loaded(&mut loading).cfg };
        let text = config::file::print_config(&cfg, defaults);
        return match args.iter().skip(i + 1).find(|a| *a != "--defaults") {
            Some(path) => std::fs::write(path, text).map_err(|e| format!("{path}: {e}")),
            None => {
                os::print(&text);
                Ok(())
            }
        };
    }
    // --export-config [archivo]: las opciones como JSON (config/json.rs), para llevarlas a otra
    // instalacion. --import-config <archivo>: las reemplaza con las de ese JSON (etherm.toml queda con
    // sus comentarios; las ventanas abiertas lo recargan solas).
    if let Some(i) = args.iter().position(|a| a == "--export-config") {
        let text = config::json::to_text(&loaded(&mut loading).cfg);
        return match args.get(i + 1) {
            Some(path) => std::fs::write(path, text).map_err(|e| format!("{path}: {e}")),
            None => {
                os::print(&text);
                Ok(())
            }
        };
    }
    if let Some(i) = args.iter().position(|a| a == "--import-config") {
        let path = args.get(i + 1).ok_or("--import-config needs a JSON file.")?;
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let (cfg, issues) = config::json::parse(&text);
        if let Some(e) = issues.iter().find(|i| i.error) {
            let at = if e.line > 0 { format!(":{}:{}", e.line, e.col) } else { String::new() };
            return Err(format!("{path}{at}: {}", e.message));
        }
        let l = loaded(&mut loading);
        // Con errores no se sabe que tiene, y quedarian opciones de antes sin reemplazar.
        if let Some(e) = l.issues.iter().find(|i| i.error && i.file == config::file::FILE) {
            return Err(format!("Nothing imported, fix this first: {e}"));
        }
        let dir = config::config_dir().ok_or("No configuration folder (USERPROFILE is not set).")?;
        config::file::save_changes(&dir.join(config::file::FILE), &l.cfg, &cfg)?;
        if dir.join(config::json::FILE).is_file() {
            config::json::write(&dir, &cfg)?;
        }
        return Ok(());
    }
    // --check-design <nombre|carpeta>: prueba un diseño de cover y overlay (cover/check.rs). El
    // resultado es el codigo de salida: sin cuadros de dialogo.
    if let Some(i) = args.iter().position(|a| a == "--check-design") {
        let l = loaded(&mut loading);
        let (text, ok) = cover::check::run(&args[i + 1..], &l.cfg, &l.style);
        os::print(&text);
        std::process::exit(if ok { 0 } else { 1 });
    }
    // Paquete D: --connect-profile / --disconnect-profile [--yes], --shell-sample <archivo> (shell::cli).
    if let Some(r) = shell::cli(&args) {
        return r;
    }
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
    } else if args.is_empty() && cwd.is_none() && !hud && !settings_only && std::env::var_os("ETHERM_NO_SPARE").is_none() {
        let req = spare::Request { test: test_mode(), trace: std::env::var_os("ETHERM_STARTUP_TRACE"), quit: false };
        if spare::hand_off(&req) {
            trace::mark("handed-off");
            return Ok(());
        }
    }
    trace::mark("config-start");
    let loaded = loaded(&mut loading);
    // Paquete B: la apariencia, antes de medir la ventana y de crear su cadena de intercambio.
    view::set_look(&loaded.cfg);
    emu::set_options(&loaded.cfg); // paquete C (emu.rs)
    let style = loaded.style.clone();
    trace::mark("config");
    // La shell: la del argumento (un perfil o `-- programa`) o el perfil por defecto.
    let shell = startup_shell(&args, &loaded.cfg)?;
    // Un perfil con opciones propias (`etherm lab`): su apariencia y su resaltado desde el primer
    // cuadro (su estilo, mas abajo). Sin ellas (lo comun), nada de esto.
    let own = config::has_overrides(&loaded.cfg, &shell.profile).then(|| config::effective(&loaded.cfg, &shell.profile));
    let look_profile = own.as_ref().map(|_| shell.profile.clone());
    if let Some(c) = &own {
        view::set_look_for(&loaded.cfg, c);
    }
    let (cols, rows) = (style.cols as usize, style.rows as usize);

    // El arranque en paralelo (docs/etherm-perf.md): lo mas lento es la shell (PowerShell tarda
    // en tener prompt) y despues Direct3D, asi que van primero y en otros hilos; la ventana se
    // crea mientras tanto y el primer cuadro sale apenas esta el renderer.
    // 1. Cover de athanor en otro hilo (ver cover.rs); la shell lo espera para abrir debajo.
    let cwd = start_dir(&loaded.cfg, &shell, cwd);
    let cover_on = loaded.cfg.startup.cover != config::sections::window::Cover::Off && !settings_only;
    // La receta queda en la pestaña: un clear vuelve a dibujar el cover (`[cover] keep_on_clear`).
    let recipe = if cover_on { cover::fetch::recipe(own.as_ref().unwrap_or(&loaded.cfg), &style, &shell, cwd.as_deref()) } else { None };
    let pre = recipe.as_ref().map(|r| pty::Pre::new(r, r.start(style.cols, style.rows)));
    // 2. La shell de la primera pestaña: avisa a la ventana cuando exista (Target).
    let target = Target::later();
    let notice = loaded.message();
    let v = ViewState { focused: true, cursor_on: true, link: None, search: None, highlighter: None, hud: None, message: None, notice: notice.clone(), hints: None };
    // Un perfil con su esquema o su fuente arranca con ellos.
    let (style, first_pal) = if let Some(c) = &own {
        let l = config::resolve_with(&config::presets::Env::from_env(), c.clone());
        let pal = l.style.palette.clone();
        (l.style, pal)
    } else {
        (style, loaded.style.palette.clone())
    };
    // El overlay del diseño, para empezar a prepararlo apenas este la placa de video (`prewarm`):
    // la misma carpeta y los mismos colores que va a pedir `sync_overlay`.
    let early = (if settings_only { Vec::new() } else { cover::overlay::wanted(&loaded.cfg) }, style.palette.clone());
    // `[startup] load_time`: la primera pestaña cuenta desde que arranco el proceso.
    let mut first_shell = shell.clone();
    if own.as_ref().unwrap_or(&loaded.cfg).startup.load_time {
        pty::timed(&mut first_shell, pty::process_start());
    }
    let mut first = Session::spawn(0, first_shell, cwd.as_deref(), cols, rows, first_pal, v, target.clone(), WM_WAKE, WM_EXIT, pre)?;
    first.emu.lock().unwrap().set_cover_recipe(recipe);
    trace::mark("shell-started");
    // 3. Direct3D, DirectWrite y los atlas, con la escala del monitor principal (donde abre la ventana).
    let dpi0 = primary_dpi();
    let style2 = style.clone();
    // Arranque comun: el primer cuadro con WARP (el dispositivo se crea en ~12 ms) y la placa de
    // video, que con el driver de NVIDIA tarda ~160 ms, se prepara al lado; la ventana pasa a ella en
    // el primer tick despues de que este lista (`switch_gpu`). El repuesto no apura: placa de video.
    // ETHERM_WARP=1: WARP siempre. ETHERM_WARP=0: la placa de video desde el principio.
    // [startup] gpu: Graphics card = como ETHERM_WARP=0; Software = WARP siempre.
    use config::sections::window::Gpu;
    let warp_env = std::env::var("ETHERM_WARP").ok();
    let gpu = loaded.cfg.startup.gpu;
    let kind = if gpu == Gpu::Warp { render::Kind::Warp } else if resident || warp_env.is_some() || gpu == Gpu::Gpu { render::Kind::Gpu } else { render::Kind::Warp };
    let switch = gpu != Gpu::Warp;
    let gpu_target = target.clone();
    let prep = std::thread::Builder::new()
        .name("renderer".into())
        .spawn(move || {
            let p = Renderer::prepare(&style2, dpi0, kind);
            if let Ok(Some(dev)) = p.as_ref().map(|p| p.gpu_device()) {
                cover::overlay::prewarm(dev, early.0.clone(), early.1.clone());
            }
            // Despues de WARP, no al mismo tiempo: crear los dos dispositivos a la vez los pone en
            // fila (un lock del runtime) y el primer cuadro esperaba al de la placa de video.
            if kind == render::Kind::Warp && switch {
                let _ = std::thread::Builder::new().name("renderer-gpu".into()).spawn(move || {
                    if let Ok(p) = Renderer::prepare(&style2, dpi0, render::Kind::Gpu) {
                        trace::mark("gpu-prepared");
                        if let Some(dev) = p.gpu_device() {
                            cover::overlay::prewarm(dev, early.0, early.1);
                        }
                        *GPU.lock().unwrap() = Some(p);
                        gpu_target.post(WM_GPU_READY, WPARAM(0), LPARAM(0));
                    }
                });
            }
            p
        })
        .map_err(|e| e.to_string())?;
    // 4. El resaltado compila sus expresiones regulares en otro hilo.
    let (hl_shell, hl_cfg) = (shell.name.clone(), own.unwrap_or_else(|| loaded.cfg.clone()));
    let hl = std::thread::spawn(move || highlight::for_shell(&hl_shell, &hl_cfg));

    // `--settings`: donde y del tamaño en que se dejo la ultima vez (settings/winplace.rs).
    SETTINGS_ONLY.store(settings_only, Ordering::Relaxed);
    let place = if settings_only { settings::winplace::restore() } else { None };
    let hwnd = unsafe { create_window(&style, place.map(|p| p.0))? };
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
        match place {
            // Ya se creo ahi (en el monitor de ese lugar, con su escala): solo sacar el marco.
            Some(([l, t, r, b], _)) => {
                let _ = SetWindowPos(hwnd, None, l, t, r - l, b - t, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            }
            None => {
                let (w, h) = Geom { s: dpi as f32 / 96.0, w: 0, h: 0, bare: false }.window_for(cols as u32, rows as u32, m.cell_w, m.cell_h);
                let _ = SetWindowPos(hwnd, None, 0, 0, w as i32, h as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            }
        }
        // La sombra de Windows alrededor de la ventana sin marco.
        let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        os::caption(hwnd, style.palette.bg, style.palette.fg, style.palette.light);
        os::dark_menus(!style.palette.light);
        // Paquete B: fondo transparente / Acrylic / Mica (`window.opacity`, `window.backdrop`).
        os::backdrop(hwnd, true);
    }
    first.v.highlighter = hl.join().ok();
    // El primer cuadro ya con el cover adentro.
    first.pty.wait_pre(1000);
    target.set(hwnd);

    let hk_combo = loaded.cfg.hotkey.combo.clone();
    let app = App {
        hwnd,
        args,
        shell,
        keymap: keys::Keymap::new(&loaded.cfg),
        cfg: loaded.cfg,
        base: loaded.style.clone(),
        stamp: loaded.watch.stamp(),
        watch: loaded.watch,
        notice,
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
        hotkey: if resident { hotkey::configured(test_mode(), &hk_combo).unwrap_or_else(|e| {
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
        live_armed: false,
        covered: false,
        over_only: false,
        live_at: None,
        gpu_lost: false,
        gpu_back: None,
        over_notice: false,
        last_consts: None,
        last_frame: Instant::now(),
        interval: refresh_interval(hwnd),
        in_modal: false,
        edits: None,
        drawer: None,
        palette: None,
        profile_styles: std::collections::HashMap::new(),
        look_profile,
        dropdown: false,
        comparing: false,
        embed: None,
        settings_only,
        drag: None,
    };
    let frame_timer = app.frame_timer;
    trace::mark("app-ready");
    set_app(hwnd, Some(std::rc::Rc::new(RefCell::new(app))));

    unsafe {
        // El repuesto queda oculto (pero dibujado) hasta que alguien lo pida.
        if resident {
            spare::set_window(hwnd);
            spare_timer(hwnd);
        } else {
            show_window(hwnd);
            // Maximizada si asi se cerro (en las pruebas no: activaria la ventana).
            if place.is_some_and(|p| p.1) && !test_mode() {
                let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
            }
        }
        // El repuesto oculto se dibuja como va a quedar al mostrarse: con foco (salvo en modo prueba,
        // que se muestra sin activarse).
        let fg = if resident { !test_mode() } else { GetForegroundWindow() == hwnd };
        with_app_for(hwnd, |a| {
            a.focused = fg;
            a.tab_mut().v.focused = fg;
            if hud {
                a.toggle_hud();
            }
            a.on_size();
            // El overlay del diseño: ya (si `prewarm` lo dejo listo, en este mismo cuadro), sin esperar al tick.
            a.sync_overlay();
        });
        if settings_only {
            with_app_for(hwnd, |a| {
                a.settings_open(None);
                if let Some(d) = a.drawer.as_mut() {
                    d.sample = true;
                }
                a.render();
            });
        }
        let _ = SetTimer(Some(hwnd), TIMER_BLINK, view::blink_ms(), None);
        let _ = SetTimer(Some(hwnd), TIMER_TICK, 250, None);
        // Solo en las pruebas: abrir settings o la paleta al arrancar (ETHERM_TEST_OPEN=settings,
        // settings:<n>, palette).
        if test_mode() {
            if let Ok(open) = std::env::var("ETHERM_TEST_OPEN") {
                with_app_for(hwnd, |a| match open.split_once(':') {
                    Some(("settings", n)) => a.on_test(1, n.parse().unwrap_or(0)),
                    _ if open == "palette" => a.on_test(2, 0),
                    _ => a.on_test(1, 0),
                });
            }
        }
        // El repuesto ya esta dibujado: recien ahora toma el atajo global, asi una tecla que le
        // llega se contesta en un cuadro. Hasta aca lo atiende la ventana del repuesto anterior.
        if resident {
            with_app_for(hwnd, |a| a.take_hotkey());
        }

        // Bucle de mensajes que ademas espera el timer de cuadros.
        let mut msg = MSG::default();
        loop {
            let r = MsgWaitForMultipleObjectsEx(Some(&[frame_timer]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if r == WAIT_OBJECT_0 {
                with_app_for(hwnd, |a| a.on_frame());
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
                    if !alt_f4 && with_app_for(msg.hwnd, |a| a.on_key(vk)).unwrap_or(false) {
                        continue;
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// La shell de la primera pestaña: `etherm` solo abre el perfil por defecto (`[profiles] default`);
/// `etherm <perfil>` ese perfil (los de siempre y los de `[profile.*]`); `etherm -- programa` lo que
/// diga.
fn startup_shell(args: &[String], cfg: &Config) -> Result<pty::Shell, String> {
    match args.first() {
        None => pty::for_profile(cfg, &cfg.profiles.default).or_else(|_| pty::resolve(args)),
        Some(a) if a != "--" && args.len() == 1 => pty::for_profile(cfg, a).or_else(|_| pty::for_profile(cfg, &a.to_ascii_lowercase())).or_else(|_| pty::resolve(args)),
        Some(_) => pty::resolve(args),
    }
}

/// Donde arranca la primera pestaña (`[startup] start_dir`): `--cwd` o la carpeta del perfil si
/// hay; si no, home, desktop-if-home (PowerShell en el escritorio en vez de la carpeta del usuario),
/// inherit (la carpeta desde la que se abrio Etherm) o una carpeta.
fn start_dir(cfg: &Config, shell: &pty::Shell, cwd: Option<PathBuf>) -> Option<PathBuf> {
    let cwd = cwd.or_else(|| shell.cwd.clone());
    match cfg.startup.start_dir.as_str() {
        "desktop-if-home" => cover::start_dir(shell, cwd),
        "home" | "" => cwd.or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from)),
        "inherit" => cwd.or_else(|| std::env::current_dir().ok()),
        p => cwd.or_else(|| Some(pty::expand(p))),
    }
}

/// Los archivos que se soltaron en la ventana.
unsafe fn dropped(h: windows::Win32::UI::Shell::HDROP) -> Vec<PathBuf> {
    use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW};
    let n = DragQueryFileW(h, u32::MAX, None);
    let mut out = Vec::new();
    for i in 0..n {
        let len = DragQueryFileW(h, i, None) as usize;
        let mut buf = vec![0u16; len + 1];
        DragQueryFileW(h, i, Some(&mut buf));
        out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
    }
    DragFinish(h);
    out
}

/// Los filtros del dialogo de abrir archivo: un esquema para importar, una config de oh-my-posh.
const FILTER_SCHEMES: &str = "Color schemes\0*.json;*.itermcolors;*.yaml;*.yml;*.toml;*.conf;*\0All files\0*.*\0\0";
const FILTER_OMP: &str = "oh-my-posh config (*.omp.json, *.json)\0*.omp.json;*.json\0All files\0*.*\0\0";

const FILTER_MEDIA: &str = "Images and videos\0*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.tif;*.tiff;*.ico;*.heic;*.avif;*.jxr;*.six;*.sixel;*.mp4;*.m4v;*.mov;*.mkv;*.webm;*.avi;*.wmv;*.mpg;*.mpeg\0All files\0*.*\0\0";

/// El dialogo de Windows para elegir una carpeta.
fn os_open_folder(hwnd: HWND) -> Option<PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        d.Show(Some(hwnd)).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

/// El dialogo de abrir archivo de Windows (`filter`: uno de los `FILTER_*`).
fn os_open_file(hwnd: HWND, filter: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW};
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let mut buf = vec![0u16; 1024];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// Windows tiene las animaciones prendidas ("Efectos de animacion" en Accesibilidad).
fn os_animations() -> bool {
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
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

/// `at`: el rectangulo donde crearla (izquierda, arriba, derecha, abajo); `None`, donde diga Windows.
unsafe fn create_window(style: &Style, at: Option<[i32; 4]>) -> Result<HWND, String> {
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
    // En modo prueba, WS_EX_NOACTIVATE: Windows tampoco la pasa al frente cuando se cierra la
    // ventana que tenia el foco (sin esto, una ventana de prueba al fondo podia quedar activa).
    let ex = if test_mode() { WS_EX_NOACTIVATE } else { WINDOW_EX_STYLE(0) };
    let [x, y, w, h] = at.map(|[l, t, r, b]| [l, t, r - l, b - t]).unwrap_or([CW_USEDEFAULT, CW_USEDEFAULT, 800, 600]);
    CreateWindowExW(ex, w!("EthermWindow"), w!("Etherm"), WS_OVERLAPPEDWINDOW, x, y, w, h, None, None, Some(hinst), None)
        .map_err(|e| format!("Could not create the window: {e}"))
}
