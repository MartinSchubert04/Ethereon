//! startbench: cuanto tarda una terminal en abrir, medido desde afuera y en la pantalla.
//!
//! `cargo run -p etherm --release --example startbench -- --name wt --class CASCADIA_HOSTING_WINDOW_CLASS --runs 10 -- wt.exe -w new`
//!
//! Por cada corrida:
//! - t0 = QPC justo antes de `CreateProcess` del comando.
//! - Un hook de WinEvent (fuera de proceso) ve aparecer la ventana nueva de la clase pedida y la
//!   pone encima de todo sin activarla, para que nada la tape.
//! - Desktop Duplication entrega cada cuadro que DWM compone, con su `LastPresentTime` (QPC). De la
//!   zona cliente de la ventana se guarda un hash por bloque de 8x8 pixeles.
//! - Se corta cuando la ventana lleva `--quiet-ms` sin mostrar un estado nuevo (el parpadeo del
//!   cursor alterna entre dos estados ya vistos y no cuenta).
//! - Despues, contra el estado final: (a) primer cuadro con la mitad de los bloques ya en su estado
//!   final (la ventana pintada), (b) desde cuando la zona del splash (todo lo que esta arriba del
//!   ultimo renglon vacio que separa el prompt) ya no cambia, (c) desde cuando la ventana entera ya
//!   no cambia: splash y prompt dibujados (con `--key`, ademas la tecla escrita al arrancar, que
//!   solo aparece cuando PSReadLine ya la leyo).
//! - `--key`: apenas existe la shell se le escribe una `x` en el buffer de entrada de su consola
//!   (AttachConsole + WriteConsoleInput), como alguien que tipea apenas abre la terminal.
//! - Si el programa escribe marcas en `ETHERM_STARTUP_TRACE` / `BENCH_MARKS` (lineas `<qpc> <fase>`),
//!   se muestran relativas a t0.
//!
//! Al terminar cierra solo lo que abrio: mata la shell por PID, cierra la ventana y espera que el
//! proceso termine.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::core::{Interface, BOOL, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Console::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const BLOCK: u32 = 8;

static CLASS: Mutex<String> = Mutex::new(String::new());
static EXCLUDE: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static FOUND: AtomicIsize = AtomicIsize::new(0);
static SHOW_T: AtomicI64 = AtomicI64::new(0);
static ARMED: AtomicU32 = AtomicU32::new(0);
static DUMP: AtomicU32 = AtomicU32::new(0);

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
    if hwnd.0.is_null() || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
        return false;
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return false;
    }
    let want = CLASS.lock().unwrap().clone();
    class_of(hwnd) == want && !EXCLUDE.lock().unwrap().contains(&(hwnd.0 as isize))
}

fn claim(hwnd: HWND) {
    if FOUND.compare_exchange(0, hwnd.0 as isize, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        SHOW_T.store(qpc(), Ordering::Release);
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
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
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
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

fn all_windows() -> Vec<isize> {
    let mut v: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

#[derive(Clone)]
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

fn kill(pid: u32) {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

fn alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let r = WaitForSingleObject(h, 0);
                let _ = CloseHandle(h);
                r == WAIT_TIMEOUT
            }
            Err(_) => false,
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

/// Escribe una `x` en el buffer de entrada de la consola de `pid`.
fn type_key(pid: u32) -> bool {
    unsafe {
        let _ = FreeConsole();
        if AttachConsole(pid).is_err() {
            return false;
        }
        let ok = (|| {
            let h = CreateFileW(windows::core::w!("CONIN$"), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None).ok()?;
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
            let r = WriteConsoleInputW(h, &recs, &mut n).is_ok();
            let _ = CloseHandle(h);
            Some(r)
        })()
        .unwrap_or(false);
        let _ = FreeConsole();
        ok
    }
}

struct Frame {
    t: i64,
    rect: (i32, i32, u32, u32),
    bw: u32,
    bh: u32,
    hashes: Vec<u64>,
    uni: Vec<u32>,
    full: u64,
}

struct Dup {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    output: IDXGIOutput1,
    dup: IDXGIOutputDuplication,
    origin: (i32, i32),
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    /// Pixeles del ultimo cuadro (para --dump).
    last_px: Vec<u32>,
    last_size: (u32, u32),
}

impl Dup {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            // La salida que contiene el punto (0,0): el monitor principal, donde se abren las ventanas.
            let mut i = 0;
            loop {
                let adapter = factory.EnumAdapters1(i)?;
                let mut j = 0;
                while let Ok(out) = adapter.EnumOutputs(j) {
                    let d = out.GetDesc()?;
                    let r = d.DesktopCoordinates;
                    if d.AttachedToDesktop.as_bool() && r.left == 0 && r.top == 0 {
                        let mut device = None;
                        let mut ctx = None;
                        D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx))?;
                        let device = device.unwrap();
                        let output: IDXGIOutput1 = out.cast()?;
                        let dup = output.DuplicateOutput(&device)?;
                        return Ok(Self { device, ctx: ctx.unwrap(), output, dup, origin: (r.left, r.top), staging: None, last_px: Vec::new(), last_size: (0, 0) });
                    }
                    j += 1;
                }
                i += 1;
            }
        }
    }

    fn reopen(&mut self) {
        for _ in 0..50 {
            if let Ok(d) = unsafe { self.output.DuplicateOutput(&self.device) } {
                self.dup = d;
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Espera el proximo cuadro (hasta `ms`). Devuelve el instante de presentacion y, si se pidio una
    /// zona, sus bloques.
    fn next(&mut self, ms: u32, region: Option<(i32, i32, u32, u32)>) -> Option<(i64, Option<(Vec<u64>, Vec<u32>, u32, u32)>)> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match self.dup.AcquireNextFrame(ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return None,
                Err(_) => {
                    self.reopen();
                    return None;
                }
            }
            let mut out = None;
            if info.LastPresentTime != 0 {
                if let (Some((x, y, w, h)), Some(res)) = (region, res.as_ref()) {
                    let tex: windows::core::Result<ID3D11Texture2D> = res.cast();
                    if let Ok(tex) = tex {
                        out = Some((info.LastPresentTime, self.blocks(&tex, x - self.origin.0, y - self.origin.1, w, h)));
                    }
                } else {
                    out = Some((info.LastPresentTime, None));
                }
            }
            let _ = self.dup.ReleaseFrame();
            out
        }
    }

    unsafe fn blocks(&mut self, tex: &ID3D11Texture2D, x: i32, y: i32, w: u32, h: u32) -> Option<(Vec<u64>, Vec<u32>, u32, u32)> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut d);
        if x < 0 || y < 0 || x as u32 + w > d.Width || y as u32 + h > d.Height || w < BLOCK || h < BLOCK {
            return None;
        }
        let (bw, bh) = (w / BLOCK, h / BLOCK);
        let (cw, ch) = (bw * BLOCK, bh * BLOCK);
        if self.staging.as_ref().map(|s| (s.1, s.2) != (cw, ch)).unwrap_or(true) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: cw,
                Height: ch,
                MipLevels: 1,
                ArraySize: 1,
                Format: d.Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut t = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut t)).ok()?;
            self.staging = Some((t.unwrap(), cw, ch));
        }
        let st = self.staging.as_ref().unwrap().0.clone();
        let b = D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: x as u32 + cw, bottom: y as u32 + ch, back: 1 };
        self.ctx.CopySubresourceRegion(&st, 0, 0, 0, 0, tex, 0, Some(&b));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut map)).ok()?;
        let pitch = map.RowPitch as usize / 4;
        let px = std::slice::from_raw_parts(map.pData as *const u32, pitch * ch as usize);
        let n = (bw * bh) as usize;
        let mut hashes = vec![0xcbf29ce484222325u64; n];
        let mut uni = vec![u32::MAX - 1; n];
        for yy in 0..ch as usize {
            let row = &px[yy * pitch..yy * pitch + cw as usize];
            let by = yy / BLOCK as usize;
            for bx in 0..bw as usize {
                let i = by * bw as usize + bx;
                let mut hsh = hashes[i];
                let mut u = uni[i];
                for &p in &row[bx * BLOCK as usize..(bx + 1) * BLOCK as usize] {
                    let p = p & 0xFF_FFFF;
                    hsh = (hsh ^ p as u64).wrapping_mul(0x100000001b3);
                    if u == u32::MAX - 1 {
                        u = p;
                    } else if u != p {
                        u = u32::MAX;
                    }
                }
                hashes[i] = hsh;
                uni[i] = u;
            }
        }
        if DUMP.load(Ordering::Relaxed) != 0 {
            self.last_px.clear();
            for yy in 0..ch as usize {
                self.last_px.extend_from_slice(&px[yy * pitch..yy * pitch + cw as usize]);
            }
            self.last_size = (cw, ch);
        }
        self.ctx.Unmap(&st, 0);
        Some((hashes, uni, bw, bh))
    }
}

fn client_rect(hwnd: HWND) -> Option<(i32, i32, u32, u32)> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc).ok()?;
        let mut p = POINT { x: 0, y: 0 };
        let _ = ClientToScreen(hwnd, &mut p);
        Some((p.x, p.y, (rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32))
    }
}

fn hash_all(v: &[u64]) -> u64 {
    v.iter().fold(0xcbf29ce484222325u64, |h, x| (h ^ x).wrapping_mul(0x100000001b3))
}

struct Args {
    name: String,
    runs: usize,
    class: String,
    shell: String,
    key: bool,
    quiet_ms: u64,
    timeout_ms: u64,
    gap_ms: u64,
    out: Option<PathBuf>,
    cmd: String,
    /// La shell ya puede existir antes de lanzar (Etherm residente con una shell precargada).
    old_shell: bool,
    dump: Option<PathBuf>,
    /// Pixeles de arriba de la zona cliente que no son la grilla (la fila de pestanas de Windows Terminal).
    top_px: u32,
}

fn parse() -> Args {
    let mut a = Args {
        name: "run".into(),
        runs: 10,
        class: String::new(),
        shell: "pwsh.exe".into(),
        key: false,
        quiet_ms: 2000,
        timeout_ms: 25000,
        gap_ms: 1500,
        out: None,
        cmd: String::new(),
        old_shell: false,
        dump: None,
        top_px: 0,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let v = |i: usize| args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--name" => a.name = v(i),
            "--runs" => a.runs = v(i).parse().unwrap(),
            "--class" => a.class = v(i),
            "--shell" => a.shell = v(i),
            "--quiet-ms" => a.quiet_ms = v(i).parse().unwrap(),
            "--timeout-ms" => a.timeout_ms = v(i).parse().unwrap(),
            "--gap-ms" => a.gap_ms = v(i).parse().unwrap(),
            "--out" => a.out = Some(PathBuf::from(v(i))),
            "--dump" => a.dump = Some(PathBuf::from(v(i))),
            "--top-px" => a.top_px = v(i).parse().unwrap(),
            "--key" => {
                a.key = true;
                i += 1;
                continue;
            }
            "--old-shell" => {
                a.old_shell = true;
                i += 1;
                continue;
            }
            "--" => {
                a.cmd = args[i + 1..].iter().map(|s| if s.contains(' ') { format!("\"{s}\"") } else { s.clone() }).collect::<Vec<_>>().join(" ");
                break;
            }
            other => panic!("argumento desconocido: {other}"),
        }
        i += 2;
    }
    assert!(!a.class.is_empty() && !a.cmd.is_empty(), "uso: startbench --class CLASE [--runs N] [--key] -- comando");
    a
}

/// Uso de CPU de todo el sistema en los ultimos `ms` (para descartar corridas con la maquina ocupada).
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
    let total = (t1 - t0).max(1) as f64;
    100.0 * (1.0 - (i1 - i0) as f64 / total)
}

#[derive(Default, Clone)]
struct Run {
    show: Option<f64>,
    a: Option<f64>,
    b: Option<f64>,
    c: Option<f64>,
    key: Option<f64>,
    shell: Option<f64>,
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

fn run_once(a: &Args, dup: &mut Dup, f: i64, idx: usize) -> Run {
    let mut r = Run::default();
    // Sin cambio de minuto en medio (el reloj del splash y el del prompt cambiarian el estado final).
    let st = unsafe { GetLocalTime() };
    if st.wSecond >= 50 {
        std::thread::sleep(Duration::from_millis(((60 - st.wSecond as u64) * 1000).saturating_sub(st.wMilliseconds as u64) + 300));
    }
    r.busy = cpu_busy(500);

    // Lo que ya existia antes: ventanas de la clase y procesos de la shell.
    *EXCLUDE.lock().unwrap() = all_windows();
    FOUND.store(0, Ordering::Release);
    SHOW_T.store(0, Ordering::Release);
    let before: HashSet<u32> = processes().iter().map(|p| p.pid).collect();
    let pre_owner_pids: HashSet<u32> = processes().iter().filter(|p| p.exe.eq_ignore_ascii_case("WindowsTerminal.exe")).map(|p| p.pid).collect();
    // Vaciar los cuadros viejos.
    while dup.next(0, None).is_some() {}

    let trace = std::env::temp_dir().join(format!("startbench-{}-{idx}.trace", std::process::id()));
    let _ = std::fs::remove_file(&trace);
    std::env::set_var("ETHERM_STARTUP_TRACE", &trace);
    std::env::set_var("BENCH_MARKS", &trace);

    let mut cmd: Vec<u16> = a.cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    ARMED.store(1, Ordering::Release);
    let t0 = qpc();
    let ok = unsafe { CreateProcessW(None, Some(PWSTR(cmd.as_mut_ptr())), None, None, false, PROCESS_CREATION_FLAGS(0), None, None, &si, &mut pi) };
    if let Err(e) = ok {
        r.note = format!("CreateProcess: {e}");
        return r;
    }
    let launched = pi.dwProcessId;
    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    let ms = |t: i64| (t - t0) as f64 * 1000.0 / f as f64;

    // Hilo que busca la shell nueva (hija del proceso lanzado o del dueño de la ventana) y le escribe la tecla.
    let shell_name = a.shell.clone();
    let want_key = a.key;
    let old_shell = a.old_shell;
    let shell_found = std::sync::Arc::new(Mutex::new(None::<(u32, i64, Option<i64>)>));
    let sf = shell_found.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let st2 = stop.clone();
    let before2 = before.clone();
    let watcher = std::thread::spawn(move || {
        while !st2.load(Ordering::Acquire) {
            let owner = FOUND.load(Ordering::Acquire);
            let owner = if owner != 0 { owner_pid(HWND(owner as *mut _)) } else { 0 };
            let found = processes().into_iter().find(|p| {
                p.exe.eq_ignore_ascii_case(&shell_name) && (old_shell || !before2.contains(&p.pid)) && (p.parent == launched || (owner != 0 && p.parent == owner))
            });
            if let Some(p) = found {
                let t = qpc();
                let mut tk = None;
                if want_key {
                    for _ in 0..200 {
                        if type_key(p.pid) {
                            tk = Some(qpc());
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                *sf.lock().unwrap() = Some((p.pid, t, tk));
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    let mut frames: Vec<Frame> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut last_new: i64 = 0;
    let deadline = t0 + a.timeout_ms as i64 * f / 1000;
    let quiet = a.quiet_ms as i64 * f / 1000;
    let mut last_poll = 0i64;
    loop {
        let now = qpc();
        if now > deadline {
            r.note = "timeout".into();
            break;
        }
        let mut hwnd = HWND(FOUND.load(Ordering::Acquire) as *mut _);
        if hwnd.0.is_null() && now - last_poll > f / 500 {
            // Respaldo del hook: buscar la ventana a mano.
            last_poll = now;
            for h in all_windows() {
                let h = HWND(h as *mut _);
                if candidate(h) {
                    claim(h);
                    break;
                }
            }
            hwnd = HWND(FOUND.load(Ordering::Acquire) as *mut _);
        }
        let region = if hwnd.0.is_null() { None } else { client_rect(hwnd) };
        if let Some((t, blocks)) = dup.next(4, region) {
            if let (Some((hashes, uni, bw, bh)), Some(rect)) = (blocks, region) {
                let full = hash_all(&hashes) ^ ((rect.2 as u64) << 32 | rect.3 as u64);
                if frames.last().map(|l| l.full != full).unwrap_or(true) {
                    if seen.insert(full) {
                        last_new = t;
                    }
                    frames.push(Frame { t, rect, bw, bh, hashes, uni, full });
                }
            }
        }
        if last_new != 0 && qpc() - last_new > quiet && shell_found.lock().unwrap().is_some() {
            break;
        }
    }
    let end_t = qpc();
    stop.store(true, Ordering::Release);
    let _ = watcher.join();
    ARMED.store(0, Ordering::Release);

    let show = SHOW_T.load(Ordering::Acquire);
    if show != 0 {
        r.show = Some(ms(show));
    }
    if let Some((_, ts, tk)) = *shell_found.lock().unwrap() {
        r.shell = Some(ms(ts));
        r.key = tk.map(ms);
    }
    analyze(&frames, end_t - quiet, (a.top_px / BLOCK) as usize, &mut r, &ms);
    if let Some(dir) = &a.dump {
        let _ = std::fs::create_dir_all(dir);
        save_bmp(&dir.join(format!("{}-{idx}.bmp", a.name)), &dup.last_px, dup.last_size.0, dup.last_size.1);
        // Que renglones de bloques cambiaron en los ultimos cuadros guardados.
        for w in frames.windows(2).rev().take(12) {
            let (p, q) = (&w[0], &w[1]);
            if p.rect != q.rect {
                eprintln!("  {:9.1} ms rect {:?} -> {:?}", ms(q.t), p.rect, q.rect);
                continue;
            }
            let bw = q.bw as usize;
            let rows: Vec<usize> = (0..q.bh as usize).filter(|y| p.hashes[y * bw..(y + 1) * bw] != q.hashes[y * bw..(y + 1) * bw]).collect();
            let cols: Vec<usize> = (0..bw).filter(|x| rows.iter().any(|y| p.hashes[y * bw + x] != q.hashes[y * bw + x])).collect();
            eprintln!("  {:9.1} ms rows {:?}..{:?} cols {:?}..{:?} ({} blocks)", ms(q.t), rows.first(), rows.last(), cols.first(), cols.last(), rows.len() * cols.len());
        }
    }
    r.marks = read_marks(&trace, t0, f);
    let _ = std::fs::remove_file(&trace);

    // Cerrar lo que se abrio: la shell, la ventana y el proceso lanzado.
    let hwnd = HWND(FOUND.load(Ordering::Acquire) as *mut _);
    let owner = if hwnd.0.is_null() { 0 } else { owner_pid(hwnd) };
    if let Some((pid, _, _)) = *shell_found.lock().unwrap() {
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
    // Windows Terminal: si este proceso lo abrio la corrida (no estaba antes), tiene que terminar.
    if owner != 0 && owner != launched && !pre_owner_pids.contains(&owner) && !before.contains(&owner) {
        if !wait_exit(owner, 5000) {
            kill(owner);
        }
    }
    let _ = alive;
    r
}

fn save_bmp(path: &std::path::Path, px: &[u32], w: u32, h: u32) {
    if px.len() < (w * h) as usize || w == 0 {
        return;
    }
    let mut out = Vec::with_capacity(54 + px.len() * 4);
    let size = 54 + w * h * 4;
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for p in &px[..(w * h) as usize] {
        out.extend_from_slice(&(p | 0xFF00_0000).to_le_bytes());
    }
    let _ = std::fs::write(path, out);
}

/// `tail`: desde ahi la ventana solo alterno entre estados ya vistos (el parpadeo del cursor); esos
/// estados, mas el que estaba al empezar ese tramo, son el estado final.
fn analyze(frames: &[Frame], tail: i64, top: usize, r: &mut Run, ms: &impl Fn(i64) -> f64) {
    let Some(last) = frames.last() else {
        r.note.push_str(" no frames");
        return;
    };
    let first_tail = frames.iter().position(|fr| fr.t >= tail).unwrap_or(frames.len() - 1).saturating_sub(1);
    let finals: Vec<&Frame> = frames[first_tail..].iter().filter(|fr| fr.rect == last.rect).collect();
    let (bw, bh) = (last.bw as usize, last.bh as usize);

    // Fondo: el color uniforme mas comun en el cuadro final.
    let mut count: HashMap<u32, usize> = HashMap::new();
    for &u in &last.uni {
        if u < u32::MAX - 1 {
            *count.entry(u).or_default() += 1;
        }
    }
    let bg = count.into_iter().max_by_key(|e| e.1).map(|e| e.0).unwrap_or(0);
    let empty_row = |y: usize| (0..bw).all(|x| last.uni[y * bw + x] == bg);
    // El prompt: el ultimo grupo de renglones con algo; el splash, lo que esta arriba del hueco anterior.
    let mut split = 0usize;
    if let Some(lastc) = (top..bh).rev().find(|&y| !empty_row(y)) {
        let mut y = lastc as isize;
        while y >= 0 && !empty_row(y as usize) {
            y -= 1;
        }
        // Hueco de al menos 2 bloques (una celda).
        let gap_end = y;
        while y >= 0 && empty_row(y as usize) {
            y -= 1;
        }
        if gap_end - y >= 2 && y >= top as isize {
            split = (y + 1) as usize;
        }
    }

    let key = |fr: &Frame, rows: std::ops::Range<usize>| -> Option<u64> {
        if fr.rect != last.rect {
            return None;
        }
        Some(hash_all(&fr.hashes[rows.start * bw..rows.end * bw]))
    };
    let settle = |rows: std::ops::Range<usize>| -> Option<f64> {
        let fin: HashSet<u64> = finals.iter().filter_map(|fr| key(fr, rows.clone())).collect();
        let mut t = None;
        for fr in frames.iter().rev() {
            match key(fr, rows.clone()) {
                Some(k) if fin.contains(&k) => t = Some(fr.t),
                _ => break,
            }
        }
        t.map(ms)
    };
    // (a): la mitad de los bloques ya como en el cuadro final.
    r.a = frames
        .iter()
        .find(|fr| {
            fr.rect == last.rect && fr.hashes.iter().zip(&last.hashes).filter(|(x, y)| x == y).count() * 2 >= last.hashes.len()
        })
        .map(|fr| ms(fr.t));
    r.b = if split > top { settle(top..split) } else { None };
    r.c = settle(top..bh);
    if split <= top {
        r.note.push_str(" no-splash-split");
    }
}

fn stats(v: &mut Vec<f64>) -> String {
    if v.is_empty() {
        return "      -        -   ".into();
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = if v.len() % 2 == 1 { v[v.len() / 2] } else { (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0 };
    // p90 por rango mas cercano.
    let p90 = v[((0.9 * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1];
    format!("{med:8.1} {p90:8.1} (n={})", v.len())
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let a = parse();
    if a.dump.is_some() {
        DUMP.store(1, Ordering::Relaxed);
    }
    *CLASS.lock().unwrap() = a.class.clone();
    hook_thread();
    let f = freq();
    let mut dup = Dup::new().expect("Desktop Duplication");
    let mut runs = Vec::new();
    let mut out = a.out.as_ref().map(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap());
    for i in 0..a.runs {
        let r = run_once(&a, &mut dup, f, i);
        let fmt = |x: Option<f64>| x.map(|v| format!("{v:.1}")).unwrap_or_else(|| "null".into());
        let marks = r.marks.iter().map(|(n, t)| format!("\"{n}\":{t:.2}")).collect::<Vec<_>>().join(",");
        let line = format!(
            "{{\"name\":\"{}\",\"run\":{},\"busy\":{:.0},\"show\":{},\"shell\":{},\"key\":{},\"a\":{},\"b\":{},\"c\":{},\"note\":\"{}\",\"marks\":{{{}}}}}",
            a.name,
            i,
            r.busy,
            fmt(r.show),
            fmt(r.shell),
            fmt(r.key),
            fmt(r.a),
            fmt(r.b),
            fmt(r.c),
            r.note.trim(),
            marks
        );
        println!("{line}");
        if let Some(o) = out.as_mut() {
            use std::io::Write;
            let _ = writeln!(o, "{line}");
        }
        runs.push(r);
        std::thread::sleep(Duration::from_millis(a.gap_ms));
    }
    let col = |g: fn(&Run) -> Option<f64>| -> Vec<f64> { runs.iter().filter_map(g).collect() };
    println!("{:<22} {:>8} {:>8}", a.name, "median", "p90");
    println!("{:<22} {}", "window shown", stats(&mut col(|r| r.show)));
    println!("{:<22} {}", "(a) first frame", stats(&mut col(|r| r.a)));
    println!("{:<22} {}", "(b) splash complete", stats(&mut col(|r| r.b)));
    println!("{:<22} {}", "(c) prompt complete", stats(&mut col(|r| r.c)));
    println!("{:<22} {}", "shell process seen", stats(&mut col(|r| r.shell)));
}
