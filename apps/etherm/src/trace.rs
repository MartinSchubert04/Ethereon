//! Traza de arranque: `ETHERM_STARTUP_TRACE=archivo` anota cada fase con el QPC del momento
//! (lineas `<qpc> <fase>`), el mismo reloj que usa `examples/startbench.rs` para t0, asi se ve que
//! parte del arranque se lleva el tiempo (ver docs/etherm-perf.md).
//!
//! Ademas mira la grilla: cada texto de `ETHERM_TRACE_WATCH` (`nombre=texto;...`; por defecto el
//! splash, el prompt y la `x` que tipea el banco) anota `<nombre>-fed` cuando entra en la
//! emulacion y `<nombre>-shown` cuando se presenta el primer cuadro que lo contiene.
//!
//! Sin la variable no hace nada: `on()` es una lectura de un `OnceLock`.

use std::io::Write;
use std::sync::{Mutex, OnceLock};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;

struct Trace {
    file: Mutex<std::fs::File>,
    /// Textos que todavia no aparecieron en la grilla.
    watch: Mutex<Vec<(String, String)>>,
    /// Ya en la grilla, esperando el proximo cuadro que se arme / que se presente.
    fed: Mutex<Vec<String>>,
    built: Mutex<Vec<String>>,
    first: std::sync::atomic::AtomicBool,
}

static T: OnceLock<Option<Trace>> = OnceLock::new();

fn get() -> Option<&'static Trace> {
    T.get_or_init(|| {
        let path = std::env::var_os("ETHERM_STARTUP_TRACE")?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        let spec = std::env::var("ETHERM_TRACE_WATCH").unwrap_or_else(|_| "splash=The card of the day;prompt=\u{276F} ;echo=\u{276F} x".into());
        let watch = spec.split(';').filter_map(|p| p.split_once('=')).map(|(n, t)| (n.to_string(), t.to_string())).collect();
        Some(Trace { file: Mutex::new(file), watch: Mutex::new(watch), fed: Mutex::new(vec![]), built: Mutex::new(vec![]), first: false.into() })
    })
    .as_ref()
}

pub fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut t);
    }
    t
}

#[allow(dead_code)]
pub fn on() -> bool {
    get().is_some()
}

/// Anota una fase con la hora de ahora.
pub fn mark(phase: &str) {
    if let Some(t) = get() {
        let _ = writeln!(t.file.lock().unwrap(), "{} {phase}", qpc());
    }
}

/// Anota la fase solo la primera vez que pasa.
pub fn mark_once(phase: &'static str) {
    static DONE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    if get().is_some() {
        let mut d = DONE.lock().unwrap();
        if !d.contains(&phase) {
            d.push(phase);
            drop(d);
            mark(phase);
        }
    }
}

/// Despues de cada pedazo que entra en la emulacion: si aparecio algun texto esperado.
pub fn fed<L>(term: &Term<L>) {
    let Some(t) = get() else { return };
    let mut watch = t.watch.lock().unwrap();
    if watch.is_empty() {
        return;
    }
    let (rows, cols) = (term.screen_lines(), term.columns());
    let mut text = String::with_capacity(rows * (cols + 1));
    for r in 0..rows {
        let row = &term.grid()[Line(r as i32)];
        for c in 0..cols {
            text.push(row[Column(c)].c);
        }
        text.push('\n');
    }
    watch.retain(|(name, needle)| {
        if text.contains(needle.as_str()) {
            mark(&format!("{name}-fed"));
            t.fed.lock().unwrap().push(name.clone());
            false
        } else {
            true
        }
    });
}

/// Hay un texto esperado en la grilla que todavia no salio en un cuadro (para depurar el ritmo).
pub fn has_fed() -> bool {
    get().is_some_and(|t| !t.fed.lock().unwrap().is_empty())
}

/// La ventana armo un cuadro con la grilla de ahora (se llama con la emulacion tomada).
pub fn frame_built() {
    let Some(t) = get() else { return };
    let mut fed = t.fed.lock().unwrap();
    t.built.lock().unwrap().append(&mut fed);
}

/// Ese cuadro se presento.
pub fn frame_presented() {
    let Some(t) = get() else { return };
    if !t.first.swap(true, std::sync::atomic::Ordering::AcqRel) {
        mark("first-present");
    }
    for name in t.built.lock().unwrap().drain(..) {
        mark(&format!("{name}-shown"));
    }
}
