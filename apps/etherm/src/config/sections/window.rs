//! Lo de la aplicacion y sus ventanas que no es apariencia: `[keys]`, `[hotkey]`, `[startup]`,
//! `[profiles]` (la tabla `[window]`, tamaño y panel, esta en appearance.rs).
//!
//! Dueño: paquete A2 (docs/ETHERM-SETTINGS-PLAN.md §8.2). Vacio a proposito: cada opcion se agrega
//! aca con su comportamiento (ver "A1 handoff" en el plan). `[profile.<nombre>]` (una tabla en la
//! raiz) va con `as ""`.

#[allow(unused_imports)]
use crate::config::schema::{choice, settings, Auto, Value};

settings! {
    /// [keys]: atajos, solo los que cambian (ver keys.rs).
    pub struct Keys in keys, section Keys {
    }

    /// [hotkey]
    pub struct Hotkey in hotkey, section StartupHotkey {
    }

    /// [startup]
    pub struct Startup in startup, section StartupHotkey {
    }

    /// [profiles]
    pub struct Profiles in profiles, section Profiles {
    }
}
