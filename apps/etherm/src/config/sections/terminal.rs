//! La salida y lo que se hace con ella: `[terminal]`, `[selection]`, `[paste]`, `[highlight]`
//! (con `[highlight.groups]` y `[highlight.tones]`), `[links]`, `[hints]`, `[search]`.
//!
//! Dueño: paquete C (docs/ETHERM-SETTINGS-PLAN.md §8.2). Vacio a proposito: cada opcion se agrega
//! aca con su comportamiento (ver "A1 handoff" en el plan).

#[allow(unused_imports)]
use crate::config::schema::{choice, settings, Auto, Value};

settings! {
    /// [terminal]
    pub struct Terminal in terminal, section Advanced {
    }

    /// [selection]
    pub struct Selection in selection, section SelectionPaste {
    }

    /// [paste]
    pub struct Paste in paste, section SelectionPaste {
    }

    /// [highlight]
    pub struct Highlight in highlight, section Highlighting {
    }

    /// [highlight.groups]
    pub struct HighlightGroups in highlight_groups as "highlight.groups", section Highlighting {
    }

    /// [highlight.tones]
    pub struct HighlightTones in highlight_tones as "highlight.tones", section Highlighting {
    }

    /// [links]
    pub struct Links in links, section LinksHints {
    }

    /// [hints]
    pub struct Hints in hints, section LinksHints {
    }

    /// [search]
    pub struct Search in search, section Advanced {
    }
}
