//! Las filas del cajon de settings, generadas del registro (`config::sections::all`): una por
//! opcion, con su control segun `Kind`, mas las paginas que no son una opcion suelta (los atajos,
//! los perfiles y las listas de otras opciones, que se abren en filas por elemento).
//!
//! Cada fila editable apunta a su valor con un `Target`: una opcion del registro, o un camino
//! adentro del valor de una (un campo de un elemento de `[[highlight.rule]]`, el esquema de
//! `[profile.lab]`). Asi el dibujo y la edicion son los mismos para todo.

use std::collections::HashSet;

use crate::config::schema::{ItemField, Kind, Section, Setting, Value};
use crate::config::{sections, Config};
use crate::keys::{self, Action};

/// Un paso adentro de un valor: indice de una lista o clave de una tabla.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Index(usize),
    Key(String),
}

/// Donde vive el valor de una fila.
#[derive(Clone)]
pub enum Target {
    Setting(&'static Setting),
    /// Adentro del valor de una opcion (que es una lista o una tabla).
    Path(&'static Setting, Vec<Seg>),
}

impl PartialEq for Target {
    fn eq(&self, o: &Target) -> bool {
        self.id() == o.id()
    }
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Target({})", self.id())
    }
}

impl Target {
    /// En un campo de un perfil (`profile.<id>.font.size`), la clave de la ventana que hereda
    /// (`font.size`); en las demas, la propia.
    pub fn window_key(&self) -> String {
        match self {
            Target::Path(s, segs) if s.key == "profile" && segs.len() > 1 => segs[1..].iter().map(|g| match g {
                Seg::Key(k) => k.clone(),
                Seg::Index(i) => i.to_string(),
            }).collect::<Vec<_>>().join("."),
            t => t.setting().key.to_string(),
        }
    }

    /// El perfil de un campo de perfil.
    pub fn profile_id(&self) -> Option<&str> {
        match self {
            Target::Path(s, segs) if s.key == "profile" => match segs.first()? {
                Seg::Key(k) => Some(k),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn setting(&self) -> &'static Setting {
        match self {
            Target::Setting(s) | Target::Path(s, _) => s,
        }
    }

    /// El valor de ahora (`None`: un campo que no esta escrito).
    pub fn get(&self, cfg: &Config) -> Option<Value> {
        match self {
            Target::Setting(s) => Some((s.get)(cfg)),
            Target::Path(s, path) => get_path(&(s.get)(cfg), path).cloned(),
        }
    }

    /// Cambia el valor (`None` borra el campo; en una opcion, vuelve al valor por defecto).
    pub fn set(&self, cfg: &mut Config, v: Option<Value>) -> Result<(), String> {
        match self {
            Target::Setting(s) => (s.set)(cfg, &v.unwrap_or_else(|| (s.default)())),
            Target::Path(s, path) => {
                let mut whole = (s.get)(cfg);
                set_path(&mut whole, path, v);
                (s.set)(cfg, &whole)
            }
        }
    }

    /// Distinto del valor por defecto (la marca de la fila y "Reset").
    pub fn changed(&self, cfg: &Config) -> bool {
        match self {
            Target::Setting(s) => !s.is_default(cfg),
            Target::Path(..) => self.get(cfg).is_some(),
        }
    }

    /// Un id estable para la fila (foco, desplegado).
    pub fn id(&self) -> String {
        match self {
            Target::Setting(s) => s.key.to_string(),
            Target::Path(s, p) => {
                let mut id = s.key.to_string();
                for seg in p {
                    match seg {
                        Seg::Index(i) => id += &format!("[{i}]"),
                        Seg::Key(k) => id += &format!(".{k}"),
                    }
                }
                id
            }
        }
    }
}

pub fn get_path<'a>(v: &'a Value, path: &[Seg]) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path {
        cur = match (seg, cur) {
            (Seg::Index(i), Value::List(l)) => l.get(*i)?,
            (Seg::Key(k), v @ Value::Table(_)) => v.get(k)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Escribe (o borra con `None`) en un camino; las tablas que quedan vacias se borran.
pub fn set_path(v: &mut Value, path: &[Seg], new: Option<Value>) {
    let Some((first, rest)) = path.split_first() else {
        if let Some(n) = new {
            *v = n;
        }
        return;
    };
    match first {
        Seg::Index(i) => {
            if let Value::List(l) = v {
                if rest.is_empty() {
                    match new {
                        Some(n) if *i < l.len() => l[*i] = n,
                        Some(n) => l.push(n),
                        None if *i < l.len() => {
                            l.remove(*i);
                        }
                        None => {}
                    }
                } else if let Some(child) = l.get_mut(*i) {
                    set_path(child, rest, new);
                }
            }
        }
        Seg::Key(k) => {
            if rest.is_empty() {
                match new {
                    Some(n) => v.set_entry(k, n),
                    None => v.remove_entry(k),
                }
                return;
            }
            let mut child = v.get(k).cloned().unwrap_or(Value::Table(Vec::new()));
            set_path(&mut child, rest, new);
            if child.entries().is_empty() && matches!(child, Value::Table(_)) {
                v.remove_entry(k);
            } else {
                v.set_entry(k, child);
            }
        }
    }
}

/// Botones que no son una opcion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    ImportScheme,
    ImportWt,
    AddProfile,
    AddSend,
    /// "Connect to my profile" / "Disconnect": el bloque del perfil de PowerShell (`shell::hook`).
    Profile,
    /// "Add a segment" a un bloque del prompt (su indice en la copia).
    AddSegment(usize),
    /// Elegir el archivo de oh-my-posh de `[prompt] config` (y pasar a `engine = "file"`).
    PickPrompt,
    /// El cover: verlo desde el principio, elegir su imagen o video, o una carpeta.
    Replay,
    PickMedia,
    PickMediaFolder,
    /// Las opciones como JSON (config/json.rs): abrir `etherm.json`, copiar, pegar.
    JsonEdit,
    JsonCopy,
    JsonPaste,
    /// "Move to Live overlay": el diseño de `[cover] overlay` pasa a `[live] overlay` (`move_to_live`).
    MoveToLive,
}

/// Un campo de un segmento del prompt (`shell::prompt::PromptDoc`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SegField {
    Template,
    Foreground,
    Background,
    Style,
    /// Subir, bajar o pasar al otro lado.
    Order,
}

impl SegField {
    /// El campo de oh-my-posh (`Order` no es uno).
    pub fn key(self) -> &'static str {
        match self {
            SegField::Template => "template",
            SegField::Foreground => "foreground",
            SegField::Background => "background",
            SegField::Style => "style",
            SegField::Order => "",
        }
    }
}

/// Los estilos de un segmento de oh-my-posh, como los muestra el control.
pub const SEG_STYLES: [(&str, &str); 3] = [("plain", "Plain"), ("powerline", "Powerline"), ("diamond", "Diamond")];

/// Lo que las filas de las paginas de la shell leen de afuera de `etherm.toml`: el perfil de
/// PowerShell (para "Connect to my profile") y la copia del prompt (sus segmentos). `None`: no se
/// miro (otras secciones).
#[derive(Default)]
pub struct ShellInfo {
    pub hook: Option<Result<crate::shell::hook::Status, String>>,
    pub segments: Option<Result<Vec<crate::shell::prompt::Segment>, String>>,
    /// Los colores de la paleta de la copia (`p:accent` -> rgb), para las muestras de color.
    pub palette: Vec<(String, u32)>,
}

impl ShellInfo {
    pub fn segment(&self, block: usize, index: usize) -> Option<&crate::shell::prompt::Segment> {
        self.segments.as_ref()?.as_ref().ok()?.iter().find(|s| s.block == block && s.index == index)
    }

    /// El rgb de un color de oh-my-posh (`#rrggbb` o `p:nombre`), si se sabe.
    pub fn color(&self, v: &str) -> Option<u32> {
        if let Some(k) = v.strip_prefix("p:") {
            return self.palette.iter().find(|(n, _)| n == k).map(|(_, c)| *c);
        }
        v.starts_with('#').then(|| crate::config::schemes::hex(v)).flatten()
    }
}

/// Lo que dice el boton del perfil segun su estado.
pub fn hook_label(st: crate::shell::hook::Status) -> (&'static str, &'static str) {
    use crate::shell::hook::Status;
    match st {
        Status::Disconnected => ("Connect to my profile", "Not connected"),
        Status::Connected => ("Disconnect from my profile", "Connected"),
        Status::Outdated => ("Update the Etherm block in my profile", "Outdated"),
    }
}

const HOOK_HELP: &str = "PSReadLine and prompt settings reach PowerShell through a marked block at the end of your PowerShell profile, which only does something inside Etherm. Etherm shows the change before writing it and keeps a dated copy of the profile next to it (.bak-etherm-<date>).";

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    /// Titulo de una seccion (con "Reset section" si tiene cambios).
    Header(Section),
    /// Un valor con su control.
    Edit { kind: Kind, target: Target },
    /// Un elemento de una lista o un perfil: se despliega en sus campos.
    Item { target: Target, removable: bool },
    /// "+ Add" de una lista.
    Add(Target),
    /// Los atajos de una accion (pagina Keys).
    Binding(Action),
    /// Un atajo que escribe texto (`[keys] "x" = { send = "..." }`), por su combinacion.
    Send(String),
    Button(Btn),
    /// Un texto (problemas de `[keys]`, "applies to new tabs").
    Note,
    /// Un segmento de la copia del prompt: se despliega en sus campos.
    Seg { block: usize, index: usize },
    SegField { block: usize, index: usize, field: SegField },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    pub label: String,
    pub help: String,
    /// Sangria (campos de un elemento desplegado).
    pub depth: u8,
}

impl Row {
    fn new(kind: RowKind, label: impl Into<String>, help: impl Into<String>, depth: u8) -> Row {
        Row { kind, label: label.into(), help: help.into(), depth }
    }

    pub fn id(&self) -> String {
        match &self.kind {
            RowKind::Header(s) => format!("#{}", s.title()),
            RowKind::Edit { target, .. } => target.id(),
            RowKind::Item { target, .. } => format!("{}+", target.id()),
            RowKind::Add(t) => format!("{}+add", t.id()),
            RowKind::Binding(a) => format!("keys:{}", a.id()),
            RowKind::Send(c) => format!("send:{c}"),
            RowKind::Button(b) => format!("btn:{b:?}"),
            RowKind::Note => format!("note:{}", self.label),
            RowKind::Seg { block, index } => format!("seg:{block}.{index}+"),
            RowKind::SegField { block, index, field } => format!("seg:{block}.{index}.{field:?}"),
        }
    }

    /// Se puede enfocar con el teclado.
    pub fn focusable(&self) -> bool {
        !matches!(self.kind, RowKind::Note)
    }

    /// La fila tiene un cambio respecto del valor por defecto (barra a la izquierda, "Reset").
    pub fn changed(&self, cfg: &Config, keymap: &keys::Keymap) -> bool {
        match &self.kind {
            RowKind::Edit { target, .. } => target.changed(cfg),
            RowKind::Binding(a) => binding_changed(cfg, keymap, a),
            RowKind::Send(_) => true,
            _ => false,
        }
    }
}

/// La accion tiene algo en `[keys]` (una combinacion propia o una de las de siempre sacada).
pub fn binding_changed(cfg: &Config, keymap: &keys::Keymap, a: &Action) -> bool {
    cfg.keys.keys.entries().iter().any(|(k, v)| match keys::binding_action(v) {
        Ok(Action::Unbound) => keys::Chord::parse(k).is_ok_and(|c| keymap.bindings.iter().any(|b| !b.user && b.action == *a && b.chord.overlaps(&c))),
        Ok(x) => x == *a,
        Err(_) => false,
    })
}

/// Las opciones de una seccion, en el orden del registro.
pub fn settings_of(sec: Section) -> impl Iterator<Item = &'static Setting> {
    sections::all().filter(move |s| s.section == sec)
}

/// Cuantas filas cambiadas tiene una seccion (el punto del riel y "N changed").
pub fn changed_in(sec: Section, cfg: &Config) -> usize {
    settings_of(sec).filter(|s| !s.is_default(cfg)).map(|s| match (s.get)(cfg) {
        Value::Table(t) => t.len(),
        Value::List(l) => l.len().max(1),
        _ => 1,
    }).sum()
}

/// Las secciones que tienen algo (las vacias, de paquetes que todavia no agregaron opciones, no se
/// muestran en el riel).
pub fn visible_sections() -> Vec<Section> {
    Section::ALL.iter().copied().filter(|s| settings_of(*s).next().is_some()).collect()
}

/// Lo que la busqueda compara de una opcion: etiqueta, clave, ayuda y opciones.
fn haystack(s: &Setting) -> String {
    let mut h = format!("{} {} {}", s.label, s.key, s.help);
    if let Kind::Choice(c) = s.kind {
        for (v, l) in c {
            h += &format!(" {v} {l}");
        }
    }
    if s.kind == Kind::Scheme {
        for b in crate::config::schemes::builtins() {
            h += " ";
            h += b.name;
        }
    }
    h
}

/// Busqueda difusa: las letras de `q` en orden en `text` (sin mayusculas). Devuelve un puntaje
/// (mas alto, mejor: seguidas, al principio de palabra) y las posiciones (en caracteres).
pub fn fuzzy(q: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = q.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    // Primero: la palabra entera seguida (vale mucho mas).
    let words: String = q.iter().collect();
    let flat: String = t.iter().collect();
    if let Some(b) = flat.find(&words) {
        let start = flat[..b].chars().count();
        let at_word = start == 0 || !t[start - 1].is_alphanumeric();
        return Some((1000 - start as i32 + if at_word { 200 } else { 0 }, (start..start + q.len()).collect()));
    }
    let mut pos = Vec::with_capacity(q.len());
    let mut score = 0;
    let mut ti = 0;
    let mut prev: Option<usize> = None;
    for qc in &q {
        while ti < t.len() && t[ti] != *qc {
            ti += 1;
        }
        if ti == t.len() {
            return None;
        }
        if prev == Some(ti.wrapping_sub(1)) {
            score += 8;
        }
        if ti == 0 || !t[ti - 1].is_alphanumeric() {
            score += 6;
        }
        score -= (ti as i32).min(40) / 8;
        pos.push(ti);
        prev = Some(ti);
        ti += 1;
    }
    Some((score, pos))
}

/// Una palabra de la busqueda esta en `text`: tal cual (sin mayusculas) o como iniciales de sus
/// palabras (`fs` -> "Font size").
pub fn word_hit(w: &str, text: &str) -> bool {
    let (w, t) = (w.to_lowercase(), text.to_lowercase());
    if t.contains(&w) {
        return true;
    }
    let initials: String = t.split(|c: char| !c.is_alphanumeric()).filter_map(|p| p.chars().next()).collect();
    w.len() >= 2 && initials.contains(&w)
}

/// La busqueda de settings: las palabras de la consulta, cada una tiene que estar.
pub fn matches(q: &str, s: &Setting) -> bool {
    let h = haystack(s);
    q.split_whitespace().all(|w| word_hit(w, &h))
}

/// Una opcion que hoy no tiene fila: `[cover] overlay` en auto (Live overlay la reemplaza; puesta a
/// mano se muestra, con su aviso). La busqueda y la paleta tampoco la ofrecen.
pub fn hidden(s: &Setting, cfg: &Config) -> bool {
    s.key == "cover.overlay" && matches!(cfg.cover.overlay, crate::config::Auto::Preset)
}

/// El aviso de `[cover] overlay` puesto a mano: que hace con el arte del cover.
fn overlay_note(cfg: &Config) -> String {
    use crate::config::sections::cover::Preset;
    let name = match &cfg.cover.overlay {
        crate::config::Auto::Set(v) => v.trim().to_string(),
        crate::config::Auto::Preset => String::new(),
    };
    let design = cfg.cover.design.trim();
    let on_design = crate::cover::fetch::chosen(cfg) == Preset::Design && !design.is_empty();
    match name.as_str() {
        "" | "off" | "none" => "Overlay is Off: the cover design's own art is not drawn. Auto draws it.".into(),
        _ if crate::cover::overlay::with_cover(cfg) => format!("Overlay: {name} is the cover's own design, the same as Auto."),
        _ if on_design => format!("Overlay: {name} takes the place of {design}'s own art, which is drawn blank. Live overlay keeps the art and draws {name} on top of it."),
        _ => format!("Overlay: {name} draws over the terminal. Live overlay is where that goes now, on top of any cover's art."),
    }
}

/// Las filas de una opcion. `open`: los elementos desplegados (por id de su fila).
fn rows_of(s: &'static Setting, cfg: &Config, keymap: &keys::Keymap, open: &HashSet<String>, shell: &ShellInfo, out: &mut Vec<Row>) {
    let page = s.key;
    match (page, s.kind) {
        // [keys]: una fila por accion y una por cada atajo que escribe texto.
        ("keys", _) => {
            for a in keys::actions() {
                out.push(Row::new(RowKind::Binding(a.clone()), a.label(), "Enter records another shortcut, Delete removes the selected one.", 0));
            }
            for (k, v) in cfg.keys.keys.entries() {
                if let Ok(Action::Send(t)) = keys::binding_action(v) {
                    out.push(Row::new(RowKind::Send(k.clone()), format!("Type {}", keys::escape(&t)), "Sends this text to the shell, like Windows Terminal's sendInput. \\e is Esc, \\r Enter, \\n a new line, \\xNN any byte.", 0));
                }
            }
            out.push(Row::new(RowKind::Button(Btn::AddSend), "Add a shortcut that types text", "", 0));
            for p in &keymap.problems {
                out.push(Row::new(RowKind::Note, p.clone(), "", 0));
            }
        }
        // Lo escribe la fila Render (settings/mod.rs, `follow_design`): no tiene fila propia.
        ("cover.render_by_design", _) => {}
        // `[cover] overlay` es de antes de Live overlay: en auto no tiene fila. Puesto a mano, un aviso
        // de que reemplaza el arte del cover, la fila (para volverlo a auto) y "Move to Live overlay".
        ("cover.overlay", _) => {
            if hidden(s, cfg) {
                return;
            }
            out.push(Row::new(RowKind::Note, overlay_note(cfg), "", 0));
            out.push(Row::new(RowKind::Edit { kind: s.kind, target: Target::Setting(s) }, s.label, s.help, 0));
            if let Some(name) = super::overlay_to_move(cfg) {
                let live = cfg.live.overlay.trim();
                let instead = if live.is_empty() || live.eq_ignore_ascii_case(&name) { String::new() } else { format!(" It takes the place of the Live overlay you have now ({live}).") };
                let help = format!("Sets Live overlay to {name} and Overlay back to Auto: the cover draws its own art again and {name} goes on top of it.{instead} Ctrl+Z undoes it.");
                out.push(Row::new(RowKind::Button(Btn::MoveToLive), "Move to Live overlay", help, 0));
            }
        }
        // [profile.*]: un elemento por perfil.
        ("profile", _) => {
            for p in crate::pty::profiles(cfg).iter().chain(hidden_profiles(cfg).iter()) {
                let t = Target::Path(s, vec![Seg::Key(p.id.clone())]);
                let summary = if p.command.is_empty() { format!("{} (built in)", p.id) } else { p.command.clone() };
                let item = Row::new(RowKind::Item { target: t.clone(), removable: !p.builtin }, p.name.clone(), summary, 0);
                let expanded = open.contains(&item.id());
                out.push(item);
                if expanded {
                    let f = |key: &[&str]| Target::Path(s, std::iter::once(Seg::Key(p.id.clone())).chain(key.iter().map(|k| Seg::Key(k.to_string()))).collect());
                    let fields: [(&str, Kind, Target, &str); 7] = [
                        ("Name", Kind::Text, f(&["name"]), "In the menu and the command palette."),
                        ("Command line", Kind::Text, f(&["command"]), "What runs in the tab, like ssh lab or wsl -d Ubuntu --cd ~. Empty: the built-in one."),
                        ("Start folder", Kind::Path, f(&["cwd"]), "~ and %VARIABLES% work. Empty: like the window (the folder of the tab it was opened from)."),
                        ("Color scheme", Kind::Scheme, f(&["appearance", "scheme"]), "Only for this profile's tabs."),
                        ("Font", Kind::Font, f(&["font", "family"]), "Only for this profile's tabs."),
                        ("Font size", Kind::Float { min: 5.0, max: 72.0, step: 0.5, unit: "pt" }, f(&["font", "size"]), "Only for this profile's tabs."),
                        ("Hidden", Kind::Bool, f(&["hidden"]), "Leaves it out of the menu."),
                    ];
                    for (label, kind, target, help) in fields {
                        out.push(Row::new(RowKind::Edit { kind, target }, label, help, 1));
                    }
                }
            }
            out.push(Row::new(RowKind::Button(Btn::AddProfile), "Add a profile", "", 0));
            out.push(Row::new(RowKind::Button(Btn::ImportWt), "Import from Windows Terminal", "Its profiles and color schemes. Reads Windows Terminal's settings.json (it is not changed).", 0));
        }
        (_, Kind::List | Kind::Items(_) | Kind::Map) => {
            out.push(Row::new(RowKind::Note, s.label, s.help, 0));
            let v = (s.get)(cfg);
            let fields: Vec<ItemField> = match s.kind {
                Kind::Items(f) => f.to_vec(),
                _ => Vec::new(),
            };
            let items: Vec<(Seg, Value)> = match &v {
                Value::List(l) => l.iter().cloned().enumerate().map(|(i, x)| (Seg::Index(i), x)).collect(),
                Value::Table(t) => t.iter().map(|(k, x)| (Seg::Key(k.clone()), x.clone())).collect(),
                _ => Vec::new(),
            };
            for (seg, item) in items {
                let title = match &seg {
                    Seg::Key(k) => k.clone(),
                    Seg::Index(_) => item.entries().first().map(|(_, x)| x.summary()).unwrap_or_else(|| item.summary()),
                };
                let t = Target::Path(s, vec![seg.clone()]);
                let summary: Vec<String> = item.entries().iter().skip(1).take(3).map(|(k, x)| format!("{k} {}", x.summary())).collect();
                let row = Row::new(RowKind::Item { target: t, removable: true }, title, summary.join(" · "), 1);
                let expanded = open.contains(&row.id());
                out.push(row);
                if !expanded {
                    continue;
                }
                // Los campos declarados, o los que tiene el elemento.
                let names: Vec<(String, String, Kind)> = if fields.is_empty() {
                    match &item {
                        Value::Table(t) => t.iter().map(|(k, x)| (k.clone(), k.clone(), kind_of(x))).collect(),
                        x => vec![(String::new(), "Value".into(), kind_of(x))],
                    }
                } else {
                    fields.iter().map(|f| (f.key.to_string(), f.label.to_string(), f.kind)).collect()
                };
                for (key, label, kind) in names {
                    let mut path = vec![seg.clone()];
                    if !key.is_empty() {
                        path.push(Seg::Key(key));
                    }
                    out.push(Row::new(RowKind::Edit { kind, target: Target::Path(s, path) }, label, "", 2));
                }
            }
            if !matches!(s.kind, Kind::Map) || !fields.is_empty() {
                out.push(Row::new(RowKind::Add(Target::Setting(s)), format!("Add to {}", s.label.to_lowercase()), "", 1));
            }
        }
        _ => {
            out.push(Row::new(RowKind::Edit { kind: s.kind, target: Target::Setting(s) }, s.label, s.help, 0));
            if s.key == "appearance.scheme" {
                out.push(Row::new(RowKind::Button(Btn::ImportScheme), "Import a color scheme", "Windows Terminal JSON, iTerm2 .itermcolors, base16 YAML, Ghostty or Alacritty. You can also drop the file on the window.", 0));
            }
            if s.key == "cover.preset" {
                out.push(Row::new(RowKind::Button(Btn::PickMedia), "Choose an image or video", "PNG, JPEG, GIF, WebP, MP4, WebM, MOV... It shows right away in the preview; the options below change how it is drawn. You can also drop the file on the window.", 0));
                out.push(Row::new(RowKind::Button(Btn::Replay), "Replay", "Plays the preview from the start, like opening another window: the next engraving with athanor, the next file of a folder.", 0));
            }
            if s.key == "cover.media.source" {
                out.push(Row::new(RowKind::Button(Btn::PickMediaFolder), "Choose a folder", "Each new window shows one of its images or videos.", 0));
            }
            if s.key == "prompt.config" {
                out.push(Row::new(RowKind::Button(Btn::PickPrompt), "Choose an oh-my-posh config file", "Uses it as the prompt (An oh-my-posh config file). Any oh-my-posh JSON theme works.", 0));
                segment_rows(cfg, open, shell, out);
            }
        }
    }
}

/// El nombre de un tipo de segmento: la etiqueta de su opcion de `[prompt.show]` si la tiene.
pub fn segment_name(kind: &str) -> String {
    if kind == "text" {
        return "Text".into();
    }
    crate::shell::prompt::CATALOG
        .iter()
        .find(|k| k.kind == kind)
        .and_then(|k| crate::config::file::lookup(&format!("prompt.show.{}", k.show)))
        .map(|s| s.label.to_string())
        .unwrap_or_else(|| kind.to_string())
}

/// La opcion de `[prompt.show]` de un tipo de segmento (si la tiene).
pub fn segment_show(kind: &str) -> Option<&'static Setting> {
    let k = crate::shell::prompt::CATALOG.iter().find(|k| k.kind == kind)?;
    crate::config::file::lookup(&format!("prompt.show.{}", k.show))
}

/// La lista de segmentos de la copia del prompt (solo con `engine = "custom"`): un elemento por
/// segmento, agrupados por lado, que se despliega en sus campos, y "Add a segment" en cada lado.
fn segment_rows(cfg: &Config, open: &HashSet<String>, shell: &ShellInfo, out: &mut Vec<Row>) {
    use crate::config::sections::shell::Engine;
    match cfg.prompt.engine {
        Engine::Custom => {}
        Engine::Off => {
            out.push(Row::new(RowKind::Note, "Segments", "The prompt is off: PowerShell shows PS C:\\folder>, and the options below do nothing until you pick a prompt again.", 1));
            return;
        }
        Engine::File => {
            out.push(Row::new(RowKind::Note, "Segments", "Edit the prompt file to change its segments (open tabs follow it), or pick Etherm's copy above to edit them here.", 1));
            return;
        }
        Engine::Theme => {
            out.push(Row::new(RowKind::Note, "Segments", "Pick Etherm's copy above to add, remove, reorder and recolor the prompt's segments.", 1));
            return;
        }
    }
    let segs = match &shell.segments {
        Some(Ok(s)) => s,
        Some(Err(e)) => {
            out.push(Row::new(RowKind::Note, format!("Segments: {e}"), "", 1));
            return;
        }
        None => return,
    };
    let mut blocks: Vec<(usize, bool)> = Vec::new();
    for s in segs {
        if !blocks.iter().any(|(b, _)| *b == s.block) {
            blocks.push((s.block, s.right));
        }
    }
    for (k, (b, right)) in blocks.into_iter().enumerate() {
        let side = if right { "Right prompt" } else { "Left prompt" };
        let help = if k == 0 { "Enter opens one, Alt+Up / Alt+Down move it, Delete removes it. Saved to shell\\prompt.omp.json right away (Ctrl+Z does not undo these)." } else { "" };
        out.push(Row::new(RowKind::Note, format!("{side} segments"), help, 1));
        for s in segs.iter().filter(|s| s.block == b) {
            let show = segment_show(&s.kind);
            let hidden = show.is_some_and(|st| (st.get)(cfg) == Value::Bool(false));
            let mut summary = s.template.replace('\n', " ");
            if hidden {
                summary = format!("hidden · {summary}");
            }
            let item = Row::new(RowKind::Seg { block: b, index: s.index }, segment_name(&s.kind), summary, 1);
            let expanded = open.contains(&item.id());
            out.push(item);
            if !expanded {
                continue;
            }
            if let Some(st) = show {
                out.push(Row::new(RowKind::Edit { kind: Kind::Bool, target: Target::Setting(st) }, "Shown", st.help, 2));
            }
            let f = |field: SegField| RowKind::SegField { block: b, index: s.index, field };
            out.push(Row::new(f(SegField::Template), "Template", "oh-my-posh template, like {{ .Path }} or <b>{{ .HEAD }}</b>. Empty: the segment's own.", 2));
            out.push(Row::new(f(SegField::Foreground), "Text color", "A palette color (p:accent; Left / Right go through them), #rrggbb or transparent. Empty: the theme's.", 2));
            out.push(Row::new(f(SegField::Background), "Background", "Like the text color. Empty: none.", 2));
            out.push(Row::new(f(SegField::Style), "Style", "Plain text, or a powerline / diamond shape (they need a background).", 2));
            out.push(Row::new(f(SegField::Order), "Move", "", 2));
        }
        out.push(Row::new(RowKind::Button(Btn::AddSegment(b)), format!("Add a segment to the {}", if right { "right" } else { "left" }), "", 1));
    }
}

/// Los perfiles ocultos (siguen en la pagina, para poder mostrarlos de nuevo).
fn hidden_profiles(cfg: &Config) -> Vec<crate::pty::Profile> {
    let shown: Vec<String> = crate::pty::profiles(cfg).into_iter().map(|p| p.id).collect();
    cfg.profile_defs
        .profile
        .entries()
        .iter()
        .filter(|(id, _)| !shown.contains(id))
        .map(|(id, t)| crate::pty::Profile {
            id: id.clone(),
            name: format!("{} (hidden)", t.get("name").and_then(|n| n.as_str()).unwrap_or(id)),
            command: t.get("command").and_then(|c| c.as_str()).unwrap_or("").to_string(),
            cwd: String::new(),
            env: Vec::new(),
            builtin: crate::pty::BUILTIN.iter().any(|(b, _)| b == id),
        })
        .collect()
}

/// El control para un valor sin declaracion (campos de una lista sin `ItemField`).
fn kind_of(v: &Value) -> Kind {
    match v {
        Value::Bool(_) => Kind::Bool,
        Value::Int(_) => Kind::Int { min: i64::MIN / 4, max: i64::MAX / 4, step: 1, unit: "" },
        Value::Float(_) => Kind::Float { min: -1e9, max: 1e9, step: 0.1, unit: "" },
        _ => Kind::Text,
    }
}

/// Las filas de lo que se ve: una seccion, o los resultados de la busqueda (agrupados por seccion).
pub fn build(section: Section, query: &str, cfg: &Config, keymap: &keys::Keymap, open: &HashSet<String>, shell: &ShellInfo) -> Vec<Row> {
    let mut out = Vec::new();
    let q = query.trim();
    if q.is_empty() {
        out.push(Row::new(RowKind::Header(section), section.title(), "", 0));
        if matches!(section, Section::Prompt | Section::PsReadLine) {
            hook_row(shell, &mut out);
        }
        if section == Section::Online {
            out.push(Row::new(RowKind::Note, crate::online::link::status(&cfg.online), "", 0));
        }
        for s in settings_of(section) {
            rows_of(s, cfg, keymap, open, shell, &mut out);
        }
        if section == Section::Advanced {
            json_rows(&mut out);
        }
        return out;
    }
    for sec in Section::ALL {
        let found: Vec<&'static Setting> = settings_of(sec).filter(|s| matches(q, s) && !hidden(s, cfg)).collect();
        // Las acciones de la pagina Keys tambien se buscan por su nombre.
        let keys_hit: Vec<Action> = if sec == Section::Keys { keys::actions().filter(|a| q.split_whitespace().all(|w| word_hit(w, &format!("{} {}", a.label(), a.id())))).collect() } else { Vec::new() };
        // El boton del perfil se busca por lo que dice (en la pagina Prompt).
        let hook_hit = sec == Section::Prompt && q.split_whitespace().all(|w| word_hit(w, &format!("Connect disconnect to my PowerShell profile hook block {HOOK_HELP}")));
        let json_hit = sec == Section::Advanced && q.split_whitespace().all(|w| word_hit(w, &format!("Edit copy paste settings as from JSON export import etherm.json {JSON_HELP}")));
        if found.is_empty() && keys_hit.is_empty() && !hook_hit && !json_hit {
            continue;
        }
        out.push(Row::new(RowKind::Header(sec), sec.title(), "", 0));
        if hook_hit {
            hook_row(shell, &mut out);
        }
        if json_hit {
            json_rows(&mut out);
        }
        for s in found {
            if s.key == "keys" {
                continue;
            }
            rows_of(s, cfg, keymap, open, shell, &mut out);
        }
        for a in keys_hit {
            out.push(Row::new(RowKind::Binding(a.clone()), a.label(), "Enter records another shortcut, Delete removes the selected one.", 0));
        }
    }
    out
}

const JSON_HELP: &str = "Every setting that differs from its default, as JSON, to edit in any editor or to carry to another Etherm (or Ethereon) installation. etherm.json stays in step with etherm.toml while it exists; an editor that reads JSON Schema (VS Code) completes the keys and shows their help.";

/// Las opciones como JSON: editar, copiar, pegar (al final de Advanced).
fn json_rows(out: &mut Vec<Row>) {
    out.push(Row::new(RowKind::Note, "Settings as JSON", JSON_HELP, 0));
    out.push(Row::new(RowKind::Button(Btn::JsonEdit), "Edit as JSON (etherm.json)", "Opens it in your editor; what you save there applies right away.", 0));
    out.push(Row::new(RowKind::Button(Btn::JsonCopy), "Copy settings as JSON", "To the clipboard.", 0));
    out.push(Row::new(RowKind::Button(Btn::JsonPaste), "Paste settings from JSON", "Replaces every setting with the clipboard's (what it leaves out goes back to its default). Ctrl+Z undoes it.", 0));
}

/// "Connect to my profile" (o "Disconnect"), con el estado del perfil; si no se pudo leer, el porque.
fn hook_row(shell: &ShellInfo, out: &mut Vec<Row>) {
    match &shell.hook {
        Some(Ok(st)) => out.push(Row::new(RowKind::Button(Btn::Profile), hook_label(*st).0, HOOK_HELP, 0)),
        Some(Err(e)) => out.push(Row::new(RowKind::Note, format!("PowerShell profile: {e}"), "", 0)),
        None => {}
    }
}

/// Un elemento nuevo para "+ Add" de una lista: los valores por defecto de sus campos, o una copia
/// vacia del ultimo.
pub fn new_item(s: &Setting, cfg: &Config) -> Value {
    if let Kind::Items(fields) = s.kind {
        return Value::Table(fields.iter().map(|f| (f.key.to_string(), f.default_value())).collect());
    }
    let blank = |v: &Value| match v {
        Value::Str(_) => Value::Str(String::new()),
        Value::Int(_) => Value::Int(0),
        Value::Float(_) => Value::Float(0.0),
        x => x.clone(),
    };
    match (s.get)(cfg) {
        Value::List(l) => match l.last() {
            Some(Value::Table(t)) => Value::Table(t.iter().map(|(k, v)| (k.clone(), blank(v))).collect()),
            Some(v) => blank(v),
            None => Value::Table(Vec::new()),
        },
        _ => Value::Table(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let mut v = Value::Table(Vec::new());
        set_path(&mut v, &[Seg::Key("lab".into()), Seg::Key("appearance".into()), Seg::Key("scheme".into())], Some(Value::Str("x".into())));
        assert_eq!(get_path(&v, &[Seg::Key("lab".into()), Seg::Key("appearance".into()), Seg::Key("scheme".into())]), Some(&Value::Str("x".into())));
        set_path(&mut v, &[Seg::Key("lab".into()), Seg::Key("appearance".into()), Seg::Key("scheme".into())], None);
        assert_eq!(v, Value::Table(Vec::new()));
        let mut l = Value::List(vec![Value::Table(vec![("a".into(), Value::Int(1))])]);
        set_path(&mut l, &[Seg::Index(0), Seg::Key("a".into())], Some(Value::Int(2)));
        set_path(&mut l, &[Seg::Index(1)], Some(Value::Table(Vec::new())));
        assert_eq!(get_path(&l, &[Seg::Index(0), Seg::Key("a".into())]), Some(&Value::Int(2)));
        set_path(&mut l, &[Seg::Index(0)], None);
        assert_eq!(l, Value::List(vec![Value::Table(Vec::new())]));
    }

    #[test]
    fn words() {
        assert!(word_hit("Size", "Font size"));
        assert!(word_hit("fs", "Font size"));
        assert!(!word_hit("hot", "Scroll to the bottom"));
    }

    #[test]
    fn fuzzy_scores() {
        assert!(fuzzy("curs", "Cursor shape").is_some());
        assert!(fuzzy("fsz", "font size").is_some());
        assert!(fuzzy("zz", "font size").is_none());
        let a = fuzzy("size", "Size").unwrap().0;
        let b = fuzzy("size", "Scrollbar visible zone").unwrap_or((-99, vec![])).0;
        assert!(a > b);
        assert_eq!(fuzzy("ize", "Size").unwrap().1, vec![1, 2, 3]);
    }

    /// Buscar "curs" deja solo filas del cursor (las opciones que haya en esa seccion).
    #[test]
    fn search_groups_by_section() {
        let cfg = Config::default();
        let km = keys::Keymap::new(&cfg);
        let rows = build(Section::Appearance, "hotkey", &cfg, &km, &HashSet::new(), &ShellInfo::default());
        assert!(rows.iter().all(|r| match &r.kind {
            RowKind::Header(s) => *s == Section::StartupHotkey,
            RowKind::Edit { target, .. } => target.setting().section == Section::StartupHotkey,
            _ => true,
        }), "{rows:?}");
        assert!(rows.iter().any(|r| r.label == "Global hotkey"));
        // Cada seccion visible arma sus filas sin problemas.
        for sec in visible_sections() {
            assert!(!build(sec, "", &cfg, &km, &HashSet::new(), &ShellInfo::default()).is_empty());
        }
        let keys = build(Section::Keys, "", &cfg, &km, &HashSet::new(), &ShellInfo::default());
        assert!(keys.iter().any(|r| r.kind == RowKind::Binding(Action::NewTab)));
    }

    /// Las paginas de la shell: el boton del perfil segun su estado, y con la copia del prompt
    /// los segmentos por lado, desplegables en sus campos ("Shown" es la opcion de `[prompt.show]`).
    #[test]
    fn shell_pages() {
        use crate::shell::hook::Status;
        use crate::shell::prompt::Segment;
        let mut cfg = Config::default();
        let km = keys::Keymap::new(&cfg);
        let seg = |block: usize, index: usize, right: bool, kind: &str| Segment { block, index, right, kind: kind.into(), template: "{{ .Path }}".into(), foreground: "p:fg".into(), background: String::new(), style: "plain".into() };
        let info = ShellInfo { hook: Some(Ok(Status::Disconnected)), segments: Some(Ok(vec![seg(0, 0, false, "path"), seg(0, 1, false, "text"), seg(1, 0, true, "time")])), palette: vec![("fg".into(), 0x112233)] };
        let rows = build(Section::Prompt, "", &cfg, &km, &HashSet::new(), &info);
        assert_eq!(rows[1].kind, RowKind::Button(Btn::Profile));
        assert_eq!(rows[1].label, "Connect to my profile");
        // Con el tema, los segmentos no se editan (una nota lo dice).
        assert!(!rows.iter().any(|r| matches!(r.kind, RowKind::Seg { .. })));
        assert!(rows.iter().any(|r| r.kind == RowKind::Note && r.label == "Segments"));
        cfg.prompt.engine = crate::config::sections::shell::Engine::Custom;
        cfg.prompt_show.time = false;
        let open: HashSet<String> = ["seg:0.0+".to_string()].into();
        let rows = build(Section::Prompt, "", &cfg, &km, &open, &info);
        let segs: Vec<&Row> = rows.iter().filter(|r| matches!(r.kind, RowKind::Seg { .. })).collect();
        assert_eq!(segs.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["Folder", "Text", "Time"]);
        assert!(segs[2].help.starts_with("hidden"));
        let at = rows.iter().position(|r| r.id() == "seg:0.0+").unwrap();
        assert_eq!(rows[at + 1].label, "Shown");
        assert!(matches!(&rows[at + 1].kind, RowKind::Edit { target: Target::Setting(s), .. } if s.key == "prompt.show.path"));
        assert_eq!(rows[at + 2].kind, RowKind::SegField { block: 0, index: 0, field: SegField::Template });
        assert!(rows.iter().any(|r| r.kind == RowKind::Button(Btn::AddSegment(1))));
        assert_eq!(info.color("p:fg"), Some(0x112233));
        assert_eq!(info.color("#010203"), Some(0x010203));
        assert_eq!(info.color("transparent"), None);
        // Conectado: el boton desconecta; y se encuentra buscando.
        let info = ShellInfo { hook: Some(Ok(Status::Connected)), ..Default::default() };
        let rows = build(Section::Prompt, "connect profile", &cfg, &km, &HashSet::new(), &info);
        assert!(rows.iter().any(|r| r.kind == RowKind::Button(Btn::Profile) && r.label == "Disconnect from my profile"), "{rows:?}");
    }

    /// Cada opcion del registro (las de todos los paquetes) tiene su fila en su seccion, y esa
    /// seccion esta en el riel.
    #[test]
    fn every_setting_has_a_row() {
        let cfg = Config::default();
        let km = keys::Keymap::new(&cfg);
        let visible = visible_sections();
        let mut n = 0;
        for s in sections::all() {
            assert!(visible.contains(&s.section), "{} sin seccion en el riel", s.key);
            // `cover.render_by_design` lo escribe la fila Render; `[cover] overlay` en auto no tiene
            // fila (`hidden`, la prueba `overlay_row_only_when_set` de settings).
            if matches!(s.key, "keys" | "profile" | "cover.render_by_design") || hidden(s, &cfg) {
                continue;
            }
            let rows = build(s.section, "", &cfg, &km, &HashSet::new(), &ShellInfo::default());
            let found = rows.iter().any(|r| match &r.kind {
                RowKind::Edit { target, .. } | RowKind::Add(target) => std::ptr::eq(target.setting(), s),
                _ => false,
            });
            assert!(found, "{} no tiene fila en {:?}", s.key, s.section);
            n += 1;
        }
        assert!(n > 100, "{n}");
    }
}
