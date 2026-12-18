//! detachtest: las shells de `etherm --embed` sobreviven a que Ethereon se cierre al actualizarse.
//!
//! ```text
//! cargo build -p etherm && cargo run -p etherm --example detachtest -- <carpeta> [etherm.exe]
//! ```
//!
//! Hace de Ethereon: abre un panel con cmd, le pide `detach` (con este exe de dueño), destruye su
//! ventana y cierra stdin como si el instalador la hubiera cerrado. Despues hace de la Ethereon
//! nueva: se conecta a los tubos, recibe `hello` y `panes`, pone el panel en otra ventana
//! (`reparent`) y le escribe: si la shell siguio viva, crea un archivo. Al cerrar los tubos el host
//! termina. Ventanas sin activarse y al fondo. Sale con 0 si todo anduvo.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

struct Ev {
    at: Instant,
    v: serde_json::Value,
}

struct T {
    stdin: Box<dyn Write>,
    rx: Receiver<Ev>,
    seen: Vec<Ev>,
    log: Vec<String>,
    t0: Instant,
}

impl T {
    fn send(&mut self, v: serde_json::Value) -> Instant {
        let l = v.to_string();
        self.log.push(format!("{:>8.1} ms  -> {l}", self.t0.elapsed().as_secs_f64() * 1000.0));
        let at = Instant::now();
        writeln!(self.stdin, "{l}").unwrap();
        self.stdin.flush().unwrap();
        at
    }

    /// Atiende los mensajes de las ventanas de prueba (los paneles son sus hijas) mientras espera
    /// un evento que cumpla `pred`.
    fn wait(&mut self, ms: u64, pred: impl Fn(&serde_json::Value) -> bool) -> Option<(Instant, serde_json::Value)> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            while let Ok(e) = self.rx.try_recv() {
                self.log.push(format!("{:>8.1} ms  <- {}", e.at.duration_since(self.t0).as_secs_f64() * 1000.0, e.v));
                self.seen.push(e);
            }
            if let Some(i) = self.seen.iter().position(|e| pred(&e.v)) {
                let e = self.seen.remove(i);
                return Some((e.at, e.v));
            }
            if Instant::now() >= end {
                return None;
            }
            pump(5);
        }
    }

    fn pause(&mut self, ms: u64) {
        let _ = self.wait(ms, |_| false);
    }
}

fn pump(ms: u32) {
    unsafe {
        let _ = MsgWaitForMultipleObjects(None, false, ms, QS_ALLINPUT);
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

extern "system" fn proc_(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// Ventana de prueba: sin activarse, al fondo, con un fondo de color (los agujeros lo dejan ver).
unsafe fn test_window(title: &str, x: i32, y: i32, w: i32, h: i32) -> HWND {
    let hwnd = CreateWindowExW(
        WS_EX_NOACTIVATE,
        w!("EthermEmbedTest"),
        &windows::core::HSTRING::from(title),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        x,
        y,
        w,
        h,
        None,
        None,
        Some(HINSTANCE(GetModuleHandleW(None).unwrap().0)),
        None,
    )
    .unwrap();
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    hwnd
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// PNG sin comprimir (deflate "stored"): sin dependencias.
fn png(path: &Path, w: u32, h: u32, rgb: &[u8]) {
    let mut raw = Vec::with_capacity((w * 3 + 1) as usize * h as usize);
    for row in rgb.chunks(w as usize * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push((i == blocks.len() - 1) as u8);
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    };
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    std::fs::write(path, out).unwrap();
}

/// La ventana entera como la compone DWM (con los paneles de otro proceso adentro).
fn capture(hwnd: HWND, path: &Path) {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rc);
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bmp.into());
        let _ = PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(2));
        let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
        let mut px = vec![0u8; (w * h * 4) as usize];
        GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        let rgb: Vec<u8> = px.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        png(path, w as u32, h as u32, &rgb);
    }
}


fn read_events(r: impl std::io::Read + Send + 'static, tx: Sender<Ev>) {
    std::thread::spawn(move || {
        for l in BufReader::new(r).lines() {
            let Ok(l) = l else { break };
            let v = serde_json::from_str::<serde_json::Value>(&l).unwrap_or_else(|_| serde_json::json!({ "NOT_JSON": l }));
            if tx.send(Ev { at: Instant::now(), v }).is_err() {
                break;
            }
        }
    });
}

fn check(ok: bool, what: &str, fails: &mut Vec<String>) {
    println!("{} {what}", if ok { "ok  " } else { "FAIL" });
    if !ok {
        fails.push(what.to_string());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().cloned().unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&out).unwrap();
    let exe = args.get(1).map(PathBuf::from).unwrap_or_else(|| std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("etherm.exe"));
    let mut fails = Vec::new();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: HINSTANCE(GetModuleHandleW(None).unwrap().0),
            hbrBackground: CreateSolidBrush(COLORREF(0x00B0_30C0)),
            lpszClassName: w!("EthermEmbedTest"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
    let a = unsafe { test_window("Detach test A", 40, 40, 900, 560) };
    pump(50);
    let files = out.join("files");
    let _ = std::fs::remove_dir_all(&files);
    std::fs::create_dir_all(&files).unwrap();

    let t0 = Instant::now();
    let mut child = Command::new(&exe)
        .arg("--embed")
        .arg((a.0 as usize).to_string())
        .env("ETHERM_TEST", "1")
        .env_remove("NO_COLOR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(out.join("stderr.txt")).unwrap())
        .spawn()
        .expect("etherm.exe");
    let pid = child.id();
    let (tx, rx) = channel();
    read_events(child.stdout.take().unwrap(), tx);
    let mut t = T { stdin: Box::new(child.stdin.take().unwrap()), rx, seen: Vec::new(), log: vec![format!("etherm pid {pid}")], t0 };

    check(t.wait(10_000, |v| v["ev"] == "hello").is_some(), "hello", &mut fails);
    t.send(serde_json::json!({ "op": "open", "id": 7, "shell": "cmd", "cwd": files.to_string_lossy(), "rect": [10, 10, 860, 480], "visible": true }));
    check(t.wait(15_000, |v| v["ev"] == "ready" && v["id"] == 7).is_some(), "pane 7 ready", &mut fails);
    t.pause(1500);
    t.send(serde_json::json!({ "op": "input", "id": 7, "text": "echo before> before.txt\r" }));
    t.pause(800);
    capture(a, &out.join("1-before.png"));

    // Ethereon se va a actualizar.
    let pipe = format!("etherm-adopt-test-{pid}");
    let me = std::env::current_exe().unwrap();
    t.send(serde_json::json!({ "op": "detach", "pipe": pipe, "owner": me.to_string_lossy() }));
    let d = t.wait(5_000, |v| v["ev"] == "detached");
    check(d.as_ref().is_some_and(|(_, v)| v["pid"] == pid && v["pipe"] == pipe.as_str()), "detached with its pid", &mut fails);

    // El instalador la cierra: sus ventanas se van y stdin/stdout se cierran.
    unsafe {
        let _ = DestroyWindow(a);
    }
    let T { stdin, rx, mut log, .. } = t;
    drop(stdin);
    drop(rx);
    // Mientras tanto, la shell sigue trabajando sola (como Claude Code).
    pump(4000);
    check(child.try_wait().unwrap().is_none(), "the host is still running without Ethereon", &mut fails);
    check(files.join("before.txt").is_file(), "the shell ran before the update", &mut fails);

    // La Ethereon nueva.
    let b = unsafe { test_window("Detach test B", 120, 80, 900, 560) };
    pump(50);
    let ops = std::fs::OpenOptions::new().write(true).open(format!(r"\\.\pipe\{pipe}.ops"));
    let ev = std::fs::OpenOptions::new().read(true).open(format!(r"\\.\pipe\{pipe}.ev"));
    check(ops.is_ok() && ev.is_ok(), "connected to both pipes", &mut fails);
    let (Ok(ops), Ok(ev)) = (ops, ev) else {
        let _ = child.kill();
        std::process::exit(1);
    };
    let (tx, rx) = channel();
    read_events(ev, tx);
    log.push("--- new Ethereon ---".into());
    let mut t = T { stdin: Box::new(ops), rx, seen: Vec::new(), log, t0 };
    check(t.wait(5_000, |v| v["ev"] == "hello").is_some(), "hello again", &mut fails);
    let panes = t.wait(5_000, |v| v["ev"] == "panes");
    check(panes.as_ref().is_some_and(|(_, v)| v["panes"][0]["id"] == 7 && v["panes"][0]["exited"].is_null()), "panes lists 7, still running", &mut fails);
    t.send(serde_json::json!({ "op": "reparent", "id": 7, "parent": b.0 as usize as u64, "rect": [10, 10, 860, 480], "visible": true }));
    check(t.wait(10_000, |v| v["ev"] == "ready" && v["id"] == 7).is_some(), "pane 7 ready in the new window", &mut fails);
    t.send(serde_json::json!({ "op": "input", "id": 7, "text": "echo after> after.txt\r" }));
    let end = Instant::now() + Duration::from_secs(5);
    while !files.join("after.txt").is_file() && Instant::now() < end {
        t.pause(100);
    }
    check(files.join("after.txt").is_file(), "the same shell answers after the update", &mut fails);
    t.pause(500);
    capture(b, &out.join("2-after.png"));

    // Cerrar los tubos es como cerrar stdin antes: el host termina.
    let T { stdin, log, .. } = t;
    drop(stdin);
    let end = Instant::now() + Duration::from_secs(8);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        pump(100);
    }
    check(child.try_wait().unwrap().is_some(), "the host quits when the new Ethereon goes away", &mut fails);
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
    }
    let mut log = log;

    // Una actualizacion que falla: `detach` y despues `attach`; cerrar stdin vuelve a cerrar el host.
    let mut child = Command::new(&exe)
        .arg("--embed")
        .arg((b.0 as usize).to_string())
        .env("ETHERM_TEST", "1")
        .env_remove("NO_COLOR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(out.join("stderr2.txt")).unwrap())
        .spawn()
        .expect("etherm.exe");
    let (tx, rx) = channel();
    read_events(child.stdout.take().unwrap(), tx);
    log.push("--- failed update ---".into());
    let mut t = T { stdin: Box::new(child.stdin.take().unwrap()), rx, seen: Vec::new(), log, t0 };
    check(t.wait(10_000, |v| v["ev"] == "hello").is_some(), "second host: hello", &mut fails);
    t.send(serde_json::json!({ "op": "open", "id": 1, "shell": "cmd", "cwd": files.to_string_lossy(), "rect": [10, 10, 860, 480], "visible": true }));
    check(t.wait(15_000, |v| v["ev"] == "ready" && v["id"] == 1).is_some(), "second host: pane ready", &mut fails);
    let pipe2 = format!("etherm-adopt-test2-{}", child.id());
    t.send(serde_json::json!({ "op": "detach", "pipe": pipe2, "owner": me.to_string_lossy() }));
    check(t.wait(5_000, |v| v["ev"] == "detached").is_some(), "second host: detached", &mut fails);
    t.send(serde_json::json!({ "op": "attach" }));
    t.send(serde_json::json!({ "op": "input", "id": 1, "text": "echo still> still.txt\r" }));
    let end = Instant::now() + Duration::from_secs(5);
    while !files.join("still.txt").is_file() && Instant::now() < end {
        t.pause(100);
    }
    check(files.join("still.txt").is_file(), "after attach the pane still takes input over stdin", &mut fails);
    let T { stdin, log, .. } = t;
    drop(stdin);
    let end = Instant::now() + Duration::from_secs(8);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        pump(100);
    }
    check(child.try_wait().unwrap().is_some(), "after attach, closing stdin quits the host again", &mut fails);
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
    }

    std::fs::write(out.join("events.txt"), log.join("\n")).unwrap();
    unsafe {
        let _ = DestroyWindow(b);
    }
    if !fails.is_empty() {
        println!("{} failed", fails.len());
        std::process::exit(1);
    }
    println!("all ok");
}
