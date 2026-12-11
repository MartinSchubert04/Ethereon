//! Atajo global (por defecto Ctrl+Alt+T) y arranque con Windows, los dos para el Etherm de
//! repuesto (spare.rs).
//!
//! El atajo lo registra el repuesto (`etherm --resident`) en su ventana oculta. Al apretarlo,
//! Windows le deja `WM_HOTKEY` en la cola y le da permiso para pasar al frente: la ventana, que ya
//! esta armada y dibujada, se muestra en un cuadro, sin crear ningun proceso (el unico camino a
//! 100x, ver docs/etherm-perf.md). Despues lanza el repuesto siguiente, que se queda con el atajo:
//! mientras ese arranca, el atajo lo sigue teniendo la ventana que se mostro, y si se aprieta abre
//! un `etherm` comun (que usa el repuesto nuevo apenas este listo). Cada vez que se aprieta se abre
//! una ventana nueva, como abrir una terminal. Con `[hotkey] mode = "toggle"` el repuesto se vuelve
//! una ventana desplegable (main.rs, `dropdown_*`): la misma baja y se esconde con cada pulsacion.
//!
//! Cual: `ETHERM_HOTKEY`, `[hotkey] combo` en etherm.toml (Settings -> Startup & hotkey) o la
//! primera linea del archivo viejo `~/.config/etherm/hotkey` (`Ctrl+Alt+T`, `Win+Alt+Enter`,
//! `Ctrl+Shift+F9`...; `off` lo apaga). Ethereon usa Ctrl+Shift+Alt+T: no choca,
//! Windows distingue los modificadores exactos. En modo prueba (`ETHERM_TEST=1`) solo
//! `ETHERM_HOTKEY`: el repuesto de prueba no le saca el atajo al de verdad.
//!
//! Arranque con Windows: `etherm --autostart=on` / `--autostart=off` agrega o saca
//! `etherm --resident` en HKCU\...\Run (solo de este usuario; no esta prendido por defecto).

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND};
use windows::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN};

/// El id del atajo en la ventana (WM_HOTKEY trae este wparam).
pub const ID: i32 = 1;
pub const DEFAULT: &str = "Ctrl+Alt+T";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Combo {
    pub mods: u32,
    pub vk: u32,
}

/// `Ctrl+Alt+T` -> modificadores y tecla virtual. `off` / `none` / vacio = sin atajo.
pub fn parse(s: &str) -> Result<Option<Combo>, String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let mut mods = 0u32;
    let mut vk = None;
    for part in s.split('+').map(str::trim) {
        let p = part.to_ascii_lowercase();
        let m = match p.as_str() {
            "ctrl" | "control" => MOD_CONTROL.0,
            "alt" => MOD_ALT.0,
            "shift" => MOD_SHIFT.0,
            "win" | "super" | "meta" => MOD_WIN.0,
            _ => 0,
        };
        if m != 0 {
            mods |= m;
            continue;
        }
        if vk.is_some() {
            return Err(format!("\"{s}\": more than one key"));
        }
        vk = Some(key(&p).ok_or_else(|| format!("\"{s}\": unknown key \"{part}\""))?);
    }
    let vk = vk.ok_or_else(|| format!("\"{s}\": no key"))?;
    if mods == 0 && !(0x70..=0x87).contains(&vk) {
        return Err(format!("\"{s}\": needs Ctrl, Alt, Shift or Win (only F1-F24 can go alone)"));
    }
    Ok(Some(Combo { mods, vk }))
}

fn key(p: &str) -> Option<u32> {
    let b = p.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = p.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x70 + n - 1);
    }
    Some(match p {
        "`" | "backtick" | "grave" => 0xC0,
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "insert" | "ins" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "pause" => 0x13,
        "scrolllock" => 0x91,
        _ => return None,
    })
}

/// El atajo configurado: `ETHERM_HOTKEY`, despues `[hotkey] combo` de etherm.toml (si no es el de
/// siempre), despues el archivo viejo `hotkey` de la carpeta de la config (de antes de settings) y si
/// no, Ctrl+Alt+T. En modo prueba solo la variable.
pub fn configured(test: bool, combo: &str) -> Result<Option<Combo>, String> {
    if let Ok(v) = std::env::var("ETHERM_HOTKEY") {
        return parse(&v);
    }
    if test {
        return Ok(None);
    }
    if combo != DEFAULT {
        return parse(combo);
    }
    let file = crate::config::config_dir().map(|d| d.join("hotkey"));
    if let Some(text) = file.and_then(|f| std::fs::read_to_string(f).ok()) {
        if let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')) {
            return parse(line);
        }
    }
    parse(DEFAULT)
}

/// Lo registra en `hwnd` (que tiene que ser de este hilo). `false` = lo tiene otro.
pub fn register(hwnd: HWND, c: Combo) -> bool {
    unsafe { RegisterHotKey(Some(hwnd), ID, HOT_KEY_MODIFIERS(c.mods | MOD_NOREPEAT.0), c.vk) }.is_ok()
}

pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), ID);
    }
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Etherm";

/// Lo que queda en Run: el exe entre comillas y `--resident`.
pub fn autostart_command(exe: &std::path::Path) -> String {
    format!("\"{}\" --resident", exe.display())
}

/// Agrega (`on`) o saca el repuesto del arranque de Windows, en `key` (bajo HKCU).
pub fn set_autostart_in(key: &str, on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    unsafe {
        let mut h = HKEY::default();
        RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut h, None).ok().map_err(|e| format!("Could not open the Run key: {e}"))?;
        let name = HSTRING::from(VALUE);
        let r = if on {
            let cmd: Vec<u16> = autostart_command(&exe).encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(cmd.as_ptr() as *const u8, cmd.len() * 2);
            RegSetValueExW(h, &name, None, REG_SZ, Some(bytes)).ok().map_err(|e| format!("Could not write the Run key: {e}"))
        } else {
            let e = RegDeleteValueW(h, &name);
            if e.is_ok() || e == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("Could not remove the Run entry: {}", e.to_hresult().message()))
            }
        };
        let _ = RegCloseKey(h);
        r
    }
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    set_autostart_in(RUN, on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos() {
        assert_eq!(parse("Ctrl+Alt+T").unwrap(), Some(Combo { mods: MOD_CONTROL.0 | MOD_ALT.0, vk: 0x54 }));
        assert_eq!(parse(" win + ` ").unwrap(), Some(Combo { mods: MOD_WIN.0, vk: 0xC0 }));
        assert_eq!(parse("Ctrl+Shift+F12").unwrap(), Some(Combo { mods: MOD_CONTROL.0 | MOD_SHIFT.0, vk: 0x7B }));
        assert_eq!(parse("F24").unwrap(), Some(Combo { mods: 0, vk: 0x87 }));
        assert_eq!(parse("off").unwrap(), None);
        assert_eq!(parse("").unwrap(), None);
        assert!(parse("T").is_err());
        assert!(parse("Ctrl+Alt").is_err());
        assert!(parse("Ctrl+A+B").is_err());
        assert!(parse("Ctrl+Nope").is_err());
    }

    /// En una clave de prueba propia, nunca en la Run de verdad.
    #[test]
    fn autostart_writes_and_removes() {
        use windows::Win32::System::Registry::{RegDeleteTreeW, RegGetValueW, RRF_RT_REG_SZ};
        let key = r"Software\EthermTest\Run";
        set_autostart_in(key, true).unwrap();
        let mut buf = [0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let got = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(VALUE), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
        assert!(got.is_ok());
        let text = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]);
        assert!(text.ends_with("\" --resident") && text.starts_with('"'), "{text}");
        set_autostart_in(key, false).unwrap();
        set_autostart_in(key, false).unwrap();
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(r"Software\EthermTest"));
            let _ = windows::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(r"Software\EthermTest"));
        }
    }
}
