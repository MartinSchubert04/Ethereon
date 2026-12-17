//! Presets: de donde salen las opciones que quedan en `auto` (docs/etherm-settings.md §3.3).
//!
//! De fabrica, `modern`: una terminal comun (esquema `etherm-modern`, JetBrains Mono de 11 pt con
//! Symbols Nerd Font Mono, las dos adentro del exe, 120x30), sin splash y sin mirar nada de athanor.
//!
//! `preset = "athanor"` (antes `auto`, que se sigue leyendo) depende del tema de athanor del usuario
//! (`~/.config/athanor/theme`, el que `theme` aplica a Windows Terminal y WezTerm) y trae tambien su
//! splash (`splash::fetch::chosen`):
//!
//! - athanor: `ethereon`, la terminal de Ethereon con su tema neovim (`[data-theme="neovim"]` en
//!   `apps/desktop/src/styles/themes.css` y las opciones de xterm de `TermPane.svelte`): sus colores
//!   y sus 16 ANSI, JetBrains Mono de 14 px CSS con Symbols Nerd Font Mono para los iconos (las dos
//!   adentro del exe), con suavizado, celdas medidas como xterm.js en el navegador, bloques y lineas
//!   de caja dibujados a mano. La paleta de athanor (`palettes.json`) sigue mandando en lo que la
//!   shell pinta en truecolor (el splash, oh-my-posh, PSReadLine).
//! - athanor con `ETHERM_STYLE=athanor`: `athanor-pxplus`, el estilo de antes, como el PowerShell de
//!   Windows Terminal: paleta de `palettes.json`, PxPlus IBM VGA 8x16 con Hack Nerd Font Mono, sin
//!   suavizado.
//! - illusi0n, o sin esos archivos, o con `palettes.json` ilegible: `dark-plus`, Dark+ con Hack Nerd
//!   Font Mono, como Windows Terminal en ese caso.
//!
//! Cualquier opcion puesta en `etherm.toml` gana sobre el preset. `preset = "none"`: lo que queda en
//! `auto` toma los valores de `ethereon`.

use std::path::{Path, PathBuf};

use super::schemes::{self, athanor_palette, read_first_line};
use super::sections::appearance::{Antialias, Preset, Render};
use super::{Config, Palette, Style};

/// Lo que el preset decide.
struct Look {
    palette: Palette,
    family: &'static str,
    fallback: &'static [&'static str],
    size_pt: f32,
    xterm: bool,
    aliased: bool,
    cols: u16,
    rows: u16,
}

fn modern() -> Look {
    Look { palette: schemes::ETHERM_MODERN.palette(), family: "JetBrains Mono", fallback: &["Symbols Nerd Font Mono", "Consolas"], size_pt: 11.0, xterm: true, aliased: false, cols: 120, rows: 30 }
}

fn ethereon() -> Look {
    Look {
        palette: schemes::ETHEREON_NEOVIM.palette(),
        // termFont() de Ethereon: la del tema, los iconos y los respaldos del tema. Su "Cascadia
        // Mono" es el subconjunto latin de @fontsource (tapa la instalada y nunca se llega a usar):
        // sin ella, lo que no esta en JetBrains Mono cae en Consolas y despues en el respaldo de
        // Windows, como alla.
        family: "JetBrains Mono",
        fallback: &["Symbols Nerd Font Mono", "Consolas"],
        // --term-font-size: 14px (14 px CSS = 10.5 pt).
        size_pt: 10.5,
        xterm: true,
        aliased: false,
        // La grilla de la captura (ventana de 1919x1140 a 120 ppp: 185x44 celdas de 10x23).
        cols: 185,
        rows: 44,
    }
}

fn athanor_pxplus(palette: Palette) -> Look {
    Look { palette, family: "PxPlus IBM VGA 8x16", fallback: &["Hack Nerd Font Mono"], size_pt: 12.0, xterm: false, aliased: true, cols: 164, rows: 46 }
}

fn dark_plus() -> Look {
    Look { palette: schemes::DARK_PLUS.palette(), family: "Hack Nerd Font Mono", fallback: &["Cascadia Mono", "Consolas"], size_pt: 12.0, xterm: false, aliased: false, cols: 130, rows: 39 }
}

/// Donde leer lo de afuera (en las pruebas, carpetas propias).
#[derive(Clone, Debug, Default)]
pub struct Env {
    /// `~/.config/athanor` (`None` sin USERPROFILE).
    pub athanor: Option<PathBuf>,
    /// La carpeta de la config (`schemes/` esta ahi).
    pub config: Option<PathBuf>,
    /// `ETHERM_STYLE=athanor`.
    pub style_athanor: bool,
}

impl Env {
    pub fn from_env() -> Self {
        Env {
            athanor: std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".config").join("athanor")),
            config: super::config_dir(),
            style_athanor: std::env::var("ETHERM_STYLE").is_ok_and(|v| v.eq_ignore_ascii_case("athanor")),
        }
    }
}

/// El resultado: el estilo, de que archivos depende (para recargar) y los problemas (un esquema
/// que no existe).
pub struct Resolved {
    pub style: Style,
    /// Depende de los archivos de athanor (preset `athanor` o `athanor-pxplus`, o un esquema `athanor:`).
    pub athanor: bool,
    /// El archivo del esquema del usuario, si se usa uno.
    pub scheme_file: Option<PathBuf>,
    pub problems: Vec<String>,
}

/// La regla de siempre del preset `athanor`. Devuelve el preset y, si es el de athanor, su paleta.
fn athanor(dir: Option<&Path>, style_athanor: bool) -> (Preset, Option<Palette>) {
    let Some(dir) = dir else { return (Preset::DarkPlus, None) };
    let theme = read_first_line(&dir.join("theme")).unwrap_or_else(|| "athanor".into());
    if theme != "athanor" {
        return (Preset::DarkPlus, None);
    }
    // La misma regla de siempre (tema athanor con su paleta legible); el estilo que se usa es el
    // de Ethereon salvo que se pida el de antes.
    match athanor_palette(dir, None) {
        Some(p) if style_athanor => (Preset::AthanorPxplus, Some(p)),
        Some(_) => (Preset::Ethereon, None),
        None => (Preset::DarkPlus, None),
    }
}

impl Preset {
    /// Los que salen de los archivos de athanor (y con `[splash] preset = "auto"`, su splash).
    pub fn follows_athanor(self) -> bool {
        matches!(self, Preset::Athanor | Preset::AthanorPxplus)
    }
}

/// El estilo de `cfg`: preset y despues cada opcion que no este en `auto`.
pub fn resolve(cfg: &Config, env: &Env) -> Resolved {
    let a = &cfg.appearance;
    let mut problems = Vec::new();
    let mut uses_athanor = a.preset.follows_athanor();
    let look = match a.preset {
        Preset::Modern => modern(),
        Preset::Athanor => match athanor(env.athanor.as_deref(), env.style_athanor) {
            (Preset::AthanorPxplus, Some(p)) => athanor_pxplus(p),
            (Preset::Ethereon, _) => ethereon(),
            _ => dark_plus(),
        },
        Preset::Ethereon | Preset::NoPreset => ethereon(),
        Preset::DarkPlus => dark_plus(),
        Preset::AthanorPxplus => {
            // Sin los archivos de athanor, la copia de su paleta (o Dark+ si tampoco esta).
            let name = env.athanor.as_deref().and_then(|d| read_first_line(&d.join("palette"))).unwrap_or_else(|| "srcery".into());
            let p = env
                .athanor
                .as_deref()
                .and_then(|d| athanor_palette(d, None))
                .or_else(|| schemes::find(&format!("athanor:{name}"), None, None).ok())
                .or_else(|| schemes::find("athanor:srcery", None, None).ok())
                .unwrap_or_else(|| schemes::DARK_PLUS.palette());
            athanor_pxplus(p)
        }
    };
    let mut scheme_file = None;
    let palette = match a.scheme.get() {
        None => look.palette,
        Some(id) => {
            if id.starts_with("athanor:") {
                uses_athanor = true;
            } else if let Some(dir) = env.config.as_deref() {
                let f = schemes::scheme_path(dir, id);
                if schemes::builtins().all(|b| b.id != id) {
                    scheme_file = Some(f);
                }
            }
            match schemes::find(id, env.athanor.as_deref(), env.config.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    problems.push(e);
                    look.palette
                }
            }
        }
    };
    // Paquete B: con las apps de Windows en modo claro, `scheme_light` (si esta puesto; sin el,
    // ni se mira el registro).
    let palette = if a.scheme_light.is_empty() || !crate::os::apps_light() {
        palette
    } else {
        let id = a.scheme_light.as_str();
        if id.starts_with("athanor:") {
            uses_athanor = true;
        } else if let Some(dir) = env.config.as_deref() {
            if schemes::builtins().all(|b| b.id != id) {
                scheme_file = Some(schemes::scheme_path(dir, id));
            }
        }
        match schemes::find(id, env.athanor.as_deref(), env.config.as_deref()) {
            Ok(p) => p,
            Err(e) => {
                problems.push(e);
                palette
            }
        }
    };
    let f = &cfg.font;
    let mut fonts = vec![f.family.or(look.family.to_string())];
    fonts.extend(f.fallback.or(look.fallback.iter().map(|s| s.to_string()).collect()));
    let style = Style {
        palette,
        fonts,
        size_pt: f.size.or(look.size_pt),
        aliased: match f.antialias.get() {
            None => look.aliased,
            Some(aa) => *aa == Antialias::Aliased,
        },
        xterm: match f.render.get() {
            None => look.xterm,
            Some(r) => *r == Render::Xterm,
        },
        cols: cfg.window.cols.or(look.cols),
        rows: cfg.window.rows.or(look.rows),
        font_x: (&cfg.font).into(),
    };
    Resolved { style, athanor: uses_athanor, scheme_file, problems }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Auto;

    /// Una carpeta de athanor de prueba (nunca la del usuario).
    fn athanor_dir(name: &str, theme: Option<&str>, palettes: Option<&str>) -> PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-test-athanor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if let Some(t) = theme {
            std::fs::write(d.join("theme"), t).unwrap();
        }
        if let Some(p) = palettes {
            std::fs::write(d.join("palettes.json"), p).unwrap();
        }
        d
    }

    const PALETTES: &str = r##"{"srcery": {"light": false, "bg": "#1C1B19", "fg": "#FCE8C3", "dim": "#918175", "active": "#FBB829",
        "ansi": ["#1C1B19","#EF2F27","#519F50","#FBB829","#2C78BF","#E02C6D","#0AAEB3","#BAA67F","#918175","#F75341","#98BC37","#FED06E","#68A8E4","#FF5C8F","#2BE4D0","#FCE8C3"]}}"##;

    fn style(cfg: &Config, env: &Env) -> Style {
        resolve(cfg, env).style
    }

    /// De fabrica: una terminal comun, aunque esten los archivos de athanor (que ni se miran).
    #[test]
    fn default_is_modern() {
        let d = athanor_dir("mod", Some("athanor"), Some(PALETTES));
        for env in [Env::default(), Env { athanor: Some(d.clone()), style_athanor: true, ..Default::default() }] {
            let r = resolve(&Config::default(), &env);
            assert!(!r.athanor && r.problems.is_empty());
            let s = r.style;
            assert!(s.palette == schemes::ETHERM_MODERN.palette());
            assert_eq!(s.fonts, ["JetBrains Mono", "Symbols Nerd Font Mono", "Consolas"]);
            assert_eq!((s.size_pt, s.xterm, s.aliased, s.cols, s.rows), (11.0, true, false, 120, 30));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// El valor viejo (`auto`) se lee como el preset athanor.
    #[test]
    fn old_auto_is_athanor() {
        use crate::config::schema::{Field, Value};
        assert_eq!(Preset::from_value(&Value::Str("auto".into())), Ok(Preset::Athanor));
        assert!(Preset::CHOICES.iter().all(|c| c.0 != "auto"));
    }

    /// Los tres estilos de etherm-v0.3.0, campo por campo.
    #[test]
    fn athanor_reproduces_v030() {
        let mut cfg = Config::default();
        cfg.appearance.preset = Preset::Athanor;
        // Sin USERPROFILE: Dark+.
        let s = style(&cfg, &Env::default());
        assert_eq!((s.palette.bg, s.size_pt, s.xterm, s.aliased, s.cols, s.rows), (0x1E1E1E, 12.0, false, false, 130, 39));
        assert_eq!(s.fonts, ["Hack Nerd Font Mono", "Cascadia Mono", "Consolas"]);
        assert!(s.palette == schemes::DARK_PLUS.palette());

        // Tema athanor (o sin archivo de tema) con paletas legibles: Ethereon.
        for theme in [Some("athanor\n"), None] {
            let d = athanor_dir("eth", theme, Some(PALETTES));
            let s = style(&cfg, &Env { athanor: Some(d.clone()), ..Default::default() });
            assert!(s.palette == schemes::ETHEREON_NEOVIM.palette());
            assert_eq!(s.fonts, ["JetBrains Mono", "Symbols Nerd Font Mono", "Consolas"]);
            assert_eq!((s.size_pt, s.xterm, s.aliased, s.cols, s.rows), (10.5, true, false, 185, 44));
            assert_eq!(s.palette.selection, 0x4C4C4C);
            // Con ETHERM_STYLE=athanor: la paleta de athanor y PxPlus.
            let s = style(&cfg, &Env { athanor: Some(d.clone()), style_athanor: true, ..Default::default() });
            assert_eq!((s.palette.bg, s.palette.fg, s.palette.cursor, s.palette.selection, s.palette.dim, s.palette.accent), (0x1C1B19, 0xFCE8C3, 0xFBB829, 0x918175, 0x918175, 0xFBB829));
            assert_eq!(s.fonts, ["PxPlus IBM VGA 8x16", "Hack Nerd Font Mono"]);
            assert_eq!((s.size_pt, s.xterm, s.aliased, s.cols, s.rows), (12.0, false, true, 164, 46));
            let _ = std::fs::remove_dir_all(&d);
        }

        // illusi0n, o athanor sin paletas: Dark+.
        let d = athanor_dir("ill", Some("illusi0n"), Some(PALETTES));
        assert!(style(&cfg, &Env { athanor: Some(d.clone()), ..Default::default() }).palette == schemes::DARK_PLUS.palette());
        let _ = std::fs::remove_dir_all(&d);
        let d = athanor_dir("nopal", Some("athanor"), None);
        let s = style(&cfg, &Env { athanor: Some(d.clone()), style_athanor: true, ..Default::default() });
        assert!(s.palette == schemes::DARK_PLUS.palette() && s.cols == 130);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn explicit_keys_win() {
        let mut cfg = Config::default();
        cfg.appearance.preset = Preset::Ethereon;
        cfg.appearance.scheme = Auto::Set("dark-plus".into());
        cfg.font.size = Auto::Set(14.0);
        cfg.font.render = Auto::Set(Render::Native);
        cfg.window.cols = Auto::Set(100);
        let r = resolve(&cfg, &Env::default());
        assert!(r.problems.is_empty() && !r.athanor);
        assert!(r.style.palette == schemes::DARK_PLUS.palette());
        assert_eq!((r.style.size_pt, r.style.xterm, r.style.cols, r.style.rows), (14.0, false, 100, 44));
        cfg.appearance.scheme = Auto::Set("no-such-scheme".into());
        let r = resolve(&cfg, &Env::default());
        assert_eq!(r.problems.len(), 1);
        assert!(r.style.palette == schemes::ETHEREON_NEOVIM.palette());
    }
}
