//! De que ventana es cada sesion (terminal, explorador de archivos). Al cerrarse la ventana se
//! cierran las suyas: el WebView se destruye sin avisarle a la interfaz, y mandar por el canal de una
//! ventana que ya no esta no da error (Tauri responde Ok), asi que nadie mas se entera.

use std::collections::HashMap;
use std::sync::Mutex;

/// Una ventana, y cuantas con ese nombre se habian cerrado ("main" se cierra y se vuelve a abrir).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    label: String,
    turn: u32,
}

impl Owner {
    pub fn is(&self, label: &str) -> bool {
        self.label == label
    }
}

#[derive(Default)]
pub struct Windows(Mutex<HashMap<String, u32>>);

impl Windows {
    /// La ventana que pide algo. Se toma antes de esperar nada: conectar puede tardar mas de lo que
    /// la persona tarda en cerrarla.
    pub fn owner(&self, label: &str) -> Owner {
        Owner { label: label.into(), turn: self.0.lock().unwrap().get(label).copied().unwrap_or(0) }
    }

    /// Se cerro. Va antes de cerrar las sesiones que ya estan anotadas: una que se anota justo
    /// despues mira `gone` y se cierra sola.
    pub fn close(&self, label: &str) {
        *self.0.lock().unwrap().entry(label.into()).or_default() += 1;
    }

    pub fn gone(&self, o: &Owner) -> bool {
        self.owner(&o.label) != *o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_opened_again_is_another_one() {
        let w = Windows::default();
        let (main, term) = (w.owner("main"), w.owner("term-1"));
        w.close("main");
        assert!(w.gone(&main) && !w.gone(&term));
        assert!(!w.gone(&w.owner("main")));
    }
}
