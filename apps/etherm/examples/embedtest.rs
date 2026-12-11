//! embedtest: prueba de punta a punta de `etherm --embed` sin Ethereon.
//!
//! ```text
//! cargo build -p etherm && cargo run -p etherm --example embedtest -- <carpeta de capturas> [etherm.exe]
//! ```
//!
//! Crea dos ventanas de prueba comunes (sin activarse, al fondo de todo: no tapan nada ni sacan el
//! foco), lanza el host con la primera de `--embed` (ETHERM_TEST=1) y le habla por el protocolo:
//! abre dos paneles, los mueve, les hace agujeros, oculta uno, escribe `echo hi`, mide cuanto
//! tarda en abrir un panel con el host andando, pasa un panel a la otra ventana (`reparent`),
//! cierra una ventana con un panel adentro (queda huerfano) y lo vuelve a poner. En cada paso
//! guarda una captura (PrintWindow con PW_RENDERFULLCONTENT, que sirve con ventanas tapadas) en
//! PNG y al final escribe los eventos y las medidas en `events.txt`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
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
    stdin: ChildStdin,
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

fn client_origin(h: HWND) -> (i32, i32) {
    // Para leer las capturas: donde empieza el area de cliente dentro de la ventana.
    unsafe {
        let mut wr = RECT::default();
        let _ = GetWindowRect(h, &mut wr);
        let mut p = POINT::default();
        let _ = ClientToScreen(h, &mut p);
        (p.x - wr.left, p.y - wr.top)
    }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().cloned().unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&out).unwrap();
    let exe = args.get(1).map(PathBuf::from).unwrap_or_else(|| std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("etherm.exe"));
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
    let a = unsafe { test_window("Embed test A", 40, 40, 1100, 700) };
    let b = unsafe { test_window("Embed test B", 200, 120, 800, 560) };
    pump(50);

    let t0 = Instant::now();
    let mut child: Child = Command::new(&exe)
        .arg("--embed")
        .arg((a.0 as usize).to_string())
        .env("ETHERM_TEST", "1")
        .env_remove("NO_COLOR")
        .env_remove("TERM_PROGRAM")
        .env_remove("WT_SESSION")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(out.join("stderr.txt")).unwrap())
        .spawn()
        .expect("etherm.exe");
    let pid = child.id();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines() {
            let Ok(l) = l else { break };
            let v = serde_json::from_str::<serde_json::Value>(&l).unwrap_or_else(|_| serde_json::json!({ "NOT_JSON": l }));
            if tx.send(Ev { at: Instant::now(), v }).is_err() {
                break;
            }
        }
    });
    let mut t = T { stdin: child.stdin.take().unwrap(), rx, seen: Vec::new(), log: vec![format!("etherm pid {pid}")], t0 };
    let mut notes: Vec<String> = Vec::new();
    let ev = |name: &'static str, id: u64| move |v: &serde_json::Value| v["ev"] == name && v["id"] == id;

    let hello = t.wait(10_000, |v| v["ev"] == "hello").expect("hello");
    notes.push(format!("spawn -> hello: {:.1} ms", hello.0.duration_since(t0).as_secs_f64() * 1000.0));
    t.send(serde_json::json!({ "op": "keys", "chords": ["Ctrl+T", "Ctrl+Tab", "Ctrl+Shift+Arrows", "Ctrl+Bogus"] }));
    let (ox, oy) = client_origin(a);
    notes.push(format!("window A client origin inside the capture: {ox},{oy}"));

    // 1. Dos paneles: cmd a la izquierda, la shell por defecto a la derecha.
    let s1 = t.send(serde_json::json!({ "op": "open", "id": 1, "shell": "cmd", "cwd": null, "rect": [10, 10, 520, 400], "visible": true, "focus": false }));
    let r1 = t.wait(15_000, ev("ready", 1)).expect("ready 1");
    notes.push(format!("open 1 -> ready (first pane, host just started; includes the device): {:.1} ms", r1.0.duration_since(s1).as_secs_f64() * 1000.0));
    let s2 = t.send(serde_json::json!({ "op": "open", "id": 2, "shell": null, "cwd": null, "rect": [540.4, 10.2, 520.3, 400.5], "visible": true, "focus": false }));
    let r2 = t.wait(15_000, ev("ready", 2)).expect("ready 2");
    notes.push(format!("open 2 -> ready (host running): {:.1} ms", r2.0.duration_since(s2).as_secs_f64() * 1000.0));
    t.pause(2500);
    t.send(serde_json::json!({ "op": "input", "id": 1, "text": "echo hi\r" }));
    t.pause(800);
    capture(a, &out.join("1-two-panes.png"));

    // 1b. Settings de Etherm adentro del panel 2 (WM_APP+20: 1 abre, 4 cierra).
    let pane2 = HWND(r2.1["hwnd"].as_u64().unwrap() as usize as *mut _);
    unsafe {
        let _ = PostMessageW(Some(pane2), WM_APP + 20, WPARAM(1), LPARAM(0));
    }
    t.pause(600);
    capture(a, &out.join("1b-settings-in-pane.png"));
    unsafe {
        let _ = PostMessageW(Some(pane2), WM_APP + 20, WPARAM(4), LPARAM(0));
    }
    t.pause(200);

    // 2. Mover y agrandar el 2; un agujero en el 1 (como un menu de Ethereon encima).
    t.send(serde_json::json!({ "op": "bounds", "id": 2, "rect": [500, 300, 560, 330] }));
    t.send(serde_json::json!({ "op": "bounds", "id": 2, "rect": [540, 260, 520, 380] }));
    t.send(serde_json::json!({ "op": "holes", "id": 1, "rects": [[100, 120, 200, 90], [480, 0, 200, 60]] }));
    t.pause(600);
    capture(a, &out.join("2-moved-holes.png"));

    // 3. El 2 oculto; el 1 sin agujeros.
    t.send(serde_json::json!({ "op": "visible", "id": 2, "visible": false }));
    t.send(serde_json::json!({ "op": "holes", "id": 1, "rects": [] }));
    t.pause(400);
    capture(a, &out.join("3-hidden.png"));

    // 3b. Atajos de Ethereon (`keys`): se mandan como en las pruebas de Etherm (WM_APP+20 con
    // ETHERM_TEST=1: tecla y modificadores, sin teclas de verdad). Campana y codigos de salida.
    let pane1 = HWND(r1.1["hwnd"].as_u64().unwrap() as usize as *mut _);
    let key = |vk: usize, mods: usize| unsafe {
        let _ = PostMessageW(Some(pane1), WM_APP + 20, WPARAM(3), LPARAM((vk | mods << 16) as isize));
    };
    key(0x54, 2); // Ctrl+T
    key(0x27, 3); // Ctrl+Shift+Right
    key(0x54, 3); // Ctrl+Shift+T: no es de Ethereon, va a la shell
    let k1 = t.wait(2000, |v| v["ev"] == "key" && v["chord"] == "Ctrl+T");
    let k2 = t.wait(2000, |v| v["ev"] == "key" && v["chord"] == "Ctrl+Shift+ArrowRight");
    let k3 = t.wait(300, |v| v["ev"] == "key" && v["id"] == 1);
    notes.push(format!("keys: Ctrl+T {}, Ctrl+Shift+Right {}, Ctrl+Shift+T not forwarded {}", k1.is_some(), k2.is_some(), k3.is_none()));
    t.send(serde_json::json!({ "op": "input", "id": 2, "text": "[char]7\r" }));
    let bell = t.wait(5000, ev("bell", 2));
    notes.push(format!("bell from pane 2 (hidden): {}", bell.is_some()));
    t.send(serde_json::json!({ "op": "open", "id": 3, "shell": "cmd", "rect": [20, 420, 400, 200], "visible": false }));
    t.wait(10_000, ev("ready", 3));
    t.send(serde_json::json!({ "op": "input", "id": 3, "text": "exit 3\r" }));
    let ex = t.wait(5000, ev("exit", 3));
    notes.push(format!("exit of pane 3: {}", ex.map(|e| e.1.to_string()).unwrap_or("NONE".into())));
    t.send(serde_json::json!({ "op": "close", "id": 3 }));
    t.send(serde_json::json!({ "op": "bounds", "id": 99, "rect": [0, 0, 1, 1] }));
    let e99 = t.wait(2000, |v| v["ev"] == "error" && v["id"] == 99);
    notes.push(format!("error for an unknown pane: {}", e99.map(|e| e.1.to_string()).unwrap_or("NONE".into())));

    // 4. Cuanto tarda un panel con el host andando: 10 seguidos (ocultos) y se cierran.
    let mut times = Vec::new();
    for i in 0..10u64 {
        let id = 100 + i;
        let s = t.send(serde_json::json!({ "op": "open", "id": id, "shell": "cmd", "rect": [20, 420, 400, 200], "visible": false }));
        if let Some(r) = t.wait(10_000, ev("ready", id)) {
            times.push(r.0.duration_since(s).as_secs_f64() * 1000.0);
        }
    }
    for i in 0..10u64 {
        t.send(serde_json::json!({ "op": "close", "id": 100 + i }));
    }
    if !times.is_empty() {
        let list = times.iter().map(|t| format!("{t:.1}")).collect::<Vec<_>>().join(", ");
        notes.push(format!("open -> ready, host running, 10 panes: median {:.1} ms (each: {list})", median(&mut times.clone())));
    }
    t.pause(300);

    // 5. El 2 vuelve, y el 1 pasa a la ventana B (reparent con la misma ventana del panel).
    t.send(serde_json::json!({ "op": "visible", "id": 2, "visible": true }));
    let s = t.send(serde_json::json!({ "op": "reparent", "id": 1, "parent": b.0 as usize as u64, "rect": [20, 20, 600, 380], "visible": true }));
    let rp = t.wait(5000, ev("ready", 1));
    notes.push(format!("reparent 1 -> ready: {}", rp.as_ref().map(|r| format!("{:.1} ms, hwnd {}", r.0.duration_since(s).as_secs_f64() * 1000.0, r.1["hwnd"])).unwrap_or("NO READY".into())));
    t.send(serde_json::json!({ "op": "input", "id": 1, "text": "echo moved to B\r" }));
    t.pause(800);
    capture(a, &out.join("4a-after-reparent.png"));
    capture(b, &out.join("4b-after-reparent.png"));

    // 6. Una ventana C con el 2 adentro se cierra: el panel queda huerfano con su shell; vuelve a A.
    let c = unsafe { test_window("Embed test C", 300, 200, 700, 500) };
    pump(30);
    t.send(serde_json::json!({ "op": "reparent", "id": 2, "parent": c.0 as usize as u64, "rect": [10, 10, 600, 400], "visible": true }));
    t.wait(5000, ev("ready", 2));
    t.send(serde_json::json!({ "op": "input", "id": 2, "text": "echo before the window closed\r" }));
    t.pause(1200);
    capture(c, &out.join("5a-in-C.png"));
    unsafe {
        let _ = DestroyWindow(c);
    }
    t.pause(500);
    let s = t.send(serde_json::json!({ "op": "reparent", "id": 2, "parent": a.0 as usize as u64, "rect": [100, 60, 700, 420], "visible": true }));
    let ro = t.wait(5000, ev("ready", 2));
    notes.push(format!("orphan 2 -> reparent -> ready: {}", ro.as_ref().map(|r| format!("{:.1} ms, hwnd {}", r.0.duration_since(s).as_secs_f64() * 1000.0, r.1["hwnd"])).unwrap_or("NO READY".into())));
    t.send(serde_json::json!({ "op": "input", "id": 2, "text": "echo back in A\r" }));
    t.pause(1200);
    capture(a, &out.join("5b-orphan-back-in-A.png"));

    // 7. Cerrar, salir.
    t.send(serde_json::json!({ "op": "close", "id": 1 }));
    t.send(serde_json::json!({ "op": "close", "id": 2 }));
    t.pause(200);
    t.send(serde_json::json!({ "op": "quit" }));
    let end = Instant::now() + Duration::from_secs(5);
    let mut exited = None;
    while Instant::now() < end {
        if let Ok(Some(s)) = child.try_wait() {
            exited = Some(s);
            break;
        }
        pump(20);
    }
    t.pause(50);
    match exited {
        Some(s) => notes.push(format!("host exited after quit: {s}")),
        None => {
            notes.push("host did NOT exit after quit: killed".into());
            let _ = child.kill();
        }
    }
    let bad: Vec<&String> = t.log.iter().filter(|l| l.contains("NOT_JSON")).collect();
    notes.push(format!("non-JSON lines on stdout: {}", bad.len()));
    let mut text = notes.join("\n");
    text.push_str("\n\n");
    text.push_str(&t.log.join("\n"));
    std::fs::write(out.join("events.txt"), &text).unwrap();
    println!("{}", notes.join("\n"));
    unsafe {
        let _ = DestroyWindow(a);
        let _ = DestroyWindow(b);
    }
}
