//! Modo pistas (plan S1, como Quick Select de WezTerm o el kitten hints de Kitty): etiquetas encima
//! de URLs, rutas, IPs y hashes; tipear la etiqueta copia o abre. overlay.rs las dibuja.
//!
//! Dueño: paquete C. Por ahora el modo no existe: `ViewState::hints` queda siempre en `None`.

/// El modo pistas de una pestaña mientras esta abierto (las etiquetas y lo que se lleva tipeado).
#[derive(Clone, Debug, Default)]
pub struct Hints {}
