//! Estilo de Etherm. Sale de la config de athanor del usuario (`~/.config/athanor`), la misma que
//! `theme` aplica a Windows Terminal y WezTerm, asi Etherm se ve igual que su PowerShell: paleta de
//! `palettes.json`, fuente PxPlus IBM VGA 8x16 con Hack Nerd Font Mono para los iconos, sin
//! suavizado, cursor de bloque y 8 px de margen. Con el tema illusi0n (o sin esos archivos) usa
//! Dark+ con Hack Nerd Font Mono, como Windows Terminal en ese caso.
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

#[derive(Clone, PartialEq)]
pub struct Style {
    pub palette: Palette,
    /// La primera es la principal (define el tamano de celda); el resto, de respaldo en orden.
    pub fonts: Vec<String>,
    pub size_pt: f32,
    /// Sin suavizado: la fuente de pixeles de athanor se ve nitida solo asi.
    pub aliased: bool,
    /// Margen alrededor de la grilla, en pixeles a 96 ppp.
    pub padding: f32,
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
    athanor().unwrap_or_else(dark_plus)
}

fn athanor() -> Option<Style> {
    let dir = athanor_dir()?;
    let theme = read_first_line(dir.join("theme")).unwrap_or_else(|| "athanor".into());
    if theme != "athanor" {
        return None;
    }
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
        padding: 8.0,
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
        padding: 8.0,
        cols: 130,
        rows: 39,
    }
}
