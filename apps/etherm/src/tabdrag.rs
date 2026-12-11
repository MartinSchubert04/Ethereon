//! Arrastrar una pestaña para cambiarla de lugar, como en Windows Terminal y los navegadores: se
//! apreta sobre la pestaña (eso ya la elige) y, mientras se mueve, pasa al lugar de la pestaña de al
//! lado cuando el mouse cruza la mitad de esa pestaña. La regla de la mitad evita que dos pestañas
//! de anchos distintos se intercambien una y otra vez.

use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};

use crate::App;

/// A que lugar va la pestaña `from` con el mouse en `x`, dadas las pestañas (x0, x1) de la barra.
pub fn target(rects: &[(f32, f32)], from: usize, x: f32) -> usize {
    let mut to = from;
    // Hacia la derecha: cada pestaña cuya mitad quedo a la izquierda del mouse; a la izquierda, igual.
    while to + 1 < rects.len() && x > (rects[to + 1].0 + rects[to + 1].1) / 2.0 {
        to += 1;
    }
    while to > 0 && x < (rects[to - 1].0 + rects[to - 1].1) / 2.0 {
        to -= 1;
    }
    to
}

impl App {
    /// Se apreto sobre la pestaña `i` (ya elegida): empieza a arrastrarla.
    pub(crate) fn tab_drag_start(&mut self, i: usize) {
        if self.tabs.len() < 2 {
            return;
        }
        self.chrome.drag = Some(i);
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    /// El mouse se movio: si se esta arrastrando una pestaña, la cambia de lugar. true si se
    /// esta arrastrando (el movimiento ya se atendio).
    pub(crate) fn tab_drag_move(&mut self, x: i32) -> bool {
        let Some(from) = self.chrome.drag else { return false };
        let rects: Vec<(f32, f32)> = (0..self.tabs.len()).filter_map(|i| self.chrome.tab_rect(i).map(|r| (r[0], r[2]))).collect();
        if rects.len() != self.tabs.len() || from >= rects.len() {
            return true;
        }
        let to = target(&rects, from, x as f32 + 0.5);
        if to != from {
            let t = self.tabs.remove(from);
            self.tabs.insert(to, t);
            self.active = to;
            self.chrome.drag = Some(to);
            self.chrome.hover = None;
            self.render();
        }
        true
    }

    /// Se solto el boton: termina el arrastre. true si habia uno.
    pub(crate) fn tab_drag_end(&mut self) -> bool {
        if self.chrome.drag.take().is_none() {
            return false;
        }
        unsafe {
            let _ = ReleaseCapture();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::target;

    #[test]
    fn moves_past_the_middle_of_the_neighbor() {
        // Tres pestañas: una angosta, una ancha y otra angosta.
        let r = [(0.0, 100.0), (100.0, 300.0), (300.0, 400.0)];
        assert_eq!(target(&r, 0, 150.0), 0);
        assert_eq!(target(&r, 0, 201.0), 1);
        assert_eq!(target(&r, 0, 390.0), 2);
        assert_eq!(target(&r, 2, 360.0), 2);
        assert_eq!(target(&r, 2, 190.0), 1);
        assert_eq!(target(&r, 2, 10.0), 0);
        // Ya cambiada de lugar (la angosta quedo despues de la ancha), el mismo mouse no la devuelve.
        let r2 = [(0.0, 200.0), (200.0, 300.0), (300.0, 400.0)];
        assert_eq!(target(&r2, 1, 201.0), 1);
        // Fuera de la barra, a los extremos.
        assert_eq!(target(&r, 1, -50.0), 0);
        assert_eq!(target(&r, 1, 5000.0), 2);
    }
}
