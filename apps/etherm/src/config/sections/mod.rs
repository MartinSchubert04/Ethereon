//! Las tablas de `etherm.toml`, un archivo por paquete de trabajo (cada uno es dueño del suyo, ver
//! docs/ETHERM-SETTINGS-PLAN.md §8.2): agregar una opcion es una entrada en el `settings!` de su
//! archivo, sin tocar nada compartido. Una tabla nueva tambien necesita su campo en `Config`
//! (config/mod.rs).

pub mod appearance;
pub mod shell;
pub mod terminal;
pub mod window;

use super::schema::Setting;

/// Todos los archivos de secciones, en el orden de `--print-config`.
static FILES: [&[&[Setting]]; 4] = [appearance::SETTINGS, terminal::SETTINGS, window::SETTINGS, shell::SETTINGS];

/// Todas las opciones del registro.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    FILES.iter().flat_map(|f| f.iter()).flat_map(|t| t.iter())
}
