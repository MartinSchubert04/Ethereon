//! El borde de la ventana maximizada con la barra de tareas en ocultar automaticamente.
//!
//! Con la barra oculta, tao deja afuera del area de cliente 1 px del lado de la barra (sin el,
//! Windows la toma por pantalla completa y la barra no vuelve a salir). Ese pixel queda en
//! pantalla y no lo pinta nadie: ni el WebView, que llega hasta el cliente, ni Windows, que lo
//! deja blanco. Se veia como una linea blanca abajo de todo. Aca se pinta con el fondo del tema.

use std::sync::atomic::{AtomicU32, Ordering};

/// El fondo del tema con la opacidad de la ventana: 0xAARRGGBB, premultiplicado (como lo
/// compone Windows). Hasta que la interfaz lo manda, transparente.
static COLOR: AtomicU32 = AtomicU32::new(0);

/// `alpha` de 0 a 1.
fn premultiplied(rgb: [u8; 3], alpha: f32) -> u32 {
    let a = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 1.0 };
    let c = |v: u8| (v as f32 * a).round() as u32;
    ((a * 255.0).round() as u32) << 24 | c(rgb[0]) << 16 | c(rgb[1]) << 8 | c(rgb[2])
}

/// Lo que rodea al cliente adentro de una ventana de `w` x `h`, como (x, y, ancho, alto).
/// `client`: izquierda, arriba, derecha y abajo, desde la esquina de la ventana.
fn bands((w, h): (i32, i32), client: (i32, i32, i32, i32)) -> [(i32, i32, i32, i32); 4] {
    let (l, t, r, b) = client;
    [(0, 0, w, t), (0, b, w, h - b), (0, t, l, b - t), (r, t, w - r, b - t)]
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{ClientToScreen, GetWindowDC, ReleaseDC, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, SRCCOPY};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, IsZoomed, WM_NCACTIVATE, WM_NCPAINT, WM_WINDOWPOSCHANGED};

    const SUBCLASS_ID: usize = 0x45_54_48_45; // "ETHE"

    /// Solo maximizada: suelta, lo de afuera del cliente es la sombra y es de Windows.
    pub fn paint(hwnd: HWND) {
        unsafe {
            if !IsZoomed(hwnd).as_bool() {
                return;
            }
            let (mut wr, mut cr, mut o) = (RECT::default(), RECT::default(), POINT::default());
            if GetWindowRect(hwnd, &mut wr).is_err() || GetClientRect(hwnd, &mut cr).is_err() || !ClientToScreen(hwnd, &mut o).as_bool() {
                return;
            }
            let (l, t) = (o.x - wr.left, o.y - wr.top);
            let dc = GetWindowDC(Some(hwnd));
            if dc.is_invalid() {
                return;
            }
            // Un DIB de 1 x 1 estirado y no FillRect: FillRect deja el alfa en 0 y se veria
            // lo que hay detras de la ventana.
            let px = COLOR.load(Ordering::Relaxed);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: 1, biHeight: 1, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            for (x, y, w, h) in bands((wr.right - wr.left, wr.bottom - wr.top), (l, t, l + cr.right, t + cr.bottom)) {
                if w > 0 && h > 0 {
                    StretchDIBits(dc, x, y, w, h, 0, 0, 1, 1, Some(&px as *const u32 as *const _), &info, DIB_RGB_COLORS, SRCCOPY);
                }
            }
            ReleaseDC(Some(hwnd), dc);
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        let zoomed = IsZoomed(hwnd).as_bool();
        let r = match msg {
            // WM_NCPAINT siempre le llega a Windows: si no, DWM deja de dibujar el marco de esta
            // ventana para siempre y al restaurarla aparece el celeste clasico alrededor.
            // -1: que cambie de activa a inactiva sin repintar el marco.
            WM_NCACTIVATE if zoomed => DefSubclassProc(hwnd, msg, wp, LPARAM(-1)),
            _ => DefSubclassProc(hwnd, msg, wp, lp),
        };
        if matches!(msg, WM_NCPAINT | WM_NCACTIVATE | WM_WINDOWPOSCHANGED) {
            paint(hwnd);
        }
        r
    }

    /// En el hilo de la ventana.
    pub fn track(hwnd: HWND) {
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(proc), SUBCLASS_ID, 0);
        }
        paint(hwnd);
    }
}

/// Engancha una ventana recien creada.
pub fn track(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    if let Ok(h) = window.hwnd() {
        let h = h.0 as isize;
        let _ = window.run_on_main_thread(move || win::track(windows::Win32::Foundation::HWND(h as *mut _)));
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// El fondo del tema y la opacidad (0 a 1), cada vez que la interfaz los aplica.
#[tauri::command]
pub fn window_edge(window: tauri::WebviewWindow, rgb: [u8; 3], alpha: f32) {
    COLOR.store(premultiplied(rgb, alpha), Ordering::Relaxed);
    #[cfg(windows)]
    if let Ok(h) = window.hwnd() {
        let h = h.0 as isize;
        let _ = window.run_on_main_thread(move || win::paint(windows::Win32::Foundation::HWND(h as *mut _)));
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_color_is_premultiplied() {
        assert_eq!(premultiplied([0x0c, 0x0c, 0x0c], 1.0), 0xFF0C0C0C);
        assert_eq!(premultiplied([200, 100, 0], 0.5), 0x80643200);
        assert_eq!(premultiplied([255, 255, 255], 0.0), 0);
    }

    #[test]
    fn the_bands_cover_the_taskbar_pixel() {
        // 2560 x 1440 maximizada: 8 px afuera de cada lado y 1 mas abajo por la barra oculta.
        let b = bands((2576, 1456), (8, 8, 2568, 1447));
        assert_eq!(b, [(0, 0, 2576, 8), (0, 1447, 2576, 9), (0, 8, 8, 1439), (2568, 8, 8, 1439)]);
    }
}
