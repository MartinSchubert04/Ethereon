//! Donde y de que tamaño quedo la ventana de `etherm --settings` (Settings → Etherm de Ethereon),
//! para abrirla igual la proxima vez en vez de con el tamaño de la grilla inicial.
//!
//! - Un archivo de texto, `%LOCALAPPDATA%\Etherm\settings-window.txt` (o
//!   `<ETHERM_CONFIG_DIR>\settings-window.txt`, que las pruebas nunca tocan el del usuario), aparte
//!   de `etherm.toml`, que es del usuario. No es nada de seguridad.
//! - Se guarda el rectangulo sin maximizar, en pixeles de la pantalla, la escala del monitor en que
//!   estaba y si quedo maximizada: al terminar de mover o de cambiar el tamaño y al cerrar.
//! - Al abrir, el monitor que mas toca ese rectangulo; si no toca ninguno (se desenchufo, cambio la
//!   resolucion), el tamaño de siempre. Con otra escala, el tamaño se pasa a la de ahora; nunca menos
//!   que el minimo ni mas que el area de trabajo, y entero adentro de ella.

use std::path::PathBuf;

/// El archivo, en la carpeta de datos de Etherm.
pub const FILE: &str = "settings-window.txt";
/// El minimo de la ventana, en px CSS: el cajon entero (540) y algo de la muestra a su izquierda.
pub const MIN_W: f32 = 640.0;
pub const MIN_H: f32 = 420.0;

/// Como quedo la ventana.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// Izquierda, arriba, derecha, abajo (pixeles de la pantalla, sin maximizar).
    pub rect: [i32; 4],
    /// La escala del monitor en que estaba (96 = 100 %).
    pub dpi: u32,
    pub max: bool,
}

impl Place {
    /// `x y ancho alto dpi max` en una linea.
    pub fn to_text(self) -> String {
        let [l, t, r, b] = self.rect;
        format!("{l} {t} {} {} {} {}\n", r - l, b - t, self.dpi, u8::from(self.max))
    }

    pub fn parse(text: &str) -> Option<Place> {
        let n: Vec<i64> = text.split_whitespace().map(|s| s.parse().ok()).collect::<Option<_>>()?;
        let [x, y, w, h, dpi, max] = n[..] else { return None };
        let ok = |v: i64| (-100_000..=100_000).contains(&v);
        if !(ok(x) && ok(y) && (1..=100_000).contains(&w) && (1..=100_000).contains(&h) && (48..=960).contains(&dpi)) {
            return None;
        }
        let (x, y, w, h) = (x as i32, y as i32, w as i32, h as i32);
        Some(Place { rect: [x, y, x + w, y + h], dpi: dpi as u32, max: max != 0 })
    }
}

/// El rectangulo para abrir en un monitor de area de trabajo `work` y escala `dpi`: el tamaño pasado
/// a esa escala, entre el minimo y el area, y movido para quedar entero adentro.
pub fn fit(p: &Place, work: [i32; 4], dpi: u32) -> [i32; 4] {
    let k = dpi.max(48) as f32 / p.dpi.max(48) as f32;
    let s = dpi.max(48) as f32 / 96.0;
    let (ww, wh) = ((work[2] - work[0]).max(1), (work[3] - work[1]).max(1));
    let w = (((p.rect[2] - p.rect[0]) as f32 * k).round() as i32).max((MIN_W * s).round() as i32).min(ww);
    let h = (((p.rect[3] - p.rect[1]) as f32 * k).round() as i32).max((MIN_H * s).round() as i32).min(wh);
    let x = p.rect[0].min(work[2] - w).max(work[0]);
    let y = p.rect[1].min(work[3] - h).max(work[1]);
    [x, y, x + w, y + h]
}

fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    match std::env::var_os("ETHERM_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => Some(PathBuf::from(d).join(FILE)),
        None => std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Etherm").join(FILE)),
    }
}

pub fn load() -> Option<Place> {
    Place::parse(&std::fs::read_to_string(path()?).ok()?)
}

fn save(p: &Place) {
    let Some(path) = path() else { return };
    if load().as_ref() == Some(p) {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, p.to_text());
}

/// Donde abrir la ventana: el rectangulo (ya adentro de un monitor) y si va maximizada. `None`: no
/// hay nada guardado o el lugar ya no esta en ninguna pantalla.
pub fn restore() -> Option<([i32; 4], bool)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let p = load()?;
    let r = RECT { left: p.rect[0], top: p.rect[1], right: p.rect[2], bottom: p.rect[3] };
    unsafe {
        let mon = MonitorFromRect(&r, MONITOR_DEFAULTTONULL);
        if mon.is_invalid() {
            return None;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
        let (mut x, mut y) = (96u32, 96u32);
        let dpi = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok() { x } else { p.dpi };
        let w = mi.rcWork;
        Some((fit(&p, [w.left, w.top, w.right, w.bottom], dpi), p.max))
    }
}

/// Anota como esta la ventana ahora (minimizada no cambia nada).
pub fn remember(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, GetWindowRect, IsIconic, IsZoomed, WINDOWPLACEMENT};
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return;
        }
        let max = IsZoomed(hwnd).as_bool();
        let mut r = RECT::default();
        if max {
            // Maximizada: el rectangulo al que vuelve, que Windows da relativo al area de trabajo.
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(hwnd, &mut wp).is_err() {
                return;
            }
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let (dx, dy) = (mi.rcWork.left - mi.rcMonitor.left, mi.rcWork.top - mi.rcMonitor.top);
            let n = wp.rcNormalPosition;
            r = RECT { left: n.left + dx, top: n.top + dy, right: n.right + dx, bottom: n.bottom + dy };
        } else if GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        if r.right - r.left < 1 || r.bottom - r.top < 1 {
            return;
        }
        save(&Place { rect: [r.left, r.top, r.right, r.bottom], dpi: GetDpiForWindow(hwnd).max(96), max });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let p = Place { rect: [-1200, 40, -200, 740], dpi: 144, max: true };
        assert_eq!(Place::parse(&p.to_text()), Some(p));
        assert_eq!(Place::parse("10 20 800 600 96 0"), Some(Place { rect: [10, 20, 810, 620], dpi: 96, max: false }));
    }

    #[test]
    fn bad_text_is_ignored() {
        for t in ["", "1 2 3", "10 20 0 600 96 0", "10 20 800 600 0 0", "a b c d e f", "10 20 800 600 96 0 7"] {
            assert_eq!(Place::parse(t), None, "{t}");
        }
    }

    #[test]
    fn fit_keeps_size_and_place() {
        let p = Place { rect: [100, 80, 1100, 780], dpi: 96, max: false };
        assert_eq!(fit(&p, [0, 0, 1920, 1040], 96), [100, 80, 1100, 780]);
    }

    #[test]
    fn fit_respects_the_minimum() {
        let p = Place { rect: [100, 80, 300, 200], dpi: 96, max: false };
        assert_eq!(fit(&p, [0, 0, 1920, 1040], 96), [100, 80, 740, 500]);
        // Al 150 %, el minimo en pixeles es mas grande.
        let p = Place { rect: [100, 80, 300, 200], dpi: 144, max: false };
        assert_eq!(fit(&p, [0, 0, 2880, 1560], 144), [100, 80, 1060, 710]);
    }

    #[test]
    fn fit_moves_inside_the_work_area() {
        // Medio afuera por la derecha y abajo: entra entera.
        let p = Place { rect: [1500, 900, 2300, 1500], dpi: 96, max: false };
        assert_eq!(fit(&p, [0, 0, 1920, 1040], 96), [1120, 440, 1920, 1040]);
        // Mas grande que la pantalla: se achica a ella.
        let p = Place { rect: [-50, -50, 4000, 3000], dpi: 96, max: false };
        assert_eq!(fit(&p, [0, 0, 1920, 1040], 96), [0, 0, 1920, 1040]);
        // Un monitor a la izquierda (coordenadas negativas).
        let p = Place { rect: [-1800, 100, -1000, 700], dpi: 96, max: false };
        assert_eq!(fit(&p, [-1920, 0, 0, 1040], 96), [-1800, 100, -1000, 700]);
    }

    #[test]
    fn fit_scales_to_the_new_dpi() {
        // Guardada al 100 % y abierta en un monitor al 200 %: el doble de pixeles.
        let p = Place { rect: [100, 100, 900, 700], dpi: 96, max: false };
        assert_eq!(fit(&p, [0, 0, 3840, 2080], 192), [100, 100, 1700, 1300]);
    }
}
