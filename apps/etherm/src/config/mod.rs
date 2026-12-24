//! La configuracion de Etherm: `~/.config/etherm/etherm.toml` (o `ETHERM_CONFIG_DIR`) encima de un
//! preset (presets.rs) que reproduce el estilo de siempre.
//!
//! - `Config`: todas las opciones, tipadas. Cada tabla es un struct declarado en el archivo de su
//!   seccion (`sections/*.rs`) con `settings!` (schema.rs), que tambien lo registra.
//! - `Style`: lo que usa el renderer (paleta, fuentes, tamaño, grilla inicial); sale de `Config`
//!   con `presets::resolve`.
//! - `etherm.json` (json.rs): la misma config en JSON, para editarla y copiarla; si existe, se
//!   mantiene igual a `etherm.toml`.
//! - `load_all` lee todo; `Watch::stamp` dice si cambio algun archivo del que depende (el timer de
//!   250 ms de la ventana lo mira y recarga, como Windows Terminal con su settings.json): el
//!   `etherm.toml`, los archivos que cambia `theme` de athanor (si el preset o el esquema los usan)
//!   y el esquema del usuario (si se usa).
//!
//! Sin `etherm.toml`, o con uno que solo tiene valores por defecto, Etherm se ve y anda igual que
//! etherm-v0.3.0. Al arrancar cuesta un `metadata` que falla (sin archivo) o el parseo de un
//! archivo chico; nada de `toml_edit`, fuentes ni la interfaz de settings.

pub mod file;
pub mod import;
pub mod json;
pub mod presets;
pub mod schema;
pub mod schemes;
mod schemes_gen;
pub mod sections;

use std::path::PathBuf;
use std::time::SystemTime;

#[allow(unused_imports)]
pub use file::Issue;
#[allow(unused_imports)]
pub use schema::{Apply, Auto, Field, Kind, Section, Setting, Value};
#[allow(unused_imports)]
pub use schemes::{resolve_color, ColorRef};

use sections::{appearance, shell, cover, terminal, window};

#[derive(Clone, PartialEq, Debug)]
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

#[derive(Clone, PartialEq, Debug)]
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
    /// Paquete B: peso, cursiva, alto de linea, ancho de celda y caracteristicas de `[font]`.
    pub font_x: appearance::FontExtra,
}

impl Style {
    /// Cambio algo que obliga a rehacer las fuentes (y el atlas).
    pub fn font_differs(&self, o: &Style) -> bool {
        self.fonts != o.fonts || self.size_pt != o.size_pt || self.aliased != o.aliased || self.xterm != o.xterm || self.font_x != o.font_x
    }
}

/// Todas las opciones de `etherm.toml`. Un campo por tabla; la tabla se declara (y se registra) en
/// el archivo de su seccion. Una tabla nueva: su struct en la seccion y una linea aca.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Config {
    pub appearance: appearance::Appearance,
    pub font: appearance::Font,
    pub cursor: appearance::Cursor,
    pub window: appearance::Window,
    pub tabs: appearance::Tabs,
    pub titlebar: appearance::Titlebar,
    pub terminal: terminal::Terminal,
    pub selection: terminal::Selection,
    pub paste: terminal::Paste,
    pub highlight: terminal::Highlight,
    pub highlight_groups: terminal::HighlightGroups,
    pub highlight_tones: terminal::HighlightTones,
    pub links: terminal::Links,
    pub hints: terminal::Hints,
    pub search: terminal::Search,
    // Paquete C: campana, duracion de los comandos y disparadores.
    pub bell: terminal::Bell,
    pub commands: terminal::Commands,
    pub triggers: terminal::Triggers,
    pub keys: window::Keys,
    pub hotkey: window::Hotkey,
    pub startup: window::Startup,
    pub profiles: window::Profiles,
    pub profile_defs: window::ProfileDefs,
    pub prompt: shell::Prompt,
    pub psreadline: shell::PsReadLine,
    // Paquete D: las subtablas de [prompt] y [psreadline] (sections/shell.rs).
    pub prompt_show: shell::PromptShow,
    pub prompt_colors: shell::PromptColors,
    pub psreadline_colors: shell::PsReadLineColors,
    pub psreadline_recipes: shell::PsReadLineRecipes,
    pub cover: cover::Cover,
    pub cover_media: cover::CoverMedia,
    pub cover_effects: cover::CoverEffects,
    pub cover_info: cover::CoverInfo,
    pub cover_modules: cover::CoverModules,
    pub live: cover::Live,
    pub online: sections::online::Online,
}

/// La carpeta de la config: `ETHERM_CONFIG_DIR` (las pruebas nunca tocan la del usuario) o
/// `~/.config/etherm`.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ETHERM_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".config").join("etherm"))
}

/// Los archivos de los que depende la config cargada.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watch {
    paths: Vec<PathBuf>,
}

impl Watch {
    /// Fechas de esos archivos: si cambia algo, hay que recargar. ~15 µs por archivo.
    pub fn stamp(&self) -> Vec<Option<SystemTime>> {
        self.paths.iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
    }
}

/// Lo que deja `load_all`.
pub struct Loaded {
    pub cfg: Config,
    pub style: Style,
    /// Problemas del archivo y de lo que nombra (un esquema que no existe). Con algun error, `cfg`
    /// es la anterior (o la de por defecto al arrancar).
    pub issues: Vec<Issue>,
    pub watch: Watch,
}

impl Loaded {
    /// La linea para mostrar, si hay algo que decir (el primer error, o el primer aviso).
    pub fn message(&self) -> Option<String> {
        let first = self.issues.iter().find(|i| i.error).or(self.issues.first())?;
        let more = self.issues.len() - 1;
        Some(if more > 0 { format!("{first} (and {more} more)") } else { first.to_string() })
    }

    #[allow(dead_code)]
    pub fn has_error(&self) -> bool {
        self.issues.iter().any(|i| i.error)
    }
}

/// Lee `etherm.toml` y lo que nombra. `prev`: la ultima config buena, que queda si el archivo
/// tiene errores (al arrancar, la de por defecto).
pub fn load_all(prev: Option<&Config>) -> Loaded {
    load_with(&presets::Env::from_env(), prev)
}

pub fn load_with(env: &presets::Env, prev: Option<&Config>) -> Loaded {
    let path = env.config.as_ref().map(|d| d.join(file::FILE));
    let mut issues = Vec::new();
    // Lo que dice el TOML; `ok`: se puede usar (y mantener igual a etherm.json).
    let (mut cfg, ok) = match path.as_ref().map(std::fs::read_to_string) {
        Some(Ok(text)) => {
            let (cfg, mut found) = file::parse(&text);
            let bad = found.iter().any(|i| i.error);
            issues.append(&mut found);
            if bad {
                (prev.cloned().unwrap_or_default(), false)
            } else {
                (cfg, true)
            }
        }
        // Sin archivo (lo comun): los valores por defecto.
        Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), true),
        Some(Err(e)) => {
            issues.push(Issue { line: 0, col: 0, message: e.to_string(), error: true, file: file::FILE });
            (prev.cloned().unwrap_or_default(), false)
        }
        None => (Config::default(), false),
    };
    // etherm.json, si esta: el que se guardo ultimo gana (json.rs).
    if let (true, Some(dir)) = (ok, env.config.as_ref()) {
        if let Some(mut s) = json::sync(dir, &cfg) {
            cfg = s.cfg;
            issues.append(&mut s.issues);
        }
    }
    let mut l = resolve_with(env, cfg);
    issues.append(&mut l.issues);
    l.issues = issues;
    l
}

/// El estilo y los archivos de los que depende una config que ya se tiene (el borrador de la
/// interfaz de settings): lo mismo que `load_with` sin leer `etherm.toml`.
pub fn resolve_with(env: &presets::Env, cfg: Config) -> Loaded {
    let path = env.config.as_ref().map(|d| d.join(file::FILE));
    let mut issues = Vec::new();
    let r = presets::resolve(&cfg, env);
    for p in r.problems {
        issues.push(Issue { line: 0, col: 0, message: p, error: false, file: file::FILE });
    }
    let mut paths: Vec<PathBuf> = path.into_iter().collect();
    paths.extend(env.config.as_ref().map(|d| d.join(json::FILE)));
    if r.athanor {
        if let Some(a) = &env.athanor {
            paths.extend(["theme", "palette", "palettes.json"].iter().map(|f| a.join(f)));
        }
    }
    paths.extend(r.scheme_file);
    // El archivo de oh-my-posh de `[prompt] engine = "file"`: editarlo se ve en las pestañas.
    if cfg.prompt.engine == shell::Engine::File {
        paths.extend(crate::shell::prompt::config_file(&cfg).ok());
    }
    Loaded { cfg, style: r.style, issues, watch: Watch { paths } }
}

/// La config y el estilo, sin mas (las pruebas y lo que no muestra problemas).
#[allow(dead_code)]
pub fn load() -> (Config, Style) {
    let l = load_all(None);
    (l.cfg, l.style)
}

/// Que cambio entre dos configs: lo que hay que rehacer y las claves.
pub fn diff(a: &Config, b: &Config) -> (Apply, Vec<&'static str>) {
    let mut apply = Apply::NONE;
    let mut keys = Vec::new();
    if a == b {
        return (apply, keys);
    }
    for s in sections::all() {
        if (s.get)(a) != (s.get)(b) {
            apply |= s.apply;
            keys.push(s.key);
        }
    }
    (apply, keys)
}

/// La config de una pestaña con el perfil `profile`: las tablas de opciones que tiene
/// `[profile.<id>]` (`[profile.lab.appearance] scheme = "..."`) pisan las de `cfg` (plan §3.1). Lo
/// demas del perfil (`command`, `cwd`, `env`...) no son opciones y se ignora aca (ver pty.rs).
pub fn effective(cfg: &Config, profile: &str) -> Config {
    let mut out = cfg.clone();
    if let Some(p) = cfg.profile_defs.profile.get(profile) {
        apply_overrides(&mut out, "", p);
    }
    out
}

/// El perfil pisa alguna opcion (si no, sus pestañas usan el estilo de la ventana tal cual).
pub fn has_overrides(cfg: &Config, profile: &str) -> bool {
    let Some(p) = cfg.profile_defs.profile.get(profile) else { return false };
    let mut c = cfg.clone();
    apply_overrides(&mut c, "", p);
    c != *cfg
}

fn apply_overrides(cfg: &mut Config, prefix: &str, v: &Value) {
    for (k, val) in v.entries() {
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        // En la raiz del perfil solo cuentan las tablas (sus campos propios no son opciones).
        match file::lookup(&key) {
            Some(s) if !prefix.is_empty() => {
                let _ = (s.set)(cfg, val);
            }
            _ => {
                if matches!(val, Value::Table(_)) && key != "profile" {
                    apply_overrides(cfg, &key, val);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-test-cfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Sin archivo, con uno de valores por defecto o con uno vacio: lo mismo que etherm-v0.3.0
    /// (el preset `auto`, ver presets.rs).
    #[test]
    fn no_file_and_defaults_file_are_the_same() {
        let d = dir("same");
        let env = presets::Env { config: Some(d.clone()), ..Default::default() };
        let none = load_with(&env, None);
        assert!(none.issues.is_empty() && none.cfg == Config::default());
        std::fs::write(d.join(file::FILE), file::print_config(&Config::default(), true)).unwrap();
        let full = load_with(&env, None);
        assert!(full.issues.is_empty(), "{:?}", full.issues);
        assert!(full.cfg == none.cfg && full.style == none.style);
        std::fs::write(d.join(file::FILE), "").unwrap();
        assert!(load_with(&env, None).style == none.style);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bad_file_keeps_the_previous_config() {
        let d = dir("bad");
        let env = presets::Env { config: Some(d.clone()), ..Default::default() };
        std::fs::write(d.join(file::FILE), "[window]\ncols = 100\n").unwrap();
        let good = load_with(&env, None);
        assert_eq!(good.style.cols, 100);
        std::fs::write(d.join(file::FILE), "[window]\ncols = \"wide\"\n").unwrap();
        let bad = load_with(&env, Some(&good.cfg));
        assert!(bad.has_error() && bad.style.cols == 100);
        assert!(bad.message().unwrap().starts_with("etherm.toml:2:8: window.cols"), "{:?}", bad.message());
        let (apply, keys) = diff(&Config::default(), &good.cfg);
        assert_eq!(keys, ["window.cols"]);
        assert!(apply.has(Apply::RESTART));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `[profile.lab.appearance] scheme` pisa el esquema solo para ese perfil; sus campos propios
    /// (`command`) no son opciones.
    #[test]
    fn profile_overrides() {
        let (cfg, issues) = file::parse("[profile.lab]\ncommand = \"ssh lab\"\n[profile.lab.appearance]\nscheme = \"dark-plus\"\n[profile.lab.font]\nsize = 14\n");
        assert!(issues.is_empty(), "{issues:?}");
        let e = effective(&cfg, "lab");
        assert_eq!(e.appearance.scheme, Auto::Set("dark-plus".into()));
        assert_eq!(e.font.size, Auto::Set(14.0));
        assert!(has_overrides(&cfg, "lab") && !has_overrides(&cfg, "pwsh"));
        assert!(effective(&cfg, "pwsh") == cfg);
    }
}
