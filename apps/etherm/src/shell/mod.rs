//! Lo que Etherm le deja a la shell: las opciones de PSReadLine y el prompt (`[psreadline]`,
//! `[prompt]`), en `~/.config/etherm/shell/` para el bloque del perfil (plan §5).
//!
//! Dueño: paquete D. Por ahora no hay opciones de shell: no se escribe nada y ninguna pestaña
//! recibe nada (la sesion es exactamente la de siempre).

use crate::config::Config;
use crate::session::Session;

/// Escribe `shell/etherm.ps1` (y `etherm.omp.json`) para `cfg`. La llama `App::apply` cuando cambia
/// una opcion con `apply SHELL`.
pub fn write(_cfg: &Config) -> std::io::Result<()> {
    Ok(())
}

/// Le pide a la pestaña que vuelva a leer lo que escribio `write` (la tecla de recarga si esta en
/// un prompt ocioso, si no en el proximo).
pub fn reapply(_tab: &Session) {}
