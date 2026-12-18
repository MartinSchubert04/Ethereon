//! Los shaders de todos los diseños, compilados de antemano y de fondo: que ninguno tarde los 5–7 s
//! de la primera vez al abrirlo en una pestaña o al pasar por el en settings.
//!
//! Un solo hilo por proceso, de a un shader, a la prioridad mas baja y en EcoQoS (los nucleos de
//! eficiencia): nunca compite con lo que se dibuja ni con un juego. Lo que ya esta en la cache de disco
//! (shader_cache.rs) cuesta leer el JSON y un hash. Antes de cada compilacion espera (`gate`) mientras
//! una pestaña compila algo que necesita ya, mientras la PC esta ocupada (`BUSY`), con una aplicacion a
//! pantalla completa (un juego) o con el ahorro de bateria prendido.
//!
//! El orden: primero lo que se va a ver (el overlay del cover en su modo, el vivo y el diseño del
//! cover), despues los demas diseños en todos sus modos (un diseño puesto como vivo usa el de
//! fabrica, que esta entre ellos). Arranca:
//! - `SETTLE` despues de que el host o la ventana empiezan a preparar el overlay (`overlay::prewarm`),
//!   cuando la primera pestaña ya esta;
//! - en el acto al abrir Settings;
//! - `QUIET` despues de que cambia algo en la carpeta de los diseños (uno nuevo, uno editado).
//!
//! Entre procesos (cada host de Ethereon, ventanas sueltas, el repuesto), uno a la vez:
//! `shader_cache::Exclusive`. Los colores son parte de la clave: con otra paleta, otra pasada.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::WaitForSingleObject;

use super::design::{self, Design, OverlayLayer};
use super::overlay::{self, Pick};
use super::shader_cache::{self, Ctx, Gate, Pace};
use crate::config::{Config, Palette};

/// Cuanto espera desde que arranca el host: que la primera pestaña termine de abrir.
const SETTLE: Duration = Duration::from_secs(5);
/// Con la PC mas ocupada que esto (todos los nucleos, de 0 a 1), espera.
const BUSY: f64 = 0.5;
/// Cada cuanto vuelve a mirar si ya puede seguir.
const NAP: Duration = Duration::from_secs(5);
/// Lo que espera despues del ultimo cambio en la carpeta de los diseños (se guardan varios archivos).
const QUIET: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Plan {
    pal: Option<Palette>,
    first: Vec<Pick>,
    /// Sube con cada cosa nueva que hacer; el hilo para lo que estaba haciendo y empieza de nuevo.
    gen: u64,
    /// Desde cuando puede empezar.
    at: Option<Instant>,
}

fn plan() -> &'static (Mutex<Plan>, Condvar) {
    static P: OnceLock<(Mutex<Plan>, Condvar)> = OnceLock::new();
    P.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, Plan> {
    plan().0.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lo que se ve con esta config: el overlay del cover en su modo, el vivo (sin modo: los modos son del
/// cover) y el diseño del cover.
pub fn picks(cfg: &Config) -> Vec<Pick> {
    let mut v: Vec<Pick> = overlay::wanted(cfg);
    if super::fetch::chosen(cfg) == crate::config::sections::cover::Preset::Design {
        let name = cfg.cover.design.trim();
        if let Some(dir) = design::find(name) {
            let p = Pick { dir, mode: design::mode_for(cfg, name) };
            if !v.contains(&p) {
                v.push(p);
            }
        }
    }
    v
}

/// Que se compilen todos los diseños con estos colores, `first` primero. `now`: ya (Settings); si no,
/// en `SETTLE` (el arranque).
pub fn kick(first: Vec<Pick>, pal: Palette, now: bool) {
    // Las pruebas no compilan los diseños del usuario.
    if cfg!(test) {
        return;
    }
    let mut p = lock();
    if p.pal.as_ref() != Some(&pal) || p.first != first {
        p.pal = Some(pal);
        p.first = first;
        p.gen += 1;
    }
    let at = Instant::now() + if now { Duration::ZERO } else { SETTLE };
    p.at = Some(p.at.map_or(at, |a| a.min(at)));
    drop(p);
    plan().1.notify_all();
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let ok = std::thread::Builder::new().name("shader-warm".into()).spawn(worker).is_ok();
        if !ok {
            STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

fn worker() {
    shader_cache::pace(Pace::Slow);
    let mut watch = Watch::default();
    let mut changed: Option<Instant> = None;
    let mut done = 0u64;
    loop {
        // Esperar algo que hacer: un plan nuevo, o un cambio en la carpeta de los diseños.
        let (pal, first, gen) = loop {
            {
                let mut p = lock();
                if changed.is_some_and(|t| t.elapsed() >= QUIET) {
                    changed = None;
                    p.gen += 1;
                }
                let due = p.at.is_some_and(|at| Instant::now() >= at);
                if let (true, true, Some(pal)) = (p.gen != done, due, p.pal.clone()) {
                    break (pal, p.first.clone(), p.gen);
                }
                let _ = plan().1.wait_timeout(p, Duration::from_secs(1));
            }
            if watch.changed() {
                changed = Some(Instant::now());
            }
        };
        let Some(_one) = shader_cache::Exclusive::try_take() else {
            // Lo hace otro proceso: mas tarde, lo que falte (casi nada) se hace aca.
            std::thread::sleep(NAP * 2);
            continue;
        };
        let t0 = Instant::now();
        let n = sweep(&pal, &first, gen);
        if let Some(n) = n {
            done = gen;
            if n > 0 {
                crate::events::note(&format!("shader warm-up: {n} shader(s) compiled in the background in {:.0} s", t0.elapsed().as_secs_f64()));
            }
        }
    }
}

/// Cada diseño en cada uno de sus modos, `first` primero. None: se paro (otro plan).
fn sweep(pal: &Palette, first: &[Pick], gen: u64) -> Option<usize> {
    let mut all: Vec<Pick> = first.to_vec();
    for name in design::list() {
        let Some(dir) = design::find(&name) else { continue };
        for mode in modes(&dir) {
            let p = Pick { dir: dir.clone(), mode };
            if !all.contains(&p) {
                all.push(p);
            }
        }
    }
    let gate: Gate = Arc::new(move || go(gen));
    let mut n = 0;
    for (i, p) in all.iter().enumerate() {
        if lock().gen != gen {
            return None;
        }
        let Ok((d, issues)) = Design::load_mode(&p.dir, pal, &p.mode) else { continue };
        if issues.iter().any(|i| i.error) {
            continue;
        }
        for layer in design::overlays(&d).0 {
            let ctx = Ctx::background(gate.clone(), i < first.len());
            for r in ctx.run(|| compile(&layer)) {
                match r {
                    Ok(true) => n += 1,
                    Err(_) if lock().gen != gen => return None,
                    _ => {}
                }
            }
        }
    }
    Some(n)
}

/// Lo mismo que compila `overlay::compile` (las mismas claves), de a uno. Ok(true): compilo algo.
fn compile(l: &OverlayLayer) -> Vec<Result<bool, String>> {
    let mut out = vec![l.code.compile("etherm_main", "ps_5_0", overlay::MAIN).map(|b| !b.is_empty())];
    if l.code.has("update") {
        out.push(l.code.compile("update", "cs_5_0", "").map(|b| !b.is_empty()));
    }
    out
}

/// Los modos de un diseño: los suyos (o el unico) y los genericos que no tiene.
fn modes(dir: &std::path::Path) -> Vec<String> {
    let (own, _) = design::modes_of(dir);
    let mut v: Vec<String> = if own.is_empty() { vec![String::new()] } else { own.into_iter().map(|m| m.0).collect() };
    let more: Vec<String> = design::GENERIC.iter().map(|g| g.0.to_string()).filter(|g| g != "original" && !v.contains(g)).collect();
    v.extend(more);
    v
}

/// Si se puede compilar ya: espera mientras una pestaña compila, la PC esta ocupada, hay un juego a
/// pantalla completa o esta el ahorro de bateria. false: hay otro plan.
fn go(gen: u64) -> bool {
    loop {
        if lock().gen != gen {
            return false;
        }
        if shader_cache::foreground_busy() {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        if saver() || full_screen() || cpu_busy(Duration::from_millis(250)) > BUSY {
            std::thread::sleep(NAP);
            continue;
        }
        return true;
    }
}

/// El ahorro de bateria de Windows esta prendido.
fn saver() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.SystemStatusFlag == 1
}

/// Una aplicacion a pantalla completa (un juego, una presentacion) que no es este proceso.
fn full_screen() -> bool {
    use windows::Win32::UI::Shell::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let Ok(s) = (unsafe { SHQueryUserNotificationState() }) else { return false };
    match s {
        QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE => true,
        QUNS_BUSY => {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
            pid != std::process::id()
        }
        _ => false,
    }
}

/// Cuanto de la CPU (todos los nucleos) se uso en `over`, de 0 a 1.
fn cpu_busy(over: Duration) -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let now = || {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
        let v = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        // `kernel` incluye `idle`.
        (v(idle), v(kernel) + v(user))
    };
    let (i0, a0) = now();
    std::thread::sleep(over);
    let (i1, a1) = now();
    let all = a1.saturating_sub(a0);
    if all == 0 {
        return 0.0;
    }
    1.0 - i1.saturating_sub(i0) as f64 / all as f64
}

/// Avisa cuando cambia algo en la carpeta de los diseños.
#[derive(Default)]
struct Watch {
    h: Option<HANDLE>,
    tried: Option<Instant>,
}

impl Watch {
    fn changed(&mut self) -> bool {
        if self.h.is_none() && self.tried.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            // La carpeta puede no existir todavia: se prueba cada tanto.
            self.tried = Some(Instant::now());
            let dir: Option<PathBuf> = design::home().filter(|d| d.is_dir());
            self.h = dir.and_then(|d| {
                let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
                unsafe { FindFirstChangeNotificationW(&windows::core::HSTRING::from(d.as_os_str()), true, what) }.ok()
            });
        }
        let Some(h) = self.h else { return false };
        if unsafe { WaitForSingleObject(h, 0) } != WAIT_OBJECT_0 {
            return false;
        }
        if unsafe { FindNextChangeNotification(h) }.is_err() {
            unsafe {
                let _ = FindCloseChangeNotification(h);
            }
            self.h = None;
        }
        true
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(h) = self.h.take() {
            unsafe {
                let _ = FindCloseChangeNotification(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_once() {
        let d = std::env::temp_dir().join(format!("etherm-warm-modes-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(design::FILE), r#"{"name": "x", "overlay": {"shader": "a.hlsl"}}"#).unwrap();
        assert_eq!(modes(&d), ["", "ascii", "dither", "dots"]);
        std::fs::write(d.join(design::FILE), r#"{"name": "x", "modes": {"hd": {}, "dots": {}}, "overlay": {"shader": "a.hlsl"}}"#).unwrap();
        let mut m = modes(&d);
        m.sort();
        assert_eq!(m, ["ascii", "dither", "dots", "hd"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    // --- Mediciones (docs/etherm-perf.md, "Shader warm-up") ---
    //
    // $env:ETHERM_CONFIG_DIR = "<una copia de los diseños>"; cargo test -p etherm compile_bench -- --ignored --nocapture

    unsafe fn fxc(src: &str, entry: &str, target: &str, flags: u32) -> Result<Vec<u8>, String> {
        use windows::core::PCSTR;
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        let (mut code, mut errors) = (None, None);
        let (e, t) = (std::ffi::CString::new(entry).unwrap(), std::ffi::CString::new(target).unwrap());
        let r = D3DCompile(src.as_ptr() as *const _, src.len(), PCSTR::null(), None, None, PCSTR(e.as_ptr() as *const u8), PCSTR(t.as_ptr() as *const u8), flags, 0, &mut code, Some(&mut errors));
        match (r, code) {
            (Ok(()), Some(c)) => Ok(std::slice::from_raw_parts(c.GetBufferPointer() as *const u8, c.GetBufferSize()).to_vec()),
            (r, _) => Err(format!("{r:?} {}", errors.map(|e| String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize())).to_string()).unwrap_or_default())),
        }
    }

    /// Los textos que compila cada diseño en cada modo, sin repetir: (diseño/modo, texto, funcion, perfil).
    fn sources() -> Vec<(String, String, String, String)> {
        let pal = crate::config::resolve_with(&Default::default(), Config::default()).style.palette;
        let mut out: Vec<(String, String, String, String)> = Vec::new();
        for name in design::list() {
            let dir = design::find(&name).unwrap();
            for m in modes(&dir) {
                let Ok((d, _)) = Design::load_mode(&dir, &pal, &m) else { continue };
                for l in design::overlays(&d).0 {
                    shader_cache::CAPTURE.with(|c| *c.borrow_mut() = Some(Vec::new()));
                    let _ = compile(&l);
                    for (src, e, t) in shader_cache::CAPTURE.with(|c| c.borrow_mut().take()).unwrap() {
                        if !out.iter().any(|o| o.1 == src && o.2 == e && o.3 == t) {
                            out.push((format!("{name}/{}", if m.is_empty() { "default" } else { &m }), src, e, t));
                        }
                    }
                }
            }
        }
        out
    }

    #[test]
    #[ignore]
    fn compile_bench() {
        let all = sources();
        let big: Vec<_> = all.iter().filter(|s| !s.0.contains("/ascii") && !s.0.contains("/dither") && !s.0.contains("/dots")).cloned().collect();
        println!("{} shaders ({} of the designs' own overlays)", all.len(), big.len());
        let time = |s: &(String, String, String, String), f: u32| {
            let t = Instant::now();
            let r = unsafe { fxc(&s.1, &s.2, &s.3, f) };
            (t.elapsed().as_secs_f64(), r.map(|b| b.len()).unwrap_or(0))
        };
        // Banderas: lo de ahora (O3) y lo que se podria usar para la primera vez.
        const O3: u32 = 1 << 15;
        const O1: u32 = 0;
        const O0: u32 = 1 << 14;
        const SKIP_OPT: u32 = 1 << 2;
        const SKIP_VAL: u32 = 1 << 1;
        let variants = [("O3 (now)", O3), ("O1", O1), ("O0", O0), ("skip optimization", SKIP_OPT), ("O3 + skip validation", O3 | SKIP_VAL)];
        let mut per: Vec<Vec<(f64, usize)>> = vec![Vec::new(); variants.len()];
        for s in &all {
            let mut line = format!("{:28} {:12}", s.0, s.2);
            for (i, (_, f)) in variants.iter().enumerate() {
                let r = time(s, *f);
                line += &format!(" {:7.2}s {:6}B", r.0, r.1);
                per[i].push(r);
            }
            println!("{line}");
        }
        for (i, (n, _)) in variants.iter().enumerate() {
            let mut t: Vec<f64> = per[i].iter().map(|r| r.0).collect();
            let sum: f64 = t.iter().sum();
            t.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("{n:22} total {sum:7.1} s  median {:.2} s  max {:.2} s", t[t.len() / 2], t[t.len() - 1]);
        }
        // En paralelo: ¿d3dcompiler compila varios a la vez, o hay un candado adentro?
        let pick: Vec<_> = big.iter().take(8).cloned().collect();
        let serial: f64 = pick.iter().map(|s| time(s, O3).0).sum();
        let t = Instant::now();
        std::thread::scope(|sc| {
            for s in &pick {
                sc.spawn(move || unsafe { fxc(&s.1, &s.2, &s.3, O3) });
            }
        });
        println!("8 shaders: serial {serial:.1} s, 8 threads {:.1} s", t.elapsed().as_secs_f64());
        // De fondo (prioridad baja + EcoQoS) contra normal, el mas lento.
        let at = (0..all.len()).max_by(|a, b| per[0][*a].0.partial_cmp(&per[0][*b].0).unwrap()).unwrap();
        let slowest = all[at].clone();
        let normal = time(&slowest, O3).0;
        let bg = std::thread::spawn(move || {
            shader_cache::pace(Pace::Slow);
            let t = Instant::now();
            let _ = unsafe { fxc(&slowest.1, &slowest.2, &slowest.3, O3) };
            t.elapsed().as_secs_f64()
        })
        .join()
        .unwrap();
        println!("slowest: normal {normal:.2} s, background pace {bg:.2} s");
    }
}
