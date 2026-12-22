//! Una pestaña: su shell en una ConPTY, su emulacion (grilla, historial, imagenes) y lo que la
//! ventana recuerda de ella (seleccion, busqueda, enlace bajo el mouse, resaltado, mensaje de
//! salida). Las de atras siguen leyendo la salida de su shell; solo la activa se dibuja.
//!
//! El nombre de la pestaña es la carpeta donde esta la shell (OSC 7 / OSC 9;9), como en
//! Ethereon: cambia cuando la shell se queda un rato en otra carpeta, asi pasar de largo por
//! varias no la hace parpadear.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::config::Palette;
use crate::emu::{Emu, Listener, Shared};
use crate::pty;
use crate::view::ViewState;

/// Lo que tarda el nombre en seguir a la carpeta (el valor por defecto de Ethereon).
const FOLDER_DELAY: Duration = Duration::from_secs(15);

pub struct Session {
    /// Identifica a la pestaña en los mensajes de sus hilos (no cambia al cerrar otras).
    pub id: usize,
    pub shell: pty::Shell,
    pub emu: Arc<Mutex<Emu>>,
    pub shared: Arc<Shared>,
    pub pty: pty::Pty,
    pub wake: Arc<AtomicBool>,
    target: Target,
    pub v: ViewState,
    pub exited: Option<u32>,
    pub scrollbar_until: Option<std::time::Instant>,
    /// Nombre de la pestaña.
    pub label: String,
    /// Ultima carpeta que aviso la shell y desde cuando.
    seen: Option<(String, Instant)>,
    /// La shell ya aviso alguna carpeta (la primera vale enseguida: es donde la dejo su perfil).
    reported: bool,
}

/// El nombre de la carpeta: lo ultimo de la ruta, o la unidad ("C:") si es la raiz.
pub fn folder_name(path: &str) -> String {
    let p = path.trim_end_matches(['\\', '/']);
    let last = p.rsplit(['\\', '/']).next().unwrap_or("");
    if !last.is_empty() {
        last.to_string()
    } else if !p.is_empty() {
        p.to_string()
    } else {
        "/".to_string()
    }
}

fn hwnd_of(h: isize) -> HWND {
    HWND(h as *mut _)
}

/// A que ventana avisan los hilos de la shell. La primera pestaña se abre antes que la ventana
/// (para que la shell arranque en paralelo): hasta que la ventana existe, los avisos se guardan.
#[derive(Clone)]
pub struct Target(Arc<(AtomicIsize, Mutex<Vec<(u32, WPARAM, LPARAM)>>)>);

impl Target {
    pub fn new(hwnd: HWND) -> Self {
        Self(Arc::new((AtomicIsize::new(hwnd.0 as isize), Mutex::new(Vec::new()))))
    }

    /// Para una ventana que todavia no existe.
    pub fn later() -> Self {
        Self::new(HWND(std::ptr::null_mut()))
    }

    pub fn post(&self, msg: u32, w: WPARAM, l: LPARAM) {
        let mut missed = self.0 .1.lock().unwrap();
        let h = self.0 .0.load(Ordering::Acquire);
        if h == 0 {
            missed.push((msg, w, l));
        } else {
            drop(missed);
            unsafe {
                let _ = PostMessageW(Some(hwnd_of(h)), msg, w, l);
            }
        }
    }

    /// La ventana ya existe: se le mandan los avisos que llegaron antes.
    pub fn set(&self, hwnd: HWND) {
        let mut missed = self.0 .1.lock().unwrap();
        self.0 .0.store(hwnd.0 as isize, Ordering::Release);
        for (m, w, l) in missed.drain(..) {
            unsafe {
                let _ = PostMessageW(Some(hwnd), m, w, l);
            }
        }
    }
}

impl Session {
    /// Abre la shell en `cwd` (o en la carpeta del usuario) con una grilla de `cols` x `rows`.
    /// La salida avisa a la ventana con `wake_msg` (wparam = id) y el fin de la shell con
    /// `exit_msg` (wparam = codigo, lparam = id). `pre`: bytes que entran en la grilla antes que
    /// la shell (el cover de la primera pestaña; ConPTY hereda el cursor, debajo de el). La
    /// consola se abre en otro hilo: esto vuelve enseguida.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(id: usize, shell: pty::Shell, cwd: Option<&Path>, cols: usize, rows: usize, palette: Palette, v: ViewState, target: Target, wake_msg: u32, exit_msg: u32, pre: Option<pty::Pre>) -> Result<Session, String> {
        let shared = Arc::new(Shared::new(palette));
        let (tx, rx) = std::sync::mpsc::channel();
        let emu = Arc::new(Mutex::new(Emu::new(cols, rows, Listener { tx: tx.clone(), shared: shared.clone() })));
        let wake = Arc::new(AtomicBool::new(false));
        let (t1, t2) = (target.clone(), target.clone());
        let w1 = wake.clone();
        let pty = pty::spawn(
            &shell,
            cwd,
            cols as u16,
            rows as u16,
            emu.clone(),
            tx,
            rx,
            pty::Wake {
                output: Box::new(move || {
                    if !w1.swap(true, Ordering::AcqRel) {
                        t1.post(wake_msg, WPARAM(id), LPARAM(0));
                    }
                }),
                exit: Box::new(move |code| t2.post(exit_msg, WPARAM(code as usize), LPARAM(id as isize))),
            },
            pre,
        );
        // Como Ethereon: la pestaña nace con el nombre de la carpeta donde arranca.
        let start = cwd.filter(|d| d.is_dir()).map(|d| d.to_string_lossy().into_owned()).or_else(|| std::env::var("USERPROFILE").ok());
        let label = match (&start, shell.name.as_str()) {
            (_, "wsl") => "~".to_string(),
            (Some(d), _) => folder_name(d),
            (None, _) => "This PC".to_string(),
        };
        Ok(Session { id, shell, emu, shared, pty, wake, target, v, exited: None, scrollbar_until: None, label, reported: false, seen: start.map(|d| (d, Instant::now().checked_sub(FOLDER_DELAY).unwrap_or_else(Instant::now))) })
    }

    /// Avisa a la ventana que hay algo nuevo para dibujar, desde otro hilo (como la salida de la shell).
    pub fn waker(&self, wake_msg: u32) -> impl FnOnce() + Send + 'static {
        let (wake, target, id) = (self.wake.clone(), self.target.clone(), self.id);
        move || {
            if !wake.swap(true, Ordering::AcqRel) {
                target.post(wake_msg, WPARAM(id), LPARAM(0));
            }
        }
    }

    /// Carpeta actual de la shell, si la aviso.
    pub fn cwd(&self) -> Option<String> {
        self.emu.lock().unwrap().cwd.clone()
    }

    /// Mira si la shell cambio de carpeta y, si ya se quedo ahi el rato, renombra la pestaña.
    /// Devuelve si cambio el nombre.
    pub fn update_label(&mut self) -> bool {
        let Some(cwd) = self.cwd() else { return false };
        let now = Instant::now();
        match &self.seen {
            Some((p, _)) if *p == cwd => {}
            _ if !self.reported => self.seen = Some((cwd.clone(), now.checked_sub(FOLDER_DELAY).unwrap_or(now))),
            _ => self.seen = Some((cwd.clone(), now)),
        }
        self.reported = true;
        let (path, since) = self.seen.as_ref().unwrap();
        if now.duration_since(*since) < FOLDER_DELAY {
            return false;
        }
        let name = folder_name(path);
        if name == self.label {
            return false;
        }
        self.label = name;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::folder_name;

    #[test]
    fn folder_names() {
        assert_eq!(folder_name(r"C:\Users\Martin\Desktop"), "Desktop");
        assert_eq!(folder_name(r"C:\Users\Martin\Desktop\"), "Desktop");
        assert_eq!(folder_name("C:\\"), "C:");
        assert_eq!(folder_name("/home/martin"), "martin");
        assert_eq!(folder_name("/"), "/");
    }
}
