//! startbench: cuanto tarda una terminal en abrir hasta el splash y el prompt de PowerShell.
//!
//! ```text
//! cargo run -p etherm --release --example startbench -- --name wt --class CASCADIA_HOSTING_WINDOW_CLASS --runs 10 --key -- wt.exe -w new
//! ```
//!
//! Sin tocar el foco del usuario: las ventanas se abren minimizadas sin activarse (STARTUPINFO
//! `SW_SHOWMINNOACTIVE`; Etherm con `ETHERM_TEST=1`, al fondo y sin activarse) y nada se mide por
//! pixeles de la pantalla. Por cada corrida:
//! - t0 = QPC justo antes de `CreateProcess` del comando.
//! - Un hook de WinEvent (fuera de proceso) anota cuando aparece la ventana nueva de la clase pedida
//!   (si no quedo minimizada y no es Etherm, la minimiza sin activarla).
//! - Apenas existe la shell (hija del proceso lanzado o del dueño de la ventana) el banco se pega a
//!   su consola (`AttachConsole`) y lee el buffer visible cada ~1 ms buscando textos: por defecto
//!   `splash` = "The card of the day" (el splash ya escrito entero), `prompt` = "❯ " y, con
//!   `--key`, `echo` = "❯ x": al pegarse escribe una `x` en el buffer de entrada, como alguien que
//!   tipea apenas abre la terminal, y `echo` aparece cuando PSReadLine ya la leyo y la dibujo.
//!   Es lo que la shell escribio en su consola: la terminal lo muestra despues (para Windows
//!   Terminal es una cota inferior de lo que ve el usuario).
//! - Lo que el programa anote en `ETHERM_STARTUP_TRACE` / `BENCH_MARKS` (lineas `<qpc> <fase>`) se
//!   muestra relativo a t0: Etherm anota ahi cada fase y cuando presenta el cuadro con cada texto.
//!
//! Al terminar cierra solo lo que abrio: mata la shell por PID, cierra la ventana y espera que el
//! proceso termine (Windows Terminal solo si la corrida lo abrio).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Console::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static CLASS: Mutex<String> = Mutex::new(String::new());
static EXCLUDE: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static FOUND: AtomicIsize = AtomicIsize::new(0);
static SHOW_T: AtomicI64 = AtomicI64::new(0);
static ARMED: AtomicU32 = AtomicU32::new(0);
static FORCED_MIN: AtomicU32 = AtomicU32::new(0);
/// Una ventana de la prueba quedo al frente (no deberia pasar nunca): se minimiza y se corta la serie.
static STOLE: AtomicU32 = AtomicU32::new(0);
/// El exe que se prueba (lo que va despues de `--`), para reconocer sus ventanas.
static EXE: Mutex<String> = Mutex::new(String::new());

fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

fn freq() -> i64 {
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f
}

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn owner_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

fn candidate(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return false;
    }
    let want = CLASS.lock().unwrap().clone();
    class_of(hwnd) == want && !EXCLUDE.lock().unwrap().contains(&(hwnd.0 as isize))
}

fn claim(hwnd: HWND) {
    if FOUND.compare_exchange(0, hwnd.0 as isize, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        SHOW_T.store(qpc(), Ordering::Release);
        // Que no tape nada: si no quedo minimizada (y no es Etherm en modo prueba, que va al fondo), se minimiza sin activarla.
        unsafe {
            if !IsIconic(hwnd).as_bool() && class_of(hwnd) != "EthermWindow" {
                let _ = ShowWindowAsync(hwnd, SW_SHOWMINNOACTIVE);
                FORCED_MIN.store(1, Ordering::Release);
            }
        }
    }
}

/// Si la ventana del frente es de la prueba (la que se encontro o una nueva de esas clases), se
/// minimiza sin activarla y se anota: el usuario puede estar trabajando y nada de esto le puede
/// tapar nada ni sacarle el foco.
fn guard_foreground(pids: &[u32]) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return;
        }
        // Solo ventanas de la prueba: la encontrada, las de los procesos lanzados y un Etherm del exe
        // que se prueba. Nunca una de otro programa (el usuario puede abrir una consola en medio).
        let pid = owner_pid(fg);
        let exe = EXE.lock().unwrap().clone();
        let ours = fg.0 as isize == FOUND.load(Ordering::Acquire)
            || pids.iter().any(|&p| p != 0 && p == pid)
            || (class_of(fg) == "EthermWindow" && !exe.is_empty() && image(pid).eq_ignore_ascii_case(&exe) && !EXCLUDE.lock().unwrap().contains(&(fg.0 as isize)));
        if ours {
            let _ = ShowWindowAsync(fg, SW_SHOWMINNOACTIVE);
            STOLE.store(1, Ordering::Release);
        }
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, _ev: u32, hwnd: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if ARMED.load(Ordering::Acquire) == 0 || obj != 0 || child != 0 || FOUND.load(Ordering::Acquire) != 0 {
        return;
    }
    if candidate(hwnd) {
        claim(hwnd);
    }
}

fn hook_thread() {
    std::thread::spawn(|| unsafe {
        let _h = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

unsafe extern "system" fn enum_cb(hwnd: HWND, l: LPARAM) -> BOOL {
    let v = &mut *(l.0 as *mut Vec<isize>);
    v.push(hwnd.0 as isize);
    true.into()
}

/// `--desktop`: el escritorio aparte donde corre la terminal (0 = el del usuario).
static DESKTOP: AtomicIsize = AtomicIsize::new(0);

fn all_windows() -> Vec<isize> {
    let mut v: Vec<isize> = Vec::new();
    unsafe {
        let d = DESKTOP.load(Ordering::Acquire);
        if d != 0 {
            let _ = windows::Win32::System::StationsAndDesktops::EnumDesktopWindows(Some(windows::Win32::System::StationsAndDesktops::HDESK(d as *mut _)), Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
        } else {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
        }
    }
    v
}

struct Proc {
    pid: u32,
    parent: u32,
    exe: String,
}

fn processes() -> Vec<Proc> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                out.push(Proc { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe: String::from_utf16_lossy(&e.szExeFile[..n]) });
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Ruta del exe de un proceso.
fn image(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if ok {
            String::from_utf16_lossy(&buf[..n as usize])
        } else {
            String::new()
        }
    }
}

/// Sin EcoQoS: Windows no le baja la velocidad aunque no tenga una ventana a la vista.
fn no_throttle(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SET_INFORMATION, false, pid) {
            let st = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
            let _ = SetProcessInformation(h, ProcessPowerThrottling, &st as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
            let _ = CloseHandle(h);
        }
    }
}

fn kill(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

fn wait_exit(pid: u32, ms: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let r = WaitForSingleObject(h, ms);
                let _ = CloseHandle(h);
                r != WAIT_TIMEOUT
            }
            Err(_) => true,
        }
    }
}

fn open_con(name: windows::core::PCWSTR) -> Option<HANDLE> {
    unsafe { CreateFileW(name, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None).ok() }
}

/// Escribe una `x` en el buffer de entrada de la consola a la que el banco esta pegado.
fn type_key() -> bool {
    let Some(h) = open_con(windows::core::w!("CONIN$")) else { return false };
    let mut recs = [INPUT_RECORD::default(); 2];
    for (i, down) in [true, false].into_iter().enumerate() {
        recs[i].EventType = KEY_EVENT as u16;
        recs[i].Event.KeyEvent = KEY_EVENT_RECORD {
            bKeyDown: down.into(),
            wRepeatCount: 1,
            wVirtualKeyCode: 0x58,
            wVirtualScanCode: 0x2D,
            uChar: KEY_EVENT_RECORD_0 { UnicodeChar: 'x' as u16 },
            dwControlKeyState: 0,
        };
    }
    let mut n = 0;
    let ok = unsafe { WriteConsoleInputW(h, &recs, &mut n) }.is_ok();
    unsafe {
        let _ = CloseHandle(h);
    }
    ok
}

/// Texto de la parte visible del buffer de la consola.
fn screen_text(h: HANDLE, buf: &mut Vec<u16>) -> Option<String> {
    unsafe {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        GetConsoleScreenBufferInfo(h, &mut info).ok()?;
        let w = info.dwSize.X.max(1) as usize;
        let rows = (info.srWindow.Bottom - info.srWindow.Top + 1).max(1) as usize;
        buf.resize(w * rows, 0);
        let mut n = 0;
        ReadConsoleOutputCharacterW(h, buf, COORD { X: 0, Y: info.srWindow.Top }, &mut n).ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// Entorno nuevo del usuario (registro), sin lo que heredo este proceso.
fn fresh_env() -> Vec<(String, String)> {
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    let mut out = Vec::new();
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return out;
        }
        let mut block = std::ptr::null_mut();
        if CreateEnvironmentBlock(&mut block, Some(tok), false).is_ok() {
            let mut p = block as *const u16;
            loop {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                if n == 0 {
                    break;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                if let Some((k, v)) = s.split_once('=').filter(|(k, _)| !k.is_empty()) {
                    out.push((k.to_string(), v.to_string()));
                }
                p = p.add(n + 1);
            }
            let _ = DestroyEnvironmentBlock(block);
        }
        let _ = CloseHandle(tok);
    }
    out
}

struct Args {
    name: String,
    runs: usize,
    class: String,
    shell: String,
    key: bool,
    timeout_ms: u64,
    gap_ms: u64,
    linger_ms: u64,
    poll_us: u64,
    key_delay_ms: u64,
    out: Option<PathBuf>,
    cmd: String,
    show: u16,
    watch: Vec<(String, String)>,
    env: Vec<(String, String)>,
    unset: Vec<String>,
    /// El entorno de una sesion nueva del usuario (como el que arma Windows Terminal), no el del arnes.
    clean_env: bool,
    /// Sacarle a la shell el recorte de velocidad de Windows para procesos en segundo plano (EcoQoS).
    no_throttle: bool,
    /// La shell puede existir antes de lanzar (Etherm residente con una shell precargada).
    old_shell: bool,
    /// Etherm de repuesto: la ventana ya existe oculta y la shell ya esta abierta.
    reuse: bool,
    /// Escritorio aparte (CreateDesktop) donde se lanza la terminal: nunca se ve ni le puede sacar
    /// el foco al usuario. Para Windows Terminal, que no respeta "minimizada sin activar" y se
    /// activa sola. Ahi no hay hook de WinEvent: la ventana se busca cada 5 ms.
    desktop: Option<String>,
    /// Sin lanzar nada: WM_HOTKEY al repuesto oculto (el atajo global).
    hotkey: bool,
    /// Donde anota el repuesto la traza del atajo (su ETHERM_HOTKEY_TRACE).
    hotkey_trace: Option<PathBuf>,
}

fn parse() -> Args {
    let mut a = Args {
        name: "run".into(),
        runs: 10,
        class: String::new(),
        shell: "pwsh.exe".into(),
        key: false,
        timeout_ms: 30000,
        gap_ms: 1500,
        linger_ms: 400,
        poll_us: 1000,
        key_delay_ms: 0,
        out: None,
        cmd: String::new(),
        show: SW_SHOWMINNOACTIVE.0 as u16,
        watch: Vec::new(),
        env: Vec::new(),
        unset: Vec::new(),
        clean_env: false,
        no_throttle: false,
        old_shell: false,
        reuse: false,
        hotkey: false,
        desktop: None,
        hotkey_trace: None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let v = |i: usize| args.get(i + 1).cloned().unwrap_or_default();
        let mut step = 2;
        match args[i].as_str() {
            "--name" => a.name = v(i),
            "--runs" => a.runs = v(i).parse().unwrap(),
            "--class" => a.class = v(i),
            "--shell" => a.shell = v(i),
            "--timeout-ms" => a.timeout_ms = v(i).parse().unwrap(),
            "--gap-ms" => a.gap_ms = v(i).parse().unwrap(),
            "--linger-ms" => a.linger_ms = v(i).parse().unwrap(),
            "--poll-us" => a.poll_us = v(i).parse().unwrap(),
            "--key-delay-ms" => a.key_delay_ms = v(i).parse().unwrap(),
            "--out" => a.out = Some(PathBuf::from(v(i))),
            // min (minimizada, sin activar) o noact (normal, sin activar: solo Etherm en modo prueba, que se va al fondo).
            "--show" => a.show = if v(i) == "noact" { SW_SHOWNOACTIVATE.0 as u16 } else { SW_SHOWMINNOACTIVE.0 as u16 },
            // --watch nombre=texto; sin ninguno: splash y prompt.
            "--watch" => {
                let s = v(i);
                let (n, t) = s.split_once('=').expect("--watch nombre=texto");
                a.watch.push((n.into(), t.into()));
            }
            "--env" => {
                let s = v(i);
                let (k, val) = s.split_once('=').expect("--env K=V");
                a.env.push((k.into(), val.into()));
            }
            "--unset" => a.unset.push(v(i)),
            "--key" => {
                a.key = true;
                step = 1;
            }
            "--no-throttle" => {
                a.no_throttle = true;
                step = 1;
            }
            "--clean-env" => {
                a.clean_env = true;
                step = 1;
            }
            "--old-shell" => {
                a.old_shell = true;
                step = 1;
            }
            "--desktop" => a.desktop = Some(v(i)),
            "--hotkey" => {
                a.hotkey = true;
                a.reuse = true;
                a.old_shell = true;
                a.hotkey_trace = Some(PathBuf::from(v(i)));
            }
            "--reuse" => {
                a.reuse = true;
                a.old_shell = true;
                step = 1;
            }
            "--" => {
                a.cmd = args[i + 1..].iter().map(|s| if s.contains(' ') { format!("\"{s}\"") } else { s.clone() }).collect::<Vec<_>>().join(" ");
                break;
            }
            other => panic!("argumento desconocido: {other}"),
        }
        i += step;
    }
    if a.watch.is_empty() {
        a.watch = vec![("splash".into(), "The card of the day".into()), ("prompt".into(), "\u{276F} ".into())];
    }
    if a.key && !a.watch.iter().any(|w| w.0 == "echo") {
        a.watch.push(("echo".into(), "\u{276F} x".into()));
    }
    assert!(!a.class.is_empty() && (a.hotkey || !a.cmd.is_empty()), "uso: startbench --class CLASE [--runs N] [--key] -- comando");
    a
}

/// Uso de CPU de todo el sistema en los ultimos `ms` (la maquina la comparten otros procesos).
fn cpu_busy(ms: u64) -> f64 {
    let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    let sample = || unsafe {
        let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        let _ = GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u));
        (ft(i), ft(k) + ft(u))
    };
    let (i0, t0) = sample();
    std::thread::sleep(Duration::from_millis(ms));
    let (i1, t1) = sample();
    100.0 * (1.0 - (i1 - i0) as f64 / (t1 - t0).max(1) as f64)
}

#[derive(Default)]
struct Run {
    show: Option<f64>,
    shell: Option<f64>,
    attached: Option<f64>,
    key: Option<f64>,
    seen: Vec<(String, f64)>,
    busy: f64,
    marks: Vec<(String, f64)>,
    note: String,
}

fn read_marks(path: &PathBuf, t0: i64, f: i64) -> Vec<(String, f64)> {
    let Ok(s) = std::fs::read_to_string(path) else { return vec![] };
    s.lines()
        .filter_map(|l| {
            let (t, name) = l.trim().split_once(' ')?;
            let t: i64 = t.parse().ok()?;
            Some((name.to_string(), (t - t0) as f64 * 1000.0 / f as f64))
        })
        .collect()
}

fn run_once(a: &Args, f: i64, idx: usize) -> Run {
    let mut r = Run::default();
    // Sin cambio de minuto en medio, asi todas las corridas dibujan lo mismo.
    let st = unsafe { GetLocalTime() };
    if st.wSecond >= 52 {
        std::thread::sleep(Duration::from_millis(((60 - st.wSecond as u64) * 1000).saturating_sub(st.wMilliseconds as u64) + 300));
    }
    r.busy = cpu_busy(500);

    // Con --reuse solo cuentan las visibles: la del repuesto existe oculta y vale cuando aparece.
    *EXCLUDE.lock().unwrap() = all_windows().into_iter().filter(|&h| !a.reuse || unsafe { IsWindowVisible(HWND(h as *mut _)) }.as_bool()).collect();
    if a.desktop.is_some() {
        // Las del escritorio del usuario tampoco son de la prueba (para guard_foreground).
        let mut mine: Vec<isize> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut mine as *mut _ as isize));
        }
        EXCLUDE.lock().unwrap().extend(mine);
    }
    FOUND.store(0, Ordering::Release);
    SHOW_T.store(0, Ordering::Release);
    FORCED_MIN.store(0, Ordering::Release);
    let before: HashSet<u32> = processes().iter().map(|p| p.pid).collect();

    if a.clean_env {
        let fresh = fresh_env();
        for (k, _) in std::env::vars_os() {
            std::env::remove_var(k);
        }
        for (k, v) in fresh {
            std::env::set_var(k, v);
        }
    }
    let trace = std::env::temp_dir().join(format!("startbench-{}-{idx}.trace", std::process::id()));
    let _ = std::fs::remove_file(&trace);
    std::env::set_var("ETHERM_STARTUP_TRACE", &trace);
    // Archivos separados: .NET (las marcas del perfil) no abre para agregar uno que Etherm tiene abierto.
    let marks = trace.with_extension("marks");
    let _ = std::fs::remove_file(&marks);
    std::env::set_var("BENCH_MARKS", &marks);
    // El entorno del arnes trae NO_COLOR y TERM: la shell no los tendria abierta a mano (y oh-my-posh cambia con ellos).
    std::env::remove_var("NO_COLOR");
    std::env::remove_var("TERM");
    for k in &a.unset {
        std::env::remove_var(k);
    }
    for (k, v) in &a.env {
        std::env::set_var(k, v);
    }

    // --hotkey: no se lanza nada. El repuesto (ventana EthermWindow oculta) y su shell ya existen:
    // el banco se pega a esa consola antes de t0 y t0 = justo antes de mandarle WM_HOTKEY, el
    // mensaje que Windows le deja en la cola cuando se aprieta el atajo (ver docs/etherm-perf.md
    // por el costo de esa parte, que aca no esta).
    let mut pre_attached = None;
    let trace = match (a.hotkey, a.hotkey_trace.as_ref()) {
        (true, Some(t)) => {
            let _ = std::fs::remove_file(t);
            t.clone()
        }
        _ => trace,
    };
    let (t0, launched) = if a.hotkey {
        // Solo el repuesto del exe que se prueba (`-- exe`), no otro Etherm que este arrancando.
        let want = a.cmd.trim_matches('"').to_ascii_lowercase();
        let spare = all_windows().into_iter().map(|h| HWND(h as *mut _)).find(|&h| class_of(h) == "EthermWindow" && !unsafe { IsWindowVisible(h) }.as_bool() && (want.is_empty() || image(owner_pid(h)).to_ascii_lowercase() == want));
        let Some(spare) = spare else {
            r.note = "no-spare".into();
            return r;
        };
        let pid = owner_pid(spare);
        let Some(sh) = processes().into_iter().find(|p| p.exe.eq_ignore_ascii_case(&a.shell) && p.parent == pid).map(|p| p.pid) else {
            r.note = "no-shell".into();
            return r;
        };
        unsafe {
            let _ = FreeConsole();
            if AttachConsole(sh).is_err() {
                r.note = "no-attach".into();
                return r;
            }
        }
        pre_attached = Some(sh);
        ARMED.store(1, Ordering::Release);
        let t0 = qpc();
        unsafe {
            let _ = PostMessageW(Some(spare), WM_HOTKEY, WPARAM(1), LPARAM(0));
        }
        (t0, pid)
    } else {
        let mut cmd: Vec<u16> = a.cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let mut desk: Vec<u16> = a.desktop.as_deref().map(|d| format!("WinSta0\\{d}")).unwrap_or_default().encode_utf16().chain(std::iter::once(0)).collect();
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: a.show,
            lpDesktop: if a.desktop.is_some() { PWSTR(desk.as_mut_ptr()) } else { PWSTR::null() },
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        ARMED.store(1, Ordering::Release);
        let t0 = qpc();
        if let Err(e) = unsafe { CreateProcessW(None, Some(PWSTR(cmd.as_mut_ptr())), None, None, false, CREATE_NEW_CONSOLE, None, None, &si, &mut pi) } {
            r.note = format!("CreateProcess: {e}");
            return r;
        }
        unsafe {
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        }
        (t0, pi.dwProcessId)
    };
    let ms = |t: i64| (t - t0) as f64 * 1000.0 / f as f64;
    let deadline = t0 + a.timeout_ms as i64 * f / 1000;

    // 1. La shell: hija del proceso lanzado o del dueño de la ventana.
    let mut shell = pre_attached;
    let mut last_poll = 0i64;
    while shell.is_none() && qpc() < deadline {
        if FOUND.load(Ordering::Acquire) == 0 && qpc() - last_poll > f / 200 {
            last_poll = qpc();
            if let Some(h) = all_windows().into_iter().map(|h| HWND(h as *mut _)).find(|h| candidate(*h)) {
                claim(h);
            }
        }
        let owner = FOUND.load(Ordering::Acquire);
        let owner = if owner != 0 { owner_pid(HWND(owner as *mut _)) } else { 0 };
        if let Some(p) = processes().into_iter().find(|p| {
            p.exe.eq_ignore_ascii_case(&a.shell) && (a.old_shell || !before.contains(&p.pid)) && (p.pid == launched || p.parent == launched || (owner != 0 && p.parent == owner))
        }) {
            r.shell = Some(ms(qpc()));
            shell = Some(p.pid);
            if a.no_throttle {
                no_throttle(p.pid);
            }
            break;
        }
        guard_foreground(&[launched, owner]);
        std::thread::sleep(Duration::from_millis(1));
    }

    // 2. Pegarse a su consola, escribir la tecla y mirar el buffer.
    let mut seen: HashMap<String, f64> = HashMap::new();
    if let Some(pid) = shell {
        if pre_attached.is_none() {
            unsafe {
                let _ = FreeConsole();
            }
            while qpc() < deadline {
                if unsafe { AttachConsole(pid) }.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        r.attached = Some(ms(qpc()));
        if a.key && a.key_delay_ms == 0 && type_key() {
            r.key = Some(ms(qpc()));
        }
        let out = open_con(windows::core::w!("CONOUT$"));
        let mut buf = Vec::new();
        let mut done_at = None;
        while qpc() < deadline {
            if FOUND.load(Ordering::Acquire) == 0 && qpc() - last_poll > f / 200 {
                last_poll = qpc();
                if let Some(h) = all_windows().into_iter().map(|h| HWND(h as *mut _)).find(|h| candidate(*h)) {
                    claim(h);
                }
            }
            if let Some(text) = out.and_then(|h| screen_text(h, &mut buf)) {
                let now = qpc();
                for (n, needle) in &a.watch {
                    if !seen.contains_key(n) && text.contains(needle.as_str()) {
                        seen.insert(n.clone(), ms(now));
                    }
                }
            }
            if seen.len() == a.watch.len() && done_at.is_none() {
                done_at = Some(qpc());
            }
            if done_at.is_some_and(|d| qpc() - d > a.linger_ms as i64 * f / 1000) {
                break;
            }
            // --key-delay-ms: la tecla mas tarde (la latencia de una tecla con todo ya abierto).
            if a.key && r.key.is_none() && ms(qpc()) >= a.key_delay_ms as f64 && type_key() {
                r.key = Some(ms(qpc()));
            }
            let owner = FOUND.load(Ordering::Acquire);
            guard_foreground(&[launched, pid, if owner != 0 { owner_pid(HWND(owner as *mut _)) } else { 0 }]);
            std::thread::sleep(Duration::from_micros(a.poll_us));
        }
        if let Some(h) = out {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
        unsafe {
            let _ = FreeConsole();
        }
    }
    if seen.len() < a.watch.len() {
        r.note.push_str("timeout ");
    }
    ARMED.store(0, Ordering::Release);
    let show = SHOW_T.load(Ordering::Acquire);
    if show != 0 {
        r.show = Some(ms(show));
    }
    if STOLE.load(Ordering::Acquire) != 0 {
        r.note.push_str("TOOK-FOREGROUND ");
    }
    if FORCED_MIN.load(Ordering::Acquire) != 0 {
        r.note.push_str("forced-min ");
    }
    r.seen = a.watch.iter().filter_map(|(n, _)| seen.get(n).map(|t| (n.clone(), *t))).collect();

    // 3. Cerrar lo que se abrio.
    let hwnd = HWND(FOUND.load(Ordering::Acquire) as *mut _);
    let owner = if hwnd.0.is_null() { 0 } else { owner_pid(hwnd) };
    if let Some(pid) = shell {
        kill(pid);
    }
    if !hwnd.0.is_null() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    if !wait_exit(launched, 5000) {
        kill(launched);
    }
    if owner != 0 && owner != launched && !before.contains(&owner) && !wait_exit(owner, 5000) {
        kill(owner);
    }
    r.marks = read_marks(&trace, t0, f);
    r.marks.extend(read_marks(&marks, t0, f));
    let _ = std::fs::remove_file(&trace);
    let _ = std::fs::remove_file(&marks);
    r
}

fn stats(v: &mut [f64]) -> String {
    if v.is_empty() {
        return "       -        -".into();
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = if v.len() % 2 == 1 { v[v.len() / 2] } else { (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0 };
    // p90 por rango mas cercano.
    let p90 = v[((0.9 * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1];
    format!("{med:8.1} {p90:8.1}  (n={})", v.len())
}

fn main() {
    let a = parse();
    *EXE.lock().unwrap() = a.cmd.split_whitespace().next().unwrap_or("").trim_matches('"').to_string();
    if let Some(d) = &a.desktop {
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS};
        // Todos los permisos de escritorio (GENERIC_ALL no alcanza para enumerar ventanas en algunos casos).
        let h = unsafe { CreateDesktopW(&windows::core::HSTRING::from(d.as_str()), None, None, DESKTOP_CONTROL_FLAGS(0), 0x01FF | 0x000F_0000, None) }.expect("CreateDesktop");
        DESKTOP.store(h.0 as isize, Ordering::Release);
    }
    *CLASS.lock().unwrap() = a.class.clone();
    hook_thread();
    let f = freq();
    let mut runs = Vec::new();
    let mut out = a.out.as_ref().map(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap());
    for i in 0..a.runs {
        let r = run_once(&a, f, i);
        let fmt = |x: Option<f64>| x.map(|v| format!("{v:.1}")).unwrap_or_else(|| "null".into());
        let obj = |v: &[(String, f64)]| v.iter().map(|(n, t)| format!("\"{n}\":{t:.2}")).collect::<Vec<_>>().join(",");
        let line = format!(
            "{{\"name\":\"{}\",\"run\":{},\"busy\":{:.0},\"show\":{},\"shell\":{},\"attached\":{},\"key\":{},\"seen\":{{{}}},\"note\":\"{}\",\"marks\":{{{}}}}}",
            a.name,
            i,
            r.busy,
            fmt(r.show),
            fmt(r.shell),
            fmt(r.attached),
            fmt(r.key),
            obj(&r.seen),
            r.note.trim(),
            obj(&r.marks)
        );
        println!("{line}");
        if let Some(o) = out.as_mut() {
            use std::io::Write;
            let _ = writeln!(o, "{line}");
        }
        runs.push(r);
        if STOLE.load(Ordering::Acquire) != 0 {
            eprintln!("una ventana de la prueba paso al frente: se corta la serie");
            std::process::exit(3);
        }
        std::thread::sleep(Duration::from_millis(a.gap_ms));
    }
    println!("{:<28} {:>8} {:>8}", a.name, "median", "p90");
    let col = |label: &str, g: &dyn Fn(&Run) -> Option<f64>| {
        let mut v: Vec<f64> = runs.iter().filter_map(g).collect();
        println!("{label:<28} {}", stats(&mut v));
    };
    col("window shown", &|r| r.show);
    col("shell process seen", &|r| r.shell);
    for (n, _) in &a.watch {
        col(&format!("in console: {n}"), &|r| r.seen.iter().find(|s| &s.0 == n).map(|s| s.1));
    }
    let mut names: Vec<String> = Vec::new();
    for r in &runs {
        for (n, _) in &r.marks {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
    }
    for n in &names {
        col(&format!("mark: {n}"), &|r| r.marks.iter().find(|s| &s.0 == n).map(|s| s.1));
    }
}
