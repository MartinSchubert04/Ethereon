//! Un registro chico en disco de lo que puede dejar mal a una pestaña que anduvo horas, para poder
//! saber despues que paso sin haberlo visto: el overlay de un diseño que no se pudo poner (y si
//! despues anduvo), la placa de video que se perdio (un TDR, un driver nuevo), la config que trae
//! claves que este Etherm no conoce (la escribio uno mas nuevo) y cada host de embed que arranca o
//! que adopta otra Ethereon.
//!
//! - `%LOCALAPPDATA%\Etherm\events.log` (o `<ETHERM_CONFIG_DIR>\events.log`, que las pruebas nunca
//!   tocan el del usuario). Una linea por cosa: hora local, pid, version y que paso. Cada proceso
//!   agrega al final, asi se ven juntos los hosts viejos y los nuevos.
//! - Pasado `MAX` pasa a `events.old.log` y empieza de nuevo: nunca mas de dos archivos.
//! - Sin secretos: nombres de diseños, errores del compilador y codigos de Direct3D. Ni texto de la
//!   terminal ni comandos.
//! - Con `ETHERM_TEST=1` tambien va a stderr.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

pub const FILE: &str = "events.log";
const OLD: &str = "events.old.log";
/// Lo mas que pesa antes de empezar otro.
const MAX: u64 = 256 * 1024;

fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    match std::env::var_os("ETHERM_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => Some(PathBuf::from(d).join(FILE)),
        None => std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Etherm").join(FILE)),
    }
}

/// La linea, sin la hora (las pruebas).
fn line(what: &str) -> String {
    format!("pid {} v{} {}", std::process::id(), env!("CARGO_PKG_VERSION"), what.trim().replace(['\r', '\n'], " | "))
}

/// Anota `what`. No falla: si no se puede escribir, no pasa nada.
pub fn note(what: &str) {
    let l = line(what);
    if crate::test_mode() {
        eprintln!("event: {l}");
    }
    let Some(p) = path() else { return };
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(&p, p.with_file_name(OLD));
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let stamp = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(format!("{stamp} {l}\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una linea por cosa, con quien la escribio.
    #[test]
    fn one_line_with_who() {
        let l = line("overlay gargantua: failed\nsecond line\r\n");
        assert!(l.starts_with(&format!("pid {} v", std::process::id())), "{l}");
        assert!(l.ends_with("overlay gargantua: failed | second line"), "{l}");
        assert!(!l.contains('\n'));
    }
}
