//! Registro de errores en un archivo: en release no hay consola, y sin esto un fallo (una
//! actualizacion que no se instalo, el puerto del MCP tomado, un panic) no dejaba rastro.
//!
//! - `ethereon.log` en la carpeta de datos; pasado `MAX` pasa a `ethereon.old.log` y empieza de
//!   nuevo.
//! - Es texto plano y lo puede leer cualquiera en esta PC, tambien el agente. Solo entra lo que
//!   registra Ethereon con `log::` (de informacion para arriba), nunca lo de las dependencias; y ahi no
//!   van comandos, direcciones ni claves.
//! - De un panic se anota donde fue, y el texto solo si es uno fijo del codigo: el que se arma con
//!   datos podria llevar cualquier cosa.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE: &str = "ethereon.log";
const OLD: &str = "ethereon.old.log";
const MAX: u64 = 256 * 1024;

struct FileLog {
    path: Mutex<PathBuf>,
}

/// Solo lo de Ethereon (`ethereon_lib`, `ethereon_core`).
fn ours(target: &str) -> bool {
    target.starts_with("ethereon")
}

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info && ours(m.target())
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            // Un panic con este candado tomado no tiene que frenar al que lo anota.
            if let Ok(p) = self.path.try_lock() {
                write(&p, &format!("{} {}", r.level(), r.args()));
            }
        }
    }
    fn flush(&self) {}
}

fn write(path: &Path, what: &str) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(path, path.with_file_name(OLD));
    }
    let line = format!("{} v{} {}\n", ethereon_core::broker::now(), env!("CARGO_PKG_VERSION"), what.trim().replace(['\r', '\n'], " | "));
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Lo que se anota de un panic.
fn panic_line(payload: &(dyn std::any::Any + Send), at: Option<String>) -> String {
    let text = payload.downcast_ref::<&'static str>().copied().unwrap_or("(sin detalle)");
    format!("panic en {}: {text}", at.unwrap_or_else(|| "?".into()))
}

/// Empieza a registrar en `dir`. Una sola vez por proceso.
pub fn start(dir: &Path) {
    let logger = Box::new(FileLog { path: Mutex::new(dir.join(FILE)) });
    if log::set_boxed_logger(logger).is_err() {
        return;
    }
    log::set_max_level(log::LevelFilter::Info);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let at = p.location().map(|l| format!("{}:{}", l.file(), l.line()));
        log::error!("{}", panic_line(p.payload(), at));
        before(p);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_lines_and_never_more_than_two_files() {
        assert!(ours("ethereon_lib::updater") && ours("ethereon_core::audit"));
        assert!(!ours("russh::client") && !ours("tauri"));
        let dir = std::env::temp_dir().join(format!("ethereon-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(FILE);
        write(&p, "uno\r\ndos");
        assert!(std::fs::read_to_string(&p).unwrap().trim_end().ends_with("uno |  | dos"));
        std::fs::write(&p, vec![b'x'; MAX as usize + 1]).unwrap();
        write(&p, "nuevo");
        assert!(std::fs::metadata(&p).unwrap().len() < 200);
        assert!(dir.join(OLD).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un `unwrap` arma el texto con el valor del error: ese no se anota.
    #[test]
    fn a_panic_leaves_the_place_but_not_the_data() {
        let fixed: Box<dyn std::any::Any + Send> = Box::new("sin carpeta de datos");
        assert_eq!(panic_line(&*fixed, Some("src/a.rs:3".into())), "panic en src/a.rs:3: sin carpeta de datos");
        let data: Box<dyn std::any::Any + Send> = Box::new(String::from("clave: hunter2"));
        assert!(!panic_line(&*data, None).contains("hunter2"));
    }
}
