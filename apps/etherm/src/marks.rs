//! Marcas de prompt (OSC 133, ver emu.rs) en la ventana, como en las terminales modernas:
//!
//! - Una raya fina en el margen izquierdo, a la altura de cada prompt: gris mientras no hay
//!   resultado, verde si el comando termino bien y roja si no (colores de la paleta, ver
//!   `Palette::mark`). Como las decoraciones de VS Code.
//! - Las mismas marcas sobre la barra de desplazamiento mientras se ve, como Windows Terminal.
//! - Ctrl+Arriba / Ctrl+Abajo: al prompt anterior / siguiente (como VS Code). Sin marcas, o en la
//!   pantalla alternativa (vim, htop), la tecla sigue yendo a la shell.
//! - Clic en la raya de un prompt: selecciona la salida de ese comando (Ctrl+C la copia).

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;

use crate::render::Quad;
use crate::App;

/// Ancho de la raya y distancia de su borde derecho a la grilla, en pixeles CSS (el margen
/// izquierdo del panel mide 12).
const TICK_W: f32 = 2.0;
const TICK_GAP: f32 = 5.0;
/// Lo que sobra arriba y abajo de la raya dentro de la fila, en pixeles CSS.
const TICK_INSET: f32 = 3.0;

impl App {
    fn mark_scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// Las rayas del margen (de las filas que se ven) y, con la barra de desplazamiento a la vista,
    /// las marcas sobre ella. Van antes que la barra, que queda encima.
    pub(crate) fn mark_quads(&mut self, show_bar: bool, history: usize) {
        let s = self.mark_scale();
        let m = self.metrics();
        let pal = self.style.palette.clone();
        let mut emu = self.tabs[self.active].emu.lock().unwrap();
        let w = (TICK_W * s).round().max(1.0);
        let x1 = self.grid[0] as f32 - (TICK_GAP * s).round();
        let inset = (TICK_INSET * s).round();
        for &(row, mark) in &emu.visible_marks {
            let y0 = self.grid[1] as f32 + (row as u32 * m.cell_h) as f32;
            let rect = [x1 - w, y0 + inset, x1, y0 + m.cell_h as f32 - inset];
            self.quads.push(Quad { rect, fill: (0xFF << 24) | pal.mark(mark), radius: w / 2.0, ..Default::default() });
        }
        if !show_bar || history == 0 || emu.term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        // Misma cuenta que la barra (main.rs): la grilla entera, historial incluido, en el alto del panel.
        let top0 = self.grid[1] as f32;
        let h = (self.rows as u32 * m.cell_h) as f32;
        let total = (history + self.rows) as f32;
        let bw = (4.0 * s).round();
        let x = self.geom().panel()[2] - s.floor().max(1.0) - bw - 2.0;
        let th = (2.0 * s).round().max(2.0);
        let mut last_y = f32::MIN;
        for &(line, mark) in emu.marks() {
            let y = top0 + (line + history as i32) as f32 / total * h;
            // Con mucho historial muchas caen en el mismo pixel: una sola.
            if y - last_y < th {
                continue;
            }
            last_y = y;
            self.quads.push(Quad { rect: [x - bw / 2.0, y, x + bw * 1.5, y + th], fill: (0xFF << 24) | pal.mark(mark), radius: th / 2.0, ..Default::default() });
        }
    }

    /// Ctrl+Arriba / Ctrl+Abajo: lleva el prompt anterior (o el siguiente) a la primera fila. false
    /// si no hay marcas o es la pantalla alternativa: entonces la tecla va a la shell.
    pub(crate) fn jump_prompt(&mut self, up: bool) -> bool {
        let to = {
            let mut emu = self.tabs[self.active].emu.lock().unwrap();
            if emu.term.mode().contains(TermMode::ALT_SCREEN) {
                return false;
            }
            let top = -(emu.term.grid().display_offset() as i32);
            match target(emu.marks(), top, up) {
                None => return false,
                Some(to) => to,
            }
        };
        self.scroll(to)
    }

    /// Clic en el margen izquierdo, sobre la raya de un prompt: selecciona la salida de su comando.
    /// true si el clic era ahi (aunque el comando no haya escrito nada).
    pub(crate) fn mark_click(&mut self, x: i32, y: i32) -> bool {
        let m = self.metrics();
        let left = self.geom().panel()[0] as i32;
        if x >= self.grid[0] as i32 || x < left || y < self.grid[1] as i32 {
            return false;
        }
        let row = ((y - self.grid[1] as i32) as u32 / m.cell_h) as usize;
        let mut emu = self.tabs[self.active].emu.lock().unwrap();
        if !emu.visible_marks.iter().any(|&(r, _)| r == row) {
            return false;
        }
        let line = row as i32 - emu.term.grid().display_offset() as i32;
        if let Some((a, b)) = emu.output_of(line) {
            let last = emu.term.last_column();
            let mut sel = Selection::new(SelectionType::Lines, Point::new(Line(a), Column(0)), Side::Left);
            sel.update(Point::new(Line(b), last), Side::Right);
            emu.term.selection = Some(sel);
        }
        drop(emu);
        self.render();
        true
    }
}

/// A donde desplazar para ir del historial que empieza en la linea `top` al prompt anterior o
/// siguiente. None si no hay marcas; sin anterior se queda donde esta, sin siguiente va al final.
pub fn target(marks: &[(i32, crate::emu::Mark)], top: i32, up: bool) -> Option<Scroll> {
    if marks.is_empty() {
        return None;
    }
    let found = if up { marks.iter().rev().find(|m| m.0 < top) } else { marks.iter().find(|m| m.0 > top) };
    Some(match found {
        // Delta positivo sube (hacia el historial).
        Some(&(l, _)) => Scroll::Delta(top - l),
        None if up => Scroll::Delta(0),
        None => Scroll::Bottom,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::Mark;

    #[test]
    fn jumps_between_prompts() {
        let marks = [(-40, Mark::Ok), (-12, Mark::Err), (3, Mark::Prompt)];
        // Al final (la primera fila es la 0): Ctrl+Arriba va al de -12, que queda arriba.
        assert!(matches!(target(&marks, 0, true), Some(Scroll::Delta(12))));
        // Desde -12, al de -40; desde -40, nada mas arriba.
        assert!(matches!(target(&marks, -12, true), Some(Scroll::Delta(28))));
        assert!(matches!(target(&marks, -40, true), Some(Scroll::Delta(0))));
        // Ctrl+Abajo desde -40: al de -12; desde -12, al de la linea 3 (pasa el final: queda abajo).
        assert!(matches!(target(&marks, -40, false), Some(Scroll::Delta(-28))));
        assert!(matches!(target(&marks, -12, false), Some(Scroll::Delta(-15))));
        assert!(matches!(target(&marks, 0, false), Some(Scroll::Delta(-3))));
        assert!(matches!(target(&marks, 5, false), Some(Scroll::Bottom)));
        assert!(target(&[], 0, true).is_none());
    }
}
