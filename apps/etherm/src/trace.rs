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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;

struct Trace {
    /// Sin archivo no anota nada (y `get` devuelve None).
    file: Mutex<Option<std::fs::File>>,
    on: AtomicBool,
    /// Textos que todavia no aparecieron en la grilla.
    watch: Mutex<Vec<(String, String)>>,
    /// Ya en la grilla, esperando el proximo cuadro que se arme / que se presente.
    fed: Mutex<Vec<String>>,
    built: Mutex<Vec<String>>,
    first: AtomicBool,
    once: Mutex<Vec<&'static str>>,
}

static T: OnceLock<Trace> = OnceLock::new();

fn watch_spec() -> Vec<(String, String)> {
    let spec = std::env::var("ETHERM_TRACE_WATCH").unwrap_or_else(|_| "splash=The card of the day;prompt=\u{276F} ;echo=\u{276F} x".into());
    spec.split(';').filter_map(|p| p.split_once('=')).map(|(n, t)| (n.to_string(), t.to_string())).collect()
}

fn open(path: &std::ffi::OsStr) -> Option<std::fs::File> {
    std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
}

fn all() -> &'static Trace {
    T.get_or_init(|| {
        let file = std::env::var_os("ETHERM_STARTUP_TRACE").and_then(|p| open(&p));
        Trace { on: AtomicBool::new(file.is_some()), file: Mutex::new(file), watch: Mutex::new(watch_spec()), fed: Mutex::new(vec![]), built: Mutex::new(vec![]), first: false.into(), once: Mutex::new(vec![]) }
    })
}

fn get() -> Option<&'static Trace> {
    let t = all();
    t.on.load(Ordering::Acquire).then_some(t)
}

/// Empieza de nuevo en `path`, como si el proceso recien arrancara: lo usa el Etherm de repuesto
/// (spare.rs) cuando se muestra, con el archivo de quien lo pidio. `term` es la grilla de ahora.
pub fn restart<L>(path: &std::ffi::OsStr, term: &Term<L>) {
    let t = all();
    let Some(f) = open(path) else { return };
    *t.file.lock().unwrap() = Some(f);
    *t.watch.lock().unwrap() = watch_spec();
    t.fed.lock().unwrap().clear();
    t.built.lock().unwrap().clear();
    t.once.lock().unwrap().clear();
    t.first.store(false, Ordering::Release);
    t.on.store(true, Ordering::Release);
    fed(term);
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
        if let Some(f) = t.file.lock().unwrap().as_mut() {
            let _ = writeln!(f, "{} {phase}", qpc());
        }
    }
}

/// Anota la fase solo la primera vez que pasa.
pub fn mark_once(phase: &'static str) {
    if let Some(t) = get() {
        let mut d = t.once.lock().unwrap();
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

/// La ventana armo un cuadro con la grilla de ahora (se llama con la emulacion tomada).
pub fn frame_built() {
    let Some(t) = get() else { return };
    let mut fed = t.fed.lock().unwrap();
    t.built.lock().unwrap().append(&mut fed);
}

/// Ese cuadro se presento.
pub fn frame_presented() {
    let Some(t) = get() else { return };
    if !t.first.swap(true, Ordering::AcqRel) {
        mark("first-present");
        // Cuando DWM compuso ese cuadro (lo que se ve en pantalla): DwmFlush espera la proxima
        // composicion con lo que estaba presentado. En otro hilo, para no frenar la ventana.
        std::thread::spawn(|| unsafe {
            if windows::Win32::Graphics::Dwm::DwmFlush().is_ok() {
                mark("first-composed");
            }
        });
    }
    for name in t.built.lock().unwrap().drain(..) {
        mark(&format!("{name}-shown"));
    }
}
