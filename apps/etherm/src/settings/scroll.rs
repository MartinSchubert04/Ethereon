//! El desplazamiento de las listas desplegables de settings. Todas (opciones, esquemas, fuentes,
//! diseños, perfiles, caracteristicas de la fuente, segmentos del prompt) son un `Popup::List` y
//! pasan por aca: abrir, flechas, paginas, rueda, filtro y el alto que entra en la ventana.
//!
//! `scroll` es la primera fila visible, contada en la lista filtrada; `rows`, cuantas se ven. Nunca
//! se pasa de la ultima pagina: sin esto, abrir una lista con la ultima opcion elegida la mostraba
//! arriba y abajo un hueco vacio.

/// Filas que se ven como mucho (menos si la ventana no da).
pub const ROWS: usize = 10;

/// Desde cuantas opciones la lista lleva el campo para filtrar (en las cortas no hace falta).
pub const FILTER_FROM: usize = 8;

/// La lista tiene campo para filtrar.
pub fn has_filter(items: usize) -> bool {
    items >= FILTER_FROM
}

/// `scroll` dentro de la lista: de 0 a la ultima pagina entera.
pub fn clamp(scroll: usize, n: usize, rows: usize) -> usize {
    scroll.min(n.saturating_sub(rows.max(1)))
}

/// Lo minimo que hay que mover `scroll` para que se vea la fila `pos`.
pub fn reveal(scroll: usize, pos: usize, n: usize, rows: usize) -> usize {
    let rows = rows.max(1);
    let s = if pos < scroll {
        pos
    } else if pos >= scroll + rows {
        pos + 1 - rows
    } else {
        scroll
    };
    clamp(s, n, rows)
}

/// Al abrir: la elegida con unas filas arriba (la mitad de la lista), sin pasar del final.
pub fn open(pos: usize, n: usize, rows: usize) -> usize {
    clamp(pos.saturating_sub(rows.max(1).saturating_sub(1) / 2), n, rows)
}

/// La rueda: `notches` muescas (positivo, hacia arriba) de a 3 filas.
pub fn wheel(scroll: usize, notches: i32, n: usize, rows: usize) -> usize {
    let s = scroll as i64 - notches as i64 * 3;
    clamp(s.max(0) as usize, n, rows)
}

/// Cuanto salta Re Pag / Av Pag: una pagina menos una fila, para no perder de vista donde estaba.
pub fn page(rows: usize) -> usize {
    rows.saturating_sub(1).max(1)
}

/// Cuantas filas entran en `room` (px CSS, ya sin el campo ni los margenes): de 1 a `ROWS`, y no
/// mas que las que hay.
pub fn fit(n: usize, room: f32, row_h: f32) -> usize {
    let by_room = if row_h > 0.0 { (room / row_h).floor().max(1.0) as usize } else { ROWS };
    n.clamp(1, ROWS).min(by_room)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_with_last_selected_leaves_no_gap() {
        // 16 diseños, la ultima elegida: se ven las 10 ultimas, no 5 y un hueco.
        assert_eq!(open(15, 16, 10), 6);
        assert_eq!(open(15, 16, 10) + 10, 16);
        // La primera, la del medio y una lista corta.
        assert_eq!(open(0, 16, 10), 0);
        assert_eq!(open(8, 16, 10), 4);
        assert_eq!(open(3, 5, 10), 0);
        assert_eq!(open(0, 0, 10), 0);
    }

    #[test]
    fn clamp_never_passes_the_end() {
        assert_eq!(clamp(11, 16, 10), 6);
        assert_eq!(clamp(3, 5, 10), 0);
        assert_eq!(clamp(4, 16, 10), 4);
        // El filtro achico la lista a 2: vuelve arriba.
        assert_eq!(clamp(6, 2, 10), 0);
        assert_eq!(clamp(6, 0, 10), 0);
    }

    #[test]
    fn reveal_moves_the_least() {
        assert_eq!(reveal(0, 12, 16, 10), 3);
        assert_eq!(reveal(5, 2, 16, 10), 2);
        assert_eq!(reveal(4, 8, 16, 10), 4);
        assert_eq!(reveal(0, 15, 16, 10), 6);
        // La ventana se achico a 3 filas: la elegida sigue a la vista.
        assert_eq!(reveal(6, 15, 16, 3), 13);
        assert_eq!(reveal(13, 15, 16, 3) + 3, 16);
    }

    #[test]
    fn wheel_stays_inside() {
        assert_eq!(wheel(0, 1, 16, 10), 0);
        assert_eq!(wheel(0, -1, 16, 10), 3);
        assert_eq!(wheel(3, -5, 16, 10), 6);
        assert_eq!(wheel(6, 1, 16, 10), 3);
        assert_eq!(wheel(0, -1, 5, 10), 0);
    }

    #[test]
    fn rows_that_fit() {
        assert_eq!(fit(16, 1000.0, 28.0), 10);
        assert_eq!(fit(4, 1000.0, 28.0), 4);
        assert_eq!(fit(16, 100.0, 28.0), 3);
        assert_eq!(fit(16, 10.0, 28.0), 1);
        assert_eq!(fit(0, 1000.0, 28.0), 1);
        assert_eq!(page(10), 9);
        assert_eq!(page(1), 1);
    }
}
