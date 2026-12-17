//! Las tablas de `etherm.toml`, un archivo por area (ver
//! docs/etherm-settings.md): agregar una opcion es una entrada en el `settings!` de su
//! archivo, sin tocar nada compartido. Una tabla nueva tambien necesita su campo en `Config`
//! (config/mod.rs).

pub mod appearance;
pub mod shell;
pub mod splash;
pub mod terminal;
pub mod window;

use super::schema::Setting;

/// Todos los archivos de secciones, en el orden de `--print-config`.
static FILES: [&[&[Setting]]; 5] = [appearance::SETTINGS, terminal::SETTINGS, window::SETTINGS, shell::SETTINGS, splash::SETTINGS];

/// Todas las opciones del registro.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    FILES.iter().flat_map(|f| f.iter()).flat_map(|t| t.iter())
}
