//! hotkeyfloor: cuanto tarda Windows en entregar un atajo global (`RegisterHotKey`) desde que la
//! tecla entra al flujo de entrada hasta que `GetMessage` devuelve `WM_HOTKEY`, y lo mismo para un
//! `PostMessage` a la misma cola (lo que usa startbench `--hotkey` como t0). La diferencia es lo que
//! la medicion de Etherm por `--hotkey` no incluye (docs/etherm-perf.md).
//!
//! ```text
//! cargo run -p etherm --release --example hotkeyfloor -- 10
//! ```
//!
//! Usa F24, que no esta en los teclados: el atajo se queda con la tecla apretada y no le llega a
//! ninguna aplicacion; la tecla soltada si le llega a la ventana con el foco, y F24 no hace nada en
//! ellas. Son pocas pulsaciones (`N`, 10 por defecto), separadas por 200 ms. Sin ventanas.

use std::time::Duration;

use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::Foundation::*;

fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

fn key(up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VK_F24, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn stats(name: &str, mut v: Vec<f64>) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    let med = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    let p90 = v[((0.9 * n as f64).ceil() as usize).max(1) - 1];
    println!("{name:<28} median {med:7.3} ms  p90 {p90:7.3} ms  min {:7.3}  max {:7.3}  (n={n})", v[0], v[n - 1]);
}

fn main() {
    let runs: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    let ms = |a: i64, b: i64| (b - a) as f64 * 1000.0 / f as f64;
    unsafe {
        // Atajo del hilo (sin ventana): WM_HOTKEY llega a la cola de este hilo.
        if RegisterHotKey(None, 7, MOD_NOREPEAT, VK_F24.0 as u32).is_err() {
            eprintln!("F24 ya esta tomado");
            return;
        }
        let tid = GetCurrentThreadId();
        let mut msg = MSG::default();
        // La cola del hilo existe desde el primer PeekMessage.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let (mut hot, mut post) = (Vec::new(), Vec::new());
        for _ in 0..runs {
            // Atajo: la tecla entra al flujo de entrada; el hilo de entrada de Windows ve el atajo y
            // deja WM_HOTKEY en esta cola.
            let t0 = qpc();
            SendInput(&[key(false)], std::mem::size_of::<INPUT>() as i32);
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY {
                    break;
                }
            }
            hot.push(ms(t0, qpc()));
            SendInput(&[key(true)], std::mem::size_of::<INPUT>() as i32);
            std::thread::sleep(Duration::from_millis(100));
            // PostMessage a la misma cola, como startbench --hotkey (alli a otro proceso).
            let t0 = qpc();
            let _ = PostThreadMessageW(tid, WM_HOTKEY, WPARAM(7), LPARAM(0));
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY {
                    break;
                }
            }
            post.push(ms(t0, qpc()));
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = UnregisterHotKey(None, 7);
        stats("key -> WM_HOTKEY", hot);
        stats("PostMessage -> WM_HOTKEY", post);
    }
}
