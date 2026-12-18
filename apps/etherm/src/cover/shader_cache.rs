//! Los shaders de los diseños ya compilados, para no compilarlos de nuevo en cada pestaña.
//!
//! Compilar uno grande con d3dcompiler tarda de uno a veinte segundos, y mientras tanto la pestaña
//! muestra el cover sin su dibujo. La clave es el SHA-256 del texto entero (common.hlsl, los
//! `params`, el archivo y lo que Etherm le agrega), la funcion y el perfil: cualquier cambio en el
//! diseño es otra clave, y lo viejo queda hasta que se lo lleva la poda.
//!
//! - En memoria, para todas las pestañas del proceso (las de Ethereon son un solo `--embed`). Si dos
//!   piden el mismo a la vez, la segunda espera a la primera en vez de compilarlo otra vez.
//! - En disco, `%LOCALAPPDATA%\Etherm\shader-cache` (o `<ETHERM_CONFIG_DIR>\shader-cache`, que las
//!   pruebas nunca tocan la del usuario): sirve al abrir Etherm de nuevo, y `--check-design` la deja
//!   lista para cuando se abra la pestaña. No es nada de seguridad: el codigo de los diseños ya es un
//!   archivo que cualquiera puede editar.
//! - Se poda por tamaño (`MAX_BYTES`), lo menos usado primero (leer uno le renueva la fecha), y
//!   nunca lo que este proceso usa o el diseño elegido (`pinned`).
//!
//! Quien pide y con que apuro (`Ctx`, por hilo; los hilos que se abren para compilar lo heredan con
//! `Ctx::run`):
//! - Una pestaña, a toda velocidad. Si trae `wanted` (overlay.rs) y deja de quererlo antes de empezar
//!   (settings ya paso a otro diseño), no se compila; si ya empezo, sigue mas despacio.
//! - El de fondo (warm.rs), de a uno y despacio, sin guardarlo en memoria. Si una pestaña pide lo que
//!   el de fondo esta compilando, lo espera y el de fondo pasa a toda velocidad.
//!
//! Los errores no se guardan: un shader que no compila se vuelve a intentar.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::*;

/// Lo mas que ocupa la cache en disco (cada archivo pesa de 10 a 200 KB, ~50 en promedio: unos 1300,
/// todos los diseños en todos sus modos con varias paletas). Lo de `pinned` queda aunque sobre.
const MAX_BYTES: u64 = 64 << 20;

/// Lo que espera un pedido con `wanted` antes de compilar: al recorrer los diseños en settings con las
/// flechas, los que se pasan de largo no llegan a empezar. La ventana mira la config una vez por tick
/// (250 ms): un diseño que se vio un solo tick ya no se quiere cuando esto termina. Al lado de lo que
/// tarda compilar (de 1 a 25 s), nada.
const GRACE: Duration = Duration::from_millis(300);

/// Lo que devuelve un pedido que se dejo de querer antes de compilar.
pub const CANCELLED: &str = "Overlay: no longer wanted";

type Key = [u8; 32];

/// Si quien lo pidio todavia lo quiere.
pub type Wanted = Arc<dyn Fn() -> bool + Send + Sync>;
/// Si el de fondo puede compilar ya: espera lo que haga falta (la PC ocupada) y dice false si tiene
/// que parar (otro plan, ahorro de bateria).
pub type Gate = Arc<dyn Fn() -> bool + Send + Sync>;

/// Quien pide, en este hilo.
#[derive(Clone, Default)]
pub struct Ctx {
    wanted: Option<Wanted>,
    /// El de fondo: cuando puede compilar; `pin`: es del diseño elegido.
    background: Option<(Gate, bool)>,
}

thread_local! {
    static CTX: RefCell<Ctx> = RefCell::default();
}

impl Ctx {
    /// El de este hilo, para pasarlo a los que abre.
    pub fn current() -> Self {
        CTX.with(|c| c.borrow().clone())
    }

    /// Una pestaña que puede dejar de quererlo (settings).
    pub fn wanted(w: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Ctx { wanted: Some(Arc::new(w)), background: None }
    }

    /// El de fondo (warm.rs).
    pub fn background(gate: Gate, pin: bool) -> Self {
        Ctx { wanted: None, background: Some((gate, pin)) }
    }

    /// `f` con este pedido en el hilo.
    pub fn run<R>(self, f: impl FnOnce() -> R) -> R {
        struct Back(Option<Ctx>);
        impl Drop for Back {
            fn drop(&mut self) {
                if let Some(c) = self.0.take() {
                    CTX.with(|x| *x.borrow_mut() = c);
                }
            }
        }
        let _back = Back(Some(CTX.with(|c| std::mem::replace(&mut *c.borrow_mut(), self))));
        f()
    }
}

// --- La velocidad de un hilo ---

/// Un hilo que esta compilando, para cambiarle la velocidad desde otro.
struct Th(HANDLE);

unsafe impl Send for Th {}

impl Th {
    fn current() -> Option<Th> {
        unsafe { OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, false, GetCurrentThreadId()) }.ok().map(Th)
    }
}

impl Drop for Th {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    /// La de siempre: que decida Windows.
    Normal,
    /// Lo que espera alguien: prioridad normal y fuera de EcoQoS.
    Urgent,
    /// De fondo: prioridad mas baja y EcoQoS (los nucleos de eficiencia, a menos frecuencia).
    Slow,
}

fn set_pace(h: HANDLE, p: Pace) {
    let prio = if p == Pace::Slow { THREAD_PRIORITY_LOWEST } else { THREAD_PRIORITY_NORMAL };
    let (control, state) = match p {
        Pace::Normal => (0, 0),
        Pace::Urgent => (THREAD_POWER_THROTTLING_EXECUTION_SPEED, 0),
        Pace::Slow => (THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_EXECUTION_SPEED),
    };
    let st = THREAD_POWER_THROTTLING_STATE { Version: THREAD_POWER_THROTTLING_CURRENT_VERSION, ControlMask: control, StateMask: state };
    unsafe {
        let _ = SetThreadPriority(h, prio);
        let _ = SetThreadInformation(h, ThreadPowerThrottling, &st as *const _ as *const _, std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32);
    }
}

/// La velocidad del hilo que llama.
pub fn pace(p: Pace) {
    set_pace(unsafe { GetCurrentThread() }, p);
}

// --- Lo compartido ---

/// Uno que se esta compilando (o leyendo del disco).
struct Run {
    th: Option<Th>,
    background: bool,
    /// None: alguien lo quiere si o si.
    wanted: Option<Wanted>,
    /// Va despacio (el de fondo, o uno que ya nadie queria).
    slow: bool,
}

impl Run {
    fn set(&mut self, slow: bool) {
        if self.slow != slow {
            self.slow = slow;
            if let Some(t) = &self.th {
                set_pace(t.0, if slow { Pace::Slow } else { Pace::Urgent });
            }
        }
    }
}

#[derive(Default)]
struct Shared {
    done: HashMap<Key, Vec<u8>>,
    busy: HashMap<Key, Run>,
    /// Lo que no se poda: lo que uso este proceso y lo del diseño elegido.
    pinned: HashSet<Key>,
}

fn shared() -> &'static (Mutex<Shared>, Condvar) {
    static S: OnceLock<(Mutex<Shared>, Condvar)> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, Shared> {
    shared().0.lock().unwrap_or_else(|e| e.into_inner())
}

fn key(src: &str, entry: &str, target: &str) -> Key {
    let mut h = Sha256::new();
    // Si cambia como se compila (las banderas de render.rs), todo lo de antes deja de valer.
    h.update(b"etherm-dxbc-1\0");
    for part in [entry, target, src] {
        h.update(part.len().to_le_bytes());
        h.update(part.as_bytes());
    }
    h.finalize().into()
}

// --- El disco ---

pub fn dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("etherm-test-shader-cache-{}", std::process::id())));
    }
    match std::env::var_os("ETHERM_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => Some(PathBuf::from(d).join("shader-cache")),
        None => std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Etherm").join("shader-cache")),
    }
}

fn file(dir: &Path, k: &Key) -> PathBuf {
    dir.join(format!("{}.dxbc", k.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

/// Un DXBC empieza asi; lo que no, es un archivo cortado o ajeno.
fn looks_right(b: &[u8]) -> bool {
    b.len() > 32 && b.starts_with(b"DXBC")
}

fn read(k: &Key) -> Option<Vec<u8>> {
    let path = file(&dir()?, k);
    let b = std::fs::read(&path).ok()?;
    if !looks_right(&b) {
        return None;
    }
    // Usado recien: lo ultimo que se poda.
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(b)
}

/// Esta en disco (el de fondo no lo lee: no lo necesita).
fn on_disk(k: &Key) -> bool {
    dir().is_some_and(|d| std::fs::metadata(file(&d, k)).is_ok_and(|m| m.len() > 32))
}

fn write(k: &Key, b: &[u8]) {
    let Some(d) = dir() else { return };
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    // Primero a un archivo propio y despues el nombre: otro proceso nunca lee uno a medias.
    let path = file(&d, k);
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, b).is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let keep: HashSet<PathBuf> = lock().pinned.iter().map(|k| file(&d, k)).collect();
    prune(&d, &keep, MAX_BYTES);
}

/// Deja lo mas nuevo hasta `max` bytes, mas lo de `keep`. Se lleva tambien los `.tmp` de mas de una
/// hora (un proceso que se cerro a mitad de guardar).
fn prune(d: &Path, keep: &HashSet<PathBuf>, max: u64) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let now = SystemTime::now();
    let mut all: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for e in rd.filter_map(|e| e.ok()) {
        let (p, Ok(m)) = (e.path(), e.metadata()) else { continue };
        let t = m.modified().unwrap_or(now);
        match p.extension().and_then(|x| x.to_str()) {
            Some("dxbc") => all.push((t, m.len(), p)),
            Some(x) if x.starts_with("tmp") && now.duration_since(t).is_ok_and(|a| a > Duration::from_secs(3600)) => drop(std::fs::remove_file(&p)),
            _ => {}
        }
    }
    let mut total: u64 = all.iter().filter(|e| keep.contains(&e.2)).map(|e| e.1).sum();
    all.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (_, len, p) in all.into_iter().filter(|e| !keep.contains(&e.2)) {
        total += len;
        if total > max {
            let _ = std::fs::remove_file(p);
        }
    }
}

// --- Pedir ---

/// Lo compilado de `src`: de la memoria, del disco o de `compile`, que corre una sola vez por clave
/// aunque lo pidan varios hilos juntos. Con el `Ctx` del de fondo solo lo deja en disco, y devuelve
/// vacio si ya estaba.
pub fn get_or(src: &str, entry: &str, target: &str, compile: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    let k = key(src, entry, target);
    let ctx = Ctx::current();
    #[cfg(test)]
    if CAPTURE.with(|c| c.borrow_mut().as_mut().map(|v| v.push((src.to_string(), entry.to_string(), target.to_string())))).is_some() {
        return Err("captured".into());
    }
    if let Some((gate, pin)) = ctx.background {
        return warm(k, &gate, pin, compile);
    }
    let (_, cv) = shared();
    {
        let mut s = lock();
        s.pinned.insert(k);
        // Llego otro pedido: el que se estaba compilando para algo que ya nadie mira, despacio.
        for r in s.busy.values_mut() {
            if !r.background && r.wanted.as_ref().is_some_and(|w| !w()) {
                r.set(true);
            }
        }
        loop {
            if let Some(b) = s.done.get(&k) {
                return Ok(b.clone());
            }
            let Some(r) = s.busy.get_mut(&k) else { break };
            // Ahora lo quiere este: a toda velocidad, y que no se lo pare.
            r.wanted = ctx.wanted.clone();
            r.set(false);
            s = cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.busy.insert(k, Run { th: Th::current(), background: false, wanted: ctx.wanted.clone(), slow: false });
    }
    let r = match read(&k) {
        Some(b) => Ok(b),
        None if ctx.wanted.is_some() && !still_wanted(&k) => Err(CANCELLED.to_string()),
        None => compile().inspect(|b| write(&k, b)),
    };
    let mut s = lock();
    if s.busy.remove(&k).is_some_and(|r| r.slow) {
        pace(Pace::Normal);
    }
    if let Ok(b) = &r {
        s.done.insert(k, b.clone());
    }
    cv.notify_all();
    r
}

/// Despues de `GRACE`, si alguien todavia quiere `k` (el que lo pidio, o el que se sumo a esperarlo).
fn still_wanted(k: &Key) -> bool {
    std::thread::sleep(GRACE);
    let w = lock().busy.get(k).and_then(|r| r.wanted.clone());
    w.is_none_or(|w| w())
}

/// El de fondo: compila `k` si no esta en ningun lado ni lo esta compilando nadie, y lo deja en disco.
/// Vacio: ya estaba. Err: `gate` dijo que pare, o no compila.
fn warm(k: Key, gate: &Gate, pin: bool, compile: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    let free = |s: &Shared| !s.done.contains_key(&k) && !s.busy.contains_key(&k) && !on_disk(&k);
    {
        let mut s = lock();
        if pin {
            s.pinned.insert(k);
        }
        if !free(&s) {
            return Ok(Vec::new());
        }
    }
    // Esperar a que se pueda (sin tomar nada: mientras tanto lo puede pedir una pestaña).
    if !gate() {
        return Err("stopped".into());
    }
    {
        let mut s = lock();
        if !free(&s) {
            return Ok(Vec::new());
        }
        s.busy.insert(k, Run { th: Th::current(), background: true, wanted: None, slow: true });
    }
    pace(Pace::Slow);
    let r = compile();
    if let Ok(b) = &r {
        write(&k, b);
    }
    let mut s = lock();
    s.busy.remove(&k);
    shared().1.notify_all();
    drop(s);
    // Si una pestaña lo apuro, de vuelta despacio.
    pace(Pace::Slow);
    r
}

/// Una pestaña esta compilando algo que quiere: el de fondo espera.
pub fn foreground_busy() -> bool {
    lock().busy.values().any(|r| !r.background && !r.slow)
}

/// Uno solo a la vez (por carpeta de cache) compila de fondo, entre todos los procesos de Etherm: un
/// mutex con nombre, del hilo que lo toma. None: lo tiene otro.
pub struct Exclusive(HANDLE);

impl Exclusive {
    pub fn try_take() -> Option<Self> {
        use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
        let d = dir()?;
        let mut h = Sha256::new();
        h.update(d.to_string_lossy().to_lowercase().as_bytes());
        let tag: String = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
        let name = windows::core::HSTRING::from(format!("Local\\etherm-shader-warm-{tag}"));
        unsafe {
            let m = CreateMutexW(None, false, &name).ok()?;
            let w = WaitForSingleObject(m, 0);
            if w == WAIT_OBJECT_0 || w == WAIT_ABANDONED {
                Some(Exclusive(m))
            } else {
                let _ = CloseHandle(m);
                None
            }
        }
    }
}

impl Drop for Exclusive {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Las pruebas que miden (warm.rs) juntan los textos en vez de compilarlos.
    pub static CAPTURE: RefCell<Option<Vec<(String, String, String)>>> = const { RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    fn dxbc(tag: u8) -> Vec<u8> {
        let mut v = b"DXBC".to_vec();
        v.extend(std::iter::repeat(tag).take(60));
        v
    }

    /// Una clave por texto, funcion y perfil; un cambio en cualquiera es otra.
    #[test]
    fn every_part_counts() {
        let a = key("x", "main", "ps_5_0");
        assert_eq!(a, key("x", "main", "ps_5_0"));
        assert_ne!(a, key("y", "main", "ps_5_0"));
        assert_ne!(a, key("x", "update", "ps_5_0"));
        assert_ne!(a, key("x", "main", "cs_5_0"));
        // Las partes no se corren de una a otra.
        assert_ne!(key("ab", "c", "t"), key("b", "ac", "t"));
    }

    fn unique(tag: &str) -> String {
        format!("// prueba {tag} {:?} {}", std::thread::current().id(), std::process::id())
    }

    /// Varios hilos con el mismo shader: se compila una vez y todos reciben lo mismo. Uno que falla no
    /// queda guardado.
    #[test]
    fn compiles_once_and_forgets_failures() {
        let src = unique("once");
        let runs = Arc::new(AtomicU32::new(0));
        let hs: Vec<_> = (0..6)
            .map(|_| {
                let (src, runs) = (src.clone(), runs.clone());
                std::thread::spawn(move || {
                    get_or(&src, "only-in-memory", "test", || {
                        runs.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(50));
                        Ok(dxbc(7))
                    })
                })
            })
            .collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), Ok(dxbc(7)));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        let bad = format!("{src} malo");
        assert!(get_or(&bad, "e", "t", || Err("no".into())).is_err());
        assert_eq!(get_or(&bad, "e", "t", || Ok(dxbc(1))), Ok(dxbc(1)));
    }

    /// Lo que no parece un DXBC no se usa.
    #[test]
    fn only_dxbc_counts() {
        assert!(looks_right(&dxbc(0)));
        assert!(!looks_right(b"DXBC"));
        assert!(!looks_right(&[0u8; 64]));
    }

    /// Lo que se dejo de querer antes de empezar no se compila; lo que alguien quiere, si.
    #[test]
    fn what_nobody_wants_is_not_compiled() {
        let src = unique("unwanted");
        let ran = Arc::new(AtomicBool::new(false));
        let r2 = ran.clone();
        let r = Ctx::wanted(|| false).run(|| get_or(&src, "e", "t", move || {
            r2.store(true, Ordering::SeqCst);
            Ok(dxbc(1))
        }));
        assert_eq!(r, Err(CANCELLED.to_string()));
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(Ctx::wanted(|| true).run(|| get_or(&src, "e", "t", || Ok(dxbc(2)))), Ok(dxbc(2)));
    }

    /// El de fondo deja el shader en disco (no en memoria) y no compila lo que ya esta; una pestaña
    /// que lo pide despues lo lee del disco. Si `gate` dice que pare, para.
    #[test]
    fn background_fills_the_disk() {
        let src = unique("background");
        let go: Gate = Arc::new(|| true);
        let runs = Arc::new(AtomicU32::new(0));
        // La primera vez lo compila; la segunda ya esta.
        for skipped in [false, true] {
            let r = runs.clone();
            let out = Ctx::background(go.clone(), false).run(|| get_or(&src, "e", "t", move || Ok(dxbc(r.fetch_add(1, Ordering::SeqCst) as u8 + 3))));
            assert_eq!(out.map(|b| b.is_empty()), Ok(skipped));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let k = key(&src, "e", "t");
        assert!(!lock().done.contains_key(&k) && on_disk(&k));
        assert_eq!(get_or(&src, "e", "t", || Err("should come from the disk".into())), Ok(dxbc(3)));

        let stop: Gate = Arc::new(|| false);
        let other = unique("background-stopped");
        assert!(Ctx::background(stop, false).run(|| get_or(&other, "e", "t", || Ok(dxbc(1)))).is_err());
        assert!(!on_disk(&key(&other, "e", "t")));
    }

    /// Una pestaña que pide lo que el de fondo esta compilando lo espera y no lo compila de nuevo.
    #[test]
    fn a_tab_waits_for_the_background() {
        let src = unique("join");
        let go: Gate = Arc::new(|| true);
        let s2 = src.clone();
        let bg = std::thread::spawn(move || {
            Ctx::background(go, false).run(|| {
                get_or(&s2, "e", "t", || {
                    std::thread::sleep(Duration::from_millis(300));
                    Ok(dxbc(9))
                })
            })
        });
        let k = key(&src, "e", "t");
        while !lock().busy.contains_key(&k) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(get_or(&src, "e", "t", || Err("compiled twice".into())), Ok(dxbc(9)));
        assert_eq!(bg.join().unwrap(), Ok(dxbc(9)));
    }

    /// La poda deja lo mas nuevo hasta el tope y nunca lo de `keep`.
    #[test]
    fn prune_keeps_the_newest_and_the_pinned() {
        let d = std::env::temp_dir().join(format!("etherm-test-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let t0 = SystemTime::now() - Duration::from_secs(1000);
        let mut paths = Vec::new();
        for i in 0..6u64 {
            let p = d.join(format!("{i}.dxbc"));
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t0 + Duration::from_secs(i * 10)).unwrap();
            paths.push(p);
        }
        // 0 es el mas viejo, pero esta en `keep`.
        let keep: HashSet<PathBuf> = [paths[0].clone()].into();
        prune(&d, &keep, 450);
        let left: Vec<bool> = paths.iter().map(|p| p.exists()).collect();
        assert_eq!(left, [true, false, false, true, true, true]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
