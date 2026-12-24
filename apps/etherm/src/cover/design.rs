//! Un diseño: una carpeta con un `design.json` y sus archivos (imagenes, shaders), para cambiar la
//! estetica sin tocar Etherm (docs/etherm-designs.md).
//!
//! - `cover`: capas con su lugar en la grilla (textos con datos del equipo, numeros grandes, barras,
//!   cajas, lineas tipo fastfetch, imagenes con transiciones o shaders). Los textos se escriben una
//!   vez; las imagenes son imagenes vivas (live.rs).
//! - `overlay`: shaders sobre la terminal entera (overlay.rs).
//!
//! Se lee de nuevo en cada pestaña. Con un error, la pestaña dice cual y donde en vez del cover;
//! `--check-design` (check.rs) dice todos y saca fotos.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value as J};

use super::anim::{Pass, Spec};
use super::athanor;
use super::fetch::{self, Art, MediaPlan, Src, Want};
use super::fx::{self, Code};
use super::info::{self, Ctx};
use super::live;
use super::media;
use super::style::Fit;
use crate::config::schemes::resolve_color;
use crate::config::sections::cover as cs;
use crate::config::{Config, Palette};

pub const FILE: &str = "design.json";
/// La clave del cover en `design.json`, y la de antes (`"splash"`), que se sigue leyendo.
pub const KEY: &str = "cover";
pub const OLD_KEY: &str = "splash";

/// Un problema del diseño: donde (`cover.layers[2].color`) y que.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub at: String,
    pub text: String,
    /// Error (no se dibuja) o aviso.
    pub error: bool,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.at.is_empty() {
            write!(f, "{}", self.text)
        } else {
            write!(f, "{}: {}", self.at, self.text)
        }
    }
}

pub struct Design {
    pub dir: PathBuf,
    pub root: Map<String, J>,
    /// Cambia si cambia cualquier archivo de la carpeta.
    pub stamp: u64,
    /// Donde esta el cover: `KEY`, o `OLD_KEY` en un diseño de antes (sin `KEY`).
    key: &'static str,
    colors: HashMap<String, u32>,
    pal: Palette,
    /// El modo con que se leyo (uno de `modes` o uno de `GENERIC`); vacio: el diseño sin modos.
    pub mode: String,
    /// La pasada que redibuja lo que hizo el overlay (ASCII, dither, puntos), si el modo la pide.
    pub post: Option<Post>,
}

// --- Los modos de render ---

/// Los modos que andan con cualquier diseño: (clave, nombre, ayuda). `original` no cambia nada.
pub const GENERIC: [(&str, &str, &str); 4] = [
    ("original", "Original", "as the design draws it"),
    ("ascii", "ASCII", "letters by brightness"),
    ("dither", "Dither", "a few colors, pixel art"),
    ("dots", "Dots", "round dots by brightness"),
];

/// Como se redibuja el overlay en un modo generico (render.hlsl).
#[derive(Clone, Debug, PartialEq)]
pub struct Post {
    /// 1 ASCII, 2 dither, 3 puntos.
    pub kind: u8,
    /// Un color para todo (ASCII y puntos de un color; dither de dos: el fondo y este).
    pub tint: Option<u32>,
    /// Cuanto mas grande que de fabrica (1).
    pub size: f64,
    /// Dither: niveles por canal (2 a 8); 0: los 16 colores del esquema.
    pub levels: u32,
    /// Donde esta el dibujo (`art_of`): fuera de eso queda lo que dibujo el overlay (el panel).
    pub art: String,
}

impl Post {
    pub fn generic(name: &str) -> Option<Post> {
        let kind = match name {
            "ascii" => 1,
            "dither" => 2,
            "dots" => 3,
            _ => return None,
        };
        Some(Post { kind, tint: None, size: 1.0, levels: 5, art: String::new() })
    }

    /// Las imagenes del cover (que no pasan por el overlay) con el estilo mas parecido de
    /// `[cover.media]` (style.rs).
    fn restyle(&self, cfg: &mut Config) {
        use crate::config::schemes::ColorRef;
        use crate::config::schema::Auto::Set;
        let m = &mut cfg.cover_media;
        let tint = self.tint.map(|c| Set(ColorRef::Rgb(c)));
        match self.kind {
            1 => m.render = Set(cs::Render::Ascii),
            3 => m.render = Set(cs::Render::Braille),
            _ => {
                (m.render, m.dither) = (Set(cs::Render::Pixels), Set(cs::Dither::Bayer4));
                m.colors = Set(if self.levels == 0 { cs::Colors::Scheme } else { cs::Colors::Levels });
                m.levels = self.levels.clamp(2, 16) as u8;
            }
        }
        if let Some(t) = tint {
            m.colors = Set(if self.kind == 2 { cs::Colors::Duotone } else { cs::Colors::Mono });
            m.color = t;
        }
    }

    /// Las constantes del shader.
    fn params(&self) -> String {
        let mut s = format!("#define MODE {}\n#define SIZE ({:?})\n#define LEVELS {}\n", self.kind, self.size, self.levels);
        if let Some(c) = self.tint {
            let [r, g, b, _] = fx::rgba(c);
            let _ = writeln!(s, "#define TINT float3({r:?}, {g:?}, {b:?})");
        }
        s.push_str(&self.art);
        s
    }
}

/// Donde esta el dibujo del cover, para que un modo generico no toque lo que el overlay escribe en
/// el panel (una altura, un rumbo, un reloj, la raya que lo separa): hasta `GAP` celdas antes de la
/// primera capa que hay a la derecha de las celdas marca (`{##1a17NN}`, las que usan los shaders
/// para ubicarse), o antes de la primera que hay debajo. Una por juego de marcas: `ART_1A` (el cover ancho) y `ART_1B` (el angosto), en
/// celdas desde la marca 1 (izquierda, arriba, derecha, abajo). `ART_ANY`, sin marcas a la vista: a la
/// izquierda de la capa que este mas a la izquierda (sin contar la columna 1), desde el principio de
/// la grilla. Sin capas al costado no hay limite: todo es dibujo.
///
/// Una capa en blanco (la que marca el ancho) o que empieza en las primeras `ART_MIN` columnas del
/// dibujo (una tira escondida que el overlay lee, como los digitos del arbol) no es el borde del panel:
/// con ella el dibujo quedaba de una columna.
fn art_of(cover: Option<&J>) -> String {
    const FAR: i64 = 1000;
    // La raya o el borde que un overlay dibuja junto al panel es del panel.
    const GAP: i64 = 2;
    const ART_MIN: i64 = 8;
    let layers = cover.and_then(|c| c.get("layers")).and_then(J::as_array).map(Vec::as_slice).unwrap_or_default();
    // (columna, fila, desde, hasta, marca: (0x1a o 0x1b, su numero), en blanco) de cada capa con `at` positivo.
    type Layer = (i64, i64, [i64; 2], [i64; 2], Option<(u8, i64)>, bool);
    let pair = |l: &J, k: &str, or: [i64; 2]| match l.get(k).and_then(J::as_array).map(Vec::as_slice) {
        Some([a, b]) => [a.as_i64().unwrap_or(or[0]), b.as_i64().unwrap_or(or[1])],
        _ => or,
    };
    let mark = |l: &J| -> Option<(u8, i64)> {
        let t = match l.get("text")? {
            J::Array(a) => a.first()?.as_str()?,
            J::String(s) => s.as_str(),
            _ => return None,
        };
        let h = t.trim_start().strip_prefix("{##")?.get(..6)?;
        let v = u32::from_str_radix(h, 16).ok()?;
        let (r, g, b) = ((v >> 16) as u8, (v >> 8) as u8, (v & 0xFF) as i64);
        (matches!(r, 0x1a | 0x1b) && g == 0x17 && (1..=40).contains(&b)).then_some((r, b))
    };
    let blank = |l: &J| match l.get("text") {
        Some(J::String(s)) => s.trim().is_empty(),
        Some(J::Array(a)) => a.iter().all(|x| x.as_str().is_some_and(|s| s.trim().is_empty())),
        _ => false,
    };
    let all: Vec<Layer> = layers
        .iter()
        .filter(|l| l.get("type").and_then(J::as_str) != Some("image"))
        .filter_map(|l| {
            let [c, r] = pair(l, "at", [1, 1]);
            (c >= 1 && r >= 1).then(|| (c, r, pair(l, "from", [0, 0]), pair(l, "upto", [FAR, FAR]), mark(l), blank(l)))
        })
        .collect();
    let together = |a: &Layer, b: &Layer| (0..2).all(|i| a.2[i].max(b.2[i]) <= a.3[i].min(b.3[i]));
    let mut out = String::new();
    for kind in [0x1a, 0x1b] {
        let Some(m) = all.iter().find(|l| l.4.is_some_and(|k| k.0 == kind)) else { continue };
        let row1 = m.1 - (m.4.map_or(1, |k| k.1) - 1);
        let side: Vec<&Layer> = all.iter().filter(|l| l.4.is_none() && !l.5 && together(m, l)).collect();
        let Some(top) = side.iter().map(|l| l.1).min() else { continue };
        let left = side.iter().map(|l| l.0).filter(|c| *c >= m.0 + ART_MIN).min();
        let r = if let Some(left) = left {
            [0, -FAR, (left - m.0 - GAP).max(1), FAR]
        } else if top > row1 {
            [-FAR, -FAR, FAR, (top - row1 - GAP).max(1)]
        } else {
            continue;
        };
        let _ = writeln!(out, "#define ART_{kind:X} float4({}, {}, {}, {})", r[0], r[1], r[2], r[3]);
    }
    if let Some(left) = all.iter().filter(|l| l.4.is_none() && !l.5 && l.0 >= 1 + ART_MIN).map(|l| l.0).min() {
        let _ = writeln!(out, "#define ART_ANY float4(0, -{FAR}, {}, {FAR})", (left - 1 - GAP).max(1));
    }
    out
}

/// Los modos propios de un diseño (clave y nombre, en orden) y el de fabrica. Lo lee settings en cada
/// cuadro: se guarda el ultimo mientras el archivo no cambie.
pub fn modes_of(dir: &Path) -> (Vec<(String, String)>, String) {
    // La fecha sola no alcanza: dos escrituras en el mismo tick del disco dejan la misma (paso en el CI).
    type Seen = (PathBuf, Option<(std::time::SystemTime, u64)>, (Vec<(String, String)>, String));
    static LAST: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    let at = std::fs::metadata(dir.join(FILE)).and_then(|m| Ok((m.modified()?, m.len()))).ok();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((d, t, v)) = last.as_ref() {
        if d == dir && *t == at && at.is_some() {
            return v.clone();
        }
    }
    let v = read_modes(dir);
    *last = Some((dir.to_path_buf(), at, v.clone()));
    v
}

/// El nombre de un modo en settings: el que le da el diseño, o el de uno generico.
pub fn mode_label(dir: Option<&Path>, mode: &str) -> String {
    let (own, default) = dir.map(modes_of).unwrap_or_default();
    let name = |k: &str| own.iter().find(|m| m.0 == k).map(|m| m.1.clone()).or_else(|| GENERIC.iter().find(|g| g.0 == k).map(|g| g.1.to_string()));
    match mode {
        "" | "default" => match name(&default) {
            Some(n) => format!("Default ({n})"),
            None => "Default".into(),
        },
        m => name(m).unwrap_or_else(|| m.to_string()),
    }
}

fn read_modes(dir: &Path) -> (Vec<(String, String)>, String) {
    let Ok(J::Object(root)) = std::fs::read_to_string(dir.join(FILE)).map_err(|_| ()).and_then(|t| serde_json::from_str::<J>(t.trim_start_matches('\u{feff}')).map_err(|_| ())) else {
        return (Vec::new(), String::new());
    };
    let list: Vec<(String, String)> = root
        .get("modes")
        .and_then(J::as_object)
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.get("label").and_then(J::as_str).unwrap_or(k).to_string())).collect())
        .unwrap_or_default();
    let default = default_mode(&root);
    (list, default)
}

/// El modo de fabrica: `"mode"`, o el primero de `"modes"`.
fn default_mode(root: &Map<String, J>) -> String {
    let modes = root.get("modes").and_then(J::as_object);
    root.get("mode")
        .and_then(J::as_str)
        .filter(|m| modes.is_some_and(|x| x.contains_key(*m)) || GENERIC.iter().any(|g| g.0 == *m))
        .map(str::to_string)
        .or_else(|| modes.and_then(|m| m.keys().next().cloned()))
        .unwrap_or_default()
}

/// El modo que va con el diseño `name` segun la config: el que recuerda ese diseño
/// (`[cover.render_by_design]`), o `[cover] render`. Vacio: el de fabrica del diseño.
pub fn mode_for(cfg: &Config, name: &str) -> String {
    remembered(cfg, name).unwrap_or_else(|| cfg.cover.render.trim().to_lowercase())
}

/// El modo de un diseño que no es el del cover (puesto solo como overlay): el que recuerda para el
/// (`[cover.render_by_design]`), nunca el `[cover] render` de todos. Vacio: el de fabrica.
pub fn own_mode(cfg: &Config, name: &str) -> String {
    remembered(cfg, name).unwrap_or_default()
}

/// El modo que recuerda el diseño `name` en `[cover.render_by_design]`.
fn remembered(cfg: &Config, name: &str) -> Option<String> {
    let name = name.trim();
    let own = cfg.cover.render_by_design.entries().iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).and_then(|(_, v)| v.as_str());
    own.map(|m| m.trim().to_lowercase())
}

/// Junta `patch` en `into` como un JSON merge patch (RFC 7396): las tablas se juntan clave por clave,
/// `null` borra y lo demas (listas incluidas) reemplaza.
fn merge(into: &mut Map<String, J>, patch: &Map<String, J>) {
    for (k, v) in patch {
        match (into.get_mut(k), v) {
            (_, J::Null) => drop(into.remove(k)),
            (Some(J::Object(a)), J::Object(b)) => merge(a, b),
            _ => drop(into.insert(k.clone(), v.clone())),
        }
    }
}

/// Lo que un modo cambia del diseño: todo menos lo suyo (`label`, `from`, `render`).
const MODE_OWN: [&str; 3] = ["label", "from", "render"];

/// Aplica el modo `want` a `root` (y le saca `modes` y `mode`). Devuelve el modo que quedo y lo que
/// pide de pasada generica (`"ascii"`, o el `"render"` del modo, sin leer: sus colores pueden ser
/// del modo); los problemas, en `issues`.
fn apply_mode(root: &mut Map<String, J>, want: &str, issues: &mut Vec<Issue>) -> (String, Option<(String, J)>) {
    let modes = match root.remove("modes") {
        Some(J::Object(m)) => m,
        None | Some(J::Null) => Map::new(),
        Some(_) => {
            issues.push(Issue { at: "modes".into(), text: "expected an object { \"name\": { \"label\", ... } }".into(), error: true });
            Map::new()
        }
    };
    let mut fake = root.clone();
    fake.insert("modes".into(), J::Object(modes.clone()));
    let default = default_mode(&fake);
    if let Some(m) = root.remove("mode") {
        if !m.as_str().is_some_and(|m| modes.contains_key(m) || Post::generic(m).is_some() || m == "original") {
            issues.push(Issue { at: "mode".into(), text: format!("{m} is not one of \"modes\" (nor original, ascii, dither, dots)"), error: false });
        }
    }
    // El modo propio que redibujan los genericos (el realista es mejor fuente que uno de letras).
    let under = match root.remove("generic") {
        None | Some(J::Null) => default.clone(),
        Some(J::String(g)) if modes.contains_key(&g) => g,
        Some(g) => {
            issues.push(Issue { at: "generic".into(), text: format!("{g} is not one of \"modes\""), error: false });
            default.clone()
        }
    };
    let want = want.trim();
    let generic = |n: &str| GENERIC.iter().any(|(k, _, _)| *k == n);
    let name = if want.is_empty() || want == "default" {
        default.clone()
    } else if modes.contains_key(want) || generic(want) {
        want.to_string()
    } else {
        let mut all: Vec<&str> = modes.keys().map(String::as_str).collect();
        all.extend(GENERIC.iter().map(|(k, _, _)| *k).filter(|k| !modes.contains_key(*k)));
        issues.push(Issue { at: "render".into(), text: format!("no mode {want:?} (here: {}): the default is used", all.join(", ")), error: false });
        default.clone()
    };
    // Un modo generico sin modo propio con ese nombre va sobre el de fabrica.
    let (own, mut post) = match modes.get(&name) {
        Some(_) => (name.clone(), None),
        None if name.is_empty() => (String::new(), None),
        None => (under.clone(), Some(("render".to_string(), J::String(name.clone())))),
    };
    if let Some(m) = modes.get(&own) {
        let at = format!("modes.{own}");
        let Some(m) = m.as_object() else {
            issues.push(Issue { at, text: "expected an object { }".into(), error: true });
            return (name, post);
        };
        // `from`: primero lo de otro modo (uno solo, sin cadenas).
        if let Some(f) = m.get("from") {
            match f.as_str().and_then(|f| modes.get(f)).and_then(J::as_object) {
                Some(base) if f.as_str() != Some(own.as_str()) => merge(root, &strip(base)),
                _ => issues.push(Issue { at: format!("{at}.from"), text: format!("{f} is not another of \"modes\""), error: true }),
            }
        }
        merge(root, &strip(m));
        // El suyo, salvo que se haya pedido uno generico encima.
        if let (Some(r), true) = (m.get("render").filter(|r| !r.is_null()), post.is_none()) {
            post = Some((format!("{at}.render"), r.clone()));
        }
        if m.get("label").is_some_and(|l| !l.is_string()) {
            issues.push(Issue { at: format!("{at}.label"), text: "expected a text".into(), error: false });
        }
    }
    (name, post)
}

/// Un modo sin sus claves propias: lo que se junta con el diseño.
fn strip(m: &Map<String, J>) -> Map<String, J> {
    m.iter().filter(|(k, _)| !MODE_OWN.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// `"render"` de un modo: `"ascii"` o `{ "type": "ascii", "tint": "gold", "size": 2, "levels": 4 }`.
fn post_of(v: &J, d: &Design) -> Result<Option<Post>, String> {
    const WANT: &str = "original, ascii, dither, dots, or { \"type\", \"tint\", \"size\", \"levels\" }";
    let (name, o) = match v {
        J::String(s) => (s.as_str(), None),
        J::Object(o) => (o.get("type").and_then(J::as_str).ok_or_else(|| format!("expected {WANT}"))?, Some(o)),
        _ => return Err(format!("expected {WANT}")),
    };
    if name == "original" {
        return Ok(None);
    }
    let mut p = Post::generic(name).ok_or_else(|| format!("{name:?}: expected {WANT}"))?;
    if let Some(o) = o {
        for (k, v) in o {
            match k.as_str() {
                "type" => {}
                "tint" => p.tint = Some(d.color(v).ok_or_else(|| format!("tint: {v} is not a color"))?),
                "size" => p.size = v.as_f64().filter(|n| (0.5..=8.0).contains(n)).ok_or("size: expected a number from 0.5 to 8")?,
                "levels" => p.levels = v.as_u64().filter(|n| *n == 0 || (2..=8).contains(n)).ok_or("levels: expected 0 (the scheme's 16 colors) or 2 to 8")? as u32,
                k if k.starts_with(['$', '_']) => {}
                k => return Err(format!("unknown key {k} (here: type, tint, size, levels)")),
            }
        }
    }
    Ok(Some(p))
}

/// La carpeta de los diseños.
pub fn home() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("designs"))
}

/// Los diseños que hay.
pub fn list() -> Vec<String> {
    let mut v: Vec<String> = home()
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|r| r.filter_map(|e| e.ok()).filter(|e| e.path().join(FILE).is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// Que es un diseño, para las listas de settings: Design muestra los covers y Live overlay los efectos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Tiene cover (capas: el texto, el panel, las celdas marca), con o sin overlay propio.
    Cover,
    /// Solo overlay: dibuja sobre la terminal (una mascota, agua, un rastro del cursor), sin cover.
    Effect,
}

/// Que es el diseño de `design.json` (su texto). `None`: no se puede leer (un JSON roto) o no tiene
/// ni cover ni overlay.
///
/// - `"live": true` lo hace un efecto aunque tenga cover (lo dice quien lo hizo).
/// - Un cover con capas (en la raiz o en alguno de sus `modes`) lo hace un cover, aunque tambien
///   traiga overlay: es el que dibuja su arte.
/// - Sin capas y con `overlay`: un efecto.
pub fn role_of(text: &str) -> Option<Role> {
    let Ok(J::Object(root)) = serde_json::from_str::<J>(text.trim_start_matches('\u{feff}')) else { return None };
    if root.get("live").and_then(J::as_bool) == Some(true) {
        return Some(Role::Effect);
    }
    let modes: Vec<&Map<String, J>> = root.get("modes").and_then(J::as_object).map(|m| m.values().filter_map(J::as_object).collect()).unwrap_or_default();
    let all = || std::iter::once(&root).chain(modes.iter().copied());
    let layers = |o: &Map<String, J>| [KEY, OLD_KEY].iter().any(|k| o.get(*k).and_then(|c| c.get("layers")).and_then(J::as_array).is_some_and(|l| !l.is_empty()));
    if all().any(layers) {
        return Some(Role::Cover);
    }
    let overlay = |o: &Map<String, J>| o.get("overlay").is_some_and(|v| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()));
    all().any(overlay).then_some(Role::Effect)
}

/// `role_of` de la carpeta de un diseño. Settings lo pide al armar sus listas y al dibujar la fila:
/// se guarda por carpeta mientras sus archivos no cambien (`stamp`, con fechas y tamaños).
pub fn role(dir: &Path) -> Option<Role> {
    static SEEN: std::sync::Mutex<Option<HashMap<PathBuf, (u64, Option<Role>)>>> = std::sync::Mutex::new(None);
    let now = stamp(dir);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let map = seen.get_or_insert_with(HashMap::new);
    if let Some((s, r)) = map.get(dir) {
        if *s == now && now != 0 {
            return *r;
        }
    }
    let r = std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| role_of(&t));
    map.insert(dir.to_path_buf(), (now, r));
    r
}

/// La carpeta de `name`: un nombre de `designs`, o la ruta de una carpeta (o de su design.json).
pub fn find(name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let by_name = home().map(|h| h.join(name)).filter(|d| d.join(FILE).is_file());
    by_name.or_else(|| {
        let p = fetch::expand_path(name);
        if p.is_file() {
            p.parent().map(Path::to_path_buf)
        } else {
            p.join(FILE).is_file().then_some(p)
        }
    })
}

/// Los nombres, fechas y tamaños de los archivos de la carpeta y de las de adentro (shaders, imagenes), en
/// un numero. Hasta tres niveles y mil archivos: se mira seguido. De una carpeta no cuenta la fecha:
/// Windows la pone al dia un rato despues, y el diseño se recargaba otra vez sin que nadie lo tocara.
pub fn stamp(dir: &Path) -> u64 {
    let mut s = 0u64;
    let mut left = 1000;
    stamp_in(dir, 3, &mut left, &mut s);
    s
}

fn stamp_in(dir: &Path, deep: u32, left: &mut u32, sum: &mut u64) {
    let mut s = *sum;
    for e in std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()) {
        if *left == 0 {
            break;
        }
        *left -= 1;
        let Ok(m) = e.metadata() else { continue };
        for b in e.file_name().as_encoded_bytes() {
            s = (s ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
        if m.is_dir() {
            if deep > 1 {
                stamp_in(&e.path(), deep - 1, left, &mut s);
            }
            continue;
        }
        let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
        s = s.wrapping_mul(0x100_0000_01b3) ^ t.wrapping_add(m.len() << 44);
    }
    *sum = s;
}

/// Los archivos de una lista de imagenes: rutas, carpetas y patrones (`carpeta/*.png`).
fn files(dir: &Path, names: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for n in names {
        let p = dir.join(fetch::expand_path(n));
        if p.is_dir() {
            out.extend(media::folder(&p));
        } else if n.contains('*') {
            let (Some(parent), Some(pat)) = (p.parent(), p.file_name().map(|f| f.to_string_lossy().to_lowercase())) else { continue };
            let Ok(re) = regex::Regex::new(&format!("^{}$", regex::escape(&pat).replace(r"\*", ".*"))) else { continue };
            out.extend(media::folder(parent).into_iter().filter(|f| f.file_name().is_some_and(|f| re.is_match(&f.to_string_lossy().to_lowercase()))));
        } else if p.is_file() {
            out.push(p);
        }
    }
    out
}

/// Las pasadas de la transicion `dust`.
pub fn dust_passes() -> Vec<Pass> {
    ["scatter", "draw"].iter().map(|e| Pass { entry: e.to_string(), groups: [0; 3] }).collect()
}

/// Una tabla del JSON que anota que claves se leyeron, para avisar de las que no existen.
struct Obj<'a> {
    o: &'a Map<String, J>,
    at: String,
    used: RefCell<Vec<&'static str>>,
    issues: &'a RefCell<Vec<Issue>>,
}

impl<'a> Obj<'a> {
    fn new(o: &'a Map<String, J>, at: impl Into<String>, issues: &'a RefCell<Vec<Issue>>) -> Self {
        Self { o, at: at.into(), used: RefCell::new(Vec::new()), issues }
    }

    fn path(&self, k: &str) -> String {
        if self.at.is_empty() {
            k.to_string()
        } else {
            format!("{}.{k}", self.at)
        }
    }

    fn issue(&self, k: &str, text: impl Into<String>, error: bool) {
        self.issues.borrow_mut().push(Issue { at: self.path(k), text: text.into(), error });
    }

    fn get(&self, k: &'static str) -> Option<&'a J> {
        self.used.borrow_mut().push(k);
        self.o.get(k).filter(|v| !v.is_null())
    }

    fn want<T>(&self, k: &'static str, what: &str, f: impl Fn(&'a J) -> Option<T>) -> Option<T> {
        let v = self.get(k)?;
        let r = f(v);
        if r.is_none() {
            self.issue(k, format!("expected {what}, not {v}"), true);
        }
        r
    }

    fn num(&self, k: &'static str, default: f64, lo: f64, hi: f64) -> f64 {
        self.want(k, &format!("a number from {lo} to {hi}"), |v| v.as_f64().filter(|n| (lo..=hi).contains(n))).unwrap_or(default)
    }

    fn int(&self, k: &'static str, default: i64, lo: i64, hi: i64) -> i64 {
        self.want(k, &format!("a whole number from {lo} to {hi}"), |v| v.as_i64().filter(|n| (lo..=hi).contains(n))).unwrap_or(default)
    }

    fn flag(&self, k: &'static str, default: bool) -> bool {
        self.want(k, "true or false", J::as_bool).unwrap_or(default)
    }

    fn text(&self, k: &'static str) -> Option<&'a str> {
        self.want(k, "a text", J::as_str)
    }

    fn one_of(&self, k: &'static str, options: &[&'static str]) -> &'static str {
        self.want(k, &format!("one of {}", options.join(", ")), |v| options.iter().find(|o| v.as_str() == Some(o)).copied()).unwrap_or(options[0])
    }

    /// Un texto o una lista de textos.
    fn texts(&self, k: &'static str) -> Vec<String> {
        self.want(k, "a text or a list of texts", |v| match v {
            J::String(s) => Some(vec![s.clone()]),
            J::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string)).collect(),
            _ => None,
        })
        .unwrap_or_default()
    }

    fn obj(&self, k: &'static str) -> Option<Obj<'a>> {
        self.want(k, "an object { }", J::as_object).map(|o| Obj::new(o, self.path(k), self.issues))
    }

    fn size(&self, k: &'static str) -> Option<[i64; 2]> {
        self.want(k, "[columns, rows]", |v| match v.as_array()?.as_slice() {
            [a, b] => Some([a.as_i64().filter(|n| (0..=1000).contains(n))?, b.as_i64().filter(|n| (0..=1000).contains(n))?]),
            _ => None,
        })
    }

    /// Avisa de las claves que nadie leyo.
    fn done(&self) {
        let used = self.used.borrow();
        for k in self.o.keys().filter(|k| !k.starts_with(['$', '_']) && !used.contains(&k.as_str())) {
            let mut known: Vec<&str> = used.clone();
            known.sort_unstable();
            known.dedup();
            self.issue(k, format!("unknown key (here: {})", known.join(", ")), false);
        }
    }
}

impl Design {
    /// Lee el diseño de `dir` en su modo de fabrica. `pal`: los colores de la terminal, para los que
    /// dependen de ella.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load(dir: &Path, pal: &Palette) -> Result<(Design, Vec<Issue>), Issue> {
        Self::load_mode(dir, pal, "")
    }

    /// Lee el diseño en el modo `mode` (uno de sus `modes` o de `GENERIC`; vacio o uno que no tiene:
    /// el de fabrica, con un aviso).
    pub fn load_mode(dir: &Path, pal: &Palette, mode: &str) -> Result<(Design, Vec<Issue>), Issue> {
        let path = dir.join(FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| Issue { at: String::new(), text: format!("{}: {e}", path.display()), error: true })?;
        let root: J = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
            let m = e.to_string();
            Issue { at: format!("{FILE}:{}:{}", e.line(), e.column()), text: m.split(" at line ").next().unwrap_or(&m).to_string(), error: true }
        })?;
        let J::Object(mut root) = root else { return Err(Issue { at: FILE.into(), text: "expected an object { }".into(), error: true }) };
        let mut found = Vec::new();
        let (mode, post) = apply_mode(&mut root, mode, &mut found);
        let key = if !root.contains_key(KEY) && root.contains_key(OLD_KEY) { OLD_KEY } else { KEY };
        let mut d = Design { dir: dir.to_path_buf(), root, stamp: stamp(dir), key, colors: HashMap::new(), pal: pal.clone(), mode, post: None };
        let issues = RefCell::new(found);
        {
            let root = d.root.clone();
            let top = Obj::new(&root, "", &issues);
            for k in ["name", "about", KEY, "overlay"] {
                top.get(k);
            }
            top.flag("live", false);
            if root.contains_key(OLD_KEY) {
                top.get(OLD_KEY);
                if key == KEY {
                    top.issue(OLD_KEY, format!("ignored: it is the old name of \"{KEY}\", which is here too"), false);
                }
            }
            if let Some(c) = top.obj("colors") {
                // En orden: un color puede usar los de arriba.
                for (k, v) in c.o {
                    match d.color(v) {
                        Some(x) => drop(d.colors.insert(k.clone(), x)),
                        None => c.issue(k, format!("{v} is not a color"), true),
                    }
                }
            }
            top.done();
        }
        if let Some((at, v)) = post {
            match post_of(&v, &d) {
                Ok(p) => d.post = p.map(|p| Post { art: art_of(d.cover()), ..p }),
                Err(e) => issues.borrow_mut().push(Issue { at, text: e, error: true }),
            }
        }
        Ok((d, issues.into_inner()))
    }

    /// El cover del diseño (`"cover"`, o `"splash"` en uno de antes).
    pub fn cover(&self) -> Option<&J> {
        self.root.get(self.key)
    }

    /// `#rrggbb`, uno de `colors`, `fg`, `accent`, `ansi:3`, `green`, `athanor:active` (la paleta de
    /// athanor), o una lista: el primero que exista.
    fn color(&self, v: &J) -> Option<u32> {
        match v {
            J::Array(a) => a.iter().find_map(|x| self.color(x)),
            J::String(s) => self.color_named(s),
            _ => None,
        }
    }

    fn color_named(&self, s: &str) -> Option<u32> {
        if let Some(c) = self.colors.get(s.trim()) {
            return Some(*c);
        }
        if let Some(k) = s.trim().strip_prefix("athanor:") {
            return athanor_color(k);
        }
        fetch::color_name(s).map(|r| resolve_color(&r, &self.pal))
    }

    /// `params` en HLSL: numeros, listas (float2 a float4) y colores (float3).
    fn params(&self, o: &Obj) -> String {
        let mut out = String::new();
        for (k, v) in o.o {
            let ok_name = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !k.starts_with(|c: char| c.is_ascii_digit());
            let hlsl = match v {
                J::Number(n) => n.as_f64().map(|n| format!("({n:?})")),
                J::Bool(b) => Some((*b as u32).to_string()),
                J::Array(a) if (2..=4).contains(&a.len()) && a.iter().all(J::is_number) => Some(format!("float{}({})", a.len(), a.iter().map(|x| format!("{:?}", x.as_f64().unwrap_or(0.0))).collect::<Vec<_>>().join(", "))),
                _ => self.color(v).map(|c| {
                    let [r, g, b, _] = fx::rgba(c);
                    format!("float3({r:?}, {g:?}, {b:?})")
                }),
            };
            match hlsl.filter(|_| ok_name) {
                // #define: el shader puede traer su valor por defecto con #ifndef.
                Some(h) => drop(writeln!(out, "#define {k} {h}")),
                None => o.issue(k, "expected a number, a list of 2 to 4 numbers or a color, with a name of letters, digits and _", true),
            }
        }
        out
    }

    /// `style` (las claves de `[cover.media]`) y `effects` de una imagen, como config.
    fn style(&self, o: &Obj) -> Config {
        let mut cfg = Config::default();
        if let Some(s) = o.obj("style") {
            for (k, v) in s.o {
                let v = match self.color(v) {
                    Some(c) if matches!(k.as_str(), "color" | "color2") => J::String(format!("#{c:06x}")),
                    _ => v.clone(),
                };
                let own = matches!(k.as_str(), "source" | "generator" | "width" | "height" | "fps" | "speed" | "animate");
                match crate::config::file::lookup(&format!("cover.media.{k}")).filter(|_| !own) {
                    Some(x) => {
                        if let Err(e) = crate::config::json::from_j(&v).and_then(|v| (x.set)(&mut cfg, &v)) {
                            s.issue(k, e, true);
                        }
                    }
                    None => s.issue(k, "unknown key (the ones of [cover.media]: render, colors, dither, fit, contrast...)", false),
                }
            }
        }
        if let Some(e) = o.get("effects") {
            let list = match e {
                // ["crt", {"name": "grain", "strength": 0.3}]
                J::Array(a) => J::Array(a.iter().map(|x| if x.is_string() { serde_json::json!({ "name": x }) } else { x.clone() }).collect()),
                x => x.clone(),
            };
            if let Err(e) = crate::config::json::from_j(&list).and_then(|v| set_key(&mut cfg, "cover.effect", &v)) {
                o.issue("effects", e, true);
            }
        }
        cfg
    }

    /// La imagen de una capa. None: no hay ninguna que mostrar.
    fn image(&self, o: &Obj, i: usize, cols: u16, rows: u16) -> Option<MediaPlan> {
        let mut names = o.texts("image");
        names.extend(o.texts("images"));
        let found = files(&self.dir, &names);
        if found.is_empty() && !names.is_empty() {
            o.issue("images", format!("no images at {}", names.join(", ")), false);
        }
        let shader = o.text("shader");
        let moves = o.text("transition");
        let always = shader.is_some();
        let params = o.obj("params").map(|p| self.params(&p)).unwrap_or_default();
        let name = shader.or(moves).unwrap_or("dust");
        let code = if name == "cut" || (!always && found.len() < 2) {
            None
        } else {
            Code::read(&self.dir, name, params).map_err(|e| o.issue(if always { "shader" } else { "transition" }, e, true)).ok()
        };
        let mut passes: Vec<Pass> = o
            .want("passes", "a list of function names, or of { \"entry\", \"groups\": [x, y, z] }", |v| {
                v.as_array()?
                    .iter()
                    .map(|p| match p {
                        J::String(s) => Some(Pass { entry: s.clone(), groups: [0; 3] }),
                        p => {
                            let g = p.get("groups")?.as_array()?;
                            let n = |i: usize| g.get(i).and_then(J::as_u64).map(|n| n as u32);
                            Some(Pass { entry: p.get("entry")?.as_str()?.into(), groups: [n(0)?, n(1).unwrap_or(1), n(2).unwrap_or(1)] })
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if name == "dust" && passes.is_empty() {
            passes = dust_passes();
        }
        let fps = o.int("fps", if always { 30 } else { 60 }, 1, 60) as u16;
        let hold = o.num("hold", 14.0, 0.1, 86400.0);
        let mv = o.num("move", 2.6, 0.0, 60.0);
        let shuffle = o.one_of("order", &["shuffle", "sequence"]) == "shuffle";
        let state = o.int("state", 1, 1, 1 << 20) as u32;
        let tint = o.want("tint", "a color", |v| self.color(v));
        let speed = o.num("speed", 1.0, 0.1, 4.0);
        let still = o.flag("still", false);
        let mut cfg = self.style(o);
        if let Some(p) = &self.post {
            p.restyle(&mut cfg);
        }
        let fit = match cfg.cover_media.fit.or(cs::Fit::Contain) {
            cs::Fit::Contain => Fit::Contain,
            cs::Fit::Cover => Fit::Cover,
            cs::Fit::Stretch => Fit::Stretch,
        };
        if always && code.is_none() || !always && found.is_empty() {
            return None;
        }
        // Una sola, sin tinta ni shader: el archivo (un video o un GIF se mueven).
        let src = if !always && found.len() == 1 && tint.is_none() {
            Src::File(found[0].clone())
        } else {
            Src::Design(Arc::new(Spec {
                key: format!("design:{}#{i}@{:x}|{cols}x{rows}|{tint:?}|{:?}", self.dir.display(), self.stamp, self.pal),
                files: found,
                code,
                always,
                passes,
                state,
                hold_ms: (hold * 1000.0) as u32,
                move_ms: (mv * 1000.0) as u32,
                shuffle,
                tint,
                fit,
                cols,
                rows,
                fps,
                pal: self.pal.clone(),
            }))
        };
        let mut p = fetch::BASE;
        (p.width, p.height, p.render, p.dither) = (cols, rows, cs::Render::Pixels, cs::Dither::None);
        let mut m = fetch::styled(&cfg, &p, &self.pal, src);
        (m.width, m.height, m.fps, m.speed) = (cols, rows, fps, speed as f32);
        if still {
            m.animate = cs::Animate::Off;
        }
        Some(m)
    }
}

/// Pone una opcion del registro por su clave.
fn set_key(cfg: &mut Config, key: &str, v: &crate::config::schema::Value) -> Result<(), String> {
    let s = crate::config::file::lookup(key).ok_or_else(|| format!("no setting {key}"))?;
    (s.set)(cfg, v)
}

/// Un color de la paleta activa de athanor (`active`, `fg`, `dim`, `plate`...).
fn athanor_color(k: &str) -> Option<u32> {
    let dir = athanor::athanor_dir()?;
    let name = athanor::first_line(&dir.join("palette")).unwrap_or_else(|| "srcery".into());
    let all: J = serde_json::from_str(&std::fs::read_to_string(dir.join("palettes.json")).ok()?).ok()?;
    let v = all.get(name)?.get(k)?;
    // `plate` es [tinta, papel]: el claro.
    let s = v.as_str().or_else(|| v.get(1)?.as_str())?;
    u32::from_str_radix(s.strip_prefix('#')?, 16).ok()
}

// --- El cover ---

/// Los datos de los `{campos}`, leidos una vez cada uno.
struct Data<'a> {
    ctx: &'a Ctx,
}

impl Data<'_> {
    /// `{cpu.name}`, o `{cpu}` con su formato de siempre. None: no existe.
    fn field(&self, name: &str) -> Option<String> {
        let (module, field) = name.split_once('.').map(|(m, f)| (m, Some(f))).unwrap_or((name, None));
        let mut seen = self.ctx.seen.lock().unwrap_or_else(|e| e.into_inner());
        let out = seen.entry(module.to_string()).or_insert_with(|| self.ctx.module(module));
        match (out, field) {
            // Existe pero esta PC no lo da (sin bateria, sin git).
            (None, _) => cs::MODULES.iter().any(|(m, _)| *m == module).then(String::new),
            (Some(o), Some(f)) => o.fields.iter().find(|(k, _)| *k == f).map(|(_, v)| v.clone()),
            (Some(o), None) => Some(info::expand(o.format, &o.fields, |_| None)),
        }
    }
}

/// Un texto del diseño con sus datos y colores. None: solo tenia datos que esta PC no da.
fn expand(text: &str, data: &Data, color: &dyn Fn(&str) -> Option<u32>, base: &str, bad: &mut Vec<String>) -> Option<String> {
    let mut out = String::new();
    let (mut asked, mut got) = (0, 0);
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else {
            rest = &rest[i..];
            break;
        };
        let name = &after[..j];
        match name.strip_prefix('#') {
            Some("") => {
                out.push_str("\x1b[0m");
                out.push_str(base);
            }
            Some("bold") => out.push_str("\x1b[1m"),
            Some("italic") => out.push_str("\x1b[3m"),
            Some(c) => match color(c) {
                Some(c) => out.push_str(&fetch::sgr(c)),
                None => bad.push(format!("{{#{c}}} is not a color")),
            },
            None => match data.field(name) {
                Some(v) => {
                    asked += 1;
                    got += !v.is_empty() as u32;
                    out.push_str(&v.replace(info::VALUE, base));
                }
                None => bad.push(format!("{{{name}}}: no such data")),
            },
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    (asked == 0 || got > 0).then_some(out)
}

/// Parte un texto con colores en lineas de hasta `width`; cada una empieza con los colores que venian.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let used = info::width(&line);
        if used > 0 && used + 1 + info::width(word) > width {
            let mut carry = String::new();
            let mut rest = line.as_str();
            while let Some(i) = rest.find("\x1b[") {
                let end = rest[i..].find('m').map(|e| i + e + 1).unwrap_or(rest.len());
                carry.push_str(&rest[i..end]);
                rest = &rest[end..];
            }
            lines.push(std::mem::replace(&mut line, carry + word));
        } else {
            if used > 0 {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines.push(line);
    lines
}

/// Un texto en los digitos grandes de athanor (Jacquard 24): 9 filas de medios bloques.
fn big(text: &str) -> Vec<String> {
    (0..9)
        .map(|r| {
            let mut line = String::new();
            for ch in text.chars() {
                let Some((_, g)) = athanor::DIGITS.iter().find(|(c, _)| *c == ch) else {
                    line.push_str("    ");
                    continue;
                };
                for (t, u) in g[r * 2].bytes().zip(g[r * 2 + 1].bytes()) {
                    line.push(match (t == b'#', u == b'#') {
                        (true, true) => '█',
                        (true, false) => '▀',
                        (false, true) => '▄',
                        _ => ' ',
                    });
                }
            }
            line
        })
        .collect()
}

/// Donde empieza algo de `len` celdas en un lado de `all`: 1 es el principio, -1 el final, 0 el centro.
fn place(v: i64, all: i64, len: i64) -> i64 {
    match v {
        0 => (all - len) / 2 + 1,
        n if n < 0 => all - len + 2 + n,
        n => n,
    }
}

/// Lo que sale de armar un cover.
pub struct Built {
    /// None: la ventana es mas chica que `min`, o no hay nada que mostrar.
    pub bytes: Option<Vec<u8>>,
    pub issues: Vec<Issue>,
    /// La ventana mas chica en la que se ve.
    pub min: (u16, u16),
}

/// Arma el cover del diseño para una ventana de `cols` x `rows`.
pub fn build(d: &Design, ctx: &Ctx, cols: u16, rows: u16, art: &mut Art) -> Built {
    let issues = RefCell::new(Vec::new());
    let root = Obj::new(&d.root, "", &issues);
    let Some(sp) = root.obj(d.key) else { return Built { bytes: None, issues: issues.into_inner(), min: (0, 0) } };
    let min = sp.size("min").unwrap_or([20, 5]);
    let min = (min[0] as u16, min[1] as u16);
    let cursor = sp.int("cursor", 0, 0, 1000);
    let center = sp.flag("center", true);
    let layers = sp.want("layers", "a list", J::as_array).map(Vec::as_slice).unwrap_or_default();
    sp.done();

    let (w, h) = (cols as i64, rows as i64);
    let fits = cols >= min.0 && rows >= min.1;
    let data = Data { ctx };
    let color = |n: &str| d.color_named(n);
    // Lo que va en la pantalla, antes de centrarlo: (fila, columna, estilo, texto) e imagenes (fila,
    // columna, ancho, numero).
    let mut lines: Vec<(i64, i64, String, String)> = Vec::new();
    let mut images: Vec<(i64, i64, i64, u32)> = Vec::new();
    let mut bottom = 0i64;
    for (i, l) in layers.iter().enumerate() {
        let at = format!("{}.layers[{i}]", d.key);
        let Some(l) = l.as_object() else {
            issues.borrow_mut().push(Issue { at, text: "expected an object { }".into(), error: true });
            continue;
        };
        let o = Obj::new(l, at, &issues);
        // Solo si la ventana es de este tamaño o mas (o menos).
        let from = o.size("from").unwrap_or([0, 0]);
        let upto = o.size("upto").unwrap_or([1000, 1000]);
        let shows = fits && w >= from[0] && h >= from[1] && w <= upto[0] && h <= upto[1];
        let [c0, r0] = o
            .want("at", "[column, row] (1 is the first, -1 the last, 0 the center)", |v| match v.as_array()?.as_slice() {
                [a, b] => Some([a.as_i64()?, b.as_i64()?]),
                _ => None,
            })
            .unwrap_or([1, 1]);
        let paint = o.want("color", "a color", |v| d.color(v)).unwrap_or(d.pal.fg);
        let mut base = fetch::sgr(paint);
        if o.flag("bold", false) {
            base.push_str("\x1b[1m");
        }
        if o.flag("italic", false) {
            base.push_str("\x1b[3m");
        }
        let align = o.one_of("align", &["left", "center", "right"]);
        let mut out: Vec<String> = Vec::new();
        let mut bad = Vec::new();
        let mut width = 0usize;
        match o.text("type").unwrap_or("text") {
            "text" => {
                width = o.int("width", 0, 0, 1000) as usize;
                let wraps = o.flag("wrap", false);
                let lines = match o.text("file") {
                    Some(f) => match std::fs::read_to_string(d.dir.join(f)) {
                        Ok(t) => t.lines().map(str::to_string).collect(),
                        Err(e) => {
                            o.issue("file", format!("{f}: {e}"), true);
                            Vec::new()
                        }
                    },
                    None => o.texts("text"),
                };
                for t in lines {
                    let Some(t) = expand(&t, &data, &color, &base, &mut bad) else { continue };
                    if wraps && width > 0 {
                        out.extend(wrap(&t, width));
                    } else if width > 0 {
                        out.push(fetch::clip(&t, width));
                    } else {
                        out.push(t);
                    }
                }
                out.truncate(o.int("lines", 1000, 1, 1000) as usize);
            }
            "big" => {
                let t = expand(&o.texts("text").concat(), &data, &color, "", &mut bad).unwrap_or_default();
                if let Some(c) = t.chars().find(|c| !c.is_ascii_digit() && !matches!(c, ':' | ' ')) {
                    o.issue("text", format!("big text only has digits and ':', not {c:?}"), false);
                }
                out = big(&t);
            }
            "sigil" => {
                let (rows, _) = athanor::sigil(&ctx.sys.computer);
                let bar = "─".repeat(12);
                out.push(format!("┌{bar}┐"));
                out.extend(rows.iter().map(|r| format!("│ {r} │")));
                out.push(format!("└{bar}┘"));
            }
            "bar" => {
                let n = o.int("width", 16, 1, 1000) as usize;
                let chars: Vec<char> = o.text("chars").unwrap_or("█░").chars().collect();
                let rest = o.want("rest", "a color", |v| d.color(v)).unwrap_or(d.pal.dim);
                let name = o.text("value").unwrap_or("");
                match ctx.fraction(name) {
                    Some(f) => {
                        let k = ((f.clamp(0.0, 1.0) * n as f64).round_ties_even() as usize).min(n);
                        let c = |i: usize| chars.get(i).copied().unwrap_or(' ').to_string();
                        out.push(format!("{}{}{}", c(0).repeat(k), fetch::sgr(rest), c(1).repeat(n - k)));
                    }
                    None if matches!(name, "battery" | "disk" | "memory") => {}
                    None => o.issue("value", "expected memory, disk, battery, sun, moon or day", true),
                }
            }
            "line" => {
                let ch = o.text("char");
                let long = o.int("length", 0, 0, 1000);
                // Sin largo: hasta el borde.
                let n = |from: i64, all: i64| if long == 0 { all - place(from, all, 1) + 1 } else { long }.clamp(0, 1000) as usize;
                if o.one_of("dir", &["down", "across"]) == "down" {
                    out = vec![ch.unwrap_or("│").to_string(); n(r0, h - 2)];
                } else {
                    out.push(ch.unwrap_or("─").repeat(n(c0, w)));
                }
            }
            "box" => {
                let s = o.size("size").unwrap_or([20, 5]);
                let bw = if s[0] == 0 { w } else { s[0] }.max(2) as usize;
                let bh = if s[1] == 0 { h - 2 } else { s[1] }.max(2) as usize;
                let b = match o.one_of("style", &["round", "single", "double", "heavy", "dashed", "ascii"]) {
                    "single" => cs::BoxStyle::Single,
                    "double" => cs::BoxStyle::Double,
                    "heavy" => cs::BoxStyle::Heavy,
                    "dashed" => cs::BoxStyle::Dashed,
                    "ascii" => cs::BoxStyle::Ascii,
                    _ => cs::BoxStyle::Round,
                };
                let title = o.text("title").and_then(|t| expand(t, &data, &color, &base, &mut bad)).map(|t| fetch::clip(&format!(" {t} "), bw.saturating_sub(4))).unwrap_or_default();
                if let Some(b) = fetch::boxes(b) {
                    let across = |n: usize| b.h.to_string().repeat(n);
                    let lead = if title.is_empty() { 0 } else { 1 };
                    out.push(format!("{}{}{title}{base}{}{}", b.tl, across(lead), across(bw - 2 - lead - info::width(&title)), b.tr));
                    // Los costados con un salto, sin tapar lo de adentro.
                    out.extend(vec![format!("{}\x1b[{}C{}", b.v, bw - 2, b.v); bh - 2]);
                    out.push(format!("{}{}{}", b.bl, across(bw - 2), b.br));
                }
            }
            "info" => {
                // Las lineas tipo fastfetch, con las opciones de [cover.info].
                let mut cfg = Config::default();
                if let Some(s) = o.obj("style") {
                    for (k, v) in s.o {
                        let v = match d.color(v) {
                            Some(c) if k.ends_with("color") => J::String(format!("#{c:06x}")),
                            _ => v.clone(),
                        };
                        if let Err(e) = crate::config::json::from_j(&v).and_then(|v| set_key(&mut cfg, &format!("cover.info.{k}"), &v)) {
                            s.issue(k, e, true);
                        }
                    }
                }
                if let Some(v) = o.get("modules") {
                    let list = match v {
                        J::Array(a) => J::Array(a.iter().map(|x| if x.is_string() { serde_json::json!({ "type": x }) } else { x.clone() }).collect()),
                        x => x.clone(),
                    };
                    if let Err(e) = crate::config::json::from_j(&list).and_then(|v| set_key(&mut cfg, "cover.module", &v)) {
                        o.issue("modules", e, true);
                    }
                }
                cfg.cover.layout = crate::config::schema::Auto::Set(cs::Layout::Info);
                out = fetch::info_rows(&fetch::plan(&cfg, cs::Preset::Fetch, &d.pal), ctx).into_iter().map(|r| r.text).collect();
            }
            "image" => {
                let s = o.size("size").unwrap_or([0, 0]);
                let iw = if s[0] == 0 { w } else { s[0] }.clamp(1, 256);
                let ih = if s[1] == 0 { h - 2 } else { s[1] }.clamp(1, 256);
                let (c, r) = (place(c0, w, iw), place(r0, h, ih));
                // Entera en la ventana: una imagen que no entra correria la pantalla.
                let inside = c >= 1 && r >= 1 && r + ih - 1 <= h;
                if let (Some(m), true) = (d.image(&o, i, iw as u16, ih as u16), shows && inside) {
                    match art(&m, iw as u16, ih as u16) {
                        // Un archivo solo ocupa lo que mide: centrado en su lugar.
                        Some(l) => {
                            bottom = bottom.max(r + ih - 1);
                            images.push((r + (ih - l.rows as i64).max(0) / 2, c + (iw - l.cols as i64).max(0) / 2, l.cols as i64, l.id));
                        }
                        None => o.issue("image", "could not be read", false),
                    }
                }
            }
            t => o.issue("type", format!("expected text, big, sigil, bar, line, box, info or image, not {t:?}"), true),
        }
        bad.sort();
        bad.dedup();
        for b in bad {
            o.issue("text", b, true);
        }
        o.done();
        if !shows || out.is_empty() {
            continue;
        }
        let wide = out.iter().map(|l| columns(l)).max().unwrap_or(0).max(width);
        let (c, r) = (place(c0, w, wide as i64), place(r0, h, out.len() as i64));
        for (n, l) in out.iter().enumerate() {
            let pad = match align {
                "center" => (wide - columns(l)) / 2,
                "right" => wide - columns(l),
                _ => 0,
            };
            let (row, col) = (r + n as i64, c + pad as i64);
            if row < 1 || row > h || col < 1 || col > w {
                continue;
            }
            lines.push((row, col, base.clone(), l.clone()));
            bottom = bottom.max(row);
        }
    }
    // En una ventana mas ancha que el diseño, todo junto al centro (ver `shift`).
    let spans = lines.iter().map(|(_, c, _, l)| (*c, columns(l) as i64)).chain(images.iter().map(|&(_, c, n, _)| (c, n)));
    let dx = if center { shift(spans, w) } else { 0 };
    let mut text = String::new();
    // Cuanto se corrio, para el overlay del diseño (emu.rs, `cover_shift`): siempre, tambien 0.
    text.push_str(&live::shift_osc(dx as u16));
    for (row, col, base, l) in &lines {
        let col = col + dx;
        let l = fetch::clip(l, (w - col + 1).max(0) as usize);
        let _ = write!(text, "\x1b[{row};{col}H{base}{l}\x1b[0m");
    }
    let mut bytes = text.into_bytes();
    for (r, c, _, id) in images {
        bytes.extend_from_slice(format!("\x1b[{r};{}H{}", c + dx, live::osc(id)).as_bytes());
    }
    let end = if cursor > 0 { cursor } else { bottom + 2 };
    bytes.extend_from_slice(format!("\x1b[{};1H", end.clamp(1, h.max(1))).as_bytes());
    Built { bytes: (fits && bottom > 0).then_some(bytes), issues: issues.into_inner(), min }
}

/// Cuantas columnas correr el cover para centrarlo en `w`: lo que sobra a la derecha de lo que ocupa
/// (`spans`: columna y ancho de cada cosa), repartido a los dos lados. Lo que ya llega al borde (algo
/// puesto con `at` negativo o 0, una imagen de todo el ancho) no se corre.
///
/// Las celdas del principio de cada fila que usan los shaders para ubicar el dibujo (`{##1a17NN}`)
/// se corren con el resto: el overlay del diseño ve `Grid.x` corrido lo mismo (render.rs,
/// `place_over`), asi lo que busca en la columna 1 sigue estando ahi.
fn shift(spans: impl Iterator<Item = (i64, i64)>, w: i64) -> i64 {
    let (mut left, mut right) = (i64::MAX, 0);
    for (c, n) in spans {
        left = left.min(c);
        right = right.max(c + n.max(1) - 1);
    }
    if right == 0 {
        return 0;
    }
    ((w - right) - (left - 1)).max(0) / 2
}

/// El ancho de una fila, contando los saltos (`ESC [ n C`) de los costados de una caja.
fn columns(s: &str) -> usize {
    let jump = s.find("\x1b[").and_then(|i| s[i + 2..].split_once('C')).and_then(|(n, _)| n.parse::<usize>().ok()).unwrap_or(0);
    info::width(s) + jump
}

/// El cover para una pestaña. Con un error en el diseño, dice cual.
pub fn compose(w: &Want, art: &mut Art) -> Option<Vec<u8>> {
    let name = w.cfg.cover.design.trim();
    let say = |lines: Vec<String>| {
        let mut s = String::from("\x1b[H");
        for l in lines.iter().take(8) {
            let _ = write!(s, "{}{}\x1b[0m\r\n", fetch::sgr(w.pal.ansi[1]), fetch::clip(l, w.cols as usize));
        }
        Some(format!("{s}\r\n").into_bytes())
    };
    if name.is_empty() {
        return say(vec!["Cover: pick a design ([cover] design).".into()]);
    }
    let Some(dir) = find(name) else {
        return say(vec![format!("Cover: no design {name:?} in {}.", home().unwrap_or_default().display())]);
    };
    let (d, mut issues) = match Design::load_mode(&dir, &w.pal, &mode_for(&w.cfg, name)) {
        Ok(x) => x,
        Err(e) => return say(vec![format!("Cover {name}: {e}")]),
    };
    let b = build(&d, &w.ctx_lately(), w.cols, w.rows, art);
    issues.extend(b.issues);
    let errors: Vec<String> = issues.iter().filter(|i| i.error).map(|i| format!("Cover {name}: {i}")).collect();
    if errors.is_empty() {
        b.bytes
    } else {
        say(errors)
    }
}

/// La ventana mas chica en la que se ve el diseño de `cfg`, y si tiene cover (para la vista previa).
pub fn glance(cfg: &Config, pal: &Palette) -> ((u16, u16), bool) {
    let Some((d, _)) = find(&cfg.cover.design).and_then(|dir| Design::load_mode(&dir, pal, &mode_for(cfg, &cfg.cover.design)).ok()) else { return ((0, 0), true) };
    let Some(s) = d.cover() else { return ((0, 0), false) };
    let n = |i: usize| s.get("min").and_then(|m| m.get(i)).and_then(J::as_u64).map_or(0, |n| n.min(400) as u16);
    ((n(0), n(1)), true)
}

// --- El overlay ---

/// Un shader sobre la terminal, con lo suyo.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayLayer {
    pub code: Code,
    pub files: Vec<PathBuf>,
    pub fps: u16,
    pub state: u32,
    /// Sin el foco se queda quieto.
    pub pause: bool,
    /// Escucha lo que suena en la PC (audio.rs).
    pub audio: bool,
    /// Ve quienes estan conectados (people.rs).
    pub people: bool,
    /// Cuadros por segundo mientras pasa algo que se mira de cerca: el mouse que se mueve encima,
    /// alguien que llega o se va (0: los de siempre).
    pub active: u16,
}

/// Los shaders de `overlay`: un objeto o una lista (cada uno ve lo que dejo el anterior).
pub fn overlays(d: &Design) -> (Vec<OverlayLayer>, Vec<Issue>) {
    let issues = RefCell::new(Vec::new());
    let list: Vec<(String, &J)> = match d.root.get("overlay") {
        None | Some(J::Null) => Vec::new(),
        Some(J::Array(a)) => a.iter().enumerate().map(|(i, x)| (format!("overlay[{i}]"), x)).collect(),
        Some(x) => vec![("overlay".to_string(), x)],
    };
    let mut out = Vec::new();
    for (at, v) in list {
        let Some(m) = v.as_object() else {
            issues.borrow_mut().push(Issue { at, text: "expected an object { }".into(), error: true });
            continue;
        };
        let o = Obj::new(m, at, &issues);
        let params = o.obj("params").map(|p| d.params(&p)).unwrap_or_default();
        let mut names = o.texts("image");
        names.extend(o.texts("images"));
        let found = files(&d.dir, &names);
        if found.len() < names.len() {
            o.issue("images", format!("not all of {} were found", names.join(", ")), true);
        }
        let code = match o.text("shader") {
            None => Err("missing: the .hlsl file".to_string()),
            Some(s) => Code::read(&d.dir, s, params).and_then(|c| if c.has("overlay") { Ok(c) } else { Err("needs float4 overlay(float2 px)".into()) }),
        };
        let (fps, state) = (o.int("fps", 30, 1, 60) as u16, o.int("state", 1, 1, 1 << 20) as u32);
        let pause = o.one_of("unfocused", &["run", "pause"]) == "pause";
        let on = o.flag("on", true);
        let audio = o.flag("audio", false);
        let people = o.flag("people", false);
        let active = o.int("active", 0, 0, 60) as u16;
        // El que pregunta por ETHERM_AUDIO ya sabe que puede no haber.
        if let (Ok(c), false) = (&code, audio) {
            if !c.text.contains("ETHERM_AUDIO") && c.uses(&["Audio", "Beat", "Spectrum", "Wave", "spectrum_at", "wave_at"]) {
                o.issue("shader", "it uses sound, but without \"audio\": true it hears nothing", false);
            }
        }
        if let (Ok(c), false) = (&code, people) {
            if !c.text.contains("ETHERM_PEOPLE") && c.uses(&["People", "PeopleName", "Online", "person_letter"]) {
                o.issue("shader", "it draws people, but without \"people\": true it sees nobody", false);
            }
        }
        o.done();
        match code {
            Ok(code) if on => out.push(OverlayLayer { code, files: found.into_iter().take(fx::MAX_IMAGES).collect(), fps, state, pause, audio, people, active }),
            Ok(_) => {}
            Err(e) => o.issue("shader", e, true),
        }
    }
    // El modo generico (ASCII, dither, puntos): una pasada mas que redibuja lo que cambiaron las de
    // arriba. Sin overlay no hay nada que redibujar (las imagenes del cover van con su estilo).
    if let (Some(p), false) = (&d.post, out.is_empty()) {
        out.push(post_layer(p));
    }
    (out, issues.into_inner())
}

/// La pasada de un modo generico (shaders/design/render.hlsl).
pub fn post_layer(p: &Post) -> OverlayLayer {
    let code = Code { name: "render.hlsl".into(), text: fx::RENDER.into(), params: p.params() };
    // Sin cuadros propios: va al ritmo de las de arriba.
    OverlayLayer { code, files: Vec::new(), fps: 1, state: 1, pause: false, audio: false, people: false, active: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str, json: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-design-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(FILE), json).unwrap();
        d
    }

    fn ctx() -> Ctx {
        Ctx::read(&std::env::current_exe().unwrap(), "pwsh", &std::env::temp_dir())
    }

    fn pal() -> Palette {
        crate::config::resolve_with(&Default::default(), Config::default()).style.palette
    }

    fn built(tag: &str, json: &str, cols: u16, rows: u16) -> (String, Vec<String>) {
        let (d, mut i) = Design::load(&folder(tag, json), &pal()).map_err(|e| e.to_string()).unwrap();
        let b = build(&d, &ctx(), cols, rows, &mut |_, _, _| None);
        i.extend(b.issues);
        let _ = std::fs::remove_dir_all(&d.dir);
        (String::from_utf8(b.bytes.unwrap_or_default()).unwrap(), i.iter().map(|i| i.to_string()).collect())
    }

    /// Editar un archivo de una carpeta de adentro (un shader, una imagen) tambien cuenta como cambio.
    #[test]
    fn the_stamp_sees_files_in_subfolders() {
        let dir = tempdir("stamp");
        std::fs::create_dir_all(dir.join("art/small")).unwrap();
        std::fs::write(dir.join("art/small/a.hlsl"), b"one").unwrap();
        let before = stamp(&dir);
        assert_eq!(before, stamp(&dir));
        std::fs::write(dir.join("art/small/a.hlsl"), b"other").unwrap();
        let edited = stamp(&dir);
        assert_ne!(before, edited);
        std::fs::rename(dir.join("art/small/a.hlsl"), dir.join("art/small/b.hlsl")).unwrap();
        assert_ne!(edited, stamp(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tempdir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("etherm-test-{name}-{}", std::process::id()))
    }

    #[test]
    fn places_text_from_both_ends_and_the_center() {
        let j = r##"{"colors": {"gold": "#FBB829", "soft": ["athanor:nope", "gold"]}, "cover": {"layers": [
            {"at": [3, 2], "color": "soft", "text": "a{#gold}b"},
            {"at": [-1, -1], "text": "end"},
            {"at": [0, 4], "text": ["four", "no"], "align": "right"},
            {"at": [1, 5], "text": "only wide", "from": [200, 0]}]}}"##;
        let (s, i) = built("place", j, 80, 24);
        assert!(i.is_empty(), "{i:?}");
        let gold = "\x1b[38;2;251;184;41m";
        assert!(s.contains(&format!("\x1b[2;3H{gold}a{gold}b\x1b[0m")), "{s:?}");
        assert!(s.contains("\x1b[24;78H"), "{s:?}");
        assert!(s.contains("\x1b[4;39H") && s.contains("\x1b[5;41H"), "{s:?}");
        assert!(!s.contains("only wide"));
        assert!(s.ends_with("\x1b[24;1H"));
    }

    #[test]
    fn centers_in_a_wide_window() {
        // Una marca en la columna 1 y un panel de la 11 a la 30: en 50 columnas sobran 20, 10 a cada lado.
        let j = r##"{"cover": {"layers": [{"at": [1, 1], "text": "{##1a1701}█"}, {"at": [11, 2], "text": "12345678901234567890"}]}}"##;
        let (s, i) = built("center", j, 50, 10);
        assert!(i.is_empty(), "{i:?}");
        assert!(s.starts_with(&crate::cover::live::shift_osc(10)), "{s:?}");
        assert!(s.contains("\x1b[1;11H") && s.contains("\x1b[2;21H"), "{s:?}");
        // Justo del ancho: no se corre (y lo dice, para el overlay).
        let (s, _) = built("center-fits", j, 30, 10);
        assert!(s.starts_with(&crate::cover::live::shift_osc(0)) && s.contains("\x1b[1;1H"), "{s:?}");
        // `"center": false`: a la izquierda.
        let j = r##"{"cover": {"center": false, "layers": [{"at": [1, 1], "text": "x"}]}}"##;
        let (s, i) = built("center-off", j, 50, 10);
        assert!(i.is_empty(), "{i:?}");
        assert!(s.contains("\x1b[1;1H"), "{s:?}");
        // Lo que llega al borde derecho no se mueve.
        let (s, _) = built("center-edge", r##"{"cover": {"layers": [{"at": [1, 1], "text": "a"}, {"at": [-1, 2], "text": "z"}]}}"##, 50, 10);
        assert!(s.contains("\x1b[1;1H") && s.contains("\x1b[2;50H"), "{s:?}");
    }

    /// Un diseño de antes, con `"splash"` en vez de `"cover"`, se ve igual; los problemas dicen la
    /// clave como esta escrita. Con las dos, gana `"cover"` y avisa.
    #[test]
    fn the_old_key_still_works() {
        let new = r##"{"name": "x", "cover": {"min": [30, 4], "layers": [{"at": [2, 2], "text": "hola"}]}}"##;
        let (a, ia) = built("old-new", new, 50, 10);
        let (b, ib) = built("old-old", &new.replace("\"cover\"", "\"splash\""), 50, 10);
        assert!(ia.is_empty() && ib.is_empty(), "{ia:?} {ib:?}");
        assert!(a == b && a.contains("hola"), "{a:?}");
        let (_, i) = built("old-wrong", r##"{"splash": {"layers": [{"at": "x"}]}}"##, 50, 10);
        assert!(i.iter().any(|x| x.starts_with("splash.layers[0].at: expected")), "{i:?}");
        let (s, i) = built("old-both", r##"{"cover": {"layers": [{"text": "new"}]}, "splash": {"layers": [{"text": "old"}]}}"##, 50, 10);
        assert!(s.contains("new") && !s.contains("old"), "{s:?}");
        assert!(i.len() == 1 && i[0].starts_with("splash: ignored"), "{i:?}");
        let d = folder("old-glance", r##"{"splash": {"min": [90, 30]}}"##);
        let (x, _) = Design::load(&d, &pal()).unwrap();
        assert!(x.cover().is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_emulator_keeps_the_shift() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let l = crate::emu::Listener { tx, shared: std::sync::Arc::new(crate::emu::Shared::new(pal())) };
        let mut e = crate::emu::Emu::new(40, 5, l);
        e.feed(crate::cover::live::shift_osc(7).as_bytes());
        assert_eq!(e.cover_shift, 7);
        e.feed(b"\x1b]9271;shift;0\x1b\\");
        assert_eq!(e.cover_shift, 0);
    }

    #[test]
    fn says_what_is_wrong_and_where() {
        let j = r##"{"cover": {"layers": [{"at": [1, 1], "text": "{cpu.nope} {#nocolor}x", "colour": "red"}, {"type": "bar", "value": "what"}, {"at": "x"}]}, "extra": 1}"##;
        let (_, i) = built("wrong", j, 80, 24);
        let has = |t: &str| assert!(i.iter().any(|x| x.contains(t)), "{t}: {i:#?}");
        has("cover.layers[0].text: {cpu.nope}: no such data");
        has("cover.layers[0].text: {#nocolor} is not a color");
        has("cover.layers[0].colour: unknown key (here: ");
        has("cover.layers[1].value: expected memory");
        has("cover.layers[2].at: expected [column, row]");
        has("extra: unknown key");
        let d = folder("syntax", "{\n  \"cover\": {,}\n}");
        let e = Design::load(&d, &pal()).err().unwrap().to_string();
        assert!(e.starts_with("design.json:2:"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_layer_type_stays_inside() {
        let j = r##"{"cover": {"layers": [
            {"type": "big", "at": [1, 1], "text": "{time.h}:{time.minute}"}, {"type": "sigil", "at": [-1, 1]},
            {"type": "bar", "at": [1, 12], "value": "disk"}, {"type": "line", "at": [30, 1]}, {"type": "line", "at": [1, 14], "dir": "across"},
            {"type": "box", "at": [1, 15], "size": [0, 4], "title": "{os.name}"},
            {"type": "info", "at": [1, 1], "modules": ["os", {"type": "cpu", "key": "C"}]},
            {"at": [1, 1], "text": "{athanor.room} {memory} {date}", "wrap": true, "width": 12}]}}"##;
        for (c, r) in [(20, 5), (80, 24), (220, 60)] {
            let (s, i) = built(&format!("types{c}"), j, c, r);
            assert!(i.is_empty(), "{i:?}");
            let re = regex::Regex::new(r"\x1b\[(\d+);(\d+)H").unwrap();
            for m in re.captures_iter(&s) {
                assert!(m[1].parse::<u16>().unwrap() <= r && m[2].parse::<u16>().unwrap() <= c);
            }
        }
        // Muy chica para `min`: nada.
        assert!(built("min", r#"{"cover": {"min": [100, 30], "layers": [{"text": "x"}]}}"#, 80, 24).0.is_empty());
    }

    #[test]
    fn wraps_keeping_the_color() {
        assert_eq!(wrap("\x1b[31mone two three", 8), ["\x1b[31mone two", "\x1b[31mthree"]);
    }

    /// Los diseños que estan en el repo: sin errores ni avisos del JSON (salvo las imagenes del usuario,
    /// que pueden no estar) y con sus shaders que compilan.
    #[test]
    fn the_designs_in_the_repo_work() {
        for d in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/designs")).unwrap().filter_map(|e| e.ok()) {
            let (x, mut i) = Design::load(&d.path(), &pal()).map_err(|e| e.to_string()).unwrap();
            let b = build(&x, &ctx(), 200, 60, &mut |_, _, _| None);
            assert!(b.bytes.is_some() || x.cover().is_none());
            i.extend(b.issues);
            i.extend(overlays(&x).1);
            i.retain(|i| i.error || !(i.text.starts_with("no images at") || i.text == "could not be read"));
            assert!(i.is_empty(), "{:?}: {i:#?}", d.file_name());
            super::super::overlay::build(&x).map(|_| ()).unwrap();
        }
    }

    /// Los modos: el de fabrica, uno propio (que cambia overlay, colores y capas), `from`, uno que no
    /// existe (aviso y el de fabrica) y los genericos sobre `"generic"`.
    #[test]
    fn render_modes() {
        let j = r##"{"name": "x", "colors": {"ink": "#ff0000"},
            "cover": {"layers": [{"text": "base", "color": "ink"}]},
            "overlay": {"shader": "a.hlsl", "params": {"K": 1}},
            "mode": "dots", "generic": "hd",
            "modes": {
                "hd": {"label": "HD", "colors": {"ink": "#00ff00"}, "overlay": {"shader": "b.hlsl", "params": {"K": null}},
                       "cover": {"layers": [{"text": "real", "color": "ink"}]}},
                "dots": {"label": "Dots"},
                "mono": {"label": "Mono", "from": "hd", "render": {"type": "ascii", "tint": "ink", "size": 2}}}}"##;
        let d = folder("modes", j);
        std::fs::write(d.join("a.hlsl"), "float4 overlay(float2 px) { return term(px); }").unwrap();
        std::fs::write(d.join("b.hlsl"), "float4 overlay(float2 px) { return term(px) * 0.5; }").unwrap();
        let load = |m: &str| Design::load_mode(&d, &pal(), m).map_err(|e| e.to_string()).unwrap();
        let shader = |x: &Design| overlays(x).0.iter().map(|l| l.code.name.clone()).collect::<Vec<_>>();

        let (x, i) = load("");
        assert!(i.is_empty(), "{i:?}");
        assert_eq!((x.mode.as_str(), x.post.clone(), shader(&x)), ("dots", None, vec!["a.hlsl".to_string()]));
        assert_eq!(modes_of(&d), (vec![("hd".into(), "HD".into()), ("dots".into(), "Dots".into()), ("mono".into(), "Mono".into())], "dots".into()));

        let (x, i) = load("hd");
        assert!(i.is_empty(), "{i:?}");
        assert_eq!(shader(&x), ["b.hlsl"]);
        assert_eq!(overlays(&x).0[0].code.params, "");
        assert_eq!(x.colors["ink"], 0x00ff00);
        assert!(x.cover().unwrap().to_string().contains("real"));

        // `from`: lo de hd, y su propia pasada (ASCII de un color, el del modo de donde viene).
        let (x, i) = load("mono");
        assert!(i.is_empty(), "{i:?}");
        assert_eq!(x.post, Some(Post { kind: 1, tint: Some(0x00ff00), size: 2.0, levels: 5, art: String::new() }));
        assert_eq!(shader(&x), ["b.hlsl", "render.hlsl"]);

        // Uno generico: sobre `"generic"` (hd), con su pasada al final.
        let (x, i) = load("dither");
        assert!(i.is_empty(), "{i:?}");
        assert_eq!((x.mode.as_str(), x.post.as_ref().map(|p| p.kind)), ("dither", Some(2)));
        assert_eq!(shader(&x), ["b.hlsl", "render.hlsl"]);
        assert!(overlays(&x).0[1].code.params.contains("#define MODE 2"));
        let (x, _) = load("original");
        assert_eq!((x.post.clone(), shader(&x)), (None, vec!["b.hlsl".to_string()]));

        // Uno que no hay: el de fabrica, con un aviso (no un error).
        let (x, i) = load("nope");
        assert_eq!(x.mode, "dots");
        assert!(i.len() == 1 && !i[0].error && i[0].to_string().starts_with("render: no mode \"nope\""), "{i:?}");
        let _ = std::fs::remove_dir_all(&d);

        // Sin modos: ninguno pedido no es un error; uno generico agrega su pasada.
        let d = folder("modes-none", r##"{"overlay": {"shader": "a.hlsl"}}"##);
        std::fs::write(d.join("a.hlsl"), "float4 overlay(float2 px) { return term(px); }").unwrap();
        let (x, i) = Design::load_mode(&d, &pal(), "").map_err(|e| e.to_string()).unwrap();
        assert!(i.is_empty() && x.post.is_none() && x.mode.is_empty(), "{i:?}");
        let (x, i) = Design::load_mode(&d, &pal(), "dots").map_err(|e| e.to_string()).unwrap();
        assert!(i.is_empty(), "{i:?}");
        let layers = overlays(&x).0;
        assert_eq!(layers.len(), 2);
        super::super::overlay::compile(&layers[1]).unwrap();
        let _ = std::fs::remove_dir_all(&d);

        // Los tres genericos compilan.
        for (m, _, _) in GENERIC {
            if let Some(p) = Post::generic(m) {
                super::super::overlay::compile(&post_layer(&p)).unwrap();
            }
        }
        for p in [Post { kind: 2, tint: None, size: 1.0, levels: 0, art: String::new() }, Post { kind: 2, tint: Some(0xffffff), size: 1.0, levels: 5, art: String::new() }, Post { kind: 3, tint: Some(0xff0000), size: 2.0, levels: 5, art: String::new() }] {
            super::super::overlay::compile(&post_layer(&p)).unwrap();
        }
    }

    /// El dibujo de un modo generico termina 2 celdas antes del panel: uno por juego de marcas, y el de
    /// sin marcas a la izquierda de todo. Sin capas al costado no hay limite.
    #[test]
    fn art_leaves_the_panel() {
        let j: J = serde_json::from_str(
            r##"{"layers": [
                {"at": [1, 1], "text": ["{##1a1701}█", "{##1a1702}█"], "from": [162, 0]},
                {"at": [1, 3], "text": ["{##1b1703}█"], "upto": [161, 1000]},
                {"type": "big", "at": [111, 2], "text": "12:00", "from": [162, 0]},
                {"at": [110, 15], "text": "log", "from": [162, 0]},
                {"at": [69, 2], "text": "12:00", "upto": [161, 1000]},
                {"at": [-20, 1], "text": "far right"}]}"##,
        )
        .unwrap();
        let a = art_of(Some(&j));
        assert_eq!(a, "#define ART_1A float4(0, -1000, 107, 1000)\n#define ART_1B float4(0, -1000, 66, 1000)\n#define ART_ANY float4(0, -1000, 66, 1000)\n");
        // El panel abajo del dibujo: hasta 2 filas antes de la suya (desde la marca 1, 2 filas arriba).
        let j: J = serde_json::from_str(r##"{"layers": [{"at": [1, 3], "text": ["{##1a1703}█"]}, {"at": [1, 30], "text": "log"}]}"##).unwrap();
        assert!(art_of(Some(&j)).starts_with("#define ART_1A float4(-1000, -1000, 1000, 27)\n"));
        assert_eq!(art_of(Some(&serde_json::from_str::<J>(r#"{"layers": [{"at": [1, 1], "text": "solo"}]}"#).unwrap())), "");
        assert_eq!(art_of(None), "");
        // Una tira escondida en la ultima fila del dibujo (los digitos del arbol) y un espacio que marca el
        // ancho no son el panel.
        let j: J = serde_json::from_str(
            r##"{"layers": [
                {"at": [1, 1], "text": ["{##1a1701}█", "{##1a1702}█"], "from": [162, 0]},
                {"at": [1, 1], "text": ["{##1b1701}█"], "upto": [161, 1000]},
                {"at": [64, 1], "text": " ", "upto": [117, 1000]},
                {"at": [111, 2], "text": "12:00", "from": [162, 0]},
                {"at": [69, 2], "text": "12:00", "upto": [161, 1000], "from": [118, 0]},
                {"at": [2, 40], "text": "0 1 2 3 4 5 6 7 8 9 1218"}]}"##,
        )
        .unwrap();
        assert_eq!(art_of(Some(&j)), "#define ART_1A float4(0, -1000, 108, 1000)\n#define ART_1B float4(0, -1000, 66, 1000)\n#define ART_ANY float4(0, -1000, 66, 1000)\n");
        // El panel abajo, aunque empiece en la columna 2.
        let j: J = serde_json::from_str(r##"{"layers": [{"at": [1, 3], "text": ["{##1a1703}█"]}, {"at": [2, 30], "text": "log"}]}"##).unwrap();
        assert!(art_of(Some(&j)).starts_with("#define ART_1A float4(-1000, -1000, 1000, 27)\n"));
        let p = Post { art: a, ..Post::generic("ascii").unwrap() };
        super::super::overlay::compile(&post_layer(&p)).unwrap();
    }

    /// Cada diseño recuerda su modo; sin eso, el de `[cover] render`.
    #[test]
    fn each_design_remembers_its_mode() {
        let mut c = Config::default();
        assert_eq!(mode_for(&c, "sailboat"), "");
        c.cover.render = "Dots".into();
        c.cover.render_by_design.set_entry("Sailboat", crate::config::schema::Value::Str("hd".into()));
        assert_eq!((mode_for(&c, "sailboat").as_str(), mode_for(&c, "eye").as_str()), ("hd", "dots"));
    }

    #[test]
    fn merge_patch() {
        let mut a: Map<String, J> = serde_json::from_str(r#"{"a": {"b": 1, "c": [1, 2]}, "d": 1}"#).unwrap();
        let p: Map<String, J> = serde_json::from_str(r#"{"a": {"b": null, "c": [3]}, "d": {"e": 2}}"#).unwrap();
        merge(&mut a, &p);
        assert_eq!(J::Object(a), serde_json::json!({"a": {"c": [3]}, "d": {"e": 2}}));
    }

    #[test]
    fn params_become_constants() {
        let d = folder("params", r##"{"overlay": {"shader": "a.hlsl", "params": {"SPEED": 2, "HOT": "#ff0000", "AT": [1, 2.5]}}}"##);
        std::fs::write(d.join("a.hlsl"), "float4 overlay(float2 px) { return over(float4(HOT, SPEED * AT.x), term(px)); }").unwrap();
        let (x, i) = Design::load(&d, &pal()).map_err(|e| e.to_string()).unwrap();
        assert!(i.is_empty());
        let (o, i) = overlays(&x);
        assert!(i.is_empty(), "{i:?}");
        let p = &o[0].code.params;
        assert!(p.contains("#define HOT float3(1.0, 0.0, 0.0)") && p.contains("#define AT float2(1.0, 2.5)"), "{p}");
        super::super::overlay::compile(&o[0]).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Cover o efecto: con capas es cover (aunque traiga overlay, y tambien con `"splash"` o capas
    /// que pone un modo); solo overlay, efecto; `"live": true` gana; roto o vacio, ninguno.
    #[test]
    fn cover_or_effect() {
        let cover = r##"{"cover": {"layers": [{"text": "{##1a1701}█"}]}}"##;
        assert_eq!(role_of(cover), Some(Role::Cover));
        assert_eq!(role_of(r#"{"cover": {"layers": [{"text": "x"}]}, "overlay": {"shader": "a.hlsl"}}"#), Some(Role::Cover));
        assert_eq!(role_of(r#"{"splash": {"min": [120, 43], "layers": [{"type": "sigil"}]}, "overlay": [{"shader": "a.hlsl"}]}"#), Some(Role::Cover));
        assert_eq!(role_of(r#"{"overlay": {"shader": "a.hlsl"}, "modes": {"big": {"cover": {"layers": [{"text": "x"}]}}}}"#), Some(Role::Cover));
        assert_eq!(role_of(r#"{"name": "rain", "$use": "x", "overlay": {"shader": "rain.hlsl"}}"#), Some(Role::Effect));
        assert_eq!(role_of(r#"{"cover": {"layers": []}, "overlay": [{"shader": "a.hlsl"}]}"#), Some(Role::Effect));
        assert_eq!(role_of(r#"{"live": true, "cover": {"layers": [{"text": "x"}]}, "overlay": {"shader": "a.hlsl"}}"#), Some(Role::Effect));
        assert_eq!(role_of(r#"{"live": false, "overlay": {"shader": "a.hlsl"}}"#), Some(Role::Effect));
        assert_eq!(role_of("\u{feff}{\"overlay\": {\"shader\": \"a.hlsl\"}}"), Some(Role::Effect));
        assert_eq!(role_of(r#"{"cover": {"layers": [{"text": "x"}]"#), None);
        assert_eq!(role_of("[1, 2]"), None);
        assert_eq!(role_of(r#"{"name": "nothing", "overlay": null}"#), None);
    }

    /// `role` lee la carpeta y se entera cuando design.json cambia (aunque sea en el mismo instante:
    /// cuenta el tamaño); los diseños del repo: ethereon es cover, mascot y music efectos.
    #[test]
    fn role_follows_the_file() {
        let d = folder("role", r#"{"overlay": {"shader": "a.hlsl"}}"#);
        assert_eq!(role(&d), Some(Role::Effect));
        std::fs::write(d.join(FILE), r#"{"cover": {"layers": [{"text": "x"}]}, "overlay": {"shader": "a.hlsl"}}"#).unwrap();
        assert_eq!(role(&d), Some(Role::Cover));
        std::fs::write(d.join(FILE), "{ broken").unwrap();
        assert_eq!(role(&d), None);
        let _ = std::fs::remove_dir_all(&d);
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("designs");
        assert_eq!(role(&repo.join("ethereon")), Some(Role::Cover));
        assert_eq!(role(&repo.join("mascot")), Some(Role::Effect));
        assert_eq!(role(&repo.join("music")), Some(Role::Effect));
    }
}
