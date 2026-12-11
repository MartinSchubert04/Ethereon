//! Seleccion con el mouse y copiar: clic y arrastre, doble clic (palabra), triple (linea), Shift
//! clic extiende; arrastrar fuera de la grilla desplaza. Copiar deja afuera las celdas de imagen.
//! Clic derecho como Windows Terminal: copia si hay seleccion, si no pega.

use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;

use crate::{emu, mods, os, App};

impl App {
    /// Copia lo seleccionado (y lo deselecciona). `false`: no habia nada.
    pub(crate) fn copy(&mut self) -> bool {
        let text = {
            let mut emu = self.tab().emu.lock().unwrap();
            let t = emu.term.selection_to_string();
            emu.term.selection = None;
            t
        };
        match text {
            Some(t) if !t.is_empty() => {
                // Sin las celdas de imagen (caracteres privados).
                let t: String = t.chars().filter(|c| !(emu::IMAGE_BASE..emu::IMAGE_BASE + 0x10000).contains(&(*c as u32))).collect();
                os::copy(self.hwnd, &t);
                self.render();
                true
            }
            _ => false,
        }
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.tab().emu.lock().unwrap().term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// Boton izquierdo apretado en la celda: cuenta los clics (doble, triple) y empieza la
    /// seleccion, o la extiende con Shift.
    pub(crate) fn select_press(&mut self, col: usize, row: usize, side: Side) {
        let now = Instant::now();
        let dbl = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
        let same = self.mouse.last_click.is_some_and(|t| now - t < dbl) && self.mouse.last_cell == (col, row);
        self.mouse.clicks = if same { self.mouse.clicks % 3 + 1 } else { 1 };
        self.mouse.last_click = Some(now);
        self.mouse.last_cell = (col, row);
        let mut emu = self.tab().emu.lock().unwrap();
        let point = Point::new(Line(row as i32 - emu.term.grid().display_offset() as i32), Column(col));
        if mods().shift && self.mouse.clicks == 1 {
            if let Some(sel) = emu.term.selection.as_mut() {
                sel.update(point, side);
                drop(emu);
                self.render();
                return;
            }
        }
        let ty = match self.mouse.clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        emu.term.selection = Some(Selection::new(ty, point, side));
        drop(emu);
        self.render();
    }

    /// Arrastrando con el boton apretado: la seleccion sigue al mouse (`y` en pixeles de la ventana).
    pub(crate) fn select_drag(&mut self, y: i32, col: usize, row: usize, side: Side) {
        let m = self.metrics();
        let emu_ref = self.tab().emu.clone();
        // Arrastrar fuera de la grilla desplaza.
        if y < self.grid[1] as i32 {
            emu_ref.lock().unwrap().term.scroll_display(Scroll::Delta(1));
        } else if y >= (self.grid[1] + self.rows as u32 * m.cell_h) as i32 {
            emu_ref.lock().unwrap().term.scroll_display(Scroll::Delta(-1));
        }
        let mut emu = emu_ref.lock().unwrap();
        let point = Point::new(Line(row as i32 - emu.term.grid().display_offset() as i32), Column(col));
        if let Some(sel) = emu.term.selection.as_mut() {
            sel.update(point, side);
        }
        drop(emu);
        self.render();
    }

    /// Se solto el boton: una seleccion vacia (un clic sin arrastrar) no queda.
    pub(crate) fn select_release(&mut self) {
        let mut emu = self.tab().emu.lock().unwrap();
        if emu.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            emu.term.selection = None;
        }
        drop(emu);
        self.render();
    }

    /// Clic derecho como en Windows Terminal: copia si hay seleccion, si no pega.
    pub(crate) fn right_click(&mut self) {
        if !(self.has_selection() && self.copy()) {
            self.paste();
        }
    }
}
