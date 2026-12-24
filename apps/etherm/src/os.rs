//! Lo de Windows que no es dibujar: portapapeles, abrir enlaces, la barra de titulo del color del
//! fondo y mensajes de error.

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL};

const CF_UNICODETEXT: u32 = 13;

pub fn copy(hwnd: HWND, text: &str) {
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn paste(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let out = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        })();
        let _ = CloseClipboard();
        out
    }
}

/// El portapapeles tiene una imagen (captura, imagen copiada del navegador): bitmap, DIB o PNG.
pub fn clipboard_has_image() -> bool {
    const CF_BITMAP: u32 = 2;
    const CF_DIB: u32 = 8;
    const CF_DIBV5: u32 = 17;
    unsafe {
        let png = RegisterClipboardFormatW(windows::core::w!("PNG"));
        [CF_BITMAP, CF_DIB, CF_DIBV5, png].iter().any(|&f| f != 0 && IsClipboardFormatAvailable(f).is_ok())
    }
}

/// Abre un enlace o una ruta con el programa que tenga asociado Windows.
pub fn open(target: &str) {
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(target), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Barra de titulo oscura o clara y del color del fondo de la terminal (Windows 11), como el tema
/// Athanor de Windows Terminal, donde la fila de pestañas va en el color del fondo.
pub fn caption(hwnd: HWND, bg: u32, fg: u32, light: bool) {
    let bgr = |c: u32| ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF);
    unsafe {
        let dark: i32 = (!light) as i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const _ as *const _, 4);
        let c = bgr(bg);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(35), &c as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &c as *const _ as *const _, 4);
        let t = bgr(fg);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(36), &t as *const _ as *const _, 4);
    }
}

/// Las apps de Windows estan en modo claro (Configuracion > Personalizacion > Colores). Solo se
/// lee si hay un esquema para el modo claro (`appearance.scheme_light`).
pub fn apps_light() -> bool {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut v = 0u32;
    let mut n = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            &HSTRING::from("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut n),
        )
    };
    r.is_ok() && v != 0
}

/// Fondo de la ventana segun `[window]` (`opacity`, `backdrop`): con algo de transparencia, el
/// "vidrio" ocupa toda la ventana (DwmExtendFrameIntoClientArea con -1) y Windows 11 pone detras
/// el material pedido (Acrylic, Mica); opaca, lo de siempre (1 px arriba, por la sombra) y el
/// material automatico. `first`: al crear la ventana, donde lo de siempre ya esta puesto.
pub fn backdrop(hwnd: HWND, first: bool) {
    use crate::config::sections::appearance::Backdrop;
    use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
    use windows::Win32::UI::Controls::MARGINS;
    let look = crate::view::look();
    let see_through = look.translucent();
    if first && !see_through {
        return;
    }
    // DWMWA_SYSTEMBACKDROP_TYPE: 0 automatico, 1 ninguno, 2 Mica, 3 Acrylic, 4 Mica Alt.
    let kind: i32 = match (see_through, look.window.backdrop) {
        (false, _) => 0,
        (true, Backdrop::Off) => 1,
        (true, Backdrop::Mica) => 2,
        (true, Backdrop::Acrylic) => 3,
        (true, Backdrop::MicaAlt) => 4,
    };
    let m = if see_through { MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 } } else { MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 } };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(38), &kind as *const _ as *const _, 4);
    }
}

/// Menus nativos oscuros (el del boton de la izquierda), como los del Explorador en modo oscuro.
/// Es `SetPreferredAppMode` de uxtheme.dll, sin nombre exportado (ordinal 135): si no esta, los
/// menus quedan claros y nada mas.
pub fn dark_menus(dark: bool) {
    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let Ok(ux) = LoadLibraryW(&HSTRING::from("uxtheme.dll")) else { return };
        if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
            let set: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            // 1: AllowDark (sigue al modo de Windows), 3: ForceLight, 2: ForceDark.
            set(if dark { 2 } else { 3 });
        }
        if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

/// Ahorro de bateria prendido, o la sesion se ve por escritorio remoto: lo que se mueve por adorno se
/// queda quieto.
pub fn resting() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 || (GetSystemPowerStatus(&mut s).is_ok() && s.SystemStatusFlag == 1) }
}

/// La ventana `hwnd` (o el panel, en modo embed) queda entera detras de la ventana en primer plano de
/// otro programa que ocupa todo su monitor: un juego en pantalla completa, un video a pantalla
/// completa. No se ve nada de ella, asi que el overlay no tiene por que dibujar. DXGI no lo avisa
/// (`DXGI_STATUS_OCCLUDED`) con un juego en ventana sin bordes: medido con Valorant, la ventana de
/// settings tapada seguia dibujando a 30 cuadros por segundo.
///
/// Una maximizada no cuenta (deja ver la barra de tareas, y puede ser translucida, como Ethereon con
/// Acrylic). Tampoco si la de adelante es transparente (capas, como el recorte de pantalla), esta
/// escondida (cloaked: otro escritorio virtual), es el escritorio o la barra de tareas, es de este
/// proceso, o si la nuestra esta siempre encima y la otra no.
pub fn covered(hwnd: HWND) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GA_ROOT, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT};
    unsafe {
        let fg = GetForegroundWindow();
        let root = GetAncestor(hwnd, GA_ROOT);
        if fg.0.is_null() || fg == root || fg == hwnd || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid as *mut u32));
        if pid == std::process::id() {
            return false;
        }
        let ex = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0 {
            return false;
        }
        let ours = if root.0.is_null() { hwnd } else { root };
        if GetWindowLongW(ours, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 && ex & WS_EX_TOPMOST.0 == 0 {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(fg, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4).is_ok() && cloaked != 0 {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        // Lo que se ve de ella (sin los bordes invisibles de Windows 10/11).
        let mut shown = RECT::default();
        if DwmGetWindowAttribute(fg, DWMWA_EXTENDED_FRAME_BOUNDS, &mut shown as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() && GetWindowRect(fg, &mut shown).is_err() {
            return false;
        }
        // Del tamaño de su monitor (pantalla completa).
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONULL);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let full = !mon.0.is_null() && GetMonitorInfoW(mon, &mut mi).as_bool() && {
            let m = mi.rcMonitor;
            shown.left <= m.left && shown.top <= m.top && shown.right >= m.right && shown.bottom >= m.bottom
        };
        if !full {
            return false;
        }
        // La nuestra: lo que se ve de la ventana (un panel es hija: su rectangulo).
        let mut me = RECT::default();
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut me as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() && GetWindowRect(hwnd, &mut me).is_err() {
            return false;
        }
        if me.right <= me.left || me.bottom <= me.top {
            return false;
        }
        me.left >= shown.left && me.top >= shown.top && me.right <= shown.right && me.bottom <= shown.bottom
    }
}

pub fn error(msg: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(msg), &HSTRING::from("Etherm"), MB_OK | MB_ICONERROR);
    }
}

/// Texto a la salida estandar (`etherm --print-config`). Etherm es una app de ventana: si la salida
/// no esta redirigida (`> etherm.toml`), se engancha a la consola de quien la lanzo.
pub fn print(text: &str) {
    use std::io::Write;
    use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
    let redirected = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
    if !redirected && unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok() {
        if let Ok(mut con) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
            let _ = con.write_all(text.replace('\n', "\r\n").as_bytes());
            return;
        }
    }
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}
