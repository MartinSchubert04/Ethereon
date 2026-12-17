//! El splash: lo que se dibuja arriba de una pestaña nueva antes de que arranque la shell.
//!
//! - `athanor.rs`: el de athanor (el grabado, el reloj, la carta del dia), igual al script.
//! - `live.rs`: imagenes vivas (video, GIF, animaciones) que siguen moviendose en la grilla.
//! - `style.rs`: de una imagen a un cuadro con estilo (pixeles, braille, ASCII, dithering, efectos).
//! - `media.rs`: imagenes, GIF y video (WIC y Media Foundation); `gen.rs`: animaciones generadas.
//! - `info.rs`: los datos de las lineas tipo fastfetch; `fetch.rs`: presets, armado y `start`.

mod athanor;
pub mod fetch;
pub mod live;
pub mod media;
pub mod gen;
pub mod info;
pub mod style;

pub use athanor::*;
pub use fetch::start;
