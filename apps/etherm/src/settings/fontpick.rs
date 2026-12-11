//! Las familias de fuentes monoespaciadas instaladas, para el selector de fuentes de settings y la
//! paleta de comandos. Se buscan una sola vez, en otro hilo, la primera vez que se abre uno de los
//! dos (nunca al arrancar): DirectWrite recorre las fuentes del sistema (~20-80 ms) y se queda con
//! las que `IDWriteFont1::IsMonospacedFont` dice que son de ancho fijo. Las que van adentro del exe
//! van primero.
//!
//! (El paquete B puede reemplazar esto por `render::monospace_families()`; la interfaz solo usa
//! `families()`.)

use std::sync::Mutex;

use windows::core::Interface;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::DirectWrite::*;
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
        let list = unsafe { enumerate() }.unwrap_or_default();
        *FAMILIES.lock().unwrap() = State::Ready(list);
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    });
    None
}

unsafe fn enumerate() -> windows::core::Result<Vec<String>> {
    let f: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let mut coll = None;
    f.GetSystemFontCollection(&mut coll, false)?;
    let coll = coll.ok_or_else(windows::core::Error::empty)?;
    let mut out: Vec<String> = EMBEDDED.iter().map(|s| s.to_string()).collect();
    for i in 0..coll.GetFontFamilyCount() {
        let Ok(fam) = coll.GetFontFamily(i) else { continue };
        let Ok(font) = fam.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL) else { continue };
        let mono = font.cast::<IDWriteFont1>().map(|f1| f1.IsMonospacedFont().as_bool()).unwrap_or(false);
        // Los simbolos (Wingdings, Marlett) dicen ser de ancho fijo y no sirven para texto.
        if !mono || font.IsSymbolFont().as_bool() {
            continue;
        }
        let Ok(names) = fam.GetFamilyNames() else { continue };
        let mut idx = 0u32;
        let mut exists = windows::core::BOOL(0);
        let _ = names.FindLocaleName(windows::core::w!("en-us"), &mut idx, &mut exists);
        if !exists.as_bool() {
            idx = 0;
        }
        let len = names.GetStringLength(idx).unwrap_or(0);
        let mut buf = vec![0u16; len as usize + 1];
        if names.GetString(idx, &mut buf).is_err() {
            continue;
        }
        let name = String::from_utf16_lossy(&buf[..len as usize]);
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out[EMBEDDED.len()..].sort_by_key(|a| a.to_lowercase());
    Ok(out)
}
