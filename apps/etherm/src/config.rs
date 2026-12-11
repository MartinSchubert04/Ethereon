//! Estilo de Etherm. Depende del tema de athanor del usuario (`~/.config/athanor/theme`, el que
//! `theme` aplica a Windows Terminal y WezTerm):
//!
//! - athanor: la terminal de Ethereon con su tema neovim (`[data-theme="neovim"]` en
//!   `apps/desktop/src/styles/themes.css` y las opciones de xterm de `TermPane.svelte`): sus colores
//!   y sus 16 ANSI, JetBrains Mono de 14 px CSS con Symbols Nerd Font Mono para los iconos (las dos
//!   adentro del exe), con suavizado, celdas medidas como xterm.js en el navegador, bloques y lineas
//!   de caja dibujados a mano y cursor de bloque. La paleta de athanor (`palettes.json`) sigue
//!   mandando en lo que la shell pinta en truecolor (el splash, oh-my-posh, PSReadLine).
//! - athanor con `ETHERM_STYLE=athanor`: el estilo de antes, como el PowerShell de Windows
//!   Terminal: paleta de `palettes.json`, PxPlus IBM VGA 8x16 con Hack Nerd Font Mono, sin
//!   suavizado.
//! - illusi0n (o sin esos archivos): Dark+ con Hack Nerd Font Mono, como Windows Terminal en ese caso.
//!
//! `stamp` devuelve la fecha de los archivos que cambia `theme`: la ventana la mira cada tanto y,
//! si cambio, vuelve a cargar el estilo (igual que Windows Terminal recarga su settings.json).

use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, PartialEq)]
pub struct Palette {
    pub bg: u32,
    pub fg: u32,
    pub cursor: u32,
    pub selection: u32,
    /// Para textos secundarios de Etherm (la barra de busqueda, el panel de rendimiento).
    pub dim: u32,
    pub accent: u32,
    pub ansi: [u32; 16],
    pub light: bool,
}

impl Palette {
    /// Las marcas de prompt (OSC 133) junto al margen y en la barra de desplazamiento: sin
    /// resultado en el gris de los textos secundarios, bien en el verde y mal en el rojo de la
    /// paleta (como las de VS Code y Windows Terminal).
    pub fn mark(&self, m: crate::emu::Mark) -> u32 {
        match m {
            crate::emu::Mark::Prompt => self.dim,
            crate::emu::Mark::Ok => self.ansi[2],
            crate::emu::Mark::Err => self.ansi[1],
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Style {
    pub palette: Palette,
    /// La primera es la principal (define el tamano de celda); el resto, de respaldo en orden.
    pub fonts: Vec<String>,
    pub size_pt: f32,
    /// Sin suavizado: la fuente de pixeles de athanor se ve nitida solo asi.
    pub aliased: bool,
    /// Como xterm.js en Ethereon: la celda se mide como la mide el navegador (ver
    /// `render::make_fonts`) y los bloques y las lineas de caja se dibujan a mano, pixel exacto
    /// (`glyphs.rs`), en vez de salir de la fuente.
    pub xterm: bool,
    pub cols: u16,
    pub rows: u16,
}

fn hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok().map(|v| v & 0xFF_FFFF)
}

fn athanor_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".config").join("athanor"))
}

fn read_first_line(p: PathBuf) -> Option<String> {
    let s = std::fs::read_to_string(p).ok()?;
    let l = s.lines().next()?.trim().to_string();
    (!l.is_empty()).then_some(l)
}

/// Fecha de los archivos que cambia `theme` (tema, paleta y paletas).
pub fn stamp() -> Vec<Option<SystemTime>> {
    let Some(dir) = athanor_dir() else { return vec![] };
    ["theme", "palette", "palettes.json"]
        .iter()
        .map(|f| std::fs::metadata(dir.join(f)).and_then(|m| m.modified()).ok())
        .collect()
}

pub fn load() -> Style {
    let Some(dir) = athanor_dir() else { return dark_plus() };
    let theme = read_first_line(dir.join("theme")).unwrap_or_else(|| "athanor".into());
    if theme != "athanor" {
        return dark_plus();
    }
    // La misma regla de siempre (tema athanor con su paleta legible); el estilo que se usa es el
    // de Ethereon salvo que se pida el de antes.
    match athanor(&dir) {
        Some(old) if std::env::var("ETHERM_STYLE").is_ok_and(|v| v.eq_ignore_ascii_case("athanor")) => old,
        Some(_) => neovim(),
        None => dark_plus(),
    }
}

/// La terminal de Ethereon con el tema neovim (la captura de referencia).
fn neovim() -> Style {
    Style {
        palette: Palette {
            bg: 0x0C0C0C,
            fg: 0xD4D4D4,
            cursor: 0xD0D0D0,
            // `--term-selection` es rgba(208, 208, 208, 0.18) encima del fondo; la vista mezcla la
            // seleccion al 55 % (view.rs), asi que este gris da ese mismo color sobre #0c0c0c.
            selection: 0x4C4C4C,
            // --text-3 y --accent del tema.
            dim: 0x626262,
            accent: 0xD0D0D0,
            ansi: [
                0x1B1B1B, 0xD77C79, 0x98C379, 0xD9BC6E, 0x7AA2C8, 0xA77FDC, 0x5FB3C6, 0xC8C8C8, 0x5A5A5A, 0xE8908C,
                0xB5D394, 0xEBCF86, 0x94B8DC, 0xC09BF0, 0x7EC9D8, 0xF0F0F0,
            ],
            light: false,
        },
        // termFont() de Ethereon: la del tema, los iconos y los respaldos del tema. Su "Cascadia
        // Mono" es el subconjunto latin de @fontsource (tapa la instalada y nunca se llega a usar):
        // sin ella, lo que no esta en JetBrains Mono cae en Consolas y despues en el respaldo de
        // Windows, como alla.
        fonts: vec!["JetBrains Mono".into(), "Symbols Nerd Font Mono".into(), "Consolas".into()],
        // --term-font-size: 14px (14 px CSS = 10.5 pt).
        size_pt: 10.5,
        aliased: false,
        xterm: true,
        // La grilla de la captura (ventana de 1919x1140 a 120 ppp: 185x44 celdas de 10x23).
        cols: 185,
        rows: 44,
    }
}

fn athanor(dir: &std::path::Path) -> Option<Style> {
    let name = read_first_line(dir.join("palette")).unwrap_or_else(|| "srcery".into());
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("palettes.json")).ok()?).ok()?;
    let p = all.get(&name).or_else(|| all.get("srcery"))?;
    let color = |k: &str| p.get(k).and_then(|v| v.as_str()).and_then(hex);
    let list = p.get("ansi")?.as_array()?;
    let mut ansi = [0u32; 16];
    for (i, c) in list.iter().take(16).enumerate() {
        ansi[i] = c.as_str().and_then(hex)?;
    }
    let palette = Palette {
        bg: color("bg")?,
        fg: color("fg")?,
        // Como `theme` en Windows Terminal: cursor en el color activo y seleccion en el atenuado.
        cursor: color("active")?,
        selection: color("dim")?,
        dim: color("dim")?,
        accent: color("active")?,
        ansi,
        light: p.get("light").and_then(|v| v.as_bool()).unwrap_or(false),
    };
    Some(Style {
        palette,
        fonts: vec!["PxPlus IBM VGA 8x16".into(), "Hack Nerd Font Mono".into()],
        size_pt: 12.0,
        aliased: true,
        xterm: false,
        cols: 164,
        rows: 46,
    })
}

fn dark_plus() -> Style {
    Style {
        palette: Palette {
            bg: 0x1E1E1E,
            fg: 0xCCCCCC,
            cursor: 0x808080,
            selection: 0x3A3D41,
            dim: 0x808080,
            accent: 0x3B8EEA,
            ansi: [
                0x000000, 0xCD3131, 0x0DBC79, 0xE5E510, 0x2472C8, 0xBC3FBC, 0x11A8CD, 0xE5E5E5, 0x666666, 0xF14C4C,
                0x23D18B, 0xF5F543, 0x3B8EEA, 0xD670D6, 0x29B8DB, 0xE5E5E5,
            ],
            light: false,
        },
        fonts: vec!["Hack Nerd Font Mono".into(), "Cascadia Mono".into(), "Consolas".into()],
        size_pt: 12.0,
        aliased: false,
        xterm: false,
        cols: 130,
        rows: 39,
    }
}
