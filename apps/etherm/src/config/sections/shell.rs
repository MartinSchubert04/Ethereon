//! Lo que lee la shell: `[prompt]` (oh-my-posh) y `[psreadline]`.
//!
//! Dueño: paquete D (docs/ETHERM-SETTINGS-PLAN.md §8.2). Vacio a proposito: cada opcion se agrega
//! aca con su comportamiento (ver "A1 handoff" en el plan); las que cambian lo que lee la shell
//! llevan `apply SHELL` (ver `crate::shell::reapply`).

#[allow(unused_imports)]
use crate::config::schema::{choice, settings, Auto, Value};

settings! {
    /// [prompt]
    pub struct Prompt in prompt, section Prompt {
    }

    /// [psreadline]
    pub struct PsReadLine in psreadline, section PsReadLine {
    }
}
