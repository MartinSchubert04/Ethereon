//! Las familias de fuentes monoespaciadas instaladas, para el selector de fuentes de settings y la
//! paleta de comandos. Se buscan una sola vez, en otro hilo, la primera vez que se abre uno de los
//! dos (nunca al arrancar): `render::monospace_families()` recorre las fuentes del sistema
//! (~20-80 ms) y se queda con las de ancho fijo. Las que van adentro del exe van primero.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Las que vienen con Etherm (render.rs las carga del exe).
pub const EMBEDDED: [&str; 2] = ["JetBrains Mono", "Symbols Nerd Font Mono"];

enum State {
    Idle,
    Loading,
    Ready(Vec<String>),
}

static FAMILIES: Mutex<State> = Mutex::new(State::Idle);

/// Las familias, si ya estan. La primera vez arranca la busqueda y avisa a `hwnd` con `msg`
/// cuando termina.
pub fn families(hwnd: HWND, msg: u32) -> Option<Vec<String>> {
    let mut st = FAMILIES.lock().unwrap();
    match &*st {
        State::Ready(v) => return Some(v.clone()),
        State::Loading => return None,
        State::Idle => {}
    }
    *st = State::Loading;
    let h = hwnd.0 as isize;
    let _ = std::thread::Builder::new().name("fonts".into()).spawn(move || {
        let list = enumerate();
        *FAMILIES.lock().unwrap() = State::Ready(list);
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    });
    None
}

/// Las de adentro del exe y despues las del sistema (render.rs: JetBrains Mono primero, el resto
/// por nombre).
fn enumerate() -> Vec<String> {
    let mut out: Vec<String> = EMBEDDED.iter().map(|s| s.to_string()).collect();
    for name in crate::render::monospace_families() {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}
