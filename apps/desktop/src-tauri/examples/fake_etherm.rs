//! Host falso de `etherm --embed`, para probar el lado de Ethereon sin la Etherm de verdad.
//!
//! Habla el mismo protocolo (docs/etherm-embed.md) y crea paneles de verdad: ventanas
//! hijas de la ventana de Ethereon, de un color liso, con su id, tamaño, foco y huecos. No hay
//! shell: lo que se escribe queda en el panel y al dar Enter se interpreta:
//!
//! - `exit` / `exit 3`: avisa que la shell termino (`exit`).
//! - `cd C:\algo`: avisa la carpeta (`cwd`). `title algo`: el titulo. `error algo`: un error.
//! - `crash`: el proceso termina de golpe (Ethereon tiene que mostrar los paneles caidos).
//!
//! Compilar: `cargo build --example fake_etherm -p ethereon`; usar con
//! `ETHEREON_ETHERM=<target>\debug\examples\fake_etherm.exe` en una copia de prueba.
//!
//! Para pruebas sin tocar el teclado de verdad (nunca SendInput): `PostMessage` al panel de
//! `WM_APP + 2` con la tecla virtual en wParam y los modificadores en lParam (1 Ctrl, 2 Alt,
//! 4 Shift, 8 Win) hace lo mismo que apretarla; `WM_LBUTTONDOWN` es un clic. Con
//! `ETHERM_TEST=1` el foco se simula (no llama a SetFocus), asi nunca activa nada.

#[cfg(not(windows))]
fn main() {
    eprintln!("fake_etherm solo corre en Windows");
}

#[cfg(windows)]
fn main() {
    win::main();
}

#[cfg(windows)]
mod win {
    use serde_json::{json, Value};
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};
    use std::io::{BufRead, Write};
    use std::sync::{Arc, Mutex};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CombineRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SetBkMode,
        SetTextColor, SetWindowRgn, DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, PAINTSTRUCT, RGN_DIFF, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, PostMessageW, RegisterClassW, SetParent, SetWindowPos,
        ShowWindow, TranslateMessage, HWND_MESSAGE, HWND_TOP, MSG, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNA, WINDOW_EX_STYLE, WM_APP, WM_CHAR,
        WM_KEYDOWN, WM_LBUTTONDOWN, WM_PAINT, WM_SYSKEYDOWN, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_VISIBLE,
    };

    const WM_OPS: u32 = WM_APP + 1;
    const WM_FAKEKEY: u32 = WM_APP + 2;

    struct Pane {
        id: u64,
        rect: [i32; 4],
        holes: Vec<[i32; 4]>,
        lines: Vec<String>,
        typed: String,
        focused: bool,
        color: u32,
    }

    #[derive(Default)]
    struct State {
        panes: HashMap<isize, Pane>,
        keys: Vec<String>,
        test: bool,
    }

    thread_local! {
        static ST: RefCell<State> = RefCell::new(State::default());
    }

    fn emit(v: Value) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    fn hwnd_of(id: u64) -> Option<HWND> {
        ST.with(|s| s.borrow().panes.iter().find(|(_, p)| p.id == id).map(|(h, _)| HWND(*h as *mut _)))
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Los huecos (en coordenadas de la ventana de Ethereon) se restan del panel.
    fn apply_region(hwnd: HWND) {
        let (rect, holes) = ST.with(|s| s.borrow().panes.get(&(hwnd.0 as isize)).map(|p| (p.rect, p.holes.clone()))).unwrap_or_default();
        unsafe {
            if holes.is_empty() {
                SetWindowRgn(hwnd, None, true);
                return;
            }
            let rgn = CreateRectRgn(0, 0, rect[2], rect[3]);
            for h in holes {
                let (x, y) = (h[0] - rect[0], h[1] - rect[1]);
                let hole = CreateRectRgn(x, y, x + h[2], y + h[3]);
                CombineRgn(Some(rgn), Some(rgn), Some(hole), RGN_DIFF);
                let _ = DeleteObject(hole.into());
            }
            // El sistema se queda con la region: no se borra.
            SetWindowRgn(hwnd, Some(rgn), true);
        }
    }

    fn repaint(hwnd: HWND) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
    }

    fn set_focus(hwnd: HWND) {
        let test = ST.with(|s| {
            let mut s = s.borrow_mut();
            for (h, p) in s.panes.iter_mut() {
                p.focused = *h == hwnd.0 as isize;
            }
            s.test
        });
        if !test {
            unsafe {
                let _ = SetFocus(Some(hwnd));
            }
        }
        ST.with(|s| s.borrow().panes.keys().for_each(|h| repaint(HWND(*h as *mut _))));
    }

    fn op(v: Value) {
        let id = v["id"].as_u64().unwrap_or(0);
        let rect = |v: &Value| -> [i32; 4] {
            let a = v.as_array().cloned().unwrap_or_default();
            // Etherm acepta fracciones (redondea los bordes).
            let n = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0).round() as i32;
            [n(0), n(1), n(2), n(3)]
        };
        // Como Etherm: un id que no existe es un error, y abrir uno que ya existe tambien.
        let op = v["op"].as_str().unwrap_or("");
        let known = hwnd_of(id).is_some();
        if op == "open" && known {
            return emit(json!({ "ev": "error", "id": id, "message": format!("pane {id} already exists") }));
        }
        if matches!(op, "reparent" | "bounds" | "visible" | "holes" | "focus" | "input" | "close") && !known {
            return emit(json!({ "ev": "error", "id": id, "message": format!("no pane {id}") }));
        }
        match op {
            "open" => {
                // La ventana de Ethereon de este panel; sin `parent`, la de `--embed`.
                let parent = v["parent"].as_u64().map(|p| HWND(p as isize as *mut _)).unwrap_or_else(|| PARENT.with(|p| *p.borrow()));
                let r = rect(&v["rect"]);
                let visible = v["visible"].as_bool().unwrap_or(true);
                let mut style = WS_CHILD | WS_CLIPSIBLINGS;
                if visible {
                    style |= WS_VISIBLE;
                }
                let hwnd = unsafe {
                    CreateWindowExW(WINDOW_EX_STYLE(0), w!("FakeEthermPane"), w!("fake etherm"), style, r[0], r[1], r[2], r[3], Some(parent), None, None, None)
                };
                let Ok(hwnd) = hwnd else {
                    emit(json!({ "ev": "error", "id": id, "message": "could not create the pane" }));
                    return;
                };
                const COLORS: [u32; 4] = [0x00402a1e, 0x001e3a28, 0x0040203a, 0x0030303a];
                let cwd = v["cwd"].as_str().map(str::to_string).or_else(|| std::env::var("USERPROFILE").ok()).unwrap_or_default();
                // El panel de settings (Settings → Etherm) dice que lo es.
                let shell = if v["settings"].as_bool() == Some(true) { "settings".to_string() } else { v["shell"].as_str().unwrap_or("default").to_string() };
                ST.with(|s| {
                    let mut s = s.borrow_mut();
                    let color = COLORS[s.panes.len() % COLORS.len()];
                    let lines = vec![format!("shell: {shell}"), format!("cwd: {cwd}")];
                    s.panes.insert(hwnd.0 as isize, Pane { id, rect: r, holes: vec![], lines, typed: String::new(), focused: false, color });
                });
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(HWND_TOP), r[0], r[1], r[2], r[3], SWP_NOACTIVATE);
                }
                if v["focus"].as_bool().unwrap_or(false) {
                    set_focus(hwnd);
                }
                emit(json!({ "ev": "ready", "id": id, "hwnd": hwnd.0 as isize }));
                emit(json!({ "ev": "cwd", "id": id, "path": cwd }));
            }
            "reparent" => {
                // El panel se muda a otra ventana de Ethereon (su pestaña se paso ahi).
                if let (Some(h), Some(p)) = (hwnd_of(id), v["parent"].as_u64()) {
                    let r = rect(&v["rect"]);
                    ST.with(|s| s.borrow_mut().panes.get_mut(&(h.0 as isize)).map(|p| (p.rect, p.holes) = (r, vec![])));
                    unsafe {
                        let _ = SetParent(h, Some(HWND(p as isize as *mut _)));
                        let _ = SetWindowPos(h, Some(HWND_TOP), r[0], r[1], r[2], r[3], SWP_NOACTIVATE);
                        let _ = ShowWindow(h, if v["visible"].as_bool().unwrap_or(true) { SW_SHOWNA } else { SW_HIDE });
                    }
                    apply_region(h);
                    emit(json!({ "ev": "ready", "id": id, "hwnd": h.0 as isize }));
                }
            }
            "bounds" => {
                if let Some(h) = hwnd_of(id) {
                    let r = rect(&v["rect"]);
                    ST.with(|s| s.borrow_mut().panes.get_mut(&(h.0 as isize)).map(|p| p.rect = r));
                    unsafe {
                        let _ = SetWindowPos(h, Some(HWND_TOP), r[0], r[1], r[2], r[3], SWP_NOACTIVATE);
                    }
                    apply_region(h);
                    repaint(h);
                }
            }
            "visible" => {
                if let Some(h) = hwnd_of(id) {
                    unsafe {
                        let _ = ShowWindow(h, if v["visible"].as_bool().unwrap_or(true) { SW_SHOWNA } else { SW_HIDE });
                    }
                }
            }
            "holes" => {
                if let Some(h) = hwnd_of(id) {
                    let holes: Vec<[i32; 4]> = v["rects"].as_array().map(|a| a.iter().map(rect).collect()).unwrap_or_default();
                    ST.with(|s| s.borrow_mut().panes.get_mut(&(h.0 as isize)).map(|p| p.holes = holes));
                    apply_region(h);
                    repaint(h);
                }
            }
            "focus" => {
                if let Some(h) = hwnd_of(id) {
                    set_focus(h);
                }
            }
            "blur" => {
                ST.with(|s| s.borrow_mut().panes.values_mut().for_each(|p| p.focused = false));
                ST.with(|s| s.borrow().panes.keys().for_each(|h| repaint(HWND(*h as *mut _))));
            }
            "input" => {
                if let Some(h) = hwnd_of(id) {
                    let text = v["text"].as_str().unwrap_or("").to_string();
                    for c in text.chars() {
                        typed(h, c);
                    }
                }
            }
            "keys" => {
                let chords = v["chords"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default();
                ST.with(|s| s.borrow_mut().keys = chords);
            }
            "close" => {
                if let Some(h) = hwnd_of(id) {
                    ST.with(|s| s.borrow_mut().panes.remove(&(h.0 as isize)));
                    unsafe {
                        let _ = DestroyWindow(h);
                    }
                }
            }
            "quit" => std::process::exit(0),
            other => emit(json!({ "ev": "error", "message": format!("unknown op {other}") })),
        }
    }

    /// Una tecla escrita en el panel (o mandada con `input`).
    fn typed(hwnd: HWND, c: char) {
        let line = ST.with(|s| {
            let mut s = s.borrow_mut();
            let p = s.panes.get_mut(&(hwnd.0 as isize))?;
            match c {
                '\r' | '\n' => {
                    let l = std::mem::take(&mut p.typed);
                    p.lines.push(format!("> {l}"));
                    if p.lines.len() > 14 {
                        p.lines.remove(0);
                    }
                    Some((p.id, l))
                }
                '\u{8}' => {
                    p.typed.pop();
                    None
                }
                c if !c.is_control() => {
                    p.typed.push(c);
                    None
                }
                _ => None,
            }
        });
        repaint(hwnd);
        let Some((id, l)) = line else { return };
        let l = l.trim();
        let (cmd, arg) = l.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((l, ""));
        match cmd {
            "exit" => emit(json!({ "ev": "exit", "id": id, "code": arg.parse::<i64>().unwrap_or(0) })),
            "cd" => emit(json!({ "ev": "cwd", "id": id, "path": arg })),
            "title" => emit(json!({ "ev": "title", "id": id, "title": arg })),
            "error" => emit(json!({ "ev": "error", "id": id, "message": arg })),
            "bell" => emit(json!({ "ev": "bell", "id": id })),
            "crash" => std::process::exit(3),
            _ => {}
        }
    }

    /// El nombre de la tecla como lo escribe Ethereon ("T", "1", "F5", "Tab", "ArrowLeft", ",").
    fn key_name(vk: u32) -> Option<String> {
        Some(match vk {
            0x41..=0x5A | 0x30..=0x39 => ((vk as u8) as char).to_string(),
            0x70..=0x87 => format!("F{}", vk - 0x6F),
            0x09 => "Tab".into(),
            0x0D => "Enter".into(),
            0x1B => "Escape".into(),
            0x20 => "Space".into(),
            0x25 => "ArrowLeft".into(),
            0x26 => "ArrowUp".into(),
            0x27 => "ArrowRight".into(),
            0x28 => "ArrowDown".into(),
            0x21 => "PageUp".into(),
            0x22 => "PageDown".into(),
            0x23 => "End".into(),
            0x24 => "Home".into(),
            0x2D => "Insert".into(),
            0x2E => "Delete".into(),
            0x08 => "Backspace".into(),
            0xBC => ",".into(),
            0xBE => ".".into(),
            0xBD => "-".into(),
            0xBB => "=".into(),
            0xBF => "/".into(),
            0xBA => ";".into(),
            0xDE => "'".into(),
            0xDB => "[".into(),
            0xDD => "]".into(),
            0xDC => "\\".into(),
            0xC0 => "`".into(),
            _ => return None,
        })
    }

    /// La combinacion en el formato de Ethereon (el de `keys`): "Ctrl+Shift+T", "Ctrl+Tab",
    /// "Ctrl+Shift+ArrowLeft", "Ctrl+1", "Ctrl+,". Modificadores en orden Ctrl, Alt, Shift, Win.
    fn chord(vk: u32, mods: u32) -> Option<String> {
        let names = [(1, "Ctrl"), (2, "Alt"), (4, "Shift"), (8, "Win")];
        let mut parts: Vec<String> = names.iter().filter(|(b, _)| mods & b != 0).map(|(_, m)| m.to_string()).collect();
        parts.push(key_name(vk)?);
        Some(parts.join("+"))
    }

    /// Si la combinacion es de Ethereon, se le devuelve y no se escribe. "…+Arrows" toma las
    /// cuatro flechas y devuelve la que se apreto (como Etherm).
    fn key_down(hwnd: HWND, vk: u32, mods: u32) -> bool {
        let Some(c) = chord(vk, mods) else { return false };
        let arrows = (0x25..=0x28).contains(&vk).then(|| c.rsplit_once('+').map(|(m, _)| format!("{m}+Arrows")).unwrap_or("Arrows".into()));
        let id = ST.with(|s| {
            let s = s.borrow();
            let p = s.panes.get(&(hwnd.0 as isize))?;
            (s.keys.contains(&c) || arrows.as_ref().is_some_and(|a| s.keys.contains(a))).then_some(p.id)
        });
        match id {
            Some(id) => {
                emit(json!({ "ev": "key", "id": id, "chord": c }));
                true
            }
            None => false,
        }
    }
    fn held(vk: u16) -> bool {
        unsafe { GetKeyState(vk as i32) < 0 }
    }

    unsafe extern "system" fn pane_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let info = ST.with(|s| {
                    s.borrow().panes.get(&(hwnd.0 as isize)).map(|p| {
                        let mut t = format!(
                            "Fake Etherm pane {} · {}x{} at {},{} · {} · {} holes\r\n\r\n",
                            p.id,
                            p.rect[2],
                            p.rect[3],
                            p.rect[0],
                            p.rect[1],
                            if p.focused { "focused" } else { "not focused" },
                            p.holes.len()
                        );
                        for l in &p.lines {
                            t.push_str(l);
                            t.push_str("\r\n");
                        }
                        t.push_str("> ");
                        t.push_str(&p.typed);
                        if p.focused {
                            t.push('█');
                        }
                        (p.color, t)
                    })
                });
                if let Some((color, text)) = info {
                    let brush = CreateSolidBrush(COLORREF(color));
                    FillRect(hdc, &rc, brush);
                    let _ = DeleteObject(brush.into());
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, COLORREF(0x00e8e8e8));
                    let mut r = RECT { left: rc.left + 10, top: rc.top + 8, right: rc.right - 10, bottom: rc.bottom - 8 };
                    let mut buf: Vec<u16> = text.encode_utf16().collect();
                    DrawTextW(hdc, &mut buf, &mut r, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                set_focus(hwnd);
                if let Some(id) = ST.with(|s| s.borrow().panes.get(&(hwnd.0 as isize)).map(|p| p.id)) {
                    emit(json!({ "ev": "focus", "id": id }));
                }
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let mods = held(VK_CONTROL.0) as u32 | (held(VK_MENU.0) as u32) << 1 | (held(VK_SHIFT.0) as u32) << 2 | ((held(VK_LWIN.0) || held(VK_RWIN.0)) as u32) << 3;
                if key_down(hwnd, wp.0 as u32, mods) {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_FAKEKEY => {
                let (vk, mods) = (wp.0 as u32, lp.0 as u32);
                if !key_down(hwnd, vk, mods) && mods & 3 == 0 {
                    // Sin Ctrl ni Alt, como si se escribiera la letra.
                    let c = key_name(vk).unwrap_or_default();
                    let c = if c == "Enter" { "\r".to_string() } else if c == "Space" { " ".to_string() } else { c };
                    for ch in c.chars().filter(|_| c.chars().count() == 1) {
                        typed(hwnd, if mods & 4 != 0 { ch } else { ch.to_ascii_lowercase() });
                    }
                }
                LRESULT(0)
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32) {
                    typed(hwnd, c);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    /// La ventana invisible que despierta al hilo de las ventanas cuando llegan ordenes.
    unsafe extern "system" fn msg_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_OPS {
            let lines: Vec<Option<String>> = QUEUE.with(|q| q.borrow().as_ref().map(|q| q.lock().unwrap().drain(..).collect()).unwrap_or_default());
            for l in lines {
                match l {
                    None => std::process::exit(0), // stdin cerrado = quit
                    Some(l) => match serde_json::from_str::<Value>(&l) {
                        Ok(v) => op(v),
                        Err(e) => emit(json!({ "ev": "error", "message": format!("bad line: {e}") })),
                    },
                }
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    thread_local! {
        static PARENT: RefCell<HWND> = const { RefCell::new(HWND(std::ptr::null_mut())) };
        static QUEUE: RefCell<Option<Arc<Mutex<VecDeque<Option<String>>>>>> = const { RefCell::new(None) };
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        let Some(parent) = args.iter().position(|a| a == "--embed").and_then(|i| args.get(i + 1)).and_then(|h| h.parse::<isize>().ok()) else {
            eprintln!("usage: fake_etherm --embed <parent hwnd>");
            std::process::exit(2);
        };
        PARENT.with(|p| *p.borrow_mut() = HWND(parent as *mut _));
        ST.with(|s| s.borrow_mut().test = std::env::var_os("ETHERM_TEST").is_some());
        unsafe {
            let inst = GetModuleHandleW(None).expect("module");
            let pane = WNDCLASSW { lpfnWndProc: Some(pane_proc), hInstance: inst.into(), lpszClassName: w!("FakeEthermPane"), ..Default::default() };
            RegisterClassW(&pane);
            let mq = WNDCLASSW { lpfnWndProc: Some(msg_proc), hInstance: inst.into(), lpszClassName: w!("FakeEthermMsg"), ..Default::default() };
            RegisterClassW(&mq);
            let msg_hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("FakeEthermMsg"), PCWSTR::null(), Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
                .expect("message window");
            let queue = Arc::new(Mutex::new(VecDeque::new()));
            QUEUE.with(|q| *q.borrow_mut() = Some(queue.clone()));
            let wake = msg_hwnd.0 as isize;
            std::thread::spawn(move || {
                let stdin = std::io::stdin();
                let post = || {
                    let _ = PostMessageW(Some(HWND(wake as *mut _)), WM_OPS, WPARAM(0), LPARAM(0));
                };
                for line in stdin.lock().lines() {
                    let Ok(line) = line else { break };
                    queue.lock().unwrap().push_back(Some(line));
                    post();
                }
                queue.lock().unwrap().push_back(None);
                post();
            });
            emit(json!({ "ev": "hello", "version": "fake" }));
            let _ = wide(""); // (para que no quede sin usar en otras plataformas de prueba)
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}
