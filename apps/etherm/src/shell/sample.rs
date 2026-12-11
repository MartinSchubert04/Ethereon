//! La muestra de la shell para el "Sample" de settings (plan §4.4): el prompt (dibujado por
//! oh-my-posh si se pudo, ver `prompt::render`) y lineas de comando con los colores de PSReadLine que
//! quedarian, sin pwsh: los tokens de unos comandos fijos estan marcados a mano.
//!
//! Un color en `auto` se muestra como lo pone el perfil del usuario: con el tema athanor, los diez
//! que saca de `palettes.json` (ver `Complete-ShellTheme` en el perfil); los demas, los de PSReadLine.

use std::path::Path;

use crate::config::schemes::{athanor_palette, hex};
use crate::config::sections::shell::{PredictionSource, PredictionView};
use crate::config::{Config, Palette};

use super::prompt::Rendered;
use super::psreadline::TOKENS;

/// Lo que el perfil pone con el tema athanor (`$p` de `palettes.json`).
pub struct ProfileColors {
    fg: u32,
    dim: u32,
    warn: u32,
    ansi: [u32; 16],
}

impl ProfileColors {
    /// Del tema y la paleta de athanor; `None` con illusi0n o sin los archivos.
    pub fn read(athanor: &Path) -> Option<ProfileColors> {
        let theme = crate::config::schemes::read_first_line(&athanor.join("theme"));
        if theme.as_deref().unwrap_or("athanor") != "athanor" {
            return None;
        }
        let p = athanor_palette(athanor, None)?;
        let name = crate::config::schemes::read_first_line(&athanor.join("palette")).unwrap_or_else(|| "srcery".into());
        let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(athanor.join("palettes.json")).ok()?).ok()?;
        let warn = all.get(&name).or_else(|| all.get("srcery"))?.get("warn")?.as_str().and_then(hex)?;
        Some(ProfileColors { fg: p.fg, dim: p.dim, warn, ansi: p.ansi })
    }
}

/// El color de un token en `auto`: (color, es fondo).
fn auto_color(name: &str, prof: Option<&ProfileColors>, pal: &Palette) -> u32 {
    if let Some(p) = prof {
        let c = match name {
            "Default" | "Command" => Some(p.fg),
            "Parameter" => Some(p.ansi[7]),
            "String" => Some(p.ansi[10]),
            "Operator" => Some(p.ansi[6]),
            "Variable" => Some(p.ansi[11]),
            "Number" => Some(p.warn),
            "Comment" | "InlinePrediction" => Some(p.dim),
            "Error" => Some(p.ansi[1]),
            _ => None,
        };
        if let Some(c) = c {
            return c;
        }
    }
    // Los de PSReadLine (SGR 93, 32, 96...), con la paleta de la terminal.
    let a = &pal.ansi;
    match name {
        "Command" => a[11],
        "Comment" => a[2],
        "Emphasis" => a[14],
        "Error" => a[9],
        "Keyword" => a[10],
        "ListPrediction" => a[3],
        "ListPredictionSelected" => 0x444444,
        "Member" | "Type" => a[7],
        "Number" => a[15],
        "Operator" | "Parameter" => a[8],
        "Selection" => a[7],
        "String" => a[6],
        "Variable" => a[10],
        "InlinePrediction" | "ListPredictionTooltip" => pal.dim,
        _ => pal.fg,
    }
}

/// Los colores de cada token para la muestra.
pub struct Colors(Vec<(&'static str, u32, bool)>);

impl Colors {
    pub fn new(cfg: &Config, pal: &Palette, prof: Option<&ProfileColors>) -> Colors {
        Colors(
            TOKENS
                .iter()
                .map(|t| {
                    let c = match (t.get)(&cfg.psreadline_colors).get() {
                        Some(c) => crate::config::resolve_color(c, pal),
                        None => auto_color(t.name, prof, pal),
                    };
                    (t.name, c & 0xFF_FFFF, t.background)
                })
                .collect(),
        )
    }

    fn sgr(&self, name: &str) -> String {
        let (_, c, bg) = self.0.iter().find(|(n, ..)| *n == name).copied().unwrap_or(("", 0xFFFFFF, false));
        format!("\x1b[{};2;{};{};{}m", if bg { 48 } else { 38 }, c >> 16, (c >> 8) & 255, c & 255)
    }
}

/// Una linea de comando como pares (token, texto).
type Line = &'static [(&'static str, &'static str)];

const LOOP: Line = &[
    ("Keyword", "foreach"), ("Default", " ("), ("Variable", "$f"), ("Default", " "), ("Keyword", "in"), ("Default", " "),
    ("Type", "[IO.File]"), ("Operator", "::"), ("Member", "ReadAllLines"), ("Default", "("), ("String", "'notes.txt'"), ("Default", ")) { "),
    ("Variable", "$f"), ("Operator", "."), ("Member", "Length"), ("Default", " "), ("Operator", "*"), ("Default", " "), ("Number", "2"), ("Default", " }"),
];

const LISTING: Line = &[
    ("Command", "Get-ChildItem"), ("Default", " "), ("Parameter", "-Path"), ("Default", " "), ("Variable", "$HOME"), ("Default", "\\Desktop "),
    ("Parameter", "-Filter"), ("Default", " *.log "), ("Operator", "|"), ("Default", " "), ("Command", "Where-Object"), ("Default", " { "),
    ("Variable", "$_"), ("Operator", "."), ("Member", "Length"), ("Default", " "), ("Operator", "-gt"), ("Default", " "), ("Number", "1MB"),
    ("Default", " }  "), ("Comment", "# big logs"),
];

fn line(c: &Colors, l: Line) -> String {
    let mut s = String::new();
    for (tok, text) in l {
        s.push_str(&c.sgr(tok));
        s.push_str(text);
    }
    s.push_str("\x1b[0m");
    s
}

/// Ancho visible (sin las secuencias CSI).
fn width(b: &[u8]) -> usize {
    let s = String::from_utf8_lossy(b);
    let mut n = 0;
    // ESC 7 / ESC 8: oh-my-posh dibuja un bloque alineado a la derecha y vuelve el cursor.
    let mut saved = 0;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            match it.next() {
                Some('[') => {
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                Some('7') => saved = n,
                Some('8') => n = saved,
                _ => {}
            }
            continue;
        }
        if !c.is_control() {
            n += 1;
        }
    }
    n
}

/// Un prompt parecido al de athanor, con la paleta de la terminal, si oh-my-posh no pudo dibujarlo.
fn fallback(pal: &Palette) -> Rendered {
    let fg = |c: u32| format!("\x1b[38;2;{};{};{}m", c >> 16, (c >> 8) & 255, c & 255);
    let primary = format!("{}@ \x1b[0m{}martin:\x1b[0m\x1b[1m{}~/Desktop\x1b[22m \x1b[0m{}on \x1b[0m{}\u{e0a0} main \x1b[0m{}\u{276f} \x1b[0m", fg(pal.accent), fg(pal.ansi[7]), fg(pal.fg), fg(pal.dim), fg(pal.accent), fg(pal.accent));
    Rendered { primary: primary.into_bytes(), right: format!("{}10:24\x1b[0m", fg(pal.dim)).into_bytes(), transient: Vec::new() }
}

/// La muestra como bytes VT, de `cols` columnas: lo que ya corrio (con el prompt corto si lo hay),
/// el prompt actual con su derecha, una prediccion en linea, la lista de predicciones, una
/// continuacion, una busqueda, una seleccion y un error.
pub fn lines(cfg: &Config, pal: &Palette, prof: Option<&ProfileColors>, prompt: Option<&Rendered>, cols: usize) -> Vec<u8> {
    let c = Colors::new(cfg, pal, prof);
    let fb = fallback(pal);
    let p = prompt.unwrap_or(&fb);
    let primary = String::from_utf8_lossy(&p.primary).into_owned();
    let past = if p.transient.is_empty() { primary.clone() } else { String::from_utf8_lossy(&p.transient).into_owned() };
    let right = |s: &mut String, used: usize| {
        let w = width(&p.right);
        if !p.right.is_empty() && used + w + 2 <= cols {
            s.push_str(&format!("\x1b[{}G{}", cols - w + 1, String::from_utf8_lossy(&p.right)));
        }
    };
    let pw = width(&p.primary);
    let mut s = String::new();
    // Lo que ya corrio.
    s.push_str(&format!("{past}{}\r\n", line(&c, LOOP)));
    s.push_str("9\r\n40\r\n");
    s.push_str(&format!("{past}{}", line(&c, &[("Command", "Get-Process"), ("Default", " "), ("Operator", "|")])));
    s.push_str(&format!("\r\n{}>> \x1b[0m{}\r\n", c.sgr("ContinuationPrompt"), line(&c, &[("Command", "Sort-Object"), ("Default", " "), ("Parameter", "-Property"), ("Default", " CPU")])));
    s.push_str("\r\n");
    // El prompt de ahora: un comando entero, con el prompt de la derecha.
    s.push_str(&primary);
    right(&mut s, pw);
    s.push_str(&format!("\r{}{}\r\n", format_args!("\x1b[{}G", pw + 1), line(&c, LISTING)));
    // Las dos vistas de predicciones, cada una con un titulo: cual es la de ahora y la tecla que
    // cambia entre ellas.
    let list_now = cfg.psreadline.prediction_view.get() == Some(&PredictionView::List);
    let off = cfg.psreadline.prediction_source.get() == Some(&PredictionSource::None);
    let key = match cfg.psreadline.prediction_key.get() {
        None => Some("Ctrl+F".to_string()),
        Some(k) => super::psreadline::chord(k).map(|_| k.clone()),
    };
    let title = |name: &str, now: bool| {
        let state = if off { " (predictions are off)".to_string() } else if now { format!(" (yours{})", key.as_ref().map(|k| format!("; {k} or F2 switches")).unwrap_or_else(|| "; F2 switches".into())) } else { String::new() };
        format!("{}# {name}{state}\x1b[0m\r\n", c.sgr("Comment"))
    };
    // Prediccion en linea.
    s.push_str(&title("Inline predictions: Right arrow accepts", !list_now));
    s.push_str(&format!("{primary}{}Get-Ch\x1b[0m{}ildItem -Path $HOME\\Desktop -Filter *.log\x1b[0m\r\n", c.sgr("Command"), c.sgr("InlinePrediction")));
    // Lista de predicciones.
    s.push_str(&title("List predictions: Up / Down choose", list_now));
    let item = |sel: bool, text: &str, src: &str| {
        let w = cols.clamp(40, 100) - 4;
        let body = format!("{text:<w$}", w = w.saturating_sub(src.len() + 2));
        format!("{}>\x1b[0m {}{}{}[{src}]\x1b[0m\r\n", c.sgr("ListPrediction"), if sel { c.sgr("ListPredictionSelected") } else { String::new() }, body, c.sgr("ListPredictionTooltip"))
    };
    s.push_str(&format!("{primary}{}git st\x1b[0m\r\n", c.sgr("Command")));
    s.push_str(&item(false, "git status --short", "History"));
    s.push_str(&item(true, "git stash list", "History"));
    s.push_str(&item(false, "git stash pop", "History"));
    // Busqueda en el historial (Ctrl+R), una seleccion y un error.
    s.push_str(&format!("{primary}{}{}Get\x1b[0m{}-ChildItem\x1b[0m\r\nbck-i-search: Get_\r\n", c.sgr("Command"), c.sgr("Emphasis"), c.sgr("Command")));
    s.push_str(&format!("{primary}{}{}{}\x1b[0m{} -split ';'\x1b[0m\r\n", c.sgr("Variable"), c.sgr("Selection"), "$env:PATH", c.sgr("Operator")));
    s.push_str(&format!("{primary}{}Write-Output\x1b[0m {}'done'\x1b[0m {})\x1b[0m\r\n", c.sgr("Command"), c.sgr("String"), c.sgr("Error")));
    s.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Auto;
    use crate::config::schemes::ETHEREON_NEOVIM;
    use crate::config::ColorRef;

    #[test]
    fn colors_follow_the_settings() {
        let pal = ETHEREON_NEOVIM.palette();
        let mut cfg = Config::default();
        let before = lines(&cfg, &pal, None, None, 120);
        cfg.psreadline_colors.command = Auto::Set(ColorRef::Rgb(0x123456));
        cfg.psreadline_colors.selection = Auto::Set(ColorRef::Ansi(4));
        let after = String::from_utf8(lines(&cfg, &pal, None, None, 120)).unwrap();
        assert_ne!(before, after.as_bytes());
        assert!(after.contains("\x1b[38;2;18;52;86mGet-ChildItem"));
        let b = pal.ansi[4];
        assert!(after.contains(&format!("\x1b[48;2;{};{};{}m$env:PATH", b >> 16, (b >> 8) & 255, b & 255)));
        // El prompt de la derecha termina en la ultima columna.
        assert!(after.contains(&format!("\x1b[{}G", 120 - 5 + 1)));
    }

    #[test]
    fn visible_width() {
        assert_eq!(width(b"\x1b[38;2;1;2;3m@ \x1b[0m\xe2\x9d\xaf "), 4);
        // El bloque de la derecha de oh-my-posh: el cursor vuelve a donde estaba.
        assert_eq!(width(b"\xe2\x9d\xaf \x1b7          3s \x1b8"), 2);
    }
}
