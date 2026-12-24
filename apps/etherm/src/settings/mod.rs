//! Settings: el cajon a la derecha de la ventana (Ctrl+, o el menu ≡), encima de la terminal, que
//! es la vista previa: cada cambio se ve en la pestaña al hacerlo (plan §4).
//!
//! - Las filas salen del registro (`rows.rs`): las opciones que agreguen otros paquetes aparecen
//!   solas, con el control de su `Kind`. Se dibuja con el segundo paso de la interfaz (rectangulos
//!   redondeados y el atlas de textos, `draw.rs`), con los colores del esquema de ahora.
//! - Cambios: se aplican enseguida (`commit`) y se guardan solos en `etherm.toml` medio segundo
//!   despues del ultimo (`file::Doc`, sin tocar mas que esas claves). Ctrl+Z / Ctrl+Y deshacen y
//!   rehacen toda la sesion; "Revert all" vuelve a como estaba al abrir.
//! - Las listas que se recorren con flechas (esquemas, fuentes, la paleta de comandos) muestran
//!   cada opcion sin guardarla (`preview`); Enter se queda con ella y Esc vuelve.
//! - "Sample" cambia la grilla por una muestra fija (`sample.rs`) para ver todo junto.
//! - Ctrl+Shift+S (`settings_live_toggle`) lo abre sobre la pestaña en "This tab" en todas las
//!   secciones, Cover incluida: ni muestra ni vista previa salvo que se elijan a mano.
//!
//! No cuesta nada hasta que se abre: el estado se crea al abrir (`Option<Box<Drawer>>` en `App`) y
//! el atlas de la interfaz crece mientras esta abierto (ver `Renderer::ui_grow`).

pub mod draw;
pub mod fontpick;
pub mod rows;
pub mod sample;
pub mod scroll;
pub mod textfield;
pub mod winplace;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::config::schema::{Kind, Section, Setting, Value};
use crate::config::{self, Auto, Config};
use crate::input::{self, Mods};
use crate::keys::{self, Action, Chord};
use crate::ui::Face;
use crate::App;
use crate::shell::{self, prompt};
use crate::cover::design::Role;
use crate::cover::preview;
use rows::{Btn, Row, RowKind, SegField, Target};
use textfield::{Edit, TextField};

/// Lo que espera el guardado despues del ultimo cambio.
pub const SAVE_DELAY: Duration = Duration::from_millis(500);
/// Cambios seguidos en la misma fila dentro de este lapso son un solo paso de deshacer.
const COALESCE: Duration = Duration::from_millis(1500);

/// Los cambios de esta sesion (el cajon y la paleta de comandos): lo que se ve, lo guardado y el
/// historial para deshacer.
pub struct Edits {
    /// La config elegida (sin vistas previas): la que se guarda.
    pub committed: Config,
    /// La que esta en el archivo.
    pub saved: Config,
    /// Al abrir el cajon ("Revert all").
    pub start: Config,
    undo: Vec<Config>,
    redo: Vec<Config>,
    last: Option<(String, Instant)>,
    pub save_due: Option<Instant>,
}

impl Edits {
    pub fn new(cfg: &Config) -> Self {
        Edits { committed: cfg.clone(), saved: cfg.clone(), start: cfg.clone(), undo: Vec::new(), redo: Vec::new(), last: None, save_due: None }
    }

    /// Cuantas claves difieren de lo que habia al abrir.
    pub fn changed_since_start(&self) -> usize {
        config::diff(&self.start, &self.committed).1.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Donde esta el foco del teclado adentro del cajon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Search,
    Rows,
    Rail,
    Footer,
}

/// Botones del pie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foot {
    Undo,
    Redo,
    Revert,
    Open,
    /// "Edit as JSON": abre `etherm.json` (lo crea si no esta).
    Json,
    Reveal,
}

pub const FOOT: [Foot; 6] = [Foot::Undo, Foot::Redo, Foot::Revert, Foot::Open, Foot::Json, Foot::Reveal];

/// Lo que se puede tocar en el cajon (lo anota draw.rs con su rectangulo).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// Adentro del cajon, sin nada.
    Panel,
    Close,
    /// "Compare": mantenido, se ve como antes de abrir settings.
    Compare,
    /// This tab / Sample (o Preview, en Cover).
    Mode(bool),
    /// Debajo de la vista previa del cover.
    Replay,
    Search,
    SearchClear,
    Rail(Section),
    Row(usize),
    /// El control principal de la fila.
    Ctl(usize),
    /// Opcion de un control segmentado.
    Seg(usize, usize),
    /// El riel de un deslizador.
    Slider(usize),
    Reset(usize),
    Remove(usize),
    /// Un atajo de una accion (fila, cual).
    Chip(usize, usize),
    ResetSection(Section),
    Foot(Foot),
    /// Un elemento de la lista desplegable.
    Pop(usize),
    PopPanel,
    /// Una muestra de color (referencias del esquema).
    Swatch(usize),
    /// Matiz, saturacion, luz.
    Hsl(u8),
}

/// Una opcion de una lista desplegable.
#[derive(Clone, Debug)]
pub struct PopItem {
    /// `None`: sacar el valor (heredar / auto).
    pub value: Option<Value>,
    pub label: String,
    pub hint: String,
    pub face: Face,
    pub swatch: Option<config::Palette>,
}

pub enum Popup {
    /// Lista (opciones, esquemas, fuentes, perfiles). `preview`: recorrerla con flechas muestra
    /// cada una sin guardarla. `scroll` y `rows`: la primera fila visible y cuantas se ven (las
    /// fija el dibujo segun la ventana; ver `scroll.rs`).
    List { row: usize, items: Vec<PopItem>, sel: usize, scroll: usize, rows: usize, filter: TextField, preview: bool, before: Config },
    /// Color: referencias del esquema, hexadecimal y H/S/L.
    Color { row: usize, text: TextField, hsl: [f32; 3], before: Config },
}

impl Popup {
    /// Una lista recien abierta, con `sel` elegida y a la vista.
    fn list(row: usize, items: Vec<PopItem>, sel: usize, preview: bool, before: Config) -> Self {
        let scroll = scroll::open(sel, items.len(), scroll::ROWS);
        Popup::List { row, items, sel, scroll, rows: scroll::ROWS, filter: TextField::default(), preview, before }
    }
}

/// La lista abierta: que se vea la opcion elegida (si el filtro la deja), sin pasar del final.
fn list_reveal(items: &[PopItem], filter: &str, sel: usize, scroll: &mut usize, rows: usize) {
    let vis = App::filtered(items, filter);
    *scroll = match vis.iter().position(|i| *i == sel) {
        Some(p) => scroll::reveal(*scroll, p, vis.len(), rows),
        None => scroll::clamp(*scroll, vis.len(), rows),
    };
}

/// Grabando una combinacion de teclas.
#[derive(Clone, Debug, PartialEq)]
pub enum Recording {
    /// Otro atajo para la accion (o el que reemplaza a `Some`).
    Binding(Action, Option<Chord>),
    /// El atajo global (`hotkey.combo`).
    Hotkey,
    /// Un atajo nuevo que escribe texto.
    Send,
}

/// Que grilla se dibuja en vez de la de la pestaña: desde donde (px), de cuantas celdas y cuanto
/// achicada.
pub struct Shown {
    pub origin: [u32; 2],
    pub grid: [u32; 2],
    pub zoom: f32,
}

/// Las opciones de texto que se eligen de una lista que cambia (perfiles, diseños).
pub fn picks(key: &str) -> bool {
    matches!(key, "profiles.default" | "cover.design" | "cover.overlay" | "cover.render" | "live.overlay")
}

/// Elegir un diseño es usarlo: el preset pasa a ser ese (y sacarlo lo deja en `auto`), con el modo de
/// render que tenia ese diseño. Elegir un modo lo recuerda para el diseño que se ve
/// (`[cover.render_by_design]`), asi cada uno vuelve con el suyo.
fn follow_design(key: &str, c: &mut Config) {
    use config::sections::cover::Preset;
    let name = c.cover.design.trim().to_string();
    if key == "cover.design" {
        if !c.cover.design.is_empty() {
            c.cover.preset = Preset::Design;
        } else if c.cover.preset == Preset::Design {
            c.cover.preset = Preset::Auto;
        }
        let own = c.cover.render_by_design.entries().iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(&name)).and_then(|(_, v)| v.as_str().map(str::to_string));
        c.cover.render = own.unwrap_or_default();
    }
    if key == "cover.render" && !name.is_empty() {
        let mode = c.cover.render.trim().to_string();
        let map = &mut c.cover.render_by_design;
        let had: Vec<String> = map.entries().iter().filter(|(k, _)| k.trim().eq_ignore_ascii_case(&name)).map(|(k, _)| k.clone()).collect();
        for k in had {
            map.remove_entry(&k);
        }
        if !mode.is_empty() {
            map.set_entry(&name, Value::Str(mode));
        }
    }
}

// --- Los diseños en las listas: covers en Design, efectos en Live overlay ---

/// Que tiene que ser un diseño para estar en la lista de la fila `key`.
fn role_for(key: &str) -> Option<Role> {
    match key {
        "cover.design" => Some(Role::Cover),
        "live.overlay" => Some(Role::Effect),
        _ => None,
    }
}

/// Lo que se dice al lado de un valor que no es para la fila `key` (uno que ya estaba en la config:
/// se sigue mostrando, con esto). `found`: `None`, no hay tal diseño; `Some(None)`, su design.json no
/// se puede leer.
fn misfit_of(key: &str, found: Option<Option<Role>>) -> Option<&'static str> {
    let want = role_for(key)?;
    match found {
        None => Some("not found"),
        Some(None) => Some("can't be read"),
        Some(Some(r)) if r == want => None,
        Some(Some(_)) if want == Role::Cover => Some("not a cover"),
        Some(Some(_)) => Some("not an effect"),
    }
}

/// `misfit_of` del diseño `name` (vacio, `off` o `none`: ninguno, nada que decir).
pub fn misfit(key: &str, name: &str) -> Option<&'static str> {
    let name = name.trim();
    if matches!(name, "" | "off" | "none") {
        return None;
    }
    misfit_of(key, crate::cover::design::find(name).map(|d| crate::cover::design::role(&d)))
}

/// La lista de una fila de diseños: (valor, nombre, ayuda). `all`: los de la carpeta con lo que son;
/// `cur`: el valor de la fila y lo que es (como en `misfit_of`). Design: ninguno y los covers; Live
/// overlay: ninguno y los efectos; Overlay (`[cover] overlay`, de antes de Live overlay): auto, off y
/// el que tiene. El valor de ahora queda aunque no sea de la lista, con lo que le pasa al lado.
fn design_choices(key: &str, all: &[(String, Option<Role>)], cur: (&str, Option<Option<Role>>)) -> Vec<(String, String, String)> {
    let s = |x: &str| x.to_string();
    let mut out = match key {
        "cover.overlay" => vec![(s("auto"), s("Auto"), s("the design's own art")), (s("off"), s("Off"), String::new())],
        _ => vec![(String::new(), s("None"), String::new())],
    };
    if let Some(want) = role_for(key) {
        out.extend(all.iter().filter(|(_, r)| *r == Some(want)).map(|(n, _)| (n.clone(), n.clone(), String::new())));
    }
    let name = cur.0.trim();
    if !matches!(name, "" | "auto" | "off" | "none") && !out.iter().any(|(v, _, _)| v.eq_ignore_ascii_case(name)) {
        let hint = if key == "cover.overlay" { "replaces the art" } else { misfit_of(key, cur.1).unwrap_or("") };
        out.push((name.to_string(), name.to_string(), hint.to_string()));
    }
    out
}

/// El diseño de `[cover] overlay` que "Move to Live overlay" pasa a `[live] overlay`: uno puesto a
/// mano que no es el del cover (ese es lo mismo que auto) ni `off`.
pub fn overlay_to_move(cfg: &Config) -> Option<String> {
    let Auto::Set(v) = &cfg.cover.overlay else { return None };
    let name = v.trim();
    if matches!(name, "" | "off" | "none" | "auto") || crate::cover::overlay::with_cover(cfg) {
        return None;
    }
    Some(name.to_string())
}

/// "Move to Live overlay": el diseño de `[cover] overlay` va a `[live] overlay` y `[cover] overlay`
/// vuelve a auto, asi el cover dibuja su arte y el otro va encima. `false`: no habia que mover.
pub fn move_to_live(c: &mut Config) -> bool {
    let Some(name) = overlay_to_move(c) else { return false };
    c.live.overlay = name;
    c.cover.overlay = Auto::Preset;
    true
}

/// La vista previa del cover: el ultimo que llego y el pedido en curso. Se pide uno por vez y al
/// llegar se pide otro si la config ya es otra, asi un deslizador se ve mientras se mueve.
#[derive(Default)]
pub struct CoverView {
    /// Se esta viendo (lo pone `App::sample_view` en cada cuadro).
    pub on: bool,
    pub shot: preview::Shot,
    /// Donde quedo en la ventana (px), para el marco.
    pub frame: [f32; 4],
    state: std::sync::Arc<std::sync::Mutex<preview::State>>,
    rx: Option<std::sync::mpsc::Receiver<preview::Shot>>,
    sent: Option<(Config, config::Style, Option<String>, String, usize, usize)>,
    /// Los archivos del diseño que se ve (`design::stamp`): al guardarlos se arma de nuevo.
    stamp: u64,
    looked: Option<Instant>,
    replay: bool,
    emu: Option<(crate::emu::Emu, crate::view::ViewState)>,
    /// Con que prompt se armo `emu`.
    prompt: Option<prompt::Rendered>,
}

pub struct Drawer {
    /// Mostrando lo de antes ("hold to compare").
    pub comparing: bool,
    pub section: Section,
    pub search: TextField,
    pub zone: Zone,
    pub rows: Vec<Row>,
    pub sel: usize,
    /// Atajo elegido en la fila de una accion (Delete lo saca).
    pub chip: usize,
    pub foot: usize,
    pub scroll: f32,
    /// Lo que mide el contenido (para limitar el desplazamiento), en px CSS.
    pub content_h: f32,
    pub view_h: f32,
    pub popup: Option<Popup>,
    /// Editando el texto de una fila (fila, campo, valor de antes).
    pub edit: Option<(usize, TextField, Option<Value>)>,
    pub record: Option<(usize, Recording)>,
    /// Elementos de listas y perfiles desplegados (por id de fila).
    pub open: HashSet<String>,
    pub sample: bool,
    /// El teclado va al cajon (si no, a la terminal: se hizo clic en ella con el cajon abierto).
    pub focused: bool,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    /// Arrastrando un deslizador (fila o H/S/L) y el valor al empezar.
    pub drag: Option<Hit>,
    pub hits: Vec<(Hit, [f32; 4])>,
    /// Un aviso en una fila (conflictos de un atajo, una expresion regular mala) o abajo.
    pub note: Option<(String, String)>,
    pub message: Option<String>,
    pub opened: Instant,
    /// La muestra (emulacion propia) y el tamaño con que se armo.
    pub sample_emu: Option<(crate::emu::Emu, crate::view::ViewState, usize, usize)>,
    /// El cajon ocupa desde aca (px de la ventana), segun el ultimo cuadro.
    pub x0: f32,
    /// El proximo cuadro desplaza el contenido hasta la fila enfocada.
    pub follow: bool,
    /// Se anima al abrir (no con "reducir animaciones" de Windows).
    pub anim: bool,
    /// Lo de afuera de `etherm.toml` que muestran las paginas de la shell (`refresh_rows`).
    pub shell: rows::ShellInfo,
    /// El prompt dibujado por oh-my-posh para la muestra (el ultimo que llego).
    pub prompt: Option<prompt::Rendered>,
    /// La vista previa del prompt pedida y todavia sin llegar.
    pub prompt_rx: Option<std::sync::mpsc::Receiver<Result<prompt::Rendered, String>>>,
    /// Lo que se va a pedir cuando pasen 150 ms sin cambios (config de oh-my-posh, carpeta, ancho),
    /// y la huella de lo ultimo pedido.
    pub prompt_job: Option<(serde_json::Value, std::path::PathBuf, u16)>,
    pub prompt_key: u64,
    /// Los colores que pone el perfil con athanor (para la muestra de PSReadLine), leidos una vez.
    pub prof: Option<Option<shell::sample::ProfileColors>>,
    /// La vista previa del cover (seccion Cover).
    pub cover: Option<CoverView>,
    /// En Cover, ver la pestaña en vez de la vista previa.
    cover_tab: bool,
    /// Abierto con Ctrl+Shift+S: sobre la pestaña, sin muestra ni vista previa salvo que se pidan.
    pub live: bool,
    /// La muestra armada es la de la shell (paginas Prompt y PSReadLine) o la general.
    pub sample_shell: bool,
}

impl Drawer {
    fn new(section: Section) -> Self {
        Drawer {
            section,
            search: TextField::default(),
            zone: Zone::Search,
            rows: Vec::new(),
            sel: 0,
            chip: 0,
            foot: 0,
            scroll: 0.0,
            content_h: 0.0,
            view_h: 0.0,
            popup: None,
            edit: None,
            record: None,
            open: HashSet::new(),
            sample: false,
            focused: true,
            hover: None,
            pressed: None,
            drag: None,
            hits: Vec::new(),
            note: None,
            message: None,
            opened: Instant::now(),
            sample_emu: None,
            x0: f32::MAX,
            follow: false,
            anim: crate::os_animations(),
            comparing: false,
            shell: rows::ShellInfo::default(),
            prompt: None,
            prompt_rx: None,
            prompt_job: None,
            prompt_key: 0,
            prof: None,
            sample_shell: false,
            cover: None,
            cover_tab: false,
            live: false,
        }
    }

    /// Se esta en las opciones del cover (la seccion, o una fila suya al buscar).
    pub fn on_cover(&self) -> bool {
        if self.search.text.trim().is_empty() {
            return self.section == Section::Cover;
        }
        self.zone == Zone::Rows
            && self.row().is_some_and(|r| match &r.kind {
                RowKind::Edit { target, .. } | RowKind::Item { target, .. } | RowKind::Add(target) => target.setting().section == Section::Cover,
                RowKind::Button(b) => matches!(b, Btn::Replay | Btn::PickMedia | Btn::PickMediaFolder | Btn::MoveToLive),
                _ => false,
            })
    }

    /// Lo que dice el control del encabezado: false, la pestaña; true, la muestra o la vista previa.
    pub fn mode(&self) -> bool {
        if self.on_cover() { !self.cover_tab } else { self.sample }
    }

    pub fn set_mode(&mut self, on: bool) {
        if self.on_cover() {
            self.cover_tab = !on;
        } else {
            self.sample = on;
            self.sample_emu = None;
        }
    }

    /// La grilla que reemplaza a la pestaña (despues de `App::sample_view`).
    pub fn grid_shown(&mut self) -> Option<(&mut crate::emu::Emu, &mut crate::view::ViewState)> {
        if let Some(v) = self.cover.as_mut().filter(|v| v.on) {
            return v.emu.as_mut().map(|(e, v)| (e, v));
        }
        self.sample_emu.as_mut().map(|(e, v, _, _)| (e, v))
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        self.hits.iter().rev().find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]).map(|(h, _)| *h)
    }

    fn row(&self) -> Option<&Row> {
        self.rows.get(self.sel)
    }

    /// La primera fila enfocable desde `i` hacia `dir` (1 o -1).
    fn next_focusable(&self, i: isize, dir: isize) -> Option<usize> {
        let mut j = i;
        while j >= 0 && (j as usize) < self.rows.len() {
            if self.rows[j as usize].focusable() && !matches!(self.rows[j as usize].kind, RowKind::Header(_)) {
                return Some(j as usize);
            }
            j += dir;
        }
        None
    }
}

/// El valor que muestra un control con `auto` (el que eligio el preset), para las opciones que
/// lleva el estilo.
pub fn effective(key: &str, style: &config::Style, cfg: &Config) -> Option<Value> {
    Some(match key {
        k if k.starts_with("cover.") => return crate::cover::fetch::auto_value(cfg, k),
        "font.size" => Value::Float(style.size_pt as f64),
        "font.family" => Value::Str(style.fonts.first()?.clone()),
        "font.fallback" => Value::List(style.fonts.iter().skip(1).map(|f| Value::Str(f.clone())).collect()),
        "window.cols" => Value::Int(style.cols as i64),
        "window.rows" => Value::Int(style.rows as i64),
        "font.render" => Value::Str(if style.xterm { "xterm" } else { "native" }.into()),
        "font.antialias" => Value::Str(if style.aliased { "aliased" } else { "grayscale" }.into()),
        _ => return None,
    })
}

/// Para mostrar un valor en una linea (con su unidad).
pub fn show_value(kind: Kind, v: &Value) -> String {
    match (kind, v) {
        (Kind::Float { unit, .. } | Kind::Int { unit, .. }, Value::Float(_) | Value::Int(_)) if !unit.is_empty() => format!("{} {unit}", v.summary()),
        (Kind::Choice(c), Value::Str(s)) => c.iter().find(|(k, _)| k == s).map(|(_, l)| l.to_string()).unwrap_or_else(|| s.clone()),
        (_, v) => v.summary(),
    }
}

/// Las opciones de un control de eleccion: con `auto` primero si la opcion lo acepta.
pub fn choices(s: Option<&Setting>, kind: Kind) -> Vec<(Value, String)> {
    let mut out = Vec::new();
    // `auto` primero, salvo que la eleccion ya lo tenga con su nombre.
    let listed = matches!(kind, Kind::Choice(c) if c.iter().any(|(v, _)| *v == "auto"));
    if s.is_some_and(|s| s.has_auto()) && !listed {
        out.push((Value::Str("auto".into()), "Auto".into()));
    }
    if let Kind::Choice(c) = kind {
        out.extend(c.iter().map(|(v, l)| (Value::Str(v.to_string()), l.to_string())));
    }
    out
}

/// Valida lo escrito en un campo de texto y lo pasa a valor.
pub fn parse_text(kind: Kind, text: &str) -> Result<Value, String> {
    let t = text.trim();
    match kind {
        Kind::Int { min, max, .. } => t.split_whitespace().next().unwrap_or("").parse::<i64>().map_err(|_| "Type a whole number.".to_string()).and_then(|n| if n < min || n > max { Err(format!("Between {min} and {max}.")) } else { Ok(Value::Int(n)) }),
        Kind::Float { min, max, .. } => t.split_whitespace().next().unwrap_or("").replace(',', ".").parse::<f64>().map_err(|_| "Type a number.".to_string()).and_then(|n| if n < min || n > max { Err(format!("Between {min} and {max}.")) } else { Ok(Value::Float(n)) }),
        Kind::FontList | Kind::Features => Ok(Value::List(t.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| Value::Str(s.to_string())).collect())),
        Kind::Regex => match regex::Regex::new(text) {
            Ok(_) => Ok(Value::Str(text.to_string())),
            Err(e) => Err(e.to_string().lines().last().unwrap_or("Not a valid regular expression.").trim().to_string()),
        },
        Kind::Color => config::ColorRef::parse(t).map(|c| Value::Str(c.to_text())).ok_or_else(|| "A #rrggbb color, or fg, bg, dim, accent, ansi:0 to ansi:15.".into()),
        _ => Ok(Value::Str(text.to_string())),
    }
}

/// Texto para editar un valor (listas separadas por coma).
pub fn edit_text(v: &Value) -> String {
    match v {
        Value::Str(s) => s.clone(),
        Value::List(l) => l.iter().map(Value::summary).collect::<Vec<_>>().join(", "),
        v => v.summary(),
    }
}

/// HSL (0..1) de un color RGB y al reves.
pub fn to_hsl(c: u32) -> [f32; 3] {
    let (r, g, b) = (((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.0;
    if mx == mn {
        return [0.0, 0.0, l];
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == r { (g - b) / d + if g < b { 6.0 } else { 0.0 } } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    [h / 6.0, s, l]
}

pub fn from_hsl(h: [f32; 3]) -> u32 {
    let [h, s, l] = h;
    let f = |n: f32| {
        let k = (n + h * 12.0) % 12.0;
        let a = s * l.min(1.0 - l);
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    let c = |v: f32| ((v.clamp(0.0, 1.0) * 255.0).round() as u32) & 255;
    (c(f(0.0)) << 16) | (c(f(8.0)) << 8) | c(f(4.0))
}

/// Las referencias de color del esquema, en el orden de la grilla del selector.
pub const REFS: [&str; 22] = ["fg", "bg", "cursor", "selection", "dim", "accent", "ansi:0", "ansi:1", "ansi:2", "ansi:3", "ansi:4", "ansi:5", "ansi:6", "ansi:7", "ansi:8", "ansi:9", "ansi:10", "ansi:11", "ansi:12", "ansi:13", "ansi:14", "ansi:15"];

impl App {
    /// Los cambios de la sesion (se crean la primera vez que se usan).
    pub(crate) fn edits(&mut self) -> &mut Edits {
        if self.edits.is_none() {
            self.edits = Some(Box::new(Edits::new(&self.cfg)));
        }
        self.edits.as_mut().unwrap()
    }

    /// Muestra `cfg` en la ventana (sin guardarla): la aplica como una recarga.
    pub(crate) fn show_cfg(&mut self, cfg: Config) {
        if cfg == self.cfg {
            return;
        }
        let l = config::resolve_with(&config::presets::Env::from_env(), cfg);
        let notice = l.message();
        if l.watch != self.watch {
            self.watch = l.watch.clone();
            self.stamp = self.watch.stamp();
        }
        let old = std::mem::replace(&mut self.cfg, l.cfg);
        self.apply(&old, l.style);
        if notice != self.notice {
            self.set_notice(notice);
        }
        self.refresh_rows();
        self.render();
    }

    /// Un cambio elegido: se aplica, entra en el historial y se guarda en un rato. `tag`: los
    /// cambios seguidos con el mismo (arrastrar, escribir) son un solo paso de deshacer.
    pub(crate) fn commit(&mut self, tag: &str, f: impl FnOnce(&mut Config) -> Result<(), String>) {
        let mut next = self.edits().committed.clone();
        if let Err(e) = f(&mut next) {
            self.drawer_message(Some(e));
            return;
        }
        self.commit_cfg(tag, next);
    }

    pub(crate) fn commit_cfg(&mut self, tag: &str, next: Config) {
        let ed = self.edits();
        if next == ed.committed {
            return;
        }
        let now = Instant::now();
        let same = !tag.is_empty() && ed.last.as_ref().is_some_and(|(t, at)| t == tag && now.duration_since(*at) < COALESCE);
        if !same {
            let prev = ed.committed.clone();
            ed.undo.push(prev);
            if ed.undo.len() > 200 {
                ed.undo.remove(0);
            }
        }
        ed.last = Some((tag.to_string(), now));
        ed.redo.clear();
        ed.committed = next.clone();
        ed.save_due = Some(now + SAVE_DELAY);
        self.schedule_save();
        self.show_cfg(next);
    }

    fn schedule_save(&mut self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(self.hwnd), crate::TIMER_SAVE, SAVE_DELAY.as_millis() as u32 + 10, None);
        }
    }

    pub(crate) fn undo(&mut self) {
        let ed = self.edits();
        let Some(prev) = ed.undo.pop() else { return };
        let cur = std::mem::replace(&mut ed.committed, prev.clone());
        ed.redo.push(cur);
        ed.last = None;
        ed.save_due = Some(Instant::now() + SAVE_DELAY);
        self.schedule_save();
        self.show_cfg(prev);
    }

    pub(crate) fn redo(&mut self) {
        let ed = self.edits();
        let Some(next) = ed.redo.pop() else { return };
        let cur = std::mem::replace(&mut ed.committed, next.clone());
        ed.undo.push(cur);
        ed.last = None;
        ed.save_due = Some(Instant::now() + SAVE_DELAY);
        self.schedule_save();
        self.show_cfg(next);
    }

    /// "Revert all": lo que habia al abrir el cajon (se puede deshacer).
    pub(crate) fn revert_all(&mut self) {
        let start = self.edits().start.clone();
        self.commit_cfg("", start);
    }

    /// Lo que todavia no se guardo (se espera medio segundo despues del ultimo cambio), ya: se cierra la
    /// pestaña, la ventana o Ethereon.
    pub(crate) fn save_pending(&mut self) {
        if self.edits.as_ref().is_some_and(|e| e.save_due.is_some()) {
            self.save_now();
        }
    }

    /// Guarda lo elegido: solo las claves que cambiaron desde lo guardado (`file::Doc`).
    pub(crate) fn save_now(&mut self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(self.hwnd), crate::TIMER_SAVE);
        }
        let Some(ed) = self.edits.as_mut() else { return };
        ed.save_due = None;
        if ed.committed == ed.saved {
            return;
        }
        let Some(dir) = config::config_dir() else { return };
        let path = dir.join(config::file::FILE);
        let r = config::file::save_changes(&path, &ed.saved, &ed.committed);
        match r {
            Ok(()) => {
                ed.saved = ed.committed.clone();
                // etherm.json (si se pidio) dice lo mismo.
                // La escritura propia no es una edicion de afuera: no se recarga. Si el JSON tiene
                // algo sin leer, si.
                if config::json::refresh(&dir, &ed.saved) {
                    self.stamp = self.watch.stamp();
                }
                if self.notice.as_deref().is_some_and(|n| n.starts_with("Could not save")) {
                    self.set_notice(None);
                }
            }
            Err(e) => {
                let msg = format!("Could not save etherm.toml: {e}");
                self.set_notice(Some(msg));
                self.render();
            }
        }
    }

    /// `etherm.toml` cambio por afuera (otro editor, otra ventana): eso manda.
    pub(crate) fn edits_reloaded(&mut self) {
        let cfg = self.cfg.clone();
        if let Some(ed) = self.edits.as_mut() {
            if ed.saved != cfg {
                ed.saved = cfg.clone();
                ed.committed = cfg;
                ed.redo.clear();
                ed.save_due = None;
            }
        }
        self.refresh_rows();
    }

    // --- El cajon ---

    /// Ctrl+, y el menu: abre (en `section`, si se dice) o cierra.
    pub(crate) fn settings_toggle(&mut self, section: Option<Section>) {
        if self.drawer.is_some() && section.is_none() {
            self.settings_close();
        } else {
            self.settings_open(section);
        }
    }

    /// Ctrl+Shift+S: settings sobre la pestaña de ahora, en "This tab" en todas las secciones (Cover
    /// tambien: sin vista previa ni Replay). Cada cambio se ve en la terminal de verdad y se guarda
    /// como siempre. Con settings abierto (de cualquier modo), lo cierra. En una pestaña o ventana
    /// que es solo settings no hace nada.
    pub(crate) fn settings_live_toggle(&mut self) {
        if self.settings_only {
            return;
        }
        if self.drawer.is_some() {
            self.settings_close();
            return;
        }
        self.settings_open(None);
        if let Some(d) = self.drawer.as_mut() {
            d.live = true;
            d.cover_tab = true;
            d.sample = false;
            d.sample_emu = None;
        }
        self.render();
    }

    pub(crate) fn settings_open(&mut self, section: Option<Section>) {
        self.palette_close(false);
        let ed = self.edits();
        ed.start = ed.committed.clone();
        if self.drawer.is_none() {
            // Las fuentes del sistema se buscan ya, en otro hilo: la lista de Font sale completa.
            let _ = fontpick::families(self.hwnd, crate::WM_SETTINGS_WAKE);
            // Los diseños se compilan ya, de fondo y de a uno: al elegirlos en Cover la vista previa sale
            // en el acto (cover/warm.rs).
            crate::cover::warm::kick(crate::cover::warm::picks(&self.cfg), self.style.palette.clone(), true);
            let first = rows::visible_sections().first().copied().unwrap_or(Section::Appearance);
            self.drawer = Some(Box::new(Drawer::new(section.unwrap_or(first))));
            self.renderer.ui_grow(true);
            unsafe {
                // Soltar un archivo de esquema en la ventana lo importa.
                windows::Win32::UI::Shell::DragAcceptFiles(self.hwnd, true);
            }
        } else if let Some(sec) = section {
            let d = self.drawer.as_mut().unwrap();
            d.section = sec;
            d.search.clear();
            d.scroll = 0.0;
            d.sel = 0;
        }
        if let Some(d) = self.drawer.as_mut() {
            d.focused = true;
        }
        self.update_focus();
        self.refresh_rows();
        self.render();
    }

    pub(crate) fn settings_close(&mut self) {
        let Some(mut d) = self.drawer.take() else { return };
        // Una vista previa sin elegir se descarta.
        if let Some(Popup::List { before, preview: true, .. } | Popup::Color { before, .. }) = d.popup.take() {
            self.show_cfg(before);
        }
        if self.edits.as_ref().is_some_and(|e| e.save_due.is_some()) {
            self.save_now();
        }
        drop(d);
        // El panel de settings de Ethereon: se oculta (no se ve la shell de abajo) y Ethereon cierra
        // la pestaña con `exit`, como cuando termina una shell.
        if let Some(e) = self.embed.as_ref().filter(|_| self.settings_only) {
            crate::embed::settings_done(e.id, self.hwnd);
            return;
        }
        // `etherm --settings`: la ventana era solo para esto.
        if self.settings_only {
            winplace::remember(self.hwnd);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd);
            }
            return;
        }
        self.renderer.ui_grow(false);
        unsafe {
            windows::Win32::UI::Shell::DragAcceptFiles(self.hwnd, false);
        }
        self.update_focus();
        self.render();
    }

    /// El foco de la terminal: la ventana tiene el foco y el cajon no se lo saco.
    pub(crate) fn update_focus(&mut self) {
        let f = self.focused && !self.drawer.as_ref().is_some_and(|d| d.focused) && self.palette.is_none();
        let t = self.tab_mut();
        if t.v.focused != f {
            t.v.focused = f;
            t.v.cursor_on = true;
        }
    }

    fn drawer_message(&mut self, m: Option<String>) {
        if let Some(d) = self.drawer.as_mut() {
            d.message = m;
        } else if let Some(m) = m {
            self.set_notice(Some(m));
        }
    }

    /// Arma de nuevo las filas (cambio la seccion, la busqueda o la config) y deja el foco en la
    /// misma fila si sigue.
    pub(crate) fn refresh_rows(&mut self) {
        let cfg = self.edits.as_ref().map(|e| e.committed.clone()).unwrap_or_else(|| self.cfg.clone());
        let km = keys::Keymap::new(&cfg);
        let Some(d) = self.drawer.as_mut() else { return };
        let id = d.row().map(Row::id);
        // El perfil de PowerShell y la copia del prompt solo se leen para las paginas de la shell
        // (o la busqueda, que puede llegar a ellas).
        d.shell = if matches!(d.section, Section::Prompt | Section::PsReadLine) || !d.search.text.trim().is_empty() { shell_info(&cfg) } else { rows::ShellInfo::default() };
        d.rows = rows::build(d.section, &d.search.text, &cfg, &km, &d.open, &d.shell);
        d.sel = id.and_then(|id| d.rows.iter().position(|r| r.id() == id)).or_else(|| d.next_focusable(0, 1)).unwrap_or(0);
        d.chip = d.chip.min(8);
    }

    fn set_section(&mut self, sec: Section) {
        if let Some(d) = self.drawer.as_mut() {
            d.section = sec;
            d.search.clear();
            d.scroll = 0.0;
            d.sel = 0;
            d.popup = None;
            d.edit = None;
            d.note = None;
        }
        self.refresh_rows();
        if let Some(d) = self.drawer.as_mut() {
            d.sel = d.next_focusable(0, 1).unwrap_or(0);
        }
    }

    /// La config sobre la que se edita (la elegida, no una vista previa).
    fn base_cfg(&mut self) -> Config {
        self.edits().committed.clone()
    }

    /// El valor de una fila (con `auto` resuelto si hace falta para un deslizador).
    fn row_value(&mut self, target: &Target) -> Option<Value> {
        let cfg = self.base_cfg();
        // Render: el del diseño que se ve (el que recuerda, o el de todos).
        if target.setting().key == "cover.render" {
            return Some(Value::Str(crate::cover::design::mode_for(&cfg, &cfg.cover.design)));
        }
        target.get(&cfg)
    }

    /// Escribe el valor de una fila.
    fn set_row(&mut self, tag: &str, target: &Target, v: Option<Value>) {
        let t = target.clone();
        let key = t.setting().key;
        self.commit(tag, move |c| {
            t.set(c, v).map_err(|e| format!("{key}: {e}"))?;
            follow_design(key, c);
            Ok(())
        });
        // El atajo global elegido aca gana sobre el archivo viejo `hotkey` (se renombra).
        if key == "hotkey.combo" {
            if let Some(dir) = config::config_dir() {
                let old = dir.join("hotkey");
                if old.is_file() {
                    let _ = std::fs::rename(&old, dir.join("hotkey.old"));
                }
            }
        }
    }

    // --- Teclado ---

    /// Una tecla con el cajon abierto y con foco. `true`: atendida.
    pub(crate) fn drawer_key(&mut self, vk: u16, m: Mods) -> bool {
        let Some(d) = self.drawer.as_mut() else { return false };
        // Grabando un atajo: la tecla es el atajo.
        if let Some((row, rec)) = d.record.clone() {
            return self.record_key(row, rec, vk, m);
        }
        if d.popup.is_some() {
            return self.popup_key(vk, m);
        }
        if d.edit.is_some() {
            return self.edit_key(vk, m);
        }
        // Las de toda la sesion.
        match (vk, m.ctrl, m.shift) {
            (0x5A, true, false) => {
                self.undo();
                return true;
            }
            (0x59, true, false) | (0x5A, true, true) => {
                self.redo();
                return true;
            }
            (0x46, true, _) => {
                let d = self.drawer.as_mut().unwrap();
                d.zone = Zone::Search;
                d.search.anchor = 0;
                d.search.caret = d.search.len();
                self.render();
                return true;
            }
            (input::VK_UP | input::VK_DOWN, true, false) => {
                let secs = rows::visible_sections();
                let d = self.drawer.as_ref().unwrap();
                let i = secs.iter().position(|s| *s == d.section).unwrap_or(0) as isize + if vk == input::VK_UP { -1 } else { 1 };
                if let Some(sec) = secs.get(i.clamp(0, secs.len() as isize - 1) as usize) {
                    self.set_section(*sec);
                    self.render();
                }
                return true;
            }
            _ => {}
        }
        let d = self.drawer.as_mut().unwrap();
        if vk == input::VK_ESCAPE {
            if d.zone == Zone::Search && !d.search.text.is_empty() {
                d.search.clear();
                self.refresh_rows();
                self.render();
            } else {
                self.settings_close();
            }
            return true;
        }
        if vk == input::VK_TAB {
            let order = [Zone::Search, Zone::Rows, Zone::Rail, Zone::Footer];
            let i = order.iter().position(|z| *z == d.zone).unwrap_or(0);
            d.zone = order[(i + if m.shift { 3 } else { 1 }) % 4];
            if d.zone == Zone::Rows && !d.rows.get(d.sel).is_some_and(|r| r.focusable() && !matches!(r.kind, RowKind::Header(_))) {
                d.sel = d.next_focusable(0, 1).unwrap_or(0);
            }
            self.scroll_to_sel();
            self.render();
            return true;
        }
        match d.zone {
            Zone::Search => {
                if matches!(vk, input::VK_DOWN | input::VK_RETURN) {
                    d.zone = Zone::Rows;
                    d.sel = d.next_focusable(0, 1).unwrap_or(0);
                    d.scroll = 0.0;
                    self.render();
                    return true;
                }
                let hwnd = self.hwnd;
                let r = d.search.key(vk, m, &mut |c| clip(hwnd, c));
                if r == Edit::Changed {
                    d.scroll = 0.0;
                    self.refresh_rows();
                }
                if r != Edit::No {
                    self.render();
                }
                true
            }
            Zone::Rail => {
                let secs = rows::visible_sections();
                let i = secs.iter().position(|s| *s == d.section).unwrap_or(0) as isize;
                let j = match vk {
                    input::VK_UP => i - 1,
                    input::VK_DOWN => i + 1,
                    input::VK_HOME => 0,
                    input::VK_END => secs.len() as isize - 1,
                    input::VK_RETURN | input::VK_RIGHT => {
                        d.zone = Zone::Rows;
                        d.sel = d.next_focusable(0, 1).unwrap_or(0);
                        self.render();
                        return true;
                    }
                    _ => return true,
                };
                if let Some(sec) = secs.get(j.clamp(0, secs.len() as isize - 1) as usize) {
                    self.set_section(*sec);
                    if let Some(d) = self.drawer.as_mut() {
                        d.zone = Zone::Rail;
                    }
                    self.render();
                }
                true
            }
            Zone::Footer => {
                match vk {
                    input::VK_LEFT => d.foot = d.foot.saturating_sub(1),
                    input::VK_RIGHT => d.foot = (d.foot + 1).min(FOOT.len() - 1),
                    input::VK_RETURN | input::VK_SPACE => {
                        let f = FOOT[d.foot];
                        self.footer(f);
                    }
                    _ => {}
                }
                self.render();
                true
            }
            Zone::Rows => self.rows_key(vk, m),
        }
    }

    fn rows_key(&mut self, vk: u16, m: Mods) -> bool {
        let d = self.drawer.as_mut().unwrap();
        // Alt+Up / Alt+Down: el segmento del prompt sube o baja.
        if m.alt && matches!(vk, input::VK_UP | input::VK_DOWN) {
            if let Some(RowKind::Seg { block, index } | RowKind::SegField { block, index, .. }) = d.rows.get(d.sel).map(|r| r.kind.clone()) {
                self.seg_step(block, index, if vk == input::VK_UP { 0 } else { 1 });
                self.render();
                return true;
            }
        }
        let d = self.drawer.as_mut().unwrap();
        let n = d.rows.len();
        let mv = |d: &mut Drawer, to: Option<usize>| {
            if let Some(t) = to {
                d.sel = t;
                d.chip = 0;
                d.note = None;
            }
        };
        match vk {
            input::VK_UP => {
                let to = d.next_focusable(d.sel as isize - 1, -1);
                if to.is_none() {
                    d.zone = Zone::Search;
                }
                mv(d, to);
            }
            input::VK_DOWN => {
                let to = d.next_focusable(d.sel as isize + 1, 1);
                mv(d, to);
            }
            input::VK_PRIOR | input::VK_NEXT => {
                let page = (d.view_h / 32.0).max(1.0) as isize;
                let to = if vk == input::VK_PRIOR { d.next_focusable((d.sel as isize - page).max(0), 1) } else { d.next_focusable((d.sel as isize + page).min(n as isize - 1), -1) };
                mv(d, to);
            }
            input::VK_HOME if !m.shift => {
                let to = d.next_focusable(0, 1);
                mv(d, to);
            }
            input::VK_END if !m.shift => {
                let to = d.next_focusable(n as isize - 1, -1);
                mv(d, to);
            }
            _ => return self.row_action_key(vk, m),
        }
        self.scroll_to_sel();
        self.render();
        true
    }

    /// Lo que hace una tecla sobre la fila enfocada, segun su control.
    fn row_action_key(&mut self, vk: u16, m: Mods) -> bool {
        let d = self.drawer.as_ref().unwrap();
        let i = d.sel;
        let Some(row) = d.rows.get(i).cloned() else { return true };
        let (enter, space, left, right, del) = (vk == input::VK_RETURN, vk == input::VK_SPACE, vk == input::VK_LEFT, vk == input::VK_RIGHT, vk == input::VK_DELETE || vk == input::VK_BACK);
        match &row.kind {
            RowKind::Edit { kind, target } => {
                if del {
                    self.set_row("", target, None);
                    return true;
                }
                match kind {
                    Kind::Bool if enter || space || left || right => {
                        let on = self.row_value(target).is_some_and(|v| v == Value::Bool(true));
                        let new = if left { false } else if right { true } else { !on };
                        self.set_row("", target, Some(Value::Bool(new)));
                    }
                    Kind::Choice(_) | Kind::Scheme | Kind::Font if left || right => self.step_choice(i, target, *kind, if left { -1 } else { 1 }),
                    Kind::Choice(_) | Kind::Scheme | Kind::Font if enter || space => self.open_list(i),
                    Kind::Text if picks(target.setting().key) && (enter || space) => self.open_list(i),
                    Kind::Int { .. } | Kind::Float { .. } if left || right => {
                        let k = if m.shift { 10.0 } else { 1.0 } * if left { -1.0 } else { 1.0 };
                        self.step_number(target, *kind, k);
                    }
                    Kind::Int { .. } | Kind::Float { .. } if enter => self.start_edit(i),
                    Kind::Color if enter || space => self.open_color(i),
                    Kind::Combo if enter || space => self.start_record(i, Recording::Hotkey),
                    Kind::Features if enter || space => self.open_list(i),
                    Kind::Text | Kind::Path | Kind::Regex | Kind::FontList | Kind::Color if enter => self.start_edit(i),
                    _ => return true,
                }
            }
            RowKind::Item { target, removable } => {
                let id = row.id();
                let d = self.drawer.as_mut().unwrap();
                if enter || space || right || left {
                    let open = d.open.contains(&id);
                    if (open && !right) || (!open && !left) {
                        if open {
                            d.open.remove(&id);
                        } else {
                            d.open.insert(id);
                        }
                        self.refresh_rows();
                    }
                } else if del && *removable {
                    let t = target.clone();
                    self.set_row("", &t, None);
                }
            }
            RowKind::Add(t) => {
                if enter || space {
                    self.add_item(t.setting());
                }
            }
            RowKind::Binding(a) => {
                let cfg = self.base_cfg();
                let chords = keys::Keymap::new(&cfg).chords_of(a);
                let d = self.drawer.as_mut().unwrap();
                if left {
                    d.chip = d.chip.saturating_sub(1);
                } else if right {
                    d.chip = (d.chip + 1).min(chords.len());
                } else if enter || space {
                    let replace = chords.get(d.chip).copied();
                    self.start_record(i, Recording::Binding(a.clone(), replace));
                } else if del {
                    if let Some(c) = chords.get(d.chip).copied() {
                        self.unbind(a, c);
                    }
                }
            }
            RowKind::Send(chord) => {
                if del {
                    let c = chord.clone();
                    self.commit("", move |cfg| {
                        cfg.keys.keys.remove_entry(&c);
                        Ok(())
                    });
                } else if enter {
                    self.start_edit(i);
                }
            }
            RowKind::Button(b) if enter || space => {
                let b = *b;
                self.button(b);
            }
            RowKind::Seg { block, index } => {
                let id = row.id();
                let d = self.drawer.as_mut().unwrap();
                if enter || space || right || left {
                    let open = d.open.contains(&id);
                    if (open && !right) || (!open && !left) {
                        if open {
                            d.open.remove(&id);
                        } else {
                            d.open.insert(id);
                        }
                        self.refresh_rows();
                    }
                } else if del {
                    let (b, x) = (*block, *index);
                    self.seg_remove(b, x);
                }
            }
            RowKind::SegField { block, index, field } => {
                let (b, x, f) = (*block, *index, *field);
                match f {
                    SegField::Template | SegField::Foreground | SegField::Background if enter => self.start_edit(i),
                    SegField::Template | SegField::Foreground | SegField::Background if del => self.seg_set(b, x, f, String::new()),
                    SegField::Foreground | SegField::Background if left || right => self.seg_step_color(b, x, f, if left { -1 } else { 1 }),
                    SegField::Style if left || right || enter || space => {
                        let cur = self.drawer.as_ref().and_then(|d| d.shell.segment(b, x)).map(|s| s.style.clone()).unwrap_or_default();
                        let k = rows::SEG_STYLES.iter().position(|(v, _)| *v == cur).map(|k| k as isize).unwrap_or(0);
                        let j = if left { (k - 1).max(0) } else if right { (k + 1).min(2) } else { (k + 1) % 3 };
                        self.seg_set(b, x, f, rows::SEG_STYLES[j as usize].0.to_string());
                    }
                    SegField::Order => {
                        let d = self.drawer.as_mut().unwrap();
                        if left {
                            d.chip = d.chip.saturating_sub(1).min(2);
                        } else if right {
                            d.chip = (d.chip + 1).min(2);
                        } else if enter || space {
                            let k = d.chip.min(2);
                            self.seg_step(b, x, k);
                        }
                    }
                    _ => {}
                }
            }
            _ => return true,
        }
        self.render();
        true
    }

    // --- Segmentos del prompt (la copia de Etherm, `shell::prompt::PromptDoc`) ---

    /// Cambia la copia del prompt y la deja en uso: `etherm.omp.json` de nuevo y la tecla de
    /// recarga a las pestañas de PowerShell. No entra en Ctrl+Z (es otro archivo).
    fn seg_change(&mut self, f: impl FnOnce(&mut prompt::PromptDoc) -> Result<(), String>) -> bool {
        let Some(dir) = shell::dir() else { return false };
        let paths = prompt::Paths::from_env(dir);
        let r = prompt::customize(&paths).and_then(|c| prompt::PromptDoc::open(&c)).and_then(|mut doc| {
            f(&mut doc)?;
            doc.save()
        });
        if let Err(e) = r {
            self.drawer_message(Some(e));
            self.refresh_rows();
            return false;
        }
        if let Err(e) = shell::write(&self.cfg) {
            self.drawer_message(Some(format!("Could not write the shell settings: {e}")));
        }
        for t in &self.tabs {
            shell::reapply(t);
        }
        if let Some(d) = self.drawer.as_mut() {
            d.sample_emu = None;
        }
        self.refresh_rows();
        true
    }

    fn seg_set(&mut self, block: usize, index: usize, field: SegField, value: String) {
        self.seg_change(move |doc| doc.set(block, index, field.key(), value.trim()));
    }

    /// ← / → en un color: el anterior o el siguiente de la paleta del prompt (vacio = el del tema).
    fn seg_step_color(&mut self, block: usize, index: usize, field: SegField, dir: isize) {
        let Some(d) = self.drawer.as_ref() else { return };
        let mut list: Vec<String> = vec![String::new()];
        list.extend(d.shell.palette.iter().map(|(k, _)| format!("p:{k}")));
        if field == SegField::Background {
            list.push("transparent".into());
        }
        let cur = d.shell.segment(block, index).map(|s| if field == SegField::Foreground { s.foreground.clone() } else { s.background.clone() }).unwrap_or_default();
        let k = list.iter().position(|v| *v == cur).map(|k| k as isize).unwrap_or(0);
        let j = (k + dir).clamp(0, list.len() as isize - 1) as usize;
        if list[j] != cur {
            self.seg_set(block, index, field, list[j].clone());
        }
    }

    /// Mueve un segmento: 0 sube, 1 baja, 2 pasa al otro lado. Queda elegido (y abierto si lo
    /// estaba).
    fn seg_step(&mut self, block: usize, index: usize, how: usize) {
        let Some(d) = self.drawer.as_ref() else { return };
        let Some(Ok(segs)) = d.shell.segments.as_ref() else { return };
        let len = segs.iter().filter(|s| s.block == block).count();
        let right = segs.iter().any(|s| s.block == block && s.right);
        let to = match how {
            0 if index > 0 => (block, index - 1),
            1 if index + 1 < len => (block, index + 1),
            2 => {
                let Some(other) = segs.iter().find(|s| s.right != right).map(|s| s.block) else {
                    self.drawer_message(Some(format!("This prompt has no {} block.", if right { "left" } else { "right" })));
                    return;
                };
                let n = segs.iter().filter(|s| s.block == other).count();
                // A la izquierda, antes del simbolo final (un `text`); a la derecha, primero.
                let last_text = segs.iter().filter(|s| s.block == other).last().is_some_and(|s| s.kind == "text");
                (other, if right { if last_text { n - 1 } else { n } } else { 0 })
            }
            _ => return,
        };
        let sel = d.rows.get(d.sel).map(|r| r.kind.clone());
        let was_open = d.open.contains(&format!("seg:{block}.{index}+"));
        if !self.seg_change(move |doc| doc.move_to((block, index), to)) {
            return;
        }
        let d = self.drawer.as_mut().unwrap();
        d.open.retain(|id| !id.starts_with("seg:"));
        if was_open {
            d.open.insert(format!("seg:{}.{}+", to.0, to.1));
        }
        self.refresh_rows();
        let want = match sel {
            Some(RowKind::SegField { field, .. }) if was_open => Row { kind: RowKind::SegField { block: to.0, index: to.1, field }, label: String::new(), help: String::new(), depth: 0 }.id(),
            _ => format!("seg:{}.{}+", to.0, to.1),
        };
        let d = self.drawer.as_mut().unwrap();
        if let Some(i) = d.rows.iter().position(|r| r.id() == want) {
            d.sel = i;
        }
        self.scroll_to_sel();
    }

    fn seg_remove(&mut self, block: usize, index: usize) {
        if self.seg_change(move |doc| doc.remove(block, index).map(|_| ())) {
            if let Some(d) = self.drawer.as_mut() {
                d.open.retain(|id| !id.starts_with("seg:"));
            }
            self.refresh_rows();
        }
    }

    /// Agrega un segmento del catalogo al final del bloque (a la izquierda, antes del simbolo).
    fn seg_add(&mut self, block: usize, kind: &str) {
        let Some(d) = self.drawer.as_ref() else { return };
        let Some(Ok(segs)) = d.shell.segments.as_ref() else { return };
        let mine: Vec<&prompt::Segment> = segs.iter().filter(|s| s.block == block).collect();
        let right = mine.first().is_some_and(|s| s.right);
        let at = if !right && mine.last().is_some_and(|s| s.kind == "text") { mine.len() - 1 } else { mine.len() };
        let k = kind.to_string();
        if !self.seg_change(move |doc| doc.add(block, at, &k)) {
            return;
        }
        // Uno del catalogo que `[prompt.show]` saca (los que el tema no trae empiezan en false): se
        // prende, si no agregarlo no se veria.
        if let Some(st) = rows::segment_show(kind) {
            if (st.get)(&self.base_cfg()) == Value::Bool(false) {
                self.set_row("", &Target::Setting(st), Some(Value::Bool(true)));
            }
        }
        let id = format!("seg:{block}.{at}+");
        if let Some(d) = self.drawer.as_mut() {
            d.open.retain(|id| !id.starts_with("seg:"));
            d.open.insert(id.clone());
        }
        self.refresh_rows();
        if let Some(d) = self.drawer.as_mut() {
            if let Some(i) = d.rows.iter().position(|r| r.id() == id) {
                d.sel = i;
            }
        }
        self.scroll_to_sel();
    }

    /// "Add a segment": la lista de los que Etherm sabe agregar.
    fn open_segment_list(&mut self, row: usize) {
        let mut items: Vec<PopItem> = prompt::CATALOG.iter().map(|k| PopItem { value: Some(Value::Str(k.kind.into())), label: rows::segment_name(k.kind), hint: k.kind.into(), face: Face::Regular, swatch: None }).collect();
        items.push(PopItem { value: Some(Value::Str("text".into())), label: "Text".into(), hint: "text".into(), face: Face::Regular, swatch: None });
        let before = self.cfg.clone();
        if let Some(d) = self.drawer.as_mut() {
            d.popup = Some(Popup::list(row, items, 0, false, before));
        }
    }

    /// "Connect to my profile" / "Disconnect": el bloque del perfil de PowerShell, con el cambio a
    /// la vista antes (en modo prueba sin cuadros: se acepta solo, con `ETHERM_PROFILE`).
    fn profile_hook(&mut self) {
        let st = self.drawer.as_ref().and_then(|d| d.shell.hook.clone()).and_then(Result::ok);
        let connect = st != Some(shell::hook::Status::Connected);
        let msg = match shell::hook::run(connect, crate::test_mode(), Some(self.hwnd)) {
            Ok(m) | Err(m) => m,
        };
        self.drawer_message(Some(msg));
        self.refresh_rows();
    }

    /// ← / → en una eleccion: la opcion de al lado, elegida (un solo paso de deshacer si se
    /// sigue apretando).
    fn step_choice(&mut self, row: usize, target: &Target, kind: Kind, dir: isize) {
        let items = self.list_items(row);
        if items.is_empty() {
            return;
        }
        let cur = self.row_value(target);
        let i = items.iter().position(|it| it.value == cur || (it.value.is_none() && cur.is_none())).map(|i| i as isize).unwrap_or(-1);
        let j = (i + dir).clamp(0, items.len() as isize - 1) as usize;
        let v = items[j].value.clone();
        let tag = format!("step:{}", target.id());
        let _ = kind;
        self.set_row(&tag, target, v);
    }

    /// ← / → en un numero: un paso (Shift: diez). Desde `auto`, desde el valor del preset.
    fn step_number(&mut self, target: &Target, kind: Kind, k: f64) {
        let cur = match self.row_value(target) {
            Some(Value::Int(n)) => n as f64,
            Some(Value::Float(f)) => f,
            _ => effective(&target.window_key(), &self.base, &self.cfg).and_then(|v| match v {
                Value::Int(n) => Some(n as f64),
                Value::Float(f) => Some(f),
                _ => None,
            }).unwrap_or(0.0),
        };
        let v = match kind {
            Kind::Int { min, max, step, .. } => Value::Int((cur as i64 + (step as f64 * k) as i64).clamp(min, max)),
            Kind::Float { min, max, step, .. } => {
                let x = ((cur + step * k) / step).round() * step;
                Value::Float((x.clamp(min, max) * 1000.0).round() / 1000.0)
            }
            _ => return,
        };
        let tag = format!("num:{}", target.id());
        self.set_row(&tag, target, Some(v));
    }

    /// Saca un atajo de una accion: si es del usuario, se borra su entrada; si es de los de
    /// siempre, se escribe `"none"`.
    fn unbind(&mut self, a: &Action, c: Chord) {
        let a = a.clone();
        self.commit("", move |cfg| {
            let id = c.id();
            let user = cfg.keys.keys.get(&id).is_some_and(|v| keys::binding_action(v).is_ok_and(|x| x == a));
            if user {
                cfg.keys.keys.remove_entry(&id);
            } else {
                cfg.keys.keys.set_entry(&id, Value::Str("none".into()));
            }
            Ok(())
        });
    }

    fn add_item(&mut self, s: &'static Setting) {
        let cfg = self.base_cfg();
        let item = rows::new_item(s, &cfg);
        let mut v = (s.get)(&cfg);
        let id = match &mut v {
            Value::List(l) => {
                l.push(item);
                format!("{}[{}]+", s.key, l.len() - 1)
            }
            Value::Table(t) => {
                let mut n = 1;
                while t.iter().any(|(k, _)| *k == format!("new{n}")) {
                    n += 1;
                }
                t.push((format!("new{n}"), item));
                format!("{}.new{n}+", s.key)
            }
            _ => return,
        };
        self.commit("", move |c| (s.set)(c, &v));
        if let Some(d) = self.drawer.as_mut() {
            d.open.insert(id.clone());
        }
        self.refresh_rows();
        if let Some(d) = self.drawer.as_mut() {
            if let Some(i) = d.rows.iter().position(|r| r.id() == id) {
                d.sel = i;
            }
        }
        self.scroll_to_sel();
    }

    pub(crate) fn button(&mut self, b: Btn) {
        match b {
            Btn::Profile => self.profile_hook(),
            Btn::AddSegment(_) => {
                let i = self.drawer.as_ref().map(|d| d.sel).unwrap_or(0);
                self.open_segment_list(i);
            }
            Btn::ImportScheme => self.import_dialog(),
            Btn::ImportWt => self.import_wt(),
            Btn::PickPrompt => self.pick_prompt(),
            Btn::Replay => self.cover_replay(),
            Btn::PickMedia => self.pick_media(false),
            Btn::PickMediaFolder => self.pick_media(true),
            Btn::JsonEdit => self.json_edit(),
            Btn::JsonCopy => self.json_copy(),
            Btn::JsonPaste => self.json_paste(),
            Btn::MoveToLive => self.overlay_move(),
            Btn::AddSend => {
                let i = self.drawer.as_ref().map(|d| d.sel).unwrap_or(0);
                self.start_record(i, Recording::Send);
            }
            Btn::AddProfile => {
                let cfg = self.base_cfg();
                let mut n = 1;
                while cfg.profile_defs.profile.get(&format!("profile{n}")).is_some() {
                    n += 1;
                }
                let id = format!("profile{n}");
                let id2 = id.clone();
                self.commit("", move |c| {
                    let mut t = Value::Table(Vec::new());
                    t.set_entry("name", Value::Str(format!("Profile {n}")));
                    t.set_entry("command", Value::Str("cmd".into()));
                    c.profile_defs.profile.set_entry(&id2, t);
                    Ok(())
                });
                let row = format!("profile.{id}+");
                if let Some(d) = self.drawer.as_mut() {
                    d.open.insert(row.clone());
                }
                self.refresh_rows();
                if let Some(d) = self.drawer.as_mut() {
                    if let Some(i) = d.rows.iter().position(|r| r.id() == row) {
                        d.sel = i;
                    }
                }
                self.scroll_to_sel();
            }
        }
    }

    pub(crate) fn footer(&mut self, f: Foot) {
        match f {
            Foot::Undo => self.undo(),
            Foot::Redo => self.redo(),
            Foot::Revert => self.revert_all(),
            Foot::Open => {
                self.save_now();
                if let Some(dir) = config::config_dir() {
                    let p = dir.join(config::file::FILE);
                    if !p.is_file() {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = std::fs::write(&p, "# Etherm settings. `etherm --print-config --defaults <file>` writes every key with its help.\n");
                    }
                    if !crate::test_mode() {
                        crate::os::open(&p.to_string_lossy());
                    }
                }
            }
            Foot::Json => self.json_edit(),
            Foot::Reveal => {
                if let Some(dir) = config::config_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    if !crate::test_mode() {
                        crate::os::open(&dir.to_string_lossy());
                    }
                }
            }
        }
    }

    // --- Las opciones como JSON (config/json.rs) ---

    /// "Edit as JSON": escribe `etherm.json` con lo de ahora (y su esquema) y lo abre en el editor.
    /// Mientras exista, lo que se guarde ahi pasa a `etherm.toml`.
    pub(crate) fn json_edit(&mut self) {
        self.save_now();
        let Some(dir) = config::config_dir() else { return };
        let cfg = self.edits.as_ref().map(|e| e.committed.clone()).unwrap_or_else(|| self.cfg.clone());
        match config::json::write_to_edit(&dir, &cfg) {
            Ok(()) => {
                // La escritura propia no es una edicion de afuera.
                self.stamp = self.watch.stamp();
                if !crate::test_mode() {
                    crate::os::open(&dir.join(config::json::FILE).to_string_lossy());
                }
                self.drawer_message(Some("etherm.json: what you save there applies here, and changes made here are written there.".into()));
            }
            Err(e) => self.drawer_message(Some(e)),
        }
        self.render();
    }

    /// "Copy settings as JSON": todas las opciones que no estan en su valor por defecto.
    pub(crate) fn json_copy(&mut self) {
        let cfg = self.edits.as_ref().map(|e| e.committed.clone()).unwrap_or_else(|| self.cfg.clone());
        let n = config::sections::all().filter(|s| !s.is_default(&cfg)).count();
        crate::os::copy(self.hwnd, &config::json::to_text(&cfg));
        self.drawer_message(Some(format!("Copied {n} setting{} as JSON. Paste them in another Etherm with \"Paste settings from JSON\".", if n == 1 { "" } else { "s" })));
        self.render();
    }

    /// "Paste settings from JSON": el JSON del portapapeles reemplaza todas las opciones (lo que no
    /// esta vuelve a su valor por defecto). Se puede deshacer.
    pub(crate) fn json_paste(&mut self) {
        let Some(text) = crate::os::paste(self.hwnd) else {
            self.drawer_message(Some("The clipboard has no text.".into()));
            self.render();
            return;
        };
        let (cfg, issues) = config::json::parse(&text);
        if let Some(e) = issues.iter().find(|i| i.error) {
            self.drawer_message(Some(format!("Nothing pasted: {e}")));
            self.render();
            return;
        }
        let n = config::diff(&self.edits().committed, &cfg).1.len();
        self.commit_cfg("", cfg);
        let warn = issues.first().map(|i| format!(" ({i})")).unwrap_or_default();
        self.drawer_message(Some(format!("Pasted: {n} setting{} changed{warn}. Ctrl+Z undoes it.", if n == 1 { "" } else { "s" })));
        self.render();
    }

    // --- Texto en una fila ---

    fn start_edit(&mut self, row: usize) {
        let d = self.drawer.as_ref().unwrap();
        let Some(r) = d.rows.get(row).cloned() else { return };
        let (text, before) = match &r.kind {
            RowKind::Edit { target, .. } => {
                let v = self.row_value(target);
                let shown = v.clone().or_else(|| effective(&target.window_key(), &self.base, &self.cfg));
                (shown.map(|v| if v == Value::Str("auto".into()) { String::new() } else { edit_text(&v) }).unwrap_or_default(), v)
            }
            RowKind::Send(c) => {
                let cfg = self.base_cfg();
                let t = cfg.keys.keys.get(c).and_then(|v| v.get("send")).and_then(|s| s.as_str()).map(keys::escape).unwrap_or_default();
                (t, None)
            }
            RowKind::SegField { block, index, field } => {
                let s = d.shell.segment(*block, *index);
                let t = s.map(|s| match field {
                    SegField::Template => s.template.clone(),
                    SegField::Foreground => s.foreground.clone(),
                    SegField::Background => s.background.clone(),
                    _ => String::new(),
                });
                (t.unwrap_or_default(), None)
            }
            _ => return,
        };
        let d = self.drawer.as_mut().unwrap();
        let mut f = TextField::new(&text);
        f.anchor = 0;
        d.edit = Some((row, f, before));
        d.note = None;
        self.render();
    }

    fn edit_key(&mut self, vk: u16, m: Mods) -> bool {
        let hwnd = self.hwnd;
        let d = self.drawer.as_mut().unwrap();
        let (row, f, before) = d.edit.as_mut().unwrap();
        let row = *row;
        let before = before.clone();
        match vk {
            input::VK_ESCAPE => {
                d.edit = None;
                d.note = None;
                // Lo que ya se habia aplicado mientras se escribia vuelve.
                if let Some(RowKind::Edit { target, .. }) = d.rows.get(row).map(|r| r.kind.clone()) {
                    self.set_row("", &target, before);
                }
                self.render();
                return true;
            }
            input::VK_RETURN | input::VK_TAB => {
                let text = f.text.clone();
                d.edit = None;
                self.apply_text(row, &text, true);
                if vk == input::VK_TAB {
                    return self.drawer_key(input::VK_DOWN, Mods::default());
                }
                self.render();
                return true;
            }
            input::VK_UP | input::VK_DOWN => {
                let text = f.text.clone();
                d.edit = None;
                self.apply_text(row, &text, true);
                return self.drawer_key(vk, m);
            }
            _ => {}
        }
        let r = f.key(vk, m, &mut |c| clip(hwnd, c));
        if r == Edit::Changed {
            let text = f.text.clone();
            self.apply_text(row, &text, false);
        }
        self.render();
        true
    }

    /// Aplica lo escrito (en vivo si es valido; `done`: al terminar, con el aviso si no lo es).
    fn apply_text(&mut self, row: usize, text: &str, done: bool) {
        let Some(r) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).cloned() else { return };
        match &r.kind {
            RowKind::Edit { kind, target } => {
                let numeric = matches!(kind, Kind::Int { .. } | Kind::Float { .. });
                if text.trim().is_empty() && (numeric || target.setting().has_auto()) {
                    if done {
                        self.set_row("", target, None);
                    }
                    return;
                }
                match parse_text(*kind, text) {
                    Ok(v) => {
                        if let Some(d) = self.drawer.as_mut() {
                            d.note = None;
                        }
                        // Los numeros se aplican al terminar (escribir "1" camino a "12" no).
                        if done || !numeric {
                            let tag = format!("text:{}", target.id());
                            self.set_row(&tag, target, Some(v));
                        }
                    }
                    Err(e) => {
                        if let Some(d) = self.drawer.as_mut() {
                            d.note = Some((r.id(), e));
                        }
                    }
                }
            }
            RowKind::SegField { block, index, field } => {
                let bad = matches!(field, SegField::Foreground | SegField::Background) && !posh_color_ok(text);
                if let Some(d) = self.drawer.as_mut() {
                    d.note = bad.then(|| (r.id(), "A palette color (p:accent), #rrggbb, a color name or transparent.".to_string()));
                }
                // La copia se escribe al terminar (no con cada letra).
                if done && !bad {
                    self.seg_set(*block, *index, *field, text.to_string());
                }
            }
            RowKind::Send(c) => {
                if done {
                    let (c, t) = (c.clone(), keys::unescape(text));
                    self.commit("", move |cfg| {
                        cfg.keys.keys.set_entry(&c, keys::binding_value(&Action::Send(t)));
                        Ok(())
                    });
                }
            }
            _ => {}
        }
    }

    // --- Grabar un atajo ---

    fn start_record(&mut self, row: usize, rec: Recording) {
        if let Some(d) = self.drawer.as_mut() {
            d.record = Some((row, rec));
            d.note = None;
        }
        self.render();
    }

    fn record_key(&mut self, row: usize, rec: Recording, vk: u16, m: Mods) -> bool {
        // Los modificadores solos no son un atajo: se espera la tecla.
        if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
            return true;
        }
        let d = self.drawer.as_mut().unwrap();
        if vk == input::VK_ESCAPE && !m.ctrl && !m.alt && !m.shift {
            d.record = None;
            self.render();
            return true;
        }
        d.record = None;
        let row_id = d.rows.get(row).map(Row::id).unwrap_or_default();
        let chord = Chord::exact(vk, m);
        let cfg = self.base_cfg();
        let km = keys::Keymap::new(&cfg);
        let hotkey = cfg.hotkey.combo.clone();
        match rec {
            Recording::Hotkey => {
                // Backspace solo: sin atajo global.
                let text = if vk == input::VK_BACK && !m.ctrl && !m.alt { "off".to_string() } else { hotkey_text(vk, m) };
                match crate::hotkey::parse(&text) {
                    Ok(_) => {
                        let s = config::file::lookup("hotkey.combo").unwrap();
                        self.set_row("", &Target::Setting(s), Some(Value::Str(text)));
                    }
                    Err(e) => {
                        if let Some(d) = self.drawer.as_mut() {
                            d.note = Some((row_id, e));
                        }
                    }
                }
            }
            Recording::Binding(a, replace) => {
                let conflicts = km.conflicts(&chord, &a, &hotkey);
                let a2 = a.clone();
                self.commit("", move |c| {
                    if let Some(old) = replace {
                        let id = old.id();
                        let user = c.keys.keys.get(&id).is_some_and(|v| keys::binding_action(v).is_ok_and(|x| x == a2));
                        if user {
                            c.keys.keys.remove_entry(&id);
                        } else if old != chord {
                            c.keys.keys.set_entry(&id, Value::Str("none".into()));
                        }
                    }
                    // Volver a poner una de las de siempre: alcanza con sacar su "none".
                    let id = chord.id();
                    if c.keys.keys.get(&id).is_some_and(|v| *v == Value::Str("none".into())) && keys::Keymap::new(&Config::default()).chords_of(&a2).iter().any(|d| d.overlaps(&chord)) {
                        c.keys.keys.remove_entry(&id);
                    } else {
                        c.keys.keys.set_entry(&id, keys::binding_value(&a2));
                    }
                    Ok(())
                });
                if !conflicts.is_empty() {
                    if let Some(d) = self.drawer.as_mut() {
                        d.note = Some((row_id, format!("{} also did: {}. This one wins.", chord.label(), conflicts.join(", "))));
                    }
                }
            }
            Recording::Send => {
                let id = chord.id();
                self.commit("", move |c| {
                    c.keys.keys.set_entry(&id, keys::binding_value(&Action::Send(String::new())));
                    Ok(())
                });
                self.refresh_rows();
                let want = format!("send:{}", chord.id());
                if let Some(d) = self.drawer.as_mut() {
                    if let Some(i) = d.rows.iter().position(|r| r.id() == want) {
                        d.sel = i;
                    }
                }
                let sel = self.drawer.as_ref().map(|d| d.sel).unwrap_or(0);
                self.start_edit(sel);
            }
        }
        self.render();
        true
    }

    // --- Listas desplegables ---

    /// Las opciones de la lista de una fila.
    fn list_items(&mut self, row: usize) -> Vec<PopItem> {
        let Some(RowKind::Edit { kind, target }) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).map(|r| r.kind.clone()) else { return Vec::new() };
        let in_profile = matches!(target, Target::Path(..));
        let inherit = || PopItem { value: None, label: "Same as the window".into(), hint: String::new(), face: Face::Regular, swatch: None };
        let item = |v: Value, label: String, hint: String| PopItem { value: Some(v), label, hint, face: Face::Regular, swatch: None };
        match kind {
            Kind::Scheme => {
                let mut out = Vec::new();
                if in_profile {
                    out.push(inherit());
                } else {
                    out.push(PopItem { value: Some(Value::Str("auto".into())), label: "Auto".into(), hint: "the preset's".into(), face: Face::Regular, swatch: None });
                }
                for (id, name, pal) in config::schemes::catalog(config::config_dir().as_deref()) {
                    out.push(PopItem { value: Some(Value::Str(id.clone())), label: name, hint: if id.starts_with("athanor:") { "athanor".into() } else { String::new() }, face: Face::Regular, swatch: Some(pal) });
                }
                out
            }
            Kind::Font => {
                let mut out = Vec::new();
                if in_profile {
                    out.push(inherit());
                } else {
                    out.push(item(Value::Str("auto".into()), "Auto".into(), "the preset's".into()));
                }
                let fams = fontpick::families(self.hwnd, crate::WM_SETTINGS_WAKE).unwrap_or_else(|| fontpick::EMBEDDED.iter().map(|s| s.to_string()).collect());
                for f in fams {
                    let hint = if fontpick::EMBEDDED.contains(&f.as_str()) { "built in".to_string() } else { String::new() };
                    out.push(PopItem { value: Some(Value::Str(f.clone())), label: f.clone(), hint, face: Face::Family(f), swatch: None });
                }
                out
            }
            Kind::Features => {
                // Casillas con las caracteristicas de una letra que trae la fuente que se ve (la tabla
                // GSUB); la ultima abre el texto (para apagar una, `-calt`, o una que no esta).
                let fam = self.style.fonts.first().cloned().unwrap_or_else(|| "JetBrains Mono".into());
                let mut out: Vec<PopItem> = crate::render::font_features(&fam).into_iter().map(|(tag, desc)| item(Value::Str(tag.clone()), desc, tag)).collect();
                let label = if out.is_empty() { format!("{fam} has none of its own: edit as text") } else { "Edit as text".to_string() };
                out.push(PopItem { value: None, label, hint: "zero, -calt".into(), face: Face::Regular, swatch: None });
                out
            }
            Kind::Text if target.setting().key == "profiles.default" => {
                let cfg = self.base_cfg();
                crate::pty::profiles(&cfg).into_iter().map(|p| item(Value::Str(p.id.clone()), p.name, p.id)).collect()
            }
            // Los modos de render del diseño elegido: los suyos y los que andan con todos.
            Kind::Text if target.setting().key == "cover.render" => {
                let cfg = self.base_cfg();
                let dir = crate::cover::design::find(&cfg.cover.design);
                let (own, _) = dir.as_deref().map(crate::cover::design::modes_of).unwrap_or_default();
                let mut out = vec![item(Value::Str(String::new()), crate::cover::design::mode_label(dir.as_deref(), ""), "the design's".into())];
                out.extend(own.iter().map(|(k, l)| item(Value::Str(k.clone()), l.clone(), "this design's".into())));
                for (k, l, h) in crate::cover::design::GENERIC {
                    // Original es el de fabrica de un diseño con modos propios; uno propio con el mismo nombre gana.
                    if own.iter().any(|m| m.0 == k) || (k == "original" && !own.is_empty()) {
                        continue;
                    }
                    out.push(item(Value::Str(k.to_string()), l.to_string(), h.to_string()));
                }
                out
            }
            // Los diseños de su carpeta: covers en Design, efectos en Live overlay (y en Overlay, el de
            // antes, nada mas que auto, off y el que tiene).
            Kind::Text if picks(target.setting().key) => {
                use crate::cover::design;
                let key = target.setting().key;
                let all: Vec<(String, Option<Role>)> = if role_for(key).is_some() { design::list().into_iter().map(|n| { let r = design::find(&n).and_then(|d| design::role(&d)); (n, r) }).collect() } else { Vec::new() };
                let cur = self.row_value(&target).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                let found = design::find(&cur).map(|d| design::role(&d));
                design_choices(key, &all, (&cur, found)).into_iter().map(|(v, l, h)| item(Value::Str(v), l, h)).collect()
            }
            _ => choices(Some(target.setting()), kind).into_iter().map(|(v, l)| {
                let hint = v.as_str().unwrap_or("").to_string();
                item(v, l, hint)
            }).collect(),
        }
    }

    /// Marca o desmarca una caracteristica de `font.features` (una apagada, `-tag`, se saca).
    fn feature_toggle(&mut self, row: usize, tag: &str) {
        let Some(RowKind::Edit { target, .. }) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).map(|r| r.kind.clone()) else { return };
        let mut list: Vec<String> = match self.row_value(&target) {
            Some(Value::List(l)) => l.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        };
        match list.iter().position(|t| t.trim_start_matches(['-', '+']) == tag) {
            Some(p) => {
                list.remove(p);
            }
            None => list.push(tag.to_string()),
        }
        let v = (!list.is_empty()).then(|| Value::List(list.into_iter().map(Value::Str).collect()));
        self.set_row("", &target, v);
    }

    fn open_list(&mut self, row: usize) {
        let items = self.list_items(row);
        let Some(RowKind::Edit { kind, target }) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).map(|r| r.kind.clone()) else { return };
        let cur = self.row_value(&target);
        let sel = items.iter().position(|it| it.value == cur || (it.value.is_none() && cur.is_none())).unwrap_or(0);
        let before = self.cfg.clone();
        // Las del cover se ven en su vista previa.
        let preview = matches!(kind, Kind::Scheme | Kind::Font) || (matches!(kind, Kind::Choice(_)) || picks(target.setting().key)) && target.setting().section == Section::Cover;
        let d = self.drawer.as_mut().unwrap();
        d.popup = Some(Popup::list(row, items, sel, preview, before));
        self.render();
    }

    /// Llegaron las fuentes del sistema: la lista de fuentes abierta las suma (con su filtro y la
    /// misma opcion elegida).
    pub(crate) fn settings_fonts(&mut self) {
        let Some(row) = self.drawer.as_ref().and_then(|d| match &d.popup {
            Some(Popup::List { row, .. }) if matches!(d.rows.get(*row).map(|r| &r.kind), Some(RowKind::Edit { kind: Kind::Font, .. })) => Some(*row),
            _ => None,
        }) else {
            return;
        };
        let fresh = self.list_items(row);
        if let Some(Popup::List { items, sel, scroll, rows, filter, .. }) = self.drawer.as_mut().and_then(|d| d.popup.as_mut()) {
            let cur = items.get(*sel).map(|i| i.value.clone());
            *items = fresh;
            *sel = cur.and_then(|v| items.iter().position(|i| i.value == v)).unwrap_or(0);
            list_reveal(items, &filter.text, *sel, scroll, *rows);
        }
    }

    /// Las opciones que deja ver el filtro de la lista.
    pub fn filtered(items: &[PopItem], filter: &str) -> Vec<usize> {
        if filter.trim().is_empty() {
            return (0..items.len()).collect();
        }
        let mut v: Vec<(i32, usize)> = items.iter().enumerate().filter_map(|(i, it)| rows::fuzzy(filter, &format!("{} {}", it.label, it.hint)).map(|(s, _)| (s, i))).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        v.into_iter().map(|(_, i)| i).collect()
    }

    /// Muestra (sin elegir) la opcion `sel` de la lista abierta.
    fn preview_list(&mut self) {
        let Some(d) = self.drawer.as_ref() else { return };
        let Some(Popup::List { row, items, sel, preview: true, before, .. }) = &d.popup else { return };
        let Some(RowKind::Edit { target, .. }) = d.rows.get(*row).map(|r| r.kind.clone()) else { return };
        let mut cfg = self.edits.as_ref().map(|e| e.committed.clone()).unwrap_or_else(|| before.clone());
        if target.set(&mut cfg, items.get(*sel).and_then(|i| i.value.clone())).is_ok() {
            follow_design(target.setting().key, &mut cfg);
            self.show_cfg(cfg);
        }
    }

    fn popup_key(&mut self, vk: u16, m: Mods) -> bool {
        let hwnd = self.hwnd;
        let d = self.drawer.as_mut().unwrap();
        match d.popup.as_mut().unwrap() {
            Popup::List { row, items, sel, filter, .. } => {
                // `font.features`: casillas. Enter marca o desmarca sin cerrar (se guarda enseguida);
                // Esc cierra sin volver atras.
                if matches!(d.rows.get(*row).map(|r| &r.kind), Some(RowKind::Edit { kind: Kind::Features, .. })) {
                    match vk {
                        input::VK_ESCAPE if filter.text.is_empty() => {
                            d.popup = None;
                            self.render();
                            return true;
                        }
                        input::VK_RETURN => {
                            let (row, v) = (*row, items.get(*sel).map(|i| i.value.clone()));
                            match v {
                                Some(Some(Value::Str(tag))) => self.feature_toggle(row, &tag),
                                Some(None) => {
                                    d.popup = None;
                                    self.start_edit(row);
                                }
                                _ => {}
                            }
                            self.render();
                            return true;
                        }
                        _ => {}
                    }
                }
                let d = self.drawer.as_mut().unwrap();
                let Some(Popup::List { row, items, sel, scroll, rows, filter, before, .. }) = d.popup.as_mut() else { return true };
                let vis = Self::filtered(items, &filter.text);
                let pos = vis.iter().position(|i| i == sel).unwrap_or(0);
                let n = vis.len();
                match vk {
                    input::VK_ESCAPE => {
                        let b = before.clone();
                        let had_filter = !filter.text.is_empty();
                        if had_filter {
                            // Vuelve la lista entera, con la elegida a la vista.
                            filter.clear();
                            list_reveal(items, "", *sel, scroll, *rows);
                        } else {
                            d.popup = None;
                            self.show_cfg(b);
                        }
                        self.render();
                        return true;
                    }
                    input::VK_RETURN | input::VK_TAB => {
                        let (row, v) = (*row, items.get(*sel).map(|i| i.value.clone()));
                        d.popup = None;
                        match (v, d.rows.get(row).map(|r| r.kind.clone())) {
                            (Some(v), Some(RowKind::Edit { target, .. })) => self.set_row("", &target, v),
                            (Some(Some(Value::Str(k))), Some(RowKind::Button(Btn::AddSegment(b)))) => self.seg_add(b, &k),
                            _ => {}
                        }
                        self.render();
                        return true;
                    }
                    input::VK_UP | input::VK_DOWN | input::VK_PRIOR | input::VK_NEXT | input::VK_HOME | input::VK_END if n > 0 => {
                        let page = scroll::page(*rows);
                        let p = match vk {
                            input::VK_UP => pos.saturating_sub(1),
                            input::VK_DOWN => (pos + 1).min(n - 1),
                            input::VK_PRIOR => pos.saturating_sub(page),
                            input::VK_NEXT => (pos + page).min(n - 1),
                            input::VK_HOME => 0,
                            _ => n - 1,
                        };
                        *sel = vis[p];
                        *scroll = scroll::reveal(*scroll, p, n, *rows);
                        self.preview_list();
                        self.render();
                        return true;
                    }
                    _ => {}
                }
                // Las listas cortas no tienen campo: escribir no filtra a ciegas.
                if scroll::has_filter(items.len()) && filter.key(vk, m, &mut |c| clip(hwnd, c)) == Edit::Changed {
                    let vis = Self::filtered(items, &filter.text);
                    if let Some(f) = vis.first() {
                        *sel = *f;
                    }
                    *scroll = 0;
                    self.preview_list();
                }
                self.render();
                true
            }
            Popup::Color { row, text, before, .. } => {
                let row = *row;
                match vk {
                    input::VK_ESCAPE => {
                        let b = before.clone();
                        d.popup = None;
                        self.show_cfg(b);
                    }
                    input::VK_RETURN => {
                        let t = text.text.clone();
                        d.popup = None;
                        self.color_commit(row, &t);
                    }
                    _ => {
                        if text.key(vk, m, &mut |c| clip(hwnd, c)) == Edit::Changed {
                            let t = text.text.clone();
                            self.color_preview(row, &t);
                        }
                    }
                }
                self.render();
                true
            }
        }
    }

    // --- Color ---

    fn open_color(&mut self, row: usize) {
        let Some(RowKind::Edit { target, .. }) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).map(|r| r.kind.clone()) else { return };
        let v = self.row_value(&target).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
        let rgb = config::ColorRef::parse(&v).map(|c| config::resolve_color(&c, &self.style.palette)).unwrap_or(self.style.palette.fg);
        let before = self.cfg.clone();
        if let Some(d) = self.drawer.as_mut() {
            d.popup = Some(Popup::Color { row, text: TextField::new(&v), hsl: to_hsl(rgb), before });
        }
        self.render();
    }

    fn color_preview(&mut self, row: usize, text: &str) {
        let Some(RowKind::Edit { target, .. }) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).map(|r| r.kind.clone()) else { return };
        if let Ok(v) = parse_text(Kind::Color, text) {
            let mut cfg = self.edits().committed.clone();
            if target.set(&mut cfg, Some(v)).is_ok() {
                self.show_cfg(cfg);
            }
        }
    }

    fn color_commit(&mut self, row: usize, text: &str) {
        let Some(RowKind::Edit { target, .. }) = self.drawer.as_ref().and_then(|d| d.rows.get(row)).map(|r| r.kind.clone()) else { return };
        match parse_text(Kind::Color, text) {
            Ok(v) => self.set_row("", &target, Some(v)),
            Err(e) => {
                let id = target.id();
                if let Some(d) = self.drawer.as_mut() {
                    d.note = Some((id, e));
                }
            }
        }
    }

    /// Una muestra o un deslizador del selector de color: cambia el texto y lo muestra.
    fn color_set(&mut self, text: String, hsl: Option<[f32; 3]>) {
        let Some(d) = self.drawer.as_mut() else { return };
        let Some(Popup::Color { row, text: t, hsl: h, .. }) = d.popup.as_mut() else { return };
        t.set(&text);
        if let Some(x) = hsl {
            *h = x;
        }
        let row = *row;
        self.color_preview(row, &text);
    }

    // --- Caracteres ---

    /// WM_CHAR con el cajon enfocado.
    pub(crate) fn drawer_char(&mut self, c: char) -> bool {
        let Some(d) = self.drawer.as_mut() else { return false };
        if d.record.is_some() {
            return true;
        }
        if let Some(p) = d.popup.as_mut() {
            match p {
                Popup::List { items, sel, scroll, filter, .. } => {
                    if scroll::has_filter(items.len()) && filter.char(c) {
                        let vis = Self::filtered(items, &filter.text);
                        if let Some(f) = vis.first() {
                            *sel = *f;
                        }
                        *scroll = 0;
                        self.preview_list();
                    }
                }
                Popup::Color { row, text, .. } => {
                    if text.char(c) {
                        let (row, t) = (*row, text.text.clone());
                        self.color_preview(row, &t);
                    }
                }
            }
            self.render();
            return true;
        }
        if let Some((row, f, _)) = d.edit.as_mut() {
            if f.char(c) {
                let (row, t) = (*row, f.text.clone());
                self.apply_text(row, &t, false);
            }
            self.render();
            return true;
        }
        if c.is_control() {
            return true;
        }
        // Un numero sobre una fila numerica empieza a editarla; lo demas va al buscador.
        if d.zone == Zone::Rows {
            if let Some(Row { kind: RowKind::Edit { kind: Kind::Int { .. } | Kind::Float { .. }, .. }, .. }) = d.rows.get(d.sel) {
                if c.is_ascii_digit() {
                    let i = d.sel;
                    self.start_edit(i);
                    if let Some((_, f, _)) = self.drawer.as_mut().and_then(|d| d.edit.as_mut()) {
                        f.clear();
                        f.char(c);
                    }
                    self.render();
                    return true;
                }
            }
            if c == ' ' {
                return true;
            }
        }
        let d = self.drawer.as_mut().unwrap();
        d.zone = Zone::Search;
        d.search.char(c);
        d.scroll = 0.0;
        self.refresh_rows();
        self.render();
        true
    }

    // --- Mouse ---

    /// Esta adentro del cajon (o de lo que abrio).
    pub(crate) fn drawer_contains(&self, x: i32, y: i32) -> bool {
        let Some(d) = self.drawer.as_ref() else { return false };
        (x as f32 >= d.x0 && y as f32 >= self.geom().bar_height() as f32) || d.hit(x, y).is_some_and(|h| d.popup.is_some() || h == Hit::Replay)
    }

    pub(crate) fn drawer_button(&mut self, down: bool, x: i32, y: i32) -> bool {
        let inside = self.drawer_contains(x, y);
        let Some(d) = self.drawer.as_mut() else { return false };
        if !inside && d.drag.is_none() {
            if down {
                // Clic en la terminal: el teclado va a la terminal; una lista abierta se cierra.
                if let Some(Popup::List { before, preview: true, .. } | Popup::Color { before, .. }) = d.popup.take() {
                    self.show_cfg(before);
                }
                let d = self.drawer.as_mut().unwrap();
                d.popup = None;
                d.focused = false;
                self.update_focus();
                self.render();
            }
            return false;
        }
        let hit = d.hit(x, y);
        if down {
            d.focused = true;
            d.pressed = hit;
            if hit == Some(Hit::Compare) {
                self.compare(true);
                return true;
            }
            if let Some(h @ (Hit::Slider(_) | Hit::Hsl(_))) = hit {
                d.drag = Some(h);
                unsafe {
                    windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.hwnd);
                }
                self.drag_to(h, x);
            }
            self.update_focus();
            self.render();
            return true;
        }
        if self.comparing {
            self.compare(false);
            if let Some(d) = self.drawer.as_mut() {
                d.pressed = None;
            }
            return true;
        }
        let d = self.drawer.as_mut().unwrap();
        if d.drag.take().is_some() {
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
            d.pressed = None;
            self.render();
            return true;
        }
        let pressed = d.pressed.take();
        if hit.is_some() && hit == pressed {
            self.click(hit.unwrap());
        }
        self.render();
        true
    }

    fn drag_to(&mut self, h: Hit, x: i32) {
        let Some(d) = self.drawer.as_ref() else { return };
        let Some(r) = d.hits.iter().find(|(k, _)| *k == h).map(|(_, r)| *r) else { return };
        let t = ((x as f32 - r[0]) / (r[2] - r[0]).max(1.0)).clamp(0.0, 1.0) as f64;
        match h {
            Hit::Slider(i) => {
                let Some(RowKind::Edit { kind, target }) = d.rows.get(i).map(|r| r.kind.clone()) else { return };
                let v = match kind {
                    Kind::Int { min, max, .. } => Value::Int((min as f64 + t * (max - min) as f64).round() as i64),
                    Kind::Float { min, max, step, .. } => {
                        let x = min + t * (max - min);
                        Value::Float((((x / step).round() * step).clamp(min, max) * 1000.0).round() / 1000.0)
                    }
                    _ => return,
                };
                let tag = format!("drag:{}", target.id());
                self.set_row(&tag, &target, Some(v));
            }
            Hit::Hsl(k) => {
                let Some(Popup::Color { hsl, .. }) = &d.popup else { return };
                let mut h = *hsl;
                h[k as usize] = t as f32;
                let text = format!("#{:06x}", from_hsl(h));
                self.color_set(text, Some(h));
            }
            _ => {}
        }
    }

    pub(crate) fn drawer_move(&mut self, x: i32, y: i32) -> bool {
        let inside = self.drawer_contains(x, y);
        let Some(d) = self.drawer.as_mut() else { return false };
        if let Some(h) = d.drag {
            self.drag_to(h, x);
            return true;
        }
        let hit = if inside { d.hit(x, y) } else { None };
        if hit != d.hover {
            d.hover = hit;
            // En las listas del cover alcanza con pasar por encima para verla.
            if let (Some(Hit::Pop(k)), true) = (hit, d.on_cover()) {
                if let Some(Popup::List { sel, preview: true, .. }) = d.popup.as_mut() {
                    *sel = k;
                    self.preview_list();
                }
            }
            self.render();
        }
        inside
    }

    pub(crate) fn drawer_wheel(&mut self, delta: i32, x: i32, y: i32) -> bool {
        if !self.drawer_contains(x, y) {
            return false;
        }
        let d = self.drawer.as_mut().unwrap();
        let in_pop = matches!(d.hit(x, y), Some(Hit::Pop(_) | Hit::PopPanel));
        if let (true, Some(Popup::List { items, filter, scroll, rows, .. })) = (in_pop, d.popup.as_mut()) {
            let n = Self::filtered(items, &filter.text).len();
            *scroll = scroll::wheel(*scroll, delta.signum(), n, *rows);
        } else if matches!(d.hit(x, y), Some(Hit::Slider(_))) {
            let Some(Hit::Slider(i)) = d.hit(x, y) else { return true };
            if let Some(RowKind::Edit { kind, target }) = d.rows.get(i).map(|r| r.kind.clone()) {
                self.step_number(&target, kind, delta.signum() as f64);
            }
        } else {
            let max = (d.content_h - d.view_h).max(0.0);
            d.scroll = (d.scroll - delta as f32 / 120.0 * 96.0).clamp(0.0, max);
        }
        self.render();
        true
    }

    fn click(&mut self, h: Hit) {
        let Some(d) = self.drawer.as_mut() else { return };
        // Un clic afuera de la lista abierta la cierra (sin elegir).
        if d.popup.is_some() && !matches!(h, Hit::Pop(_) | Hit::PopPanel | Hit::Swatch(_) | Hit::Hsl(_)) {
            if let Some(Popup::List { before, .. } | Popup::Color { before, .. }) = d.popup.take() {
                self.show_cfg(before);
            }
            return;
        }
        let d = self.drawer.as_mut().unwrap();
        if let Some((row, f, _)) = d.edit.take() {
            let t = f.text.clone();
            self.apply_text(row, &t, true);
        }
        let d = self.drawer.as_mut().unwrap();
        d.record = None;
        match h {
            Hit::Close => self.settings_close(),
            Hit::Mode(s) => {
                d.set_mode(s);
            }
            Hit::Replay => self.cover_replay(),
            Hit::Search => d.zone = Zone::Search,
            Hit::SearchClear => {
                d.search.clear();
                d.zone = Zone::Search;
                self.refresh_rows();
            }
            Hit::Rail(sec) => {
                self.set_section(sec);
                if let Some(d) = self.drawer.as_mut() {
                    d.zone = Zone::Rail;
                }
            }
            Hit::Row(i) => {
                d.zone = Zone::Rows;
                d.sel = i;
                d.note = None;
                if matches!(d.rows.get(i).map(|r| &r.kind), Some(RowKind::Item { .. } | RowKind::Add(_) | RowKind::Button(_) | RowKind::Seg { .. })) {
                    self.row_action_key(input::VK_RETURN, Mods::default());
                }
            }
            Hit::Ctl(i) => {
                d.zone = Zone::Rows;
                d.sel = i;
                d.note = None;
                let kind = d.rows.get(i).map(|r| r.kind.clone());
                match kind {
                    Some(RowKind::Edit { kind: Kind::Bool, .. }) => {
                        self.row_action_key(input::VK_SPACE, Mods::default());
                    }
                    Some(RowKind::Edit { kind: Kind::Features, .. }) => self.open_list(i),
                    Some(RowKind::Edit { kind: Kind::Text, ref target }) if picks(target.setting().key) => self.open_list(i),
                    Some(RowKind::Edit { kind: Kind::Text | Kind::Path | Kind::Regex | Kind::FontList | Kind::Int { .. } | Kind::Float { .. }, ref target }) if !picks(target.setting().key) => self.start_edit(i),
                    Some(RowKind::Send(_)) => self.start_edit(i),
                    Some(RowKind::SegField { field: SegField::Template | SegField::Foreground | SegField::Background, .. }) => self.start_edit(i),
                    Some(RowKind::Binding(_)) => {
                        if let Some(d) = self.drawer.as_mut() {
                            d.chip = 99;
                        }
                        self.row_action_key(input::VK_RETURN, Mods::default());
                    }
                    _ => {
                        self.row_action_key(input::VK_RETURN, Mods::default());
                    }
                }
            }
            Hit::Seg(i, j) => {
                d.zone = Zone::Rows;
                d.sel = i;
                if let Some(RowKind::SegField { block, index, field }) = d.rows.get(i).map(|r| r.kind.clone()) {
                    match field {
                        SegField::Style => self.seg_set(block, index, field, rows::SEG_STYLES[j.min(2)].0.to_string()),
                        SegField::Order => {
                            if let Some(d) = self.drawer.as_mut() {
                                d.chip = j.min(2);
                            }
                            self.seg_step(block, index, j.min(2));
                        }
                        _ => {}
                    }
                    self.scroll_to_sel();
                    return;
                }
                let items = self.list_items(i);
                if let (Some(it), Some(RowKind::Edit { target, .. })) = (items.get(j), self.drawer.as_ref().and_then(|d| d.rows.get(i)).map(|r| r.kind.clone())) {
                    self.set_row("", &target, it.value.clone());
                }
            }
            Hit::Chip(i, j) => {
                d.zone = Zone::Rows;
                d.sel = i;
                d.chip = j;
                self.row_action_key(input::VK_RETURN, Mods::default());
            }
            Hit::Reset(i) => {
                let kind = d.rows.get(i).map(|r| r.kind.clone());
                match kind {
                    Some(RowKind::Edit { target, .. }) => self.set_row("", &target, None),
                    Some(RowKind::Binding(a)) => {
                        let km = keys::Keymap::new(&self.base_cfg());
                        let a2 = a.clone();
                        self.commit("", move |c| {
                            let keys_now: Vec<(String, Value)> = c.keys.keys.entries().to_vec();
                            for (k, v) in keys_now {
                                let drop = match keys::binding_action(&v) {
                                    Ok(Action::Unbound) => keys::Chord::parse(&k).is_ok_and(|ch| km.bindings.iter().any(|b| !b.user && b.action == a2 && b.chord.overlaps(&ch))),
                                    Ok(x) => x == a2,
                                    Err(_) => false,
                                };
                                if drop {
                                    c.keys.keys.remove_entry(&k);
                                }
                            }
                            Ok(())
                        });
                    }
                    Some(RowKind::Send(c)) => {
                        self.commit("", move |cfg| {
                            cfg.keys.keys.remove_entry(&c);
                            Ok(())
                        });
                    }
                    _ => {}
                }
            }
            Hit::Remove(i) => {
                match d.rows.get(i).map(|r| r.kind.clone()) {
                    Some(RowKind::Item { target, .. }) => self.set_row("", &target, None),
                    Some(RowKind::Seg { block, index }) => self.seg_remove(block, index),
                    _ => {}
                }
            }
            Hit::ResetSection(sec) => {
                self.commit("", move |c| {
                    for s in rows::settings_of(sec) {
                        (s.set)(c, &(s.default)())?;
                    }
                    Ok(())
                });
            }
            Hit::Foot(f) => {
                d.zone = Zone::Footer;
                d.foot = FOOT.iter().position(|x| *x == f).unwrap_or(0);
                self.footer(f);
            }
            Hit::Pop(k) => {
                if let Some(Popup::List { sel, .. }) = d.popup.as_mut() {
                    *sel = k;
                }
                self.popup_key(input::VK_RETURN, Mods::default());
            }
            Hit::Swatch(k) => {
                if let Some(r) = REFS.get(k) {
                    self.color_set(r.to_string(), None);
                    let row = match self.drawer.as_ref().and_then(|d| d.popup.as_ref()) {
                        Some(Popup::Color { row, .. }) => *row,
                        _ => return,
                    };
                    if let Some(d) = self.drawer.as_mut() {
                        d.popup = None;
                    }
                    self.color_commit(row, r);
                }
            }
            Hit::Panel | Hit::PopPanel | Hit::Slider(_) | Hit::Hsl(_) | Hit::Compare => {}
        }
        self.scroll_to_sel();
    }

    /// Desplaza el contenido para que se vea la fila enfocada.
    pub(crate) fn scroll_to_sel(&mut self) {
        if let Some(d) = self.drawer.as_mut() {
            d.follow = true;
        }
    }

    // --- Importar ---

    /// "Import a color scheme": el dialogo de abrir archivo de Windows (solo con un clic o Enter
    /// del usuario; nunca en las pruebas).
    fn import_dialog(&mut self) {
        if crate::test_mode() {
            self.drawer_message(Some("Import: file dialogs are off in test mode.".into()));
            return;
        }
        if let Some(path) = crate::os_open_file(self.hwnd, crate::FILTER_SCHEMES) {
            self.import_files(&[path]);
        }
    }

    /// "Choose an oh-my-posh config file": el dialogo de abrir archivo, y ese archivo pasa a ser el
    /// prompt (`engine = "file"`).
    fn pick_prompt(&mut self) {
        if crate::test_mode() {
            self.drawer_message(Some("Prompt file: file dialogs are off in test mode.".into()));
            return;
        }
        if let Some(path) = crate::os_open_file(self.hwnd, crate::FILTER_OMP) {
            self.use_prompt_file(&path);
        }
    }

    /// Un archivo de oh-my-posh (elegido o soltado en la ventana) pasa a ser el prompt, si se puede
    /// leer como tal.
    pub(crate) fn use_prompt_file(&mut self, path: &std::path::Path) {
        match prompt::read_json(path) {
            Ok(j) if j.get("blocks").is_some_and(|b| b.is_array()) => {
                let p = path.to_string_lossy().into_owned();
                self.commit("", move |c| {
                    c.prompt.engine = crate::config::sections::shell::Engine::File;
                    c.prompt.config = p;
                    Ok(())
                });
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.drawer_message(Some(format!("The prompt is now {name}.")));
            }
            Ok(_) => self.drawer_message(Some(format!("{}: not an oh-my-posh config (it has no \"blocks\").", path.display()))),
            Err(e) => self.drawer_message(Some(e)),
        }
        self.render();
    }

    /// "Choose an image or video" / "Choose a folder", para el cover.
    fn pick_media(&mut self, folder: bool) {
        if crate::test_mode() {
            self.drawer_message(Some("Cover image: file dialogs are off in test mode.".into()));
            return;
        }
        let path = if folder { crate::os_open_folder(self.hwnd) } else { crate::os_open_file(self.hwnd, crate::FILTER_MEDIA) };
        if let Some(path) = path {
            self.use_media(&path);
        }
    }

    /// El archivo (o la carpeta) pasa a ser la imagen del cover y se ve en la vista previa. Lo que
    /// la taparia (una animacion, el cover apagado, una disposicion sin imagen) deja de estar.
    fn use_media(&mut self, path: &std::path::Path) {
        use crate::config::sections::{cover as cs, window};
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        if path.is_dir() && crate::cover::media::folder(path).is_empty() {
            self.drawer_message(Some(format!("{name}: no images or videos in this folder.")));
            self.render();
            return;
        }
        let p = path.to_string_lossy().into_owned();
        self.commit("", move |c| {
            c.cover_media.source = Auto::Set(p);
            c.cover_media.generator = Auto::Preset;
            if c.cover.preset == cs::Preset::Off {
                c.cover.preset = cs::Preset::Auto;
            }
            if c.cover.layout == Auto::Set(cs::Layout::Info) {
                c.cover.layout = Auto::Preset;
            }
            if c.cover.preset == cs::Preset::Minimal && c.cover.layout == Auto::Preset {
                c.cover.layout = Auto::Set(cs::Layout::Left);
            }
            c.startup.cover = window::Cover::Auto;
            Ok(())
        });
        if self.drawer.as_ref().is_some_and(|d| !d.on_cover()) {
            self.set_section(Section::Cover);
        }
        // Con Ctrl+Shift+S se sigue viendo la pestaña.
        if let Some(d) = self.drawer.as_mut().filter(|d| !d.live) {
            d.cover_tab = false;
        }
        self.drawer_message(Some(format!("The cover image is now {name}.")));
        self.render();
    }

    /// Importa archivos de esquemas (el dialogo o soltarlos en la ventana): los guarda en
    /// `schemes/` y elige el primero.
    pub(crate) fn import_files(&mut self, paths: &[std::path::PathBuf]) {
        // Una config de oh-my-posh (`.omp.json`, o un JSON con `blocks`) no es un esquema: es el prompt.
        if let [p] = paths {
            let is_omp = p.to_string_lossy().to_ascii_lowercase().ends_with(".omp.json") || prompt::read_json(p).is_ok_and(|j| j.get("blocks").is_some_and(|b| b.is_array()));
            if is_omp {
                self.use_prompt_file(p);
                return;
            }
        }
        // Una imagen, un video o una carpeta: la imagen del cover.
        if let Some(p) = paths.iter().find(|p| p.is_dir() || crate::cover::media::supported(p)) {
            self.use_media(p);
            return;
        }
        let Some(dir) = config::config_dir() else { return };
        let mut ids = Vec::new();
        let mut errs = Vec::new();
        for p in paths {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| config::import::detect(&name, &t)) {
                Ok(list) => {
                    for s in list {
                        match config::import::save(&dir, &s) {
                            Ok(id) => ids.push(id),
                            Err(e) => errs.push(e),
                        }
                    }
                }
                Err(e) => errs.push(format!("{name}: {e}")),
            }
        }
        if let Some(first) = ids.first().cloned() {
            self.commit("", move |c| {
                c.appearance.scheme = Auto::Set(first);
                Ok(())
            });
        }
        let msg = if errs.is_empty() { format!("Imported {} scheme{}.", ids.len(), if ids.len() == 1 { "" } else { "s" }) } else { errs.join(" ") };
        self.drawer_message(Some(msg));
        self.render();
    }

    /// Perfiles y esquemas de Windows Terminal (solo se lee su `settings.json`).
    fn import_wt(&mut self) {
        let path = std::env::var_os("ETHERM_WT_SETTINGS").filter(|_| crate::test_mode()).map(std::path::PathBuf::from).or_else(config::import::wt_settings);
        let Some(path) = path else {
            self.drawer_message(Some("Windows Terminal's settings.json was not found.".into()));
            return;
        };
        let Some(dir) = config::config_dir() else { return };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                self.drawer_message(Some(format!("{}: {e}", path.display())));
                return;
            }
        };
        let mut names: Vec<(String, String)> = Vec::new();
        if let Ok(list) = config::import::windows_terminal(&text) {
            for s in list {
                if let Ok(id) = config::import::save(&dir, &s) {
                    names.push((s.name.clone(), id));
                }
            }
        }
        let builtin: Vec<(String, String)> = config::schemes::builtins().map(|b| (b.name.to_string(), b.id.to_string())).collect();
        let lookup = |n: &str| names.iter().chain(builtin.iter()).find(|(name, _)| name.eq_ignore_ascii_case(n)).map(|(_, id)| id.clone());
        let profiles = match config::import::wt_profiles(&text, &lookup) {
            Ok(p) => p,
            Err(e) => {
                self.drawer_message(Some(e));
                return;
            }
        };
        let count = profiles.len();
        self.commit("", move |c| {
            for (id, t) in profiles {
                // Los de siempre no se pisan: el de Windows Terminal entra con otro id.
                let id = if crate::pty::BUILTIN.iter().any(|(b, _)| *b == id) { format!("wt-{id}") } else { id };
                c.profile_defs.profile.set_entry(&id, t);
            }
            Ok(())
        });
        self.drawer_message(Some(format!("Imported {} profiles and {} schemes from Windows Terminal.", count, names.len())));
        self.render();
    }

    // --- Sample ---

    /// La muestra del tamaño de la grilla (se arma de nuevo si cambio). En las paginas Prompt y
    /// PSReadLine es la de la shell (`shell::sample::lines`: prompts y las vistas de PSReadLine);
    /// en las demas, la general. El prompt es el que dibuja oh-my-posh con la config de ahora
    /// (`prompt_preview`, 150 ms despues del ultimo cambio); mientras no llega, uno parecido.
    ///
    /// En Cover es la vista previa del cover. None: se ve la pestaña.
    pub(crate) fn sample_view(&mut self) -> Option<Shown> {
        let cover = self.drawer.as_ref().is_some_and(|d| d.on_cover());
        if cover {
            let shown = if self.drawer.as_ref().is_some_and(|d| d.mode()) { self.cover_view() } else { None };
            if let Some(v) = self.drawer.as_mut().and_then(|d| d.cover.as_mut()) {
                v.on = shown.is_some();
            }
            return shown;
        }
        if let Some(d) = self.drawer.as_mut() {
            d.cover = None;
        }
        let (cols, rows) = (self.cols, self.rows);
        let shell = self.tab().shell.name.clone();
        let cwd = self.tab().cwd();
        let cfg = self.cfg.clone();
        let pal = self.style.palette.clone();
        let (grid_x, cell_w) = (self.grid[0] as f32, self.metrics().cell_w as f32);
        let Some(d) = self.drawer.as_mut().filter(|d| d.sample) else { return None };
        let shell_page = matches!(d.section, Section::Prompt | Section::PsReadLine) && d.search.text.trim().is_empty();
        if d.sample_emu.as_ref().is_none_or(|s| s.2 != cols || s.3 != rows) || d.sample_shell != shell_page {
            d.sample_shell = shell_page;
            // Lo que se ve al lado del cajon: el prompt de la derecha y las listas van ahi.
            let vis = if d.x0 < f32::MAX { (((d.x0 - grid_x) / cell_w).floor().max(20.0) as usize).min(cols) } else { cols };
            let bytes = if shell_page {
                let prof = d.prof.get_or_insert_with(|| prompt::Paths::from_env(Default::default()).athanor.as_deref().and_then(shell::sample::ProfileColors::read));
                shell::sample::lines(&cfg, &pal, prof.as_ref(), d.prompt.as_ref(), vis)
            } else {
                sample::bytes(cols, d.prompt.as_ref().map(|p| p.primary.as_slice()))
            };
            prompt_job(d, &cfg, &pal, cwd, vis);
            if d.prompt_job.is_some() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(self.hwnd), crate::TIMER_PREVIEW, PREVIEW_DELAY.as_millis() as u32, None);
                }
            }
            let d = self.drawer.as_mut().unwrap();
            let (tx, _rx) = std::sync::mpsc::channel();
            let shared = std::sync::Arc::new(crate::emu::Shared::new(pal));
            let mut emu = crate::emu::Emu::new(cols, rows, crate::emu::Listener { tx, shared });
            emu.feed(&bytes);
            let v = crate::view::ViewState { focused: false, cursor_on: true, link: None, search: None, highlighter: Some(crate::highlight::for_shell(&shell, &cfg)), hud: None, message: None, notice: None, hints: None };
            d.sample_emu = Some((emu, v, cols, rows));
        }
        Some(Shown { origin: [self.grid[0], self.grid[1]], grid: [cols as u32, rows as u32], zoom: 1.0 })
    }

    /// La vista previa del cover: una ventana nueva entera (del tamaño de esta), achicada a lo que
    /// queda a la izquierda del cajon. Pide el cover si cambio algo desde el ultimo.
    fn cover_view(&mut self) -> Option<Shown> {
        let (cols, rows, grid) = (self.cols, self.rows, self.grid);
        let (g, m) = (self.geom(), self.metrics());
        let (shell, cwd) = (self.tab().shell.clone(), self.tab().cwd());
        let cfg = self.tab_cfg(&shell.profile).into_owned();
        let (style, hwnd) = (self.style.clone(), self.hwnd.0 as isize);
        let pal = style.palette.clone();
        let d = self.drawer.as_mut()?;
        let v = d.cover.get_or_insert_with(CoverView::default);

        let key = (cfg, style, cwd, shell.profile.clone(), cols, rows);
        // Solo lo mira un cuadro cada tanto: con algo moviendose son 60 por segundo.
        if v.looked.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) && crate::cover::fetch::chosen(&key.0) == config::sections::cover::Preset::Design {
            v.looked = Some(Instant::now());
            let stamp = crate::cover::design::find(&key.0.cover.design).map(|d| crate::cover::design::stamp(&d)).unwrap_or(0);
            if std::mem::replace(&mut v.stamp, stamp) != stamp {
                v.sent = None;
            }
        }
        if v.rx.is_none() && (v.replay || v.sent.as_ref() != Some(&key)) {
            let dir = key.2.as_ref().map(std::path::PathBuf::from);
            if let Some(want) = crate::cover::fetch::Want::new(&key.0, &key.1, &shell, dir.as_deref(), cols as u16, rows as u16) {
                let (tx, rx) = std::sync::mpsc::channel();
                let (state, replay) = (v.state.clone(), std::mem::take(&mut v.replay));
                let h = std::thread::Builder::new().name("cover-preview".into()).spawn(move || {
                    let shot = state.lock().unwrap_or_else(|e| e.into_inner()).shoot(&want, replay);
                    let _ = tx.send(shot);
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(windows::Win32::Foundation::HWND(hwnd as *mut _)), crate::WM_SETTINGS_WAKE, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
                    }
                });
                v.rx = h.is_ok().then_some(rx);
            }
            let changed = v.sent.as_ref() != Some(&key);
            v.sent = Some(key.clone());
            // El prompt de abajo, como en "Sample" (leer y armar su config no es para cada cuadro).
            let was = d.prompt_key;
            if changed {
                prompt_job(d, &key.0, &pal, key.2.clone(), cols);
            }
            if d.prompt_key != was && d.prompt_job.is_some() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(Some(self.hwnd), crate::TIMER_PREVIEW, PREVIEW_DELAY.as_millis() as u32, None);
                }
            }
        }
        let v = d.cover.as_mut()?;

        // Donde entra: entre el borde de la grilla y el cajon, con lugar abajo para lo que se avisa.
        let (pc, pr) = if v.shot.cols > 0 { (v.shot.cols as usize, v.shot.rows as usize) } else { (cols, rows) };
        let pad = (12.0 * g.s).round();
        let (x, y) = (grid[0] as f32 + pad, grid[1] as f32 + pad);
        let room_w = g.w as f32 - draw::WIDTH * g.s - pad - x;
        let room_h = grid[3] as f32 - draw::cover_caption(v.shot.note.is_some()) * g.s - y;
        if room_w < 160.0 * g.s || room_h < 80.0 * g.s {
            return None;
        }
        let (w, h) = ((pc as u32 * m.cell_w) as f32, (pr as u32 * m.cell_h) as f32);
        let zoom = (w / room_w).max(h / room_h).max(1.0);
        v.frame = [x, y, x + (w / zoom).round(), y + (h / zoom).round()];

        let now = d.prompt.clone();
        let v = d.cover.as_mut()?;
        if v.emu.is_none() || v.prompt != now {
            let (tx, _rx) = std::sync::mpsc::channel();
            let shared = std::sync::Arc::new(crate::emu::Shared::new(pal));
            let mut emu = crate::emu::Emu::new(pc, pr, crate::emu::Listener { tx, shared });
            // Hasta que llega el primero, la ventana vacia.
            if v.shot.cols > 0 {
                emu.feed(&v.shot.bytes);
                emu.feed(&sample::prompt_only(now.as_ref().map(|p| p.primary.as_slice()), key.2.as_deref()));
            }
            v.prompt = now;
            v.emu = Some((emu, crate::view::ViewState { focused: false, cursor_on: true, link: None, search: None, highlighter: None, hud: None, message: None, notice: None, hints: None }));
        }
        Some(Shown { origin: [x as u32, y as u32], grid: [pc as u32, pr as u32], zoom })
    }

    /// Llego un cover para la vista previa.
    pub(crate) fn cover_arrived(&mut self) {
        let Some(v) = self.drawer.as_mut().and_then(|d| d.cover.as_mut()) else { return };
        match v.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(shot)) => {
                v.rx = None;
                v.shot = shot;
                v.emu = None;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => v.rx = None,
            _ => {}
        }
    }

    /// "Replay": la vista previa desde el principio.
    fn cover_replay(&mut self) {
        if let Some(d) = self.drawer.as_mut() {
            d.cover_tab = false;
            d.cover.get_or_insert_with(CoverView::default).replay = true;
        }
    }

    /// Cambio lo que dice la pagina Online (la conexion va por su lado): se arma de nuevo.
    pub(crate) fn online_status(&mut self) {
        let Some(d) = self.drawer.as_ref().filter(|d| d.section == Section::Online && d.edit.is_none() && d.popup.is_none()) else { return };
        let says = crate::online::link::status(&self.cfg.online);
        let shown = d.rows.iter().find_map(|r| (r.kind == RowKind::Note).then_some(&r.label));
        if shown.is_some_and(|s| *s != says) && d.search.text.trim().is_empty() {
            self.refresh_rows();
            self.render();
        }
    }

    /// "Move to Live overlay": un cambio mas (se guarda y se deshace como los otros). La fila de
    /// Overlay se va con el (queda en auto); queda elegida la de Live overlay.
    fn overlay_move(&mut self) {
        let Some(name) = overlay_to_move(&self.base_cfg()) else { return };
        self.commit("", |c| if move_to_live(c) { Ok(()) } else { Err("Nothing to move.".into()) });
        if let Some(d) = self.drawer.as_mut() {
            if let Some(i) = d.rows.iter().position(|r| matches!(&r.kind, RowKind::Edit { target, .. } if target.setting().key == "live.overlay")) {
                d.sel = i;
            }
            d.message = Some(format!("{name} is now the Live overlay; Overlay is back to Auto. Ctrl+Z undoes it."));
        }
        self.scroll_to_sel();
        self.render();
    }
}

impl App {
    /// Pasaron 150 ms sin cambios: se pide el prompt a oh-my-posh en otro hilo (despierta a la
    /// ventana al terminar, `prompt_arrived`).
    pub(crate) fn prompt_preview(&mut self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(self.hwnd), crate::TIMER_PREVIEW);
        }
        let h = self.hwnd.0 as isize;
        let Some(d) = self.drawer.as_mut() else { return };
        let Some((json, cwd, cols)) = d.prompt_job.take() else { return };
        let Some(dir) = shell::dir() else { return };
        let done = move || unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(windows::Win32::Foundation::HWND(h as *mut _)), crate::WM_SETTINGS_WAKE, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
        };
        // Pedir otro deja sin efecto el anterior (su resultado no tiene a quien llegar).
        d.prompt_rx = Some(prompt::preview(json, prompt::Paths::from_env(dir), cwd, cols, done));
    }

    /// Llego el prompt de oh-my-posh: la muestra se arma de nuevo con el. Si fallo (no esta
    /// instalado, tardo mas de 2 s), queda el parecido.
    pub(crate) fn prompt_arrived(&mut self) {
        let Some(d) = self.drawer.as_mut() else { return };
        let Some(rx) = d.prompt_rx.as_ref() else { return };
        match rx.try_recv() {
            Ok(r) => {
                d.prompt_rx = None;
                if let Ok(r) = r {
                    if d.prompt.as_ref() != Some(&r) {
                        d.prompt = Some(r);
                        d.sample_emu = None;
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => d.prompt_rx = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
}

/// Lo que se espera sin cambios antes de pedir el prompt a oh-my-posh.
const PREVIEW_DELAY: Duration = Duration::from_millis(150);

/// Anota el prompt que habria que pedir para la muestra, si no es el mismo que el ultimo: la
/// config de oh-my-posh que generaria la de ahora, la carpeta de la pestaña y el ancho.
fn prompt_job(d: &mut Drawer, cfg: &Config, pal: &config::Palette, cwd: Option<String>, cols: usize) {
    use std::hash::{Hash, Hasher};
    let Some(dir) = shell::dir() else { return };
    let paths = prompt::Paths::from_env(dir);
    let cwd = cwd.map(std::path::PathBuf::from).filter(|p| p.is_dir()).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    // Sin oh-my-posh, el prompt de PowerShell (no hay nada que pedir).
    if !prompt::uses_omp(cfg) {
        let plain = prompt::plain(&cwd);
        if d.prompt.as_ref() != Some(&plain) {
            d.prompt = Some(plain);
            d.sample_emu = None;
        }
        d.prompt_key = 0;
        d.prompt_job = None;
        return;
    }
    let Ok(base) = prompt::base(cfg, &paths) else { return };
    let json = prompt::generate(cfg, pal, base);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&json).unwrap_or_default().hash(&mut h);
    cwd.hash(&mut h);
    cols.hash(&mut h);
    paths.palette().hash(&mut h);
    let key = h.finish();
    if key == d.prompt_key {
        return;
    }
    d.prompt_key = key;
    d.prompt_job = Some((json, cwd, cols.min(u16::MAX as usize) as u16));
}

/// Lo que lee una pagina de la shell de afuera de `etherm.toml`: el estado del bloque del perfil y,
/// con la copia del prompt en uso, sus segmentos y su paleta.
fn shell_info(cfg: &Config) -> rows::ShellInfo {
    let mut info = rows::ShellInfo { hook: Some(shell::hook::profile_path().ok_or_else(|| "Could not find the Documents folder.".to_string()).and_then(|p| shell::hook::Profile::read(&p)).map(|p| p.status())), ..Default::default() };
    if cfg.prompt.engine == crate::config::sections::shell::Engine::Custom {
        if let Some(dir) = shell::dir() {
            let paths = prompt::Paths::from_env(dir);
            match prompt::customize(&paths).and_then(|c| prompt::PromptDoc::open(&c)) {
                Ok(doc) => {
                    info.palette = prompt::palette_colors(&doc.json, &paths.palette());
                    info.segments = Some(Ok(doc.segments()));
                }
                Err(e) => info.segments = Some(Err(e)),
            }
        }
    }
    info
}

/// Un color de oh-my-posh que se puede escribir: vacio, `p:nombre`, `#rgb` / `#rrggbb` /
/// `#rrggbbaa`, un nombre (`transparent`, `red`, `parentBackground`) o un numero de la paleta de 256.
fn posh_color_ok(t: &str) -> bool {
    let t = t.trim();
    if t.is_empty() {
        return true;
    }
    if let Some(h) = t.strip_prefix('#') {
        return matches!(h.len(), 3 | 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if let Some(k) = t.strip_prefix("p:") {
        return !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.');
    }
    t.chars().all(|c| c.is_ascii_alphabetic()) || t.parse::<u8>().is_ok()
}

/// Copiar (`Some`) o pegar (`None`) para los campos de texto.
fn clip(hwnd: windows::Win32::Foundation::HWND, c: Option<&str>) -> Option<String> {
    match c {
        Some(t) => {
            crate::os::copy(hwnd, t);
            None
        }
        None => crate::os::paste(hwnd),
    }
}

/// `Ctrl+Alt+T` (el formato de hotkey.rs) de una tecla apretada.
fn hotkey_text(vk: u16, m: Mods) -> String {
    let mut s = String::new();
    if m.ctrl {
        s += "Ctrl+";
    }
    if m.alt {
        s += "Alt+";
    }
    if m.shift {
        s += "Shift+";
    }
    let key = match vk {
        0xC0 => "`".to_string(),
        _ => keys::key_name(vk, false).unwrap_or_else(|| format!("{vk}")),
    };
    let key = match key.as_str() {
        "PgUp" => "PageUp".to_string(),
        "PgDn" => "PageDown".to_string(),
        "Ins" => "Insert".to_string(),
        _ => key,
    };
    s + &key
}


#[cfg(test)]
mod tests {
    use super::*;
    use rows::Seg;

    /// Elegir un modo lo recuerda para ese diseño; volver a un diseño trae el suyo (o el de fabrica).
    #[test]
    fn render_follows_the_design() {
        let mut c = Config::default();
        c.cover.design = "sailboat".into();
        follow_design("cover.design", &mut c);
        c.cover.render = "hd".into();
        follow_design("cover.render", &mut c);
        assert_eq!(crate::cover::design::mode_for(&c, "sailboat"), "hd");
        c.cover.design = "eye".into();
        follow_design("cover.design", &mut c);
        assert_eq!((c.cover.render.as_str(), crate::cover::design::mode_for(&c, "eye").as_str()), ("", ""));
        c.cover.design = "sailboat".into();
        follow_design("cover.design", &mut c);
        assert_eq!(c.cover.render, "hd");
        // Default: lo olvida.
        c.cover.render = String::new();
        follow_design("cover.render", &mut c);
        assert!(c.cover.render_by_design.entries().is_empty());
    }

    #[test]
    fn posh_colors() {
        for ok in ["", "p:accent", "#fff", "#12ABef", "#12345678", "transparent", "parentBackground", "202"] {
            assert!(posh_color_ok(ok), "{ok}");
        }
        for bad in ["#12", "p:", "ansi:3", "#ggg", "1000", "red blue"] {
            assert!(!posh_color_ok(bad), "{bad}");
        }
    }

    #[test]
    fn hsl_roundtrip() {
        for c in [0x000000, 0xFFFFFF, 0xD77C79, 0x98C379, 0x7AA2C8, 0x123456] {
            assert_eq!(from_hsl(to_hsl(c)), c, "{c:06x}");
        }
    }

    #[test]
    fn text_values() {
        let f = Kind::Float { min: 5.0, max: 72.0, step: 0.5, unit: "pt" };
        assert_eq!(parse_text(f, "12,5"), Ok(Value::Float(12.5)));
        assert!(parse_text(f, "100").is_err());
        assert!(parse_text(Kind::Regex, "(a").is_err());
        assert_eq!(parse_text(Kind::FontList, "Consolas, , Cascadia Mono"), Ok(Value::List(vec![Value::Str("Consolas".into()), Value::Str("Cascadia Mono".into())])));
        assert_eq!(show_value(f, &Value::Float(10.5)), "10.5 pt");
        assert_eq!(hotkey_text(0x54, Mods { ctrl: true, alt: true, shift: false }), "Ctrl+Alt+T");
        assert!(crate::hotkey::parse(&hotkey_text(0xC0, Mods { ctrl: false, alt: true, shift: false })).is_ok());
    }

    /// Guardar escribe solo lo que cambio: una clave de `[keys]` o de un perfil, sin tocar lo demas.
    #[test]
    fn saves_are_surgical() {
        let path = std::env::temp_dir().join(format!("etherm-test-save-{}.toml", std::process::id()));
        let text = "# mio\n[keys]\n\"ctrl+t\" = \"new_tab\" # el mio\n\n[profile.lab]\ncommand = \"ssh lab\"\n";
        let mut doc = config::file::Doc::from_text(&path, text).unwrap();
        let (old, _) = config::file::parse(text);
        let mut new = old.clone();
        new.keys.keys.set_entry("ctrl+shift+p", Value::Str("none".into()));
        rows::set_path(&mut new.profile_defs.profile, &[Seg::Key("lab".into()), Seg::Key("appearance".into()), Seg::Key("scheme".into())], Some(Value::Str("dark-plus".into())));
        for s in config::sections::all() {
            let (o, n) = ((s.get)(&old), (s.get)(&new));
            if o != n {
                config::file::write_value(&mut doc, s.key, Some(&o), &n).unwrap();
            }
        }
        let out = doc.text();
        assert!(out.starts_with("# mio\n[keys]\n\"ctrl+t\" = \"new_tab\" # el mio\n"), "{out}");
        let (back, issues) = config::file::parse(&out);
        assert!(issues.is_empty(), "{issues:?}\n{out}");
        assert!(back == new, "{out}");
        // Y sacarlo vuelve al texto de antes.
        for s in config::sections::all() {
            let (o, n) = ((s.get)(&new), (s.get)(&old));
            if o != n {
                config::file::write_value(&mut doc, s.key, Some(&o), &n).unwrap();
            }
        }
        assert_eq!(config::file::parse(&doc.text()).0, old);
    }

    /// Lo que dice una fila de diseños de un valor que no es para ella.
    #[test]
    fn design_misfits() {
        assert_eq!(misfit_of("cover.design", Some(Some(Role::Cover))), None);
        assert_eq!(misfit_of("cover.design", Some(Some(Role::Effect))), Some("not a cover"));
        assert_eq!(misfit_of("live.overlay", Some(Some(Role::Cover))), Some("not an effect"));
        assert_eq!(misfit_of("live.overlay", Some(Some(Role::Effect))), None);
        assert_eq!(misfit_of("live.overlay", Some(None)), Some("can't be read"));
        assert_eq!(misfit_of("cover.design", None), Some("not found"));
        assert_eq!(misfit_of("cover.overlay", Some(Some(Role::Effect))), None);
        assert_eq!(misfit("cover.design", ""), None);
        assert_eq!(misfit("live.overlay", "off"), None);
    }

    /// Design lista los covers, Live overlay los efectos, Overlay auto, off y el que tiene; uno roto en
    /// ninguna. El valor de ahora queda aunque no sea de la lista, con su aviso.
    #[test]
    fn design_lists() {
        let all: Vec<(String, Option<Role>)> = [("afterlight", Some(Role::Effect)), ("broken", None), ("gargantua", Some(Role::Cover)), ("ronin", Some(Role::Cover)), ("wick", Some(Role::Effect))]
            .iter()
            .map(|(n, r)| (n.to_string(), *r))
            .collect();
        let values = |l: Vec<(String, String, String)>| l.into_iter().map(|(v, _, h)| format!("{v}{}", if h.is_empty() { String::new() } else { format!(" ({h})") })).collect::<Vec<_>>();
        assert_eq!(values(design_choices("cover.design", &all, ("ronin", Some(Some(Role::Cover))))), ["", "gargantua", "ronin"]);
        assert_eq!(values(design_choices("cover.design", &all, ("", None))), ["", "gargantua", "ronin"]);
        assert_eq!(values(design_choices("cover.design", &all, ("afterlight", Some(Some(Role::Effect))))), ["", "gargantua", "ronin", "afterlight (not a cover)"]);
        assert_eq!(values(design_choices("cover.design", &all, ("broken", Some(None)))), ["", "gargantua", "ronin", "broken (can't be read)"]);
        assert_eq!(values(design_choices("live.overlay", &all, ("wick", Some(Some(Role::Effect))))), ["", "afterlight", "wick"]);
        assert_eq!(values(design_choices("live.overlay", &all, ("ronin", Some(Some(Role::Cover))))), ["", "afterlight", "wick", "ronin (not an effect)"]);
        assert_eq!(values(design_choices("live.overlay", &all, ("gone", None))), ["", "afterlight", "wick", "gone (not found)"]);
        assert_eq!(values(design_choices("cover.overlay", &all, ("auto", Some(None)))), ["auto (the design's own art)", "off"]);
        assert_eq!(values(design_choices("cover.overlay", &all, ("afterlight", Some(Some(Role::Effect))))), ["auto (the design's own art)", "off", "afterlight (replaces the art)"]);
    }

    /// `[cover] overlay` en auto no tiene fila (ni en la busqueda); puesto a mano, el aviso, la fila y
    /// "Move to Live overlay", que no aparece con off ni con el diseño del cover.
    #[test]
    fn overlay_row_only_when_set() {
        let rows_for = |text: &str, q: &str| {
            let (cfg, issues) = config::file::parse(text);
            assert!(issues.is_empty(), "{issues:?}");
            rows::build(Section::Cover, q, &cfg, &keys::Keymap::new(&cfg), &HashSet::new(), &rows::ShellInfo::default())
        };
        let has = |rows: &[Row], key: &str| rows.iter().any(|r| matches!(&r.kind, RowKind::Edit { target, .. } if target.setting().key == key));
        let moves = |rows: &[Row]| rows.iter().any(|r| r.kind == RowKind::Button(Btn::MoveToLive));
        let plain = rows_for("[cover]\npreset = \"design\"\ndesign = \"gargantua\"\n", "");
        assert!(!has(&plain, "cover.overlay") && has(&plain, "live.overlay") && has(&plain, "cover.design"));
        assert!(!has(&rows_for("[cover]\ndesign = \"gargantua\"\n", "overlay"), "cover.overlay"));
        let set = rows_for("[cover]\npreset = \"design\"\ndesign = \"gargantua\"\noverlay = \"afterlight\"\n", "");
        assert!(has(&set, "cover.overlay") && moves(&set));
        let note = set.iter().find(|r| r.kind == RowKind::Note && r.label.starts_with("Overlay:")).expect("the notice");
        assert!(note.label.contains("afterlight takes the place of gargantua's own art"), "{}", note.label);
        let off = rows_for("[cover]\npreset = \"design\"\ndesign = \"gargantua\"\noverlay = \"off\"\n", "");
        assert!(has(&off, "cover.overlay") && !moves(&off));
        let own = rows_for("[cover]\npreset = \"design\"\ndesign = \"gargantua\"\noverlay = \"gargantua\"\n", "");
        assert!(has(&own, "cover.overlay") && !moves(&own));
    }

    /// "Move to Live overlay": `[live] overlay` pasa a ser el diseño y `[cover] overlay` sale del archivo
    /// (auto); lo demas del archivo queda como estaba.
    #[test]
    fn move_to_live_overlay() {
        let text = "[font]\nsize = 12\n\n[cover]\ngap = 0\ndesign = \"gargantua\" # mio\npreset = \"design\"\noverlay = \"afterlight\"\n\n[appearance]\npreset = \"ethereon\"\n";
        let (old, issues) = config::file::parse(text);
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(overlay_to_move(&old).as_deref(), Some("afterlight"));
        let mut new = old.clone();
        assert!(move_to_live(&mut new));
        assert_eq!((new.live.overlay.as_str(), &new.cover.overlay), ("afterlight", &Auto::Preset));
        assert!(!move_to_live(&mut new.clone()), "nothing left to move");
        let path = std::env::temp_dir().join(format!("etherm-test-move-{}.toml", std::process::id()));
        std::fs::write(&path, text).unwrap();
        config::file::save_changes(&path, &old, &new).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(!out.contains("overlay = \"afterlight\"\n\n[appearance]") && out.contains("design = \"gargantua\" # mio"), "{out}");
        assert!(out.contains("[live]\noverlay = \"afterlight\""), "{out}");
        assert_eq!(config::file::parse(&out).0, new, "{out}");
        // Con otro Live overlay, lo reemplaza; off y el diseño del cover no se mueven.
        let mut c = old.clone();
        c.live.overlay = "gloamwater".into();
        assert!(move_to_live(&mut c) && c.live.overlay == "afterlight");
        for v in ["off", "gargantua", "auto"] {
            let mut c = old.clone();
            c.cover.overlay = Auto::Set(v.into());
            assert!(!move_to_live(&mut c), "{v}");
        }
    }
}
