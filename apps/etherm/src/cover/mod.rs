//! El cover: lo que se dibuja arriba de una pestaña nueva antes de que arranque la shell.
//!
//! - `athanor.rs`: el de athanor (el grabado, el reloj, la carta del dia), igual al script.
//! - `live.rs`: imagenes vivas (video, GIF, animaciones) que siguen moviendose en la grilla.
//! - `style.rs`: de una imagen a un cuadro con estilo (pixeles, braille, ASCII, dithering, efectos).
//! - `media.rs`: imagenes, GIF y video (WIC y Media Foundation); `gen.rs`: animaciones generadas.
//! - `design.rs`: un cover hecho con archivos (`designs/<nombre>/design.json` y sus shaders);
//!   `anim.rs`: sus imagenes (pasadas con transicion y shaders); `overlay.rs`: sus shaders sobre toda
//!   la terminal; `fx.rs`: lo que los shaders tienen a mano; `shader_cache.rs`: lo ya compilado;
//!   `place.rs`: donde quedo el cover, para los overlays; `warm.rs`: compilar todos de fondo;
//!   `people.rs`: quienes estan conectados; `check.rs`: `--check-design`.
//! - `preview.rs`: la vista previa de settings, con la imagen que sigue andando al cambiar el estilo.
//! - `info.rs`: los datos de las lineas tipo fastfetch; `fetch.rs`: presets, armado y `start`.

mod anim;
mod athanor;
mod audio;
pub mod check;
pub mod design;
pub mod fx;
pub mod overlay;
pub mod fetch;
pub mod live;
pub mod media;
pub mod people;
pub mod place;
pub mod preview;
mod shader_cache;
pub mod gen;
pub mod info;
pub mod style;
pub mod warm;

pub use athanor::*;
pub use fetch::start;
