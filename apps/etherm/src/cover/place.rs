//! Donde quedo el cover de la pestaña, para los overlays (docs/etherm-designs.md, "Where the cover is").
//!
//! El cover de un diseño lleva celdas marca en la columna de su izquierda (`{##1a17NN}█` o
//! `{##1b17NN}█`, NN de 1 a 40, una por fila). Antes cada overlay las buscaba en cada cuadro leyendo la
//! pantalla (`locate()`, `scan_marks`); ahora Etherm las lee de la grilla una vez por cambio de la
//! grilla (emu.rs, con la misma clave que `cover_marks_ok`) y le pasa el resultado a todos los shaders
//! (`CoverOn`, `CoverRect`... de common.hlsl). Las marcas siguen en la grilla, invisibles: un diseño
//! hecho para antes las sigue encontrando igual.

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::vte::ansi::{Color, Rgb};

/// El cover en celdas, como lo ve la grilla que se muestra.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// Hay un cover con sus marcas intactas en pantalla (todo lo demas vale solo con esto).
    pub on: bool,
    /// Que juego de marcas se ve: 0 el de 0x1a (`ART_1A`, el cover ancho), 1 el de 0x1b.
    pub layout: u8,
    /// Fila de la pantalla de la marca 1 (0 la de arriba): negativa si subio fuera de la vista.
    pub row: i32,
    /// Cuantas filas con marca tiene el cover (el numero mas grande).
    pub rows: u32,
    /// Columna de las marcas (lo que se corrio para quedar centrado, `cover_shift`).
    pub col: u32,
    /// La columna despues de lo ultimo escrito en las filas del cover (lo cortado al angostar cuenta).
    pub right: u32,
}

/// El juego (0 para 0x1a, 1 para 0x1b) y el numero de una celda marca: su fondo, o la letra si esta
/// escrita (el cover usa `█`). Lo mismo que buscan los shaders en la pantalla.
pub fn mark_of(cell: &Cell) -> Option<(u8, u8)> {
    let mark = |c: Color| match c {
        Color::Spec(Rgb { r, g, b }) if matches!(r, 0x1a | 0x1b) && g == 0x17 && (1..=40).contains(&b) => Some((r - 0x1a, b)),
        _ => None,
    };
    mark(cell.bg).or_else(|| if cell.c != ' ' && cell.c != '\0' { mark(cell.fg) } else { None })
}

/// Hasta que columna llega lo escrito en una fila (0: nada).
pub fn row_right(row: &alacritty_terminal::grid::Row<Cell>, cols: usize) -> u32 {
    (0..cols).rev().find(|&c| {
        let x = &row[Column(c)];
        !((x.c == ' ' || x.c == '\0') && matches!(x.bg, Color::Named(alacritty_terminal::vte::ansi::NamedColor::Background)))
    }).map_or(0, |c| c as u32 + 1)
}

/// El cover que se ve en `g`, con las marcas en la columna `col`. `known`: lo que se anoto al
/// dibujarlo (filas con marca y columna derecha); sin eso (las vistas previas) sale de lo que se ve.
/// Quien llama ya sabe que las marcas valen (`cover_marks_ok`).
pub fn find(g: &Grid<Cell>, col: usize, known: Option<(u32, u32)>) -> Place {
    let (rows, cols, off) = (g.screen_lines() as i32, g.columns(), g.display_offset() as i32);
    if col >= cols {
        return Place::default();
    }
    // La de numero mas grande (y la primera con ese numero), como hacia el shader.
    let mut best: Option<(i32, u8, u8)> = None;
    let mut right = 0;
    for s in 0..rows {
        let row = &g[Line(s - off)];
        let Some((set, n)) = mark_of(&row[Column(col)]) else { continue };
        if best.is_none_or(|b| n > b.2) {
            best = Some((s, set, n));
        }
        if known.is_none() {
            right = right.max(row_right(row, cols));
        }
    }
    let Some((s, layout, n)) = best else { return Place::default() };
    let (tall, right) = known.unwrap_or((n as u32, right));
    Place { on: true, layout, row: s - (n as i32 - 1), rows: tall.max(n as u32), col: col as u32, right: right.max(col as u32 + 1) }
}

/// Lo que ve un shader (los `Cover*` de common.hlsl), en pixeles de la pantalla.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shown {
    /// Izquierda, arriba, derecha, abajo.
    pub rect: [f32; 4],
    pub place: Place,
    /// El overlay es el del diseño del cover (ve `Grid.x` corrido como el cover centrado).
    pub mine: bool,
}

impl Place {
    /// En pixeles: `origin` es la esquina de la grilla y `cell` lo que mide una celda en la pantalla.
    pub fn shown(self, origin: [f32; 2], cell: [f32; 2], mine: bool) -> Shown {
        if !self.on {
            return Shown { mine, ..Default::default() };
        }
        let (x, y) = (origin[0] + self.col as f32 * cell[0], origin[1] + self.row as f32 * cell[1]);
        Shown { rect: [x, y, origin[0] + self.right as f32 * cell[0], y + self.rows as f32 * cell[1]], place: self, mine }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_pixels() {
        let p = Place { on: true, layout: 1, row: -3, rows: 40, col: 5, right: 120 };
        let s = p.shown([8.0, 8.0], [10.0, 20.0], true);
        assert_eq!(s.rect, [58.0, -52.0, 1208.0, 748.0]);
        assert!(s.mine && s.place == p);
        // Sin cover: todo en cero.
        assert_eq!(Place::default().shown([8.0, 8.0], [10.0, 20.0], false), Shown::default());
    }
}
