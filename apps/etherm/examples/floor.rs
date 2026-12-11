//! floor: lo minimo que cuesta cada paso de abrir una terminal en esta maquina, sin Etherm
//! alrededor (docs/etherm-perf.md, "Floors").
//!
//! ```text
//! cargo run -p etherm --release --example floor -- 20
//! ```
//!
//! Se lanza a si mismo N veces por modo (t0 = QPC antes de CreateProcess) y el hijo anota en un
//! archivo el QPC de cada paso. Modos:
//! - `exit`: el proceso llega a `main` y sale (crear un proceso; el antivirus mira cada uno).
//! - `gdi`: ventana Win32 pintada con GDI (FillRect en WM_PAINT): la primera ventana posible.
//! - `d3d`: ventana + dispositivo Direct3D 11 + swapchain + Clear + Present: el primer cuadro de
//!   un renderer de GPU.
//! - `warp`: lo mismo con el Direct3D por software de Windows (WARP) en vez de la placa de video.
//! - `dwrite`: fabrica de DirectWrite y buscar la fuente principal en las del sistema.
//!
//! Las ventanas aparecen sin activarse y al fondo (no tapan nada) y el hijo sale enseguida.

use std::io::Write;
use std::time::Duration;

use windows::core::{w, Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn qpc() -> i64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

fn mark(name: &str) {
    if let Some(p) = std::env::var_os("FLOOR_MARKS") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{} {name}", qpc());
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_PAINT && std::env::var("FLOOR_MODE").as_deref() == Ok("gdi") {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let b = CreateSolidBrush(COLORREF(0x0019_1B1C));
            FillRect(dc, &ps.rcPaint, b);
            let _ = DeleteObject(b.into());
            let _ = EndPaint(hwnd, &ps);
            mark("gdi-painted");
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe fn window() -> HWND {
    let hinst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
    let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: w!("FloorWindow"), ..Default::default() };
    RegisterClassExW(&class);
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("FloorWindow"), w!("floor"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 1336, 960, None, None, Some(hinst), None).unwrap();
    mark("window-created");
    hwnd
}

unsafe fn show(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

unsafe fn child(mode: &str) {
    mark("main");
    match mode {
        "gdi" => {
            let hwnd = window();
            show(hwnd);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        "d3d" | "warp" => {
            let hwnd = window();
            let mut device = None;
            let mut ctx = None;
            let kind = if mode == "warp" { D3D_DRIVER_TYPE_WARP } else { D3D_DRIVER_TYPE_HARDWARE };
            D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)).unwrap();
            mark("d3d-device");
            let device: ID3D11Device = device.unwrap();
            let ctx: ID3D11DeviceContext = ctx.unwrap();
            let dxgi: IDXGIDevice1 = device.cast().unwrap();
            let factory: IDXGIFactory2 = dxgi.GetAdapter().unwrap().GetParent().unwrap();
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None).unwrap();
            mark("swapchain");
            show(hwnd);
            let back: ID3D11Texture2D = swap.GetBuffer(0).unwrap();
            let mut rtv = None;
            device.CreateRenderTargetView(&back, None, Some(&mut rtv)).unwrap();
            ctx.ClearRenderTargetView(rtv.as_ref().unwrap(), &[0.11, 0.105, 0.098, 1.0]);
            let _ = swap.Present(1, DXGI_PRESENT(0));
            mark("d3d-present");
        }
        "dwrite" => {
            let dw: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            mark("dwrite-factory");
            let mut coll = None;
            dw.GetSystemFontCollection(&mut coll, false).unwrap();
            let (mut idx, mut exists) = (0u32, windows::core::BOOL(0));
            coll.unwrap().FindFamilyName(&HSTRING::from("PxPlus IBM VGA 8x16"), &mut idx, &mut exists).unwrap();
            mark("dwrite-font");
        }
        _ => {}
    }
}

fn main() {
    if let Ok(mode) = std::env::var("FLOOR_MODE") {
        unsafe { child(&mode) };
        return;
    }
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let exe = std::env::current_exe().unwrap();
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    let marks = std::env::temp_dir().join(format!("floor-{}.marks", std::process::id()));
    // Segundo argumento: los modos a correr, separados por comas (por defecto todos).
    let only = std::env::args().nth(2).unwrap_or_else(|| "exit,gdi,d3d,warp,dwrite".into());
    for mode in only.split(',') {
        let mut rows: Vec<Vec<(String, f64)>> = Vec::new();
        for _ in 0..n {
            let _ = std::fs::remove_file(&marks);
            std::env::set_var("FLOOR_MODE", mode);
            std::env::set_var("FLOOR_MARKS", &marks);
            let mut cmd: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain(std::iter::once(0)).collect();
            let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
            let mut pi = PROCESS_INFORMATION::default();
            let t0 = qpc();
            unsafe {
                CreateProcessW(None, Some(PWSTR(cmd.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, None, &si, &mut pi).unwrap();
                WaitForSingleObject(pi.hProcess, 10000);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(pi.hThread);
            }
            let t_exit = qpc();
            let mut row: Vec<(String, f64)> = std::fs::read_to_string(&marks)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    let (t, n) = l.split_once(' ')?;
                    Some((n.to_string(), (t.parse::<i64>().ok()? - t0) as f64 * 1000.0 / f as f64))
                })
                .collect();
            row.push(("exited".into(), (t_exit - t0) as f64 * 1000.0 / f as f64));
            rows.push(row);
            std::thread::sleep(Duration::from_millis(300));
        }
        let mut names: Vec<String> = Vec::new();
        for r in &rows {
            for (n, _) in r {
                if !names.contains(n) {
                    names.push(n.clone());
                }
            }
        }
        for name in names {
            let mut v: Vec<f64> = rows.iter().filter_map(|r| r.iter().find(|x| x.0 == name).map(|x| x.1)).collect();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let med = if v.len() % 2 == 1 { v[v.len() / 2] } else { (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0 };
            let p90 = v[((0.9 * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1];
            println!("{mode:<7} {name:<16} median {med:7.1} ms  p90 {p90:7.1} ms  (n={})", v.len());
        }
    }
    let _ = std::fs::remove_file(&marks);
}
