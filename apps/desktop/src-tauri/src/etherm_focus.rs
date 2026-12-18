//! El foco del teclado entre una ventana de Ethereon y sus paneles de Etherm (ver etherm.rs).
//!
//! Dos cosas que Windows no hace solo:
//!
//! - **Si la ventana es la activa.** Solo ahi se le pasa el foco a un panel: nunca se le saca el
//!   teclado a otra app. No sirve `isFocused` de Tauri: tao lo calcula con los WM_SETFOCUS y
//!   WM_KILLFOCUS de la ventana de arriba, y apenas el WebView (o un panel, que son hijas) toma el
//!   foco, la de arriba recibe WM_KILLFOCUS y queda en `false` aunque la ventana este adelante.
//!   Con eso Ethereon casi nunca mandaba `focus`: al cambiar de pestaña con Ctrl+Tab la de Etherm
//!   quedaba marcada pero el teclado seguia en el WebView. Aca se pregunta a Windows cual es la
//!   ventana activa de su cola de entrada.
//! - **Volver a la app.** Al activarse (Alt+Tab, la barra de tareas, el atajo global) Windows le
//!   da el foco a la ventana de arriba y wry se lo pasa al WebView, aunque al irse el teclado
//!   estuviera en un panel. Como hace el administrador de dialogos: al desactivarse se anota el
//!   panel que tenia el foco y al volver (si sigue a la vista) se le devuelve. Si vuelve
//!   minimizada, se le devuelve con el WM_SETFOCUS que llega al restaurarla.

#[cfg(windows)]
use std::collections::HashMap;
#[cfg(windows)]
use std::sync::Mutex;

/// Lo que se hace con el foco en WM_ACTIVATE.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    /// Se va: se anota el panel que tenia el foco (o nada, si lo tenia la interfaz).
    Remember(Option<isize>),
    /// Vuelve con el teclado: el foco al panel anotado, sin pasar por el WebView.
    Restore(isize),
    /// Vuelve minimizada: el panel sigue anotado hasta el WM_SETFOCUS de cuando se restaure.
    Wait(isize),
    /// Lo de siempre (el foco al WebView; con un clic, a donde se hizo clic).
    Default,
}

/// `state`: la palabra baja de WM_ACTIVATE (0 se va, 1 vuelve, 2 vuelve con un clic);
/// `focused_pane`: el panel que tiene el foco ahora; `saved`: el anotado al irse, si sigue siendo un
/// panel a la vista de esta ventana.
pub(crate) fn activation(state: u32, minimized: bool, focused_pane: Option<isize>, saved: Option<isize>) -> Activation {
    match state {
        0 => Activation::Remember(focused_pane),
        // Con un clic decide el clic: si fue en el panel, el panel toma el foco solo; si fue en la
        // interfaz, devolverselo al panel la haria reaccionar (cerrar menus, cambiar de pestaña)
        // a algo que no paso.
        1 => match saved {
            Some(p) if minimized => Activation::Wait(p),
            Some(p) => Activation::Restore(p),
            None => Activation::Default,
        },
        _ => Activation::Default,
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsChild, IsIconic, IsWindow, IsWindowVisible, GUITHREADINFO, WM_ACTIVATE, WM_NCDESTROY, WM_SETFOCUS};

    /// Ventana de Ethereon → el panel que tenia el foco cuando se desactivo.
    static SAVED: Mutex<Option<HashMap<isize, isize>>> = Mutex::new(None);

    const SUBCLASS_ID: usize = 0x45_54_48_46; // "ETHF"

    fn h(v: isize) -> HWND {
        HWND(v as *mut _)
    }

    /// Si `hwnd` es la ventana activa de su cola de entrada (la del frente, cuando la app esta
    /// adelante). Si hay una ventana adelante en este escritorio, tiene que ser esta.
    pub fn window_active(hwnd: isize) -> bool {
        let w = h(hwnd);
        unsafe {
            let tid = GetWindowThreadProcessId(w, None);
            let mut gi = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            if tid == 0 || GetGUIThreadInfo(tid, &mut gi).is_err() || gi.hwndActive != w {
                return false;
            }
            let fg = GetForegroundWindow();
            fg.is_invalid() || fg == w
        }
    }

    /// Un panel de Etherm de esta ventana, a la vista.
    fn pane_of(top: HWND, w: HWND) -> Option<isize> {
        unsafe {
            if w.is_invalid() || !IsWindow(Some(w)).as_bool() || !IsChild(top, w).as_bool() || !IsWindowVisible(w).as_bool() {
                return None;
            }
            let mut buf = [0u16; 32];
            let n = GetClassNameW(w, &mut buf) as usize;
            (String::from_utf16_lossy(&buf[..n]) == "EthermPane").then_some(w.0 as isize)
        }
    }

    /// El panel anotado para esta ventana (sale de la lista), si sigue siendo uno a la vista.
    fn take(hwnd: HWND) -> Option<isize> {
        let p = SAVED.lock().unwrap().get_or_insert_with(HashMap::new).remove(&(hwnd.0 as isize));
        p.and_then(|p| pane_of(hwnd, h(p)))
    }

    fn keep(hwnd: HWND, pane: isize) {
        SAVED.lock().unwrap().get_or_insert_with(HashMap::new).insert(hwnd.0 as isize, pane);
    }

    /// El foco al panel, sin DefWindowProc (le daria el foco a esta ventana y wry al WebView).
    /// `false` si no lo tomo: sigue lo de siempre.
    unsafe fn restore(pane: isize) -> bool {
        let _ = SetFocus(Some(h(pane)));
        GetFocus() == h(pane)
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        match msg {
            WM_ACTIVATE => {
                let state = (wp.0 & 0xFFFF) as u32;
                let minimized = (wp.0 >> 16) & 0xFFFF != 0;
                match activation(state, minimized, pane_of(hwnd, GetFocus()), take(hwnd)) {
                    Activation::Remember(Some(p)) | Activation::Wait(p) => keep(hwnd, p),
                    Activation::Restore(p) if restore(p) => return LRESULT(0),
                    _ => {}
                }
            }
            // Restaurada despues de volver minimizada (`Wait`).
            WM_SETFOCUS if !IsIconic(hwnd).as_bool() => {
                if let Some(p) = take(hwnd) {
                    if restore(p) {
                        return LRESULT(0);
                    }
                }
            }
            WM_NCDESTROY => {
                take(hwnd);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }

    /// Engancha la ventana (una vez basta; repetirlo no hace nada). En el hilo de la ventana.
    pub fn track(hwnd: isize) {
        unsafe {
            let _ = SetWindowSubclass(h(hwnd), Some(proc), SUBCLASS_ID, 0);
        }
    }
}

/// Si la ventana de Ethereon `hwnd` es la activa: solo ahi un panel puede tomar el foco.
pub fn window_active(hwnd: u64) -> bool {
    #[cfg(windows)]
    return win::window_active(hwnd as isize);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Recordar el panel con el foco cuando esta ventana se desactiva y devolverselo al volver.
pub fn track(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    if let Ok(hw) = window.hwnd() {
        let hwnd = hw.0 as isize;
        let _ = window.run_on_main_thread(move || win::track(hwnd));
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_remembers_the_focused_pane() {
        assert_eq!(activation(0, false, Some(7), None), Activation::Remember(Some(7)));
        // El teclado estaba en la interfaz: no hay a quien devolverselo.
        assert_eq!(activation(0, false, None, Some(7)), Activation::Remember(None));
    }

    #[test]
    fn coming_back_with_the_keyboard_restores_it() {
        assert_eq!(activation(1, false, None, Some(7)), Activation::Restore(7));
        // Nada anotado (o el panel ya no se ve, `saved` llega vacio): lo de siempre.
        assert_eq!(activation(1, false, None, None), Activation::Default);
    }

    #[test]
    fn a_click_keeps_the_default() {
        assert_eq!(activation(2, false, None, Some(7)), Activation::Default);
    }

    #[test]
    fn a_minimized_window_waits_until_it_is_restored() {
        assert_eq!(activation(1, true, None, Some(7)), Activation::Wait(7));
        assert_eq!(activation(1, true, None, None), Activation::Default);
    }
}
