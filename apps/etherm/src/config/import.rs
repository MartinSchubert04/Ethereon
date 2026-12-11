//! Importar esquemas de colores de otras terminales a `schemes/<id>.toml` (plan §3.2, M3), y los
//! perfiles y esquemas de Windows Terminal de una vez (C9).
//!
//! Cada formato es una funcion pura texto -> esquemas, sin dependencias nuevas:
//!
//! - Windows Terminal: `schemes[]` de su `settings.json` (JSON con comentarios) o un esquema suelto.
//! - iTerm2: `.itermcolors` (un plist XML; los componentes son reales de 0 a 1).
//! - base16 / base24 (YAML): las lineas `baseXX: "hex"`, con el mapeo de base16-shell.
//! - Ghostty: `palette = N=#hex`, `background = ...`.
//! - Alacritty: `[colors.primary]`, `[colors.normal]`, `[colors.bright]` del TOML.
//!
//! `detect` elige por la extension y, si no alcanza, por el contenido.

use std::path::{Path, PathBuf};

use super::schemes::hex;
use super::Value;

/// Un esquema leido de otro formato.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub name: String,
    pub bg: u32,
    pub fg: u32,
    pub cursor: Option<u32>,
    pub cursor_text: Option<u32>,
    pub selection: Option<u32>,
    pub ansi: [u32; 16],
}

fn luma(c: u32) -> f32 {
    (((c >> 16) & 255) as f32 * 0.299 + ((c >> 8) & 255) as f32 * 0.587 + (c & 255) as f32 * 0.114) / 255.0
}

impl Imported {
    pub fn light(&self) -> bool {
        luma(self.bg) > 0.5
    }

    /// El archivo `schemes/<id>.toml` (el formato de schemes.rs).
    pub fn to_toml(&self) -> String {
        let c = |v: u32| format!("\"#{v:06x}\"");
        let mut s = format!("# Imported by Etherm.\nname = {}\nlight = {}\nbackground = {}\nforeground = {}\n", Value::Str(self.name.clone()).to_toml(), self.light(), c(self.bg), c(self.fg));
        if let Some(v) = self.cursor {
            s += &format!("cursor = {}\n", c(v));
        }
        if let Some(v) = self.cursor_text {
            s += &format!("cursor_text = {}\n", c(v));
        }
        if let Some(v) = self.selection {
            s += &format!("selection = {}\n", c(v));
        }
        let list: Vec<String> = self.ansi.iter().map(|v| c(*v)).collect();
        s += &format!("ansi = [{}]\n", list.join(", "));
        s
    }
}

/// Un id de archivo a partir del nombre: minusculas, letras y numeros, el resto `-`.
pub fn id_for(name: &str) -> String {
    let mut id = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch.to_ascii_lowercase());
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-').to_string();
    if id.is_empty() {
        "imported".into()
    } else {
        id
    }
}

/// Lo escribe en `schemes/` de la carpeta de la config. Devuelve el id.
pub fn save(config_dir: &Path, s: &Imported) -> Result<String, String> {
    let id = id_for(&s.name);
    let path = super::schemes::scheme_path(config_dir, &id);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(&path, s.to_toml()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(id)
}

/// Lee un archivo de esquema de cualquiera de los formatos.
pub fn detect(file_name: &str, text: &str) -> Result<Vec<Imported>, String> {
    let lower = file_name.to_ascii_lowercase();
    let stem = Path::new(file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let t = text.trim_start();
    if lower.ends_with(".itermcolors") || t.starts_with("<?xml") || t.starts_with("<plist") {
        return iterm(text, &stem).map(|s| vec![s]);
    }
    if lower.ends_with(".json") || t.starts_with('{') {
        return windows_terminal(text);
    }
    if lower.ends_with(".yaml") || lower.ends_with(".yml") || text.contains("base00") {
        return base16(text, &stem).map(|s| vec![s]);
    }
    if lower.ends_with(".toml") || text.contains("[colors") {
        return alacritty(text, &stem).map(|s| vec![s]);
    }
    if text.contains("palette") || lower.ends_with(".conf") || !lower.contains('.') {
        return ghostty(text, &stem).map(|s| vec![s]);
    }
    Err("Not a color scheme Etherm can read (Windows Terminal JSON, .itermcolors, base16 YAML, Ghostty or Alacritty).".into())
}

/// JSON con comentarios (`//`, `/* */`) y comas de mas, como el `settings.json` de Windows
/// Terminal, a JSON estricto.
pub fn strip_jsonc(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut in_str) = (0, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 1;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        } else if c == ',' {
            // Una coma antes de } o ] sobra.
            let next = b[i + 1..].iter().find(|c| !c.is_whitespace());
            if !matches!(next, Some('}') | Some(']')) {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

const WT_KEYS: [&str; 16] = ["black", "red", "green", "yellow", "blue", "purple", "cyan", "white", "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightPurple", "brightCyan", "brightWhite"];

fn wt_scheme(v: &serde_json::Value) -> Option<Imported> {
    let c = |k: &str| v.get(k).and_then(|x| x.as_str()).and_then(hex);
    let mut ansi = [0u32; 16];
    for (i, k) in WT_KEYS.iter().enumerate() {
        ansi[i] = c(k)?;
    }
    Some(Imported { name: v.get("name")?.as_str()?.to_string(), bg: c("background")?, fg: c("foreground")?, cursor: c("cursorColor"), cursor_text: None, selection: c("selectionBackground"), ansi })
}

/// Los esquemas de un `settings.json` de Windows Terminal (o un esquema suelto, como los de
/// windowsterminalthemes.dev).
pub fn windows_terminal(text: &str) -> Result<Vec<Imported>, String> {
    let v: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).map_err(|e| format!("Not valid JSON: {e}"))?;
    let list: Vec<Imported> = match v.get("schemes").and_then(|s| s.as_array()) {
        Some(a) => a.iter().filter_map(wt_scheme).collect(),
        None => v.as_array().map(|a| a.iter().filter_map(wt_scheme).collect()).unwrap_or_else(|| wt_scheme(&v).into_iter().collect()),
    };
    if list.is_empty() {
        return Err("No Windows Terminal color schemes in this file.".into());
    }
    Ok(list)
}

/// Un `.itermcolors`: un plist con un diccionario por color.
pub fn iterm(text: &str, name: &str) -> Result<Imported, String> {
    // Cada `<key>Nombre</key><dict>...</dict>` de primer nivel.
    let color = |key: &str| -> Option<u32> {
        let at = text.find(&format!("<key>{key}</key>"))?;
        let rest = &text[at..];
        let d0 = rest.find("<dict>")?;
        let d1 = rest[d0..].find("</dict>")? + d0;
        let dict = &rest[d0..d1];
        let comp = |c: &str| -> Option<f32> {
            let k = dict.find(&format!("<key>{c} Component</key>"))?;
            let r = &dict[k..];
            let s = r.find("<real>")? + 6;
            let e = r[s..].find("</real>")? + s;
            r[s..e].trim().parse::<f32>().ok()
        };
        let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        Some((ch(comp("Red")?) << 16) | (ch(comp("Green")?) << 8) | ch(comp("Blue")?))
    };
    let mut ansi = [0u32; 16];
    for (i, a) in ansi.iter_mut().enumerate() {
        *a = color(&format!("Ansi {i} Color")).ok_or_else(|| format!("missing Ansi {i} Color"))?;
    }
    Ok(Imported {
        name: name.to_string(),
        bg: color("Background Color").ok_or("missing Background Color")?,
        fg: color("Foreground Color").ok_or("missing Foreground Color")?,
        cursor: color("Cursor Color"),
        cursor_text: color("Cursor Text Color"),
        selection: color("Selection Color"),
        ansi,
    })
}

fn unquote(v: &str) -> &str {
    let v = v.split(" #").next().unwrap_or(v).trim();
    v.trim_matches(|c| c == '"' || c == '\'')
}

/// base16 / base24 en YAML (el formato viejo y el de tinted-theming, con `palette:`).
pub fn base16(text: &str, fallback: &str) -> Result<Imported, String> {
    let mut base = [None::<u32>; 24];
    let mut name = None;
    for line in text.lines() {
        let l = line.trim();
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim(), unquote(v));
        if (k == "scheme" || k == "name") && name.is_none() && !v.is_empty() {
            name = Some(v.to_string());
        } else if let Some(n) = k.strip_prefix("base").filter(|n| n.len() == 2).and_then(|n| u8::from_str_radix(n, 16).ok()) {
            if (n as usize) < 24 {
                base[n as usize] = hex(v);
            }
        }
    }
    let b = |i: usize| base[i].ok_or_else(|| format!("missing base{i:02X}"));
    // El mapeo de base16-shell; base24 trae sus brillantes en base12-17.
    let bright = |i: usize, fallback: usize| base[i].map_or_else(|| b(fallback), Ok);
    let ansi = [
        b(0x00)?, b(0x08)?, b(0x0B)?, b(0x0A)?, b(0x0D)?, b(0x0E)?, b(0x0C)?, b(0x05)?,
        b(0x03)?, bright(0x12, 0x08)?, bright(0x14, 0x0B)?, bright(0x13, 0x0A)?, bright(0x16, 0x0D)?, bright(0x17, 0x0E)?, bright(0x15, 0x0C)?, b(0x07)?,
    ];
    Ok(Imported { name: name.unwrap_or_else(|| fallback.to_string()), bg: b(0)?, fg: b(5)?, cursor: Some(b(5)?), cursor_text: Some(b(0)?), selection: Some(b(2)?), ansi })
}

/// Un tema de Ghostty (`palette = 0=#1d1f21`, `background = 1d1f21`...).
pub fn ghostty(text: &str, name: &str) -> Result<Imported, String> {
    let mut ansi = [None::<u32>; 16];
    let (mut bg, mut fg, mut cursor, mut cursor_text, mut sel) = (None, None, None, None, None);
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('#') {
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "palette" => {
                if let Some((n, c)) = v.split_once('=') {
                    if let Ok(n) = n.trim().parse::<usize>() {
                        if n < 16 {
                            ansi[n] = hex(c);
                        }
                    }
                }
            }
            "background" => bg = hex(v),
            "foreground" => fg = hex(v),
            "cursor-color" => cursor = hex(v),
            "cursor-text" => cursor_text = hex(v),
            "selection-background" => sel = hex(v),
            _ => {}
        }
    }
    let mut out = [0u32; 16];
    for (i, a) in ansi.iter().enumerate() {
        out[i] = a.ok_or_else(|| format!("missing palette = {i}=..."))?;
    }
    Ok(Imported { name: name.to_string(), bg: bg.ok_or("missing background")?, fg: fg.ok_or("missing foreground")?, cursor, cursor_text, selection: sel, ansi: out })
}

/// Los colores del TOML de Alacritty (`0xrrggbb` o `#rrggbb`).
pub fn alacritty(text: &str, name: &str) -> Result<Imported, String> {
    let t: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    let colors = t.get("colors").and_then(|c| c.as_table()).ok_or("missing [colors]")?;
    let get = |tbl: &str, k: &str| -> Option<u32> {
        let s = colors.get(tbl)?.as_table()?.get(k)?.as_str()?;
        hex(&s.replace("0x", "#"))
    };
    const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
    let mut ansi = [0u32; 16];
    for (i, n) in NAMES.iter().enumerate() {
        ansi[i] = get("normal", n).ok_or_else(|| format!("missing colors.normal.{n}"))?;
        ansi[i + 8] = get("bright", n).unwrap_or(ansi[i]);
    }
    Ok(Imported {
        name: name.to_string(),
        bg: get("primary", "background").ok_or("missing colors.primary.background")?,
        fg: get("primary", "foreground").ok_or("missing colors.primary.foreground")?,
        cursor: get("cursor", "cursor"),
        cursor_text: get("cursor", "text"),
        selection: get("selection", "background"),
        ansi,
    })
}

/// Donde guarda Windows Terminal su `settings.json` (la version de la tienda, la preview y la
/// que no es de la tienda), el primero que existe. Solo se lee.
pub fn wt_settings() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    [
        local.join(r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json"),
        local.join(r"Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json"),
        local.join(r"Microsoft\Windows Terminal\settings.json"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Los perfiles de Windows Terminal como `[profile.<id>]` de Etherm: nombre, linea de comandos,
/// carpeta y el esquema (por su id de Etherm si se importo o viene adentro). Los ocultos y los
/// que generan otros programas sin linea de comandos (Azure Cloud Shell) quedan afuera.
pub fn wt_profiles(text: &str, scheme_ids: &dyn Fn(&str) -> Option<String>) -> Result<Vec<(String, Value)>, String> {
    let v: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).map_err(|e| format!("Not valid JSON: {e}"))?;
    let defaults = v.pointer("/profiles/defaults");
    let list = v.pointer("/profiles/list").or_else(|| v.get("profiles")).and_then(|l| l.as_array()).ok_or("No profiles in this file.")?;
    let mut out: Vec<(String, Value)> = Vec::new();
    for p in list {
        let s = |k: &str| p.get(k).or_else(|| defaults.and_then(|d| d.get(k))).and_then(|x| x.as_str()).map(str::to_string);
        if p.get("hidden").and_then(|h| h.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(name) = s("name") else { continue };
        let Some(cmd) = p.get("commandline").and_then(|c| c.as_str()) else { continue };
        let mut id = id_for(&name);
        while out.iter().any(|(k, _)| *k == id) {
            id.push('2');
        }
        let mut t = Value::Table(Vec::new());
        t.set_entry("name", Value::Str(name.clone()));
        t.set_entry("command", Value::Str(cmd.to_string()));
        if let Some(dir) = s("startingDirectory").filter(|d| !d.is_empty() && !d.contains("%USERPROFILE%")) {
            t.set_entry("cwd", Value::Str(dir));
        }
        if let Some(scheme) = s("colorScheme").and_then(|n| scheme_ids(&n)) {
            let mut app = Value::Table(Vec::new());
            app.set_entry("scheme", Value::Str(scheme));
            t.set_entry("appearance", app);
        }
        out.push((id, t));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> [u32; 16] {
        let mut a = [0u32; 16];
        for (i, v) in a.iter_mut().enumerate() {
            *v = (i as u32) * 0x111111;
        }
        a
    }

    #[test]
    fn windows_terminal_settings() {
        let text = r##"// comentario
{
  "profiles": { "defaults": {}, "list": [
    { "name": "PowerShell", "commandline": "pwsh.exe -NoLogo", "colorScheme": "Campbell" },
    { "name": "Ubuntu-24.04", "commandline": "wsl.exe -d Ubuntu-24.04", "startingDirectory": "~", },
    { "name": "Hidden", "commandline": "x", "hidden": true },
    { "name": "Azure", "source": "Windows.Terminal.Azure" }
  ]},
  /* bloque */
  "schemes": [
    { "name": "Mi Esquema", "background": "#000000", "foreground": "#FFFFFF", "cursorColor": "#FF0000", "selectionBackground": "#333333",
      "black": "#000000", "red": "#111111", "green": "#222222", "yellow": "#333333", "blue": "#444444", "purple": "#555555",
      "cyan": "#666666", "white": "#777777", "brightBlack": "#888888", "brightRed": "#999999", "brightGreen": "#aaaaaa",
      "brightYellow": "#bbbbbb", "brightBlue": "#cccccc", "brightPurple": "#dddddd", "brightCyan": "#eeeeee", "brightWhite": "#ffffff", },
  ],
}"##;
        let s = windows_terminal(text).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].name.as_str(), s[0].bg, s[0].fg, s[0].cursor, s[0].selection), ("Mi Esquema", 0, 0xFFFFFF, Some(0xFF0000), Some(0x333333)));
        assert_eq!(s[0].ansi, ramp());
        assert_eq!(detect("settings.json", text).unwrap(), s);
        let p = wt_profiles(text, &|n| (n == "Campbell").then(|| "campbell".to_string())).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].0, "powershell");
        assert_eq!(p[0].1.get("command"), Some(&Value::Str("pwsh.exe -NoLogo".into())));
        assert_eq!(p[0].1.get("appearance").and_then(|a| a.get("scheme")), Some(&Value::Str("campbell".into())));
        assert_eq!(p[1].0, "ubuntu-24-04");
        assert_eq!(p[1].1.get("cwd"), Some(&Value::Str("~".into())));
    }

    #[test]
    fn iterm_plist() {
        let mut text = String::from("<?xml version=\"1.0\"?>\n<plist version=\"1.0\">\n<dict>\n");
        let entry = |k: &str, c: u32| {
            let f = |s: u32| ((c >> s) & 255) as f32 / 255.0;
            format!("\t<key>{k}</key>\n\t<dict>\n\t\t<key>Alpha Component</key>\n\t\t<real>1</real>\n\t\t<key>Blue Component</key>\n\t\t<real>{}</real>\n\t\t<key>Color Space</key>\n\t\t<string>sRGB</string>\n\t\t<key>Green Component</key>\n\t\t<real>{}</real>\n\t\t<key>Red Component</key>\n\t\t<real>{}</real>\n\t</dict>\n", f(0), f(8), f(16))
        };
        for (i, c) in ramp().iter().enumerate() {
            text += &entry(&format!("Ansi {i} Color"), *c);
        }
        text += &entry("Background Color", 0x1F1F28);
        text += &entry("Foreground Color", 0xDCD7BA);
        text += &entry("Cursor Color", 0xC8C093);
        text += "</dict>\n</plist>\n";
        let s = detect("Kanagawa.itermcolors", &text).unwrap().remove(0);
        assert_eq!((s.name.as_str(), s.bg, s.fg, s.cursor, s.selection), ("Kanagawa", 0x1F1F28, 0xDCD7BA, Some(0xC8C093), None));
        assert_eq!(s.ansi, ramp());
    }

    #[test]
    fn base16_and_base24() {
        let mut text = String::from("scheme: \"Test 16\"\nauthor: \"x\"\n");
        for i in 0..16 {
            text += &format!("base{i:02X}: \"{:06x}\" # comment\n", i * 0x101010);
        }
        let s = detect("test.yaml", &text).unwrap().remove(0);
        assert_eq!(s.name, "Test 16");
        assert_eq!((s.bg, s.fg, s.ansi[1], s.ansi[9], s.ansi[15]), (0, 0x505050, 0x808080, 0x808080, 0x707070));
        // tinted-theming con palette: y brillantes de base24.
        let mut t24 = String::from("system: \"base24\"\nname: \"Test 24\"\npalette:\n");
        for i in 0..24 {
            t24 += &format!("  base{i:02X}: \"#{:06x}\"\n", i * 0x010101);
        }
        let s = base16(&t24, "x").unwrap();
        assert_eq!((s.name.as_str(), s.ansi[9], s.ansi[12]), ("Test 24", 0x121212, 0x161616));
    }

    #[test]
    fn ghostty_theme() {
        let mut text = String::from("# tema\nbackground = 1d1f21\nforeground = #c5c8c6\ncursor-color = c5c8c6\nselection-background = 373b41\n");
        for (i, c) in ramp().iter().enumerate() {
            text += &format!("palette = {i}=#{c:06x}\n");
        }
        let s = detect("Tomorrow Night", &text).unwrap().remove(0);
        assert_eq!((s.name.as_str(), s.bg, s.fg, s.selection), ("Tomorrow Night", 0x1D1F21, 0xC5C8C6, Some(0x373B41)));
        assert_eq!(s.ansi, ramp());
        assert!(ghostty("background = 000000\n", "x").is_err());
    }

    #[test]
    fn alacritty_toml() {
        let text = r##"
[colors.primary]
background = "0x282828"
foreground = "#ebdbb2"
[colors.cursor]
cursor = "#ebdbb2"
text = "#282828"
[colors.normal]
black = "#000000"
red = "#111111"
green = "#222222"
yellow = "#333333"
blue = "#444444"
magenta = "#555555"
cyan = "#666666"
white = "#777777"
[colors.bright]
black = "#888888"
red = "#999999"
green = "#aaaaaa"
yellow = "#bbbbbb"
blue = "#cccccc"
magenta = "#dddddd"
cyan = "#eeeeee"
white = "#ffffff"
"##;
        let s = detect("gruvbox.toml", text).unwrap().remove(0);
        assert_eq!((s.name.as_str(), s.bg, s.fg, s.cursor, s.cursor_text), ("gruvbox", 0x282828, 0xEBDBB2, Some(0xEBDBB2), Some(0x282828)));
        assert_eq!(s.ansi, ramp());
    }

    /// Lo que se guarda se lee igual como esquema del usuario.
    #[test]
    fn saved_scheme_loads() {
        let s = Imported { name: "Mi \"Raro\" 2".into(), bg: 0x101010, fg: 0xEEEEEE, cursor: Some(0xFF0000), cursor_text: None, selection: None, ansi: ramp() };
        assert_eq!(id_for(&s.name), "mi-raro-2");
        let p = super::super::schemes::parse_user(&s.to_toml()).unwrap();
        assert_eq!((p.bg, p.fg, p.cursor, p.ansi), (0x101010, 0xEEEEEE, 0xFF0000, ramp()));
        let d = std::env::temp_dir().join(format!("etherm-test-import-{}", std::process::id()));
        let id = save(&d, &s).unwrap();
        assert!(super::super::schemes::find(&id, None, Some(&d)).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }
}
