//! Esquemas de colores: los que vienen adentro (sin archivo ni parseo al arrancar), las paletas de
//! athanor (leidas en vivo de `~/.config/athanor/palettes.json`, como siempre) y los del usuario
//! (`schemes/<id>.toml` en la carpeta de la config, solo si se piden).
//!
//! Ids: `etherm-modern` (el de fabrica), `ethereon-neovim` (la terminal de Ethereon con su tema
//! neovim), `dark-plus`, los 51 de Ethereon (`schemes_gen.rs`, generado por `scripts/gen-schemes.py` desde
//! `apps/ethereon/scripts/termschemes.json`), `athanor:<paleta>` y el nombre de un archivo de
//! `schemes/`.
//!
//! Colores en las opciones (`ColorRef`): `#rrggbb`, `#rrggbbaa` o una referencia al esquema
//! (`fg`, `bg`, `cursor`, `selection`, `dim`, `accent`, `ansi:0`...`ansi:15`), asi los resaltados y
//! las insignias siguen al esquema cuando cambia.

use std::path::Path;

use super::schema::{Field, Value};
use super::schemes_gen::{ATHANOR, TERMSCHEMES};
use super::Palette;

/// Un esquema compilado adentro. `selection` ya en la convencion de `Palette` (se mezcla al 55 %).
#[allow(dead_code)]
pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    pub light: bool,
    pub bg: u32,
    pub fg: u32,
    pub cursor: u32,
    pub selection: u32,
    pub dim: u32,
    pub accent: u32,
    pub ansi: [u32; 16],
}

impl Builtin {
    pub fn palette(&self) -> Palette {
        Palette { bg: self.bg, fg: self.fg, cursor: self.cursor, selection: self.selection, dim: self.dim, accent: self.accent, ansi: self.ansi, light: self.light }
    }
}

/// El de fabrica (preset `modern`): gris casi negro apenas frio, texto claro y los 16 ANSI en tonos
/// parejos. Todo lo que se lee (tambien el gris del ANSI 8, el de las predicciones de PSReadLine)
/// pasa 4.5:1 contra el fondo.
pub static ETHERM_MODERN: Builtin = Builtin {
    id: "etherm-modern",
    name: "Etherm Modern",
    light: false,
    bg: 0x101114,
    fg: 0xE4E4E7,
    cursor: 0xE4E4E7,
    // Mezclado al 55 % (view.rs) da #2c3038.
    selection: 0x434955,
    dim: 0x7D818A,
    accent: 0x6FB1F0,
    ansi: [0x24262C, 0xF2757E, 0x7FD198, 0xE8C070, 0x6FB1F0, 0xC79BF2, 0x62C9CF, 0xC9CCD3, 0x7D818A, 0xFF9198, 0x9BE3B0, 0xF5D58C, 0x93C8FA, 0xDAB6FA, 0x86DEE2, 0xF7F7F8],
};

/// La terminal de Ethereon con el tema neovim (la captura de referencia).
pub static ETHEREON_NEOVIM: Builtin = Builtin {
    id: "ethereon-neovim",
    name: "Ethereon Neovim",
    light: false,
    bg: 0x0C0C0C,
    fg: 0xD4D4D4,
    cursor: 0xD0D0D0,
    // `--term-selection` es rgba(208, 208, 208, 0.18) encima del fondo; la vista mezcla la
    // seleccion al 55 % (view.rs), asi que este gris da ese mismo color sobre #0c0c0c.
    selection: 0x4C4C4C,
    // --text-3 y --accent del tema.
    dim: 0x626262,
    accent: 0xD0D0D0,
    ansi: [0x1B1B1B, 0xD77C79, 0x98C379, 0xD9BC6E, 0x7AA2C8, 0xA77FDC, 0x5FB3C6, 0xC8C8C8, 0x5A5A5A, 0xE8908C, 0xB5D394, 0xEBCF86, 0x94B8DC, 0xC09BF0, 0x7EC9D8, 0xF0F0F0],
};

/// Dark+ (el tema illusi0n o sin athanor), como Windows Terminal.
pub static DARK_PLUS: Builtin = Builtin {
    id: "dark-plus",
    name: "Dark+",
    light: false,
    bg: 0x1E1E1E,
    fg: 0xCCCCCC,
    cursor: 0x808080,
    selection: 0x3A3D41,
    dim: 0x808080,
    accent: 0x3B8EEA,
    ansi: [0x000000, 0xCD3131, 0x0DBC79, 0xE5E510, 0x2472C8, 0xBC3FBC, 0x11A8CD, 0xE5E5E5, 0x666666, 0xF14C4C, 0x23D18B, 0xF5F543, 0x3B8EEA, 0xD670D6, 0x29B8DB, 0xE5E5E5],
};

/// Los que vienen adentro, sin las paletas de athanor: los de Etherm y los de Ethereon.
#[allow(dead_code)]
pub fn builtins() -> impl Iterator<Item = &'static Builtin> {
    [&ETHERM_MODERN, &ETHEREON_NEOVIM, &DARK_PLUS].into_iter().chain(TERMSCHEMES.iter())
}

/// Todos los esquemas que se pueden elegir: id, nombre y colores. Los de adentro, las paletas de
/// athanor (en vivo si esta `palettes.json`) y, con `config_dir`, los archivos de `schemes/`.
pub fn catalog(config_dir: Option<&Path>) -> Vec<(String, String, Palette)> {
    let mut out: Vec<(String, String, Palette)> = builtins().map(|b| (b.id.to_string(), b.name.to_string(), b.palette())).collect();
    let athanor = std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join(".config").join("athanor"));
    for b in ATHANOR.iter() {
        let live = athanor.as_deref().and_then(|d| find(b.id, Some(d), None).ok());
        out.push((b.id.to_string(), format!("athanor {}", b.name), live.unwrap_or_else(|| b.palette())));
    }
    if let Some(dir) = config_dir {
        let mut files: Vec<_> = std::fs::read_dir(dir.join("schemes")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect();
        files.sort();
        for f in files {
            let Some(id) = f.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            let Ok(p) = parse_user(&text) else { continue };
            let name = text.parse::<toml::Table>().ok().and_then(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string)).unwrap_or_else(|| id.clone());
            out.push((id, name, p));
        }
    }
    out
}

pub fn hex(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    if !matches!(h.len(), 6 | 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        // Los de athanor siempre son #rrggbb; el parseo laxo de siempre para ellos.
        return u32::from_str_radix(h, 16).ok().map(|v| v & 0xFF_FFFF);
    }
    u32::from_str_radix(&h[..6], 16).ok()
}

/// Seleccion translucida (`#rrggbbaa` encima del fondo, como en Ethereon) a la de `Palette`, que
/// se mezcla al 55 %: el color que da lo mismo sobre el fondo.
pub fn selection_from(bg: u32, s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    let c = hex(s)?;
    let a = if h.len() == 8 { u8::from_str_radix(&h[6..8], 16).ok()? as f32 / 255.0 } else { 1.0 };
    let mut out = 0;
    for sh in [16, 8, 0] {
        let (b, v) = (((bg >> sh) & 255) as f32, ((c >> sh) & 255) as f32);
        let want = b + (v - b) * a;
        out |= ((b + (want - b) / 0.55).round().clamp(0.0, 255.0) as u32) << sh;
    }
    Some(out)
}

pub(crate) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let x = ((a >> s) & 255) as f32;
        let y = ((b >> s) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Una paleta de athanor de `palettes.json` (la de `palette`, o srcery si no esta), como la usa
/// `theme` en Windows Terminal: cursor en el color activo y seleccion en el atenuado. `None` si el
/// archivo no esta o le falta algo (como siempre: entonces se usa Dark+).
pub fn athanor_palette(dir: &Path, name: Option<&str>) -> Option<Palette> {
    let name = match name {
        Some(n) => n.to_string(),
        None => read_first_line(&dir.join("palette")).unwrap_or_else(|| "srcery".into()),
    };
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("palettes.json")).ok()?).ok()?;
    let p = all.get(&name).or_else(|| all.get("srcery"))?;
    let color = |k: &str| p.get(k).and_then(|v| v.as_str()).and_then(hex);
    let list = p.get("ansi")?.as_array()?;
    let mut ansi = [0u32; 16];
    for (i, c) in list.iter().take(16).enumerate() {
        ansi[i] = c.as_str().and_then(hex)?;
    }
    Some(Palette {
        bg: color("bg")?,
        fg: color("fg")?,
        cursor: color("active")?,
        selection: color("dim")?,
        dim: color("dim")?,
        accent: color("active")?,
        ansi,
        light: p.get("light").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

pub fn read_first_line(p: &Path) -> Option<String> {
    let s = std::fs::read_to_string(p).ok()?;
    let l = s.lines().next()?.trim().to_string();
    (!l.is_empty()).then_some(l)
}

/// Un esquema del usuario (`schemes/<id>.toml`, ver el plan §3.2): `background`, `foreground` y
/// `ansi` (16) obligatorios; el resto sale de esos.
pub fn parse_user(text: &str) -> Result<Palette, String> {
    let t: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    let get = |k: &str| -> Result<Option<u32>, String> {
        match t.get(k) {
            None => Ok(None),
            Some(toml::Value::String(s)) if s.is_empty() => Ok(None),
            Some(toml::Value::String(s)) => hex(s).map(Some).ok_or_else(|| format!("{k}: \"{s}\" is not a #rrggbb color")),
            Some(_) => Err(format!("{k}: expected a \"#rrggbb\" string")),
        }
    };
    let bg = get("background")?.ok_or("missing background")?;
    let fg = get("foreground")?.ok_or("missing foreground")?;
    let list = t.get("ansi").and_then(|v| v.as_array()).ok_or("missing ansi (16 colors)")?;
    if list.len() != 16 {
        return Err(format!("ansi has {} colors, needs 16", list.len()));
    }
    let mut ansi = [0u32; 16];
    for (i, c) in list.iter().enumerate() {
        ansi[i] = c.as_str().and_then(hex).ok_or_else(|| format!("ansi[{i}] is not a #rrggbb color"))?;
    }
    let selection = match t.get("selection").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        Some(s) => selection_from(bg, s).ok_or_else(|| format!("selection: \"{s}\" is not a color"))?,
        None => mix(bg, fg, 0.25),
    };
    Ok(Palette {
        bg,
        fg,
        cursor: get("cursor")?.unwrap_or(fg),
        selection,
        dim: get("dim")?.unwrap_or_else(|| mix(bg, fg, 0.43)),
        accent: get("accent")?.unwrap_or_else(|| mix(bg, fg, 0.98)),
        ansi,
        light: t.get("light").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

/// La paleta del esquema `id`. `athanor` y `user`: las carpetas de athanor y de la config.
/// `Err` con el problema si no existe o esta mal.
pub fn find(id: &str, athanor: Option<&Path>, user: Option<&Path>) -> Result<Palette, String> {
    if let Some(b) = builtins().find(|b| b.id == id) {
        return Ok(b.palette());
    }
    if let Some(name) = id.strip_prefix("athanor:") {
        let live = athanor.and_then(|d| {
            // La de `palettes.json` con ese nombre, sin caer en srcery si no esta.
            let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("palettes.json")).ok()?).ok()?;
            all.get(name)?;
            athanor_palette(d, Some(name))
        });
        return live.or_else(|| ATHANOR.iter().find(|b| b.id == id).map(Builtin::palette)).ok_or_else(|| format!("unknown athanor palette \"{name}\""));
    }
    let file = user.map(|d| scheme_path(d, id));
    match file.as_ref().map(std::fs::read_to_string) {
        Some(Ok(text)) => parse_user(&text).map_err(|e| format!("schemes\\{id}.toml: {e}")),
        _ => Err(format!("unknown color scheme \"{id}\"")),
    }
}

pub fn scheme_path(config_dir: &Path, id: &str) -> std::path::PathBuf {
    config_dir.join("schemes").join(format!("{id}.toml"))
}

/// Un color de una opcion: propio o una referencia al esquema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ColorRef {
    Fg,
    Bg,
    Cursor,
    Selection,
    Dim,
    Accent,
    Ansi(u8),
    /// RGB.
    Rgb(u32),
    /// RGB y alfa (`#rrggbbaa`).
    Rgba(u32, u8),
}

#[allow(dead_code)]
impl ColorRef {
    pub fn parse(s: &str) -> Option<ColorRef> {
        let s = s.trim();
        Some(match s {
            "fg" => ColorRef::Fg,
            "bg" => ColorRef::Bg,
            "cursor" => ColorRef::Cursor,
            "selection" => ColorRef::Selection,
            "dim" => ColorRef::Dim,
            "accent" => ColorRef::Accent,
            _ => {
                if let Some(n) = s.strip_prefix("ansi:") {
                    let n: u8 = n.parse().ok().filter(|n| *n < 16)?;
                    return Some(ColorRef::Ansi(n));
                }
                let h = s.strip_prefix('#')?;
                if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                match h.len() {
                    6 => ColorRef::Rgb(u32::from_str_radix(h, 16).ok()?),
                    8 => ColorRef::Rgba(u32::from_str_radix(&h[..6], 16).ok()?, u8::from_str_radix(&h[6..], 16).ok()?),
                    _ => return None,
                }
            }
        })
    }

    pub fn to_text(self) -> String {
        match self {
            ColorRef::Fg => "fg".into(),
            ColorRef::Bg => "bg".into(),
            ColorRef::Cursor => "cursor".into(),
            ColorRef::Selection => "selection".into(),
            ColorRef::Dim => "dim".into(),
            ColorRef::Accent => "accent".into(),
            ColorRef::Ansi(n) => format!("ansi:{n}"),
            ColorRef::Rgb(c) => format!("#{c:06x}"),
            ColorRef::Rgba(c, a) => format!("#{c:06x}{a:02x}"),
        }
    }

    /// Alfa (255 salvo `#rrggbbaa`).
    pub fn alpha(self) -> u8 {
        match self {
            ColorRef::Rgba(_, a) => a,
            _ => 255,
        }
    }
}

/// RGB del color con la paleta de ahora (sin alfa: ver `ColorRef::alpha`).
#[allow(dead_code)]
pub fn resolve_color(c: &ColorRef, pal: &Palette) -> u32 {
    match *c {
        ColorRef::Fg => pal.fg,
        ColorRef::Bg => pal.bg,
        ColorRef::Cursor => pal.cursor,
        ColorRef::Selection => pal.selection,
        ColorRef::Dim => pal.dim,
        ColorRef::Accent => pal.accent,
        ColorRef::Ansi(n) => pal.ansi[n as usize & 15],
        ColorRef::Rgb(c) | ColorRef::Rgba(c, _) => c,
    }
}

impl Field for ColorRef {
    fn to_value(&self) -> Value {
        Value::Str(self.to_text())
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        v.as_str().and_then(ColorRef::parse).ok_or_else(|| "expected \"#rrggbb\", \"#rrggbbaa\", fg, bg, cursor, selection, dim, accent or ansi:0..15".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// El esquema de fabrica se lee: 4.5:1 (WCAG AA) en el texto y en cada ANSI menos el negro.
    #[test]
    fn modern_is_readable() {
        let lum = |c: u32| {
            let f = |v: u32| {
                let v = (v & 255) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c >> 16) + 0.7152 * f(c >> 8) + 0.0722 * f(c)
        };
        let p = ETHERM_MODERN.palette();
        for c in p.ansi[1..].iter().chain([&p.fg, &p.cursor, &p.dim, &p.accent]) {
            let k = (lum(*c) + 0.05) / (lum(p.bg) + 0.05);
            assert!(k >= 4.5, "{c:06X}: {k:.2}");
        }
    }

    #[test]
    fn ids_are_unique_and_found() {
        let mut seen = std::collections::HashSet::new();
        for b in builtins() {
            assert!(seen.insert(b.id), "repetido: {}", b.id);
            assert_eq!(find(b.id, None, None).unwrap(), b.palette());
        }
        assert!(seen.len() >= 53);
        assert!(find("nope", None, None).is_err());
    }

    #[test]
    fn color_refs() {
        for s in ["fg", "bg", "cursor", "selection", "dim", "accent", "ansi:0", "ansi:15", "#a0b1c2", "#a0b1c280"] {
            assert_eq!(ColorRef::parse(s).unwrap().to_text(), s);
        }
        for s in ["ansi:16", "#12345", "red", "#zzzzzz"] {
            assert!(ColorRef::parse(s).is_none(), "{s}");
        }
        let p = ETHEREON_NEOVIM.palette();
        assert_eq!(resolve_color(&ColorRef::Ansi(2), &p), 0x98C379);
        assert_eq!(resolve_color(&ColorRef::Dim, &p), 0x626262);
    }

    /// La seleccion de neovim (rgba(208,208,208,0.18) sobre #0c0c0c) da el gris de siempre.
    #[test]
    fn selection_matches_neovim() {
        assert_eq!(selection_from(0x0C0C0C, "#d0d0d02e"), Some(0x4C4C4C));
    }

    #[test]
    fn user_scheme() {
        let text = r##"
name = "Test"
background = "#1F1F28"
foreground = "#DCD7BA"
ansi = ["#000000", "#111111", "#222222", "#333333", "#444444", "#555555", "#666666", "#777777",
        "#888888", "#999999", "#aaaaaa", "#bbbbbb", "#cccccc", "#dddddd", "#eeeeee", "#ffffff"]
"##;
        let p = parse_user(text).unwrap();
        assert_eq!((p.bg, p.fg, p.cursor, p.ansi[15]), (0x1F1F28, 0xDCD7BA, 0xDCD7BA, 0xFFFFFF));
        assert!(parse_user("background = \"#000000\"").is_err());
    }
}
