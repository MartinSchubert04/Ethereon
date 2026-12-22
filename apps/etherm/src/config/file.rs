//! `etherm.toml`: leerlo (con linea y columna de cada problema), escribirlo sin tocar mas que la
//! clave que cambia (los comentarios, el orden y las claves desconocidas quedan) y la referencia
//! comentada de `etherm --print-config`.
//!
//! - Leer usa el parser de `toml` con posiciones (rapido: sin `toml_edit` al arrancar). Cada clave
//!   se busca en el registro y se guarda con su `set`; una que no esta es un aviso, un valor que no
//!   sirve (o un error de sintaxis) es un error: quien carga se queda con la config anterior.
//! - Escribir (`Doc`) usa `toml_edit`: solo se guarda lo que difiere del valor por defecto
//!   (`set` con el valor por defecto borra la clave) y se escribe en un temporal al lado y despues
//!   se reemplaza (atomico: la recarga nunca lee medio archivo).
//! - Nombres viejos (`OLD_NAMES`): `[splash]` es el nombre de antes de `[cover]`. Se lee igual que
//!   `[cover]` (si estan las dos, `[cover]` gana clave por clave) y al guardar se reescribe como
//!   `[cover]` (`Doc` lo cambia al abrir, con sus comentarios).

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use toml::de::{DeTable, DeValue};

use super::schema::{Kind, Setting, Value};
use super::{sections, Config};

pub const FILE: &str = "etherm.toml";

/// Un problema del archivo, con su lugar (1 = primera linea / columna).
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub line: usize,
    pub col: usize,
    pub message: String,
    /// Error (el archivo no se usa) o aviso (se usa igual).
    pub error: bool,
    /// De que archivo (`etherm.toml` o `etherm.json`).
    pub file: &'static str,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "{}: {}", self.file, self.message)
        } else {
            write!(f, "{}:{}:{}: {}", self.file, self.line, self.col, self.message)
        }
    }
}

/// Tablas y claves que cambiaron de nombre: (viejo, nuevo). Las viejas se siguen leyendo como las
/// nuevas (en `etherm.toml`, `etherm.json`, los perfiles y lo que se pega) y `Doc` las reescribe.
pub const OLD_NAMES: &[(&str, &str)] = &[("splash", "cover"), ("startup.splash", "startup.cover")];

/// La clave con su nombre de hoy (`splash.media.width` -> `cover.media.width`).
pub fn canonical(key: &str) -> Cow<'_, str> {
    for (old, new) in OLD_NAMES {
        if let Some(rest) = key.strip_prefix(old) {
            if rest.is_empty() || rest.starts_with('.') {
                return Cow::Owned(format!("{new}{rest}"));
            }
        }
    }
    Cow::Borrowed(key)
}

/// La clave usa un nombre viejo: al leer va antes, asi la nueva gana si estan las dos.
pub(crate) fn is_old(key: &str) -> bool {
    matches!(canonical(key), Cow::Owned(_))
}

/// Una opcion del registro por su clave (tambien con un nombre viejo, ver `OLD_NAMES`).
pub fn lookup(key: &str) -> Option<&'static Setting> {
    static MAP: OnceLock<HashMap<&'static str, &'static Setting>> = OnceLock::new();
    MAP.get_or_init(|| sections::all().map(|s| (s.key, s)).collect()).get(canonical(key).as_ref()).copied()
}

/// Hay alguna opcion debajo de esta tabla.
pub(crate) fn is_table(prefix: &str) -> bool {
    let prefix = canonical(prefix);
    let prefix = prefix.as_ref();
    sections::all().any(|s| s.key.len() > prefix.len() && s.key.starts_with(prefix) && s.key.as_bytes()[prefix.len()] == b'.')
}

fn line_col(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map(|l| l.chars().count()).unwrap_or(0) + 1;
    (line, col)
}

fn convert(v: &DeValue) -> Result<Value, String> {
    Ok(match v {
        DeValue::String(s) => Value::Str(s.to_string()),
        DeValue::Integer(i) => Value::Int(i64::from_str_radix(i.as_str(), i.radix()).map_err(|_| format!("{} is out of range", i.as_str()))?),
        DeValue::Float(f) => Value::Float(f.as_str().parse().map_err(|_| format!("bad number {}", f.as_str()))?),
        DeValue::Boolean(b) => Value::Bool(*b),
        DeValue::Datetime(_) => return Err("dates are not used here".into()),
        DeValue::Array(a) => Value::List(a.iter().map(|v| convert(v.get_ref())).collect::<Result<_, _>>()?),
        DeValue::Table(t) => {
            let mut out: Vec<(String, Value)> = Vec::with_capacity(t.len());
            for (k, v) in t.iter() {
                out.push((k.get_ref().to_string(), convert(v.get_ref())?));
            }
            Value::Table(out)
        }
    })
}

fn walk(table: &DeTable, prefix: &str, text: &str, cfg: &mut Config, issues: &mut Vec<Issue>) {
    // Primero los nombres viejos (`[splash]`): si tambien esta el nuevo, gana el nuevo.
    let full = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
    let (old, new): (Vec<_>, Vec<_>) = table.iter().partition(|(k, _)| is_old(&full(k.get_ref())));
    for (k, v) in old.into_iter().chain(new) {
        let key = full(k.get_ref());
        if let Some(s) = lookup(&key) {
            let r = convert(v.get_ref()).and_then(|val| (s.set)(cfg, &val));
            if let Err(e) = r {
                let (line, col) = line_col(text, v.span().start);
                issues.push(Issue { line, col, message: format!("{key}: {e}"), error: true, file: FILE });
            }
        } else if let (DeValue::Table(t), true) = (v.get_ref(), is_table(&key)) {
            walk(t, &key, text, cfg, issues);
        } else {
            let (line, col) = line_col(text, k.span().start);
            issues.push(Issue { line, col, message: format!("unknown key {key}"), error: false, file: FILE });
        }
    }
}

/// El texto de `etherm.toml` encima de los valores por defecto. Con algun error, quien llama no
/// deberia usar el resultado (ver `Issue::error`).
pub fn parse(text: &str) -> (Config, Vec<Issue>) {
    let mut cfg = Config::default();
    let mut issues = Vec::new();
    match DeTable::parse(text) {
        Ok(t) => walk(t.get_ref(), "", text, &mut cfg, &mut issues),
        Err(e) => {
            let (line, col) = e.span().map(|s| line_col(text, s.start)).unwrap_or((0, 0));
            issues.push(Issue { line, col, message: e.message().trim().to_string(), error: true, file: FILE });
        }
    }
    (cfg, issues)
}

/// La tabla y el nombre de una clave (`highlight.groups.ip` -> `highlight.groups`, `ip`).
fn split(key: &str) -> (&str, &str) {
    key.rsplit_once('.').unwrap_or(("", key))
}

fn wrap(text: &str, out: &mut String) {
    let mut line = String::from("#");
    for word in text.split_whitespace() {
        if line.len() + 1 + word.len() > 100 && line.len() > 1 {
            out.push_str(&line);
            out.push('\n');
            line = String::from("#");
        }
        line.push(' ');
        line.push_str(word);
    }
    out.push_str(&line);
    out.push('\n');
}

/// La referencia comentada: todas las opciones con su ayuda y su valor (`defaults`: el valor por
/// defecto; si no, el de `cfg`). Cargarla da la misma config.
pub fn print_config(cfg: &Config, defaults: bool) -> String {
    let mut out = String::from(
        "# Etherm settings (etherm.toml). Every key is optional: a key that is not written takes its\n\
         # default, and \"auto\" means the preset decides (see [appearance] preset). Edits apply to open\n\
         # windows within a quarter of a second.\n",
    );
    let mut all: Vec<&Setting> = sections::all().collect();
    // Las de la raiz antes de cualquier tabla; despues, por tabla en el orden del registro.
    all.sort_by_key(|s| !split(s.key).0.is_empty());
    let mut order: Vec<&str> = Vec::new();
    for s in &all {
        let t = split(s.key).0;
        if !order.contains(&t) {
            order.push(t);
        }
    }
    for table in order {
        out.push('\n');
        if !table.is_empty() {
            out.push_str(&format!("[{table}]\n"));
        }
        for s in all.iter().filter(|s| split(s.key).0 == table) {
            wrap(&format!("{}: {}", s.label, s.help), &mut out);
            if let Kind::Choice(c) = s.kind {
                let list: Vec<String> = c.iter().map(|(v, l)| format!("{v}: {l}")).collect();
                wrap(&format!("One of: {}.", list.join("; ")), &mut out);
            }
            let v = if defaults { (s.default)() } else { (s.get)(cfg) };
            // Una lista de tablas vacia no se escribe `rule = []`: quien agregue despues un
            // `[[tabla.rule]]` a mano tendria la clave dos veces (TOML no lo deja).
            if matches!(s.kind, Kind::Items(_)) && v == Value::List(Vec::new()) {
                out.push_str(&format!("# Add [[{}]] tables here.\n", s.key));
                continue;
            }
            out.push_str(&format!("{} = {}\n", split(s.key).1, v.to_toml()));
        }
    }
    out
}

/// `etherm.toml` abierto para cambiar claves sueltas.
pub struct Doc {
    path: PathBuf,
    doc: toml_edit::DocumentMut,
}

#[allow(dead_code)]
impl Doc {
    /// Si no existe, uno vacio (se crea al guardar).
    pub fn open(path: &Path) -> Result<Doc, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Doc::from_text(path, &text)
    }

    /// Los nombres viejos (`[splash]`) pasan a los nuevos ya al abrir: lo que se guarde despues
    /// sale con `[cover]`.
    pub fn from_text(path: &Path, text: &str) -> Result<Doc, String> {
        let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|e| format!("{FILE}: {}", e.message()))?;
        for (old, new) in OLD_NAMES {
            rename(doc.as_item_mut(), old, new);
        }
        Ok(Doc { path: path.to_path_buf(), doc })
    }

    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// El valor que tiene escrito la clave, si lo tiene.
    pub fn get(&self, key: &str) -> Option<Value> {
        let mut item = self.doc.as_item();
        for part in key.split('.') {
            item = item.as_table_like()?.get(part)?;
        }
        item_value(item)
    }

    /// Escribe la clave; con el valor por defecto de la opcion, la borra (solo se guardan las
    /// diferencias). Las tablas que faltan se crean al final; un valor que ya estaba conserva sus
    /// comentarios.
    pub fn set(&mut self, key: &str, v: &Value) -> Result<(), String> {
        if lookup(key).is_some_and(|s| (s.default)() == *v) {
            self.remove(key);
            return Ok(());
        }
        let parts: Vec<&str> = key.split('.').collect();
        let (leaf, parents) = parts.split_last().ok_or("empty key")?;
        let mut cur = self.doc.as_item_mut();
        for (i, p) in parents.iter().enumerate() {
            let t = cur.as_table_like_mut().ok_or_else(|| format!("{} is not a table", parents[..i].join(".")))?;
            if t.get(p).is_none() {
                let mut nt = toml_edit::Table::new();
                nt.set_implicit(true);
                t.insert(p, toml_edit::Item::Table(nt));
            }
            cur = t.get_mut(p).unwrap();
        }
        if let Some(t) = cur.as_table_mut() {
            t.set_implicit(false);
        }
        let inline = cur.is_inline_table();
        let t = cur.as_table_like_mut().ok_or_else(|| format!("{} is not a table", parents.join(".")))?;
        let mut item = if inline { toml_edit::Item::Value(v.to_edit()) } else { v.to_item() };
        match t.get_mut(leaf) {
            // En el lugar: la clave conserva su comentario de arriba y el valor el del costado.
            Some(old) => {
                if let (Some(o), Some(new)) = (old.as_value(), item.as_value_mut()) {
                    *new.decor_mut() = o.decor().clone();
                }
                *old = item;
            }
            None => {
                t.insert(leaf, item);
            }
        }
        Ok(())
    }

    /// Borra la clave (vuelve al valor por defecto) y las tablas que quedan vacias sin comentarios.
    pub fn remove(&mut self, key: &str) {
        let parts: Vec<&str> = key.split('.').collect();
        for n in (1..=parts.len()).rev() {
            let (leaf, parents) = parts[..n].split_last().unwrap();
            let mut cur = self.doc.as_item_mut();
            for p in parents {
                match cur.as_table_like_mut().and_then(|t| t.get_mut(p)) {
                    Some(i) => cur = i,
                    None => return,
                }
            }
            let Some(t) = cur.as_table_like_mut() else { return };
            if n == parts.len() {
                t.remove(leaf);
                continue;
            }
            // Una tabla de arriba: solo si quedo vacia y sin comentarios.
            let empty = t.get(leaf).is_some_and(|i| match i {
                toml_edit::Item::Table(tt) => tt.is_empty() && !tt.decor().prefix().and_then(|p| p.as_str()).is_some_and(|p| p.contains('#')),
                _ => false,
            });
            if !empty {
                return;
            }
            t.remove(leaf);
        }
    }

    /// Guarda: a un temporal (uno por proceso: varios pueden guardar a la vez) y despues reemplaza el
    /// archivo, con el contenido ya en el disco por si se corta la luz.
    pub fn save(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = self.path.with_extension(format!("toml.tmp{}", std::process::id()));
        let written = std::fs::File::create(&tmp).and_then(|mut f| {
            std::io::Write::write_all(&mut f, self.doc.to_string().as_bytes())?;
            f.sync_all()
        });
        written.map_err(|e| format!("{}: {e}", tmp.display())).and_then(|()| std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// Escribe en el documento el cambio de una opcion: las tablas (`[keys]`, `[profile.*]`) clave por
/// clave, asi lo demas del archivo (y sus comentarios) queda igual.
pub fn write_value(doc: &mut Doc, key: &str, old: Option<&Value>, new: &Value) -> Result<(), String> {
    let default = lookup(key).map(|s| (s.default)());
    if let (Some(Value::Table(o)), Value::Table(n)) = (old, new) {
        let dotted = o.iter().chain(n.iter()).any(|(k, _)| k.contains('.') || k.contains('"'));
        if !dotted && !n.is_empty() {
            for (k, v) in n {
                let ov = o.iter().find(|(ok, _)| ok == k).map(|(_, v)| v);
                if ov != Some(v) {
                    write_value(doc, &format!("{key}.{k}"), ov, v)?;
                }
            }
            for (k, _) in o {
                if !n.iter().any(|(nk, _)| nk == k) {
                    doc.remove(&format!("{key}.{k}"));
                }
            }
            return Ok(());
        }
    }
    if default.as_ref() == Some(new) {
        doc.remove(key);
        return Ok(());
    }
    doc.set(key, new)
}

/// Lleva `etherm.toml` de `old` (lo que tiene) a `new`: solo las claves que cambian (`write_value`).
pub fn save_changes(path: &Path, old: &Config, new: &Config) -> Result<(), String> {
    let mut doc = Doc::open(path)?;
    for s in sections::all() {
        let (o, n) = ((s.get)(old), (s.get)(new));
        if o != n {
            write_value(&mut doc, s.key, Some(&o), &n)?;
        }
    }
    doc.save()
}

/// Cambia el nombre de una clave (`startup.splash` -> `startup.cover`) en el lugar: conserva su
/// comentario, su posicion y, si es una tabla, las suyas. Si ya esta la nueva, se juntan y en lo que
/// dicen las dos gana la nueva (igual que al leer).
fn rename(root: &mut toml_edit::Item, old: &str, new: &str) {
    let (parents, from) = old.rsplit_once('.').unwrap_or(("", old));
    let to = new.rsplit_once('.').map_or(new, |(_, n)| n);
    let mut cur = root;
    for p in parents.split('.').filter(|p| !p.is_empty()) {
        match cur.as_table_like_mut().and_then(|t| t.get_mut(p)) {
            Some(i) => cur = i,
            None => return,
        }
    }
    let Some(t) = cur.as_table_like_mut() else { return };
    if t.get(from).is_none() {
        return;
    }
    if t.get(to).is_some() {
        if let Some(gone) = t.remove(from) {
            if let Some(have) = t.get_mut(to) {
                merge(have, gone);
            }
        }
        return;
    }
    match cur {
        // Una tabla comun: la clave nueva con la decoracion de la vieja, en el mismo orden.
        toml_edit::Item::Table(t) => {
            let order: Vec<String> = t.iter().map(|(k, _)| if k == from { to.to_string() } else { k.to_string() }).collect();
            let Some((k, item)) = t.remove_entry(from) else { return };
            let mut nk = toml_edit::Key::new(to);
            *nk.leaf_decor_mut() = k.leaf_decor().clone();
            *nk.dotted_decor_mut() = k.dotted_decor().clone();
            t.insert_formatted(&nk, item);
            let at = |k: &toml_edit::Key| order.iter().position(|o| o == k.get()).unwrap_or(usize::MAX);
            t.sort_values_by(|a, _, b, _| at(a).cmp(&at(b)));
        }
        other => {
            if let Some(t) = other.as_table_like_mut() {
                if let Some(item) = t.remove(from) {
                    t.insert(to, item);
                }
            }
        }
    }
}

/// Junta `from` en `into`: lo que `into` no tiene pasa; en lo que tienen los dos gana `into`.
fn merge(into: &mut toml_edit::Item, from: toml_edit::Item) {
    let (Some(dst), Some(src)) = (into.as_table_like_mut(), from.as_table_like()) else { return };
    for (k, v) in src.iter() {
        match dst.get_mut(k) {
            Some(have) => merge(have, v.clone()),
            None => {
                dst.insert(k, v.clone());
            }
        }
    }
}

fn edit_value(v: &toml_edit::Value) -> Option<Value> {
    use toml_edit::Value as V;
    Some(match v {
        V::String(s) => Value::Str(s.value().clone()),
        V::Integer(i) => Value::Int(*i.value()),
        V::Float(f) => Value::Float(*f.value()),
        V::Boolean(b) => Value::Bool(*b.value()),
        V::Datetime(_) => return None,
        V::Array(a) => Value::List(a.iter().filter_map(edit_value).collect()),
        V::InlineTable(t) => Value::Table(t.iter().filter_map(|(k, v)| Some((k.to_string(), edit_value(v)?))).collect()),
    })
}

fn item_value(item: &toml_edit::Item) -> Option<Value> {
    match item {
        toml_edit::Item::None => None,
        toml_edit::Item::Value(v) => edit_value(v),
        toml_edit::Item::Table(t) => Some(Value::Table(t.iter().filter_map(|(k, i)| Some((k.to_string(), item_value(i)?))).collect())),
        toml_edit::Item::ArrayOfTables(a) => Some(Value::List(a.iter().map(|t| Value::Table(t.iter().filter_map(|(k, i)| Some((k.to_string(), item_value(i)?))).collect())).collect())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::{Auto, Field};

    fn errors(issues: &[Issue]) -> Vec<&Issue> {
        issues.iter().filter(|i| i.error).collect()
    }

    /// Cada opcion del registro: etiqueta, ayuda, clave valida, un valor por defecto que se puede
    /// guardar, y `get(set(x)) == x`.
    #[test]
    fn registry_is_sound() {
        let mut keys = std::collections::HashSet::new();
        let cfg = Config::default();
        for s in sections::all() {
            assert!(keys.insert(s.key), "clave repetida {}", s.key);
            assert!(!s.label.is_empty() && !s.help.is_empty(), "{} sin etiqueta o ayuda", s.key);
            assert!(s.key.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')), "clave rara {}", s.key);
            assert!(lookup(s.key).is_some());
            let d = (s.default)();
            assert_eq!((s.get)(&cfg), d, "{}: el default del struct y el del registro difieren", s.key);
            let mut c = Config::default();
            (s.set)(&mut c, &d).unwrap();
            assert_eq!((s.get)(&c), d, "{}", s.key);
            // La forma en el TOML vuelve a dar lo mismo.
            let (c2, issues) = parse(&format!("{} = {}", s.key, d.to_toml()));
            assert!(c2 == Config::default(), "{}", s.key);
            assert!(errors(&issues).is_empty(), "{}: {:?}", s.key, issues);
        }
    }

    #[test]
    fn defaults_file_loads_as_defaults() {
        let text = print_config(&Config::default(), true);
        let (cfg, issues) = parse(&text);
        assert!(issues.is_empty(), "{issues:?}");
        assert!(cfg == Config::default());
        // Y lo que no es default sale y vuelve igual.
        let mut c = Config::default();
        c.font.size = Auto::Set(13.5);
        c.font.fallback = Auto::Set(vec!["Consolas".into()]);
        let (back, issues) = parse(&print_config(&c, false));
        assert!(issues.is_empty(), "{issues:?}");
        assert!(back == c);
    }

    #[test]
    fn empty_table_lists_leave_room() {
        // Despues de la referencia se puede agregar un `[[tabla.clave]]` a mano.
        let text = print_config(&Config::default(), true);
        for s in sections::all().filter(|s| matches!(s.kind, Kind::Items(_))) {
            assert!(!text.contains(&format!("\n{} = []", split(s.key).1)), "{}", s.key);
            let more = format!("{text}\n[[{}]]\n", s.key);
            assert!(more.parse::<toml_edit::DocumentMut>().is_ok(), "{}", s.key);
        }
    }

    #[test]
    fn errors_and_warnings_have_places() {
        let (_, issues) = parse("[font]\nsize = \"big\"\n");
        assert_eq!(issues.len(), 1);
        assert!(issues[0].error && issues[0].line == 2 && issues[0].col == 8, "{:?}", issues[0]);
        assert!(issues[0].to_string().starts_with("etherm.toml:2:8: font.size"), "{}", issues[0]);
        let (cfg, issues) = parse("[font]\nsize = 12\nnope = 1\n[nada]\nx = 1\n");
        assert_eq!(cfg.font.size, Auto::Set(12.0));
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|i| !i.error));
        assert_eq!((issues[0].line, issues[0].col), (3, 1));
        let (_, issues) = parse("[font\nsize = 1");
        assert!(issues.len() == 1 && issues[0].error && issues[0].line == 1, "{issues:?}");
    }

    #[test]
    fn writes_are_surgical() {
        let path = std::env::temp_dir().join(format!("etherm-test-doc-{}.toml", std::process::id()));
        let text = "# mi config\n[font]\n# el tamaño\nsize = 12.0 # grande\n\n[otra]\nx = 1\n";
        let mut d = Doc::from_text(&path, text).unwrap();
        d.set("font.size", &Value::Float(13.0)).unwrap();
        assert_eq!(d.text(), "# mi config\n[font]\n# el tamaño\nsize = 13.0 # grande\n\n[otra]\nx = 1\n");
        d.set("font.family", &Value::Str("Consolas".into())).unwrap();
        assert!(d.text().contains("size = 13.0 # grande\nfamily = \"Consolas\"\n"), "{}", d.text());
        // El valor por defecto borra la clave.
        d.set("font.family", &Auto::<String>::Preset.to_value()).unwrap();
        assert_eq!(d.get("font.family"), None);
        d.set("window.cols", &Value::Int(120)).unwrap();
        assert!(d.text().ends_with("[window]\ncols = 120\n"), "{}", d.text());
        d.remove("window.cols");
        assert!(!d.text().contains("[window]"), "{}", d.text());
        assert!(d.text().contains("[otra]\nx = 1"));
        d.save().unwrap();
        let (cfg, issues) = parse(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(cfg.font.size, Auto::Set(13.0));
        assert_eq!(issues.len(), 1); // otra.x: desconocida, pero queda
        let _ = std::fs::remove_file(&path);
    }

    /// `[splash]` (el nombre de antes) se lee igual que `[cover]`, con sus subtablas, sus listas y
    /// `[startup] splash`; tambien en un perfil.
    #[test]
    fn old_names_read_as_new() {
        use crate::config::sections::{cover, window};
        let old = "[splash]\npreset = \"design\"\ndesign = \"crypt\"\nkeep_on_clear = false\n[splash.media]\nwidth = 30\n[splash.info]\nbox_width = 50\n[[splash.effect]]\nname = \"crt\"\n[[splash.module]]\ntype = \"cpu\"\n[startup]\nsplash = \"off\"\n";
        let new = old.replace("splash", "cover");
        let (a, ia) = parse(old);
        let (b, ib) = parse(&new);
        assert!(ia.is_empty() && ib.is_empty(), "{ia:?} {ib:?}");
        assert!(a == b);
        assert_eq!((a.cover.preset, a.cover.design.as_str(), a.cover.keep_on_clear), (cover::Preset::Design, "crypt", false));
        assert_eq!((a.cover_media.width, a.cover_info.box_width), (Auto::Set(30), Auto::Set(50)));
        assert!(matches!(&a.cover_effects.effect, Value::List(l) if l.len() == 1));
        assert!(matches!(&a.cover_modules.module, Value::List(l) if l.len() == 1));
        assert_eq!(a.startup.cover, window::Cover::Off);
        // Con un error, el lugar y la clave como estan escritos.
        let (_, issues) = parse("[splash]\ngap = \"wide\"\n");
        assert!(issues.len() == 1 && issues[0].error && issues[0].line == 2, "{issues:?}");
        assert!(issues[0].message.starts_with("splash.gap:"), "{issues:?}");
        // En un perfil.
        let (cfg, issues) = parse("[profile.lab.splash]\ndesign = \"eye\"\n");
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(crate::config::effective(&cfg, "lab").cover.design, "eye");
        assert_eq!(canonical("splash.media.width"), "cover.media.width");
        assert_eq!(canonical("startup.splash"), "startup.cover");
        assert_eq!(canonical("splashy"), "splashy");
        assert_eq!(canonical("cover.gap"), "cover.gap");
    }

    /// Con `[splash]` y `[cover]` a la vez, `[cover]` gana clave por clave (en el orden que sea).
    #[test]
    fn cover_wins_over_splash() {
        for text in [
            "[cover]\ngap = 5\n[splash]\ngap = 2\npadding_top = 3\n[startup]\ncover = \"auto\"\nsplash = \"off\"\n",
            "[startup]\nsplash = \"off\"\ncover = \"auto\"\n[splash]\ngap = 2\npadding_top = 3\n[cover]\ngap = 5\n",
        ] {
            let (cfg, issues) = parse(text);
            assert!(issues.is_empty(), "{issues:?}");
            assert_eq!((cfg.cover.gap, cfg.cover.padding_top), (Auto::Set(5), Auto::Set(3)), "{text}");
            assert_eq!(cfg.startup.cover, crate::config::sections::window::Cover::Auto, "{text}");
        }
    }

    /// Guardar un archivo con `[splash]` lo deja con `[cover]`: el mismo lugar, los mismos
    /// comentarios, las subtablas y `[startup] splash` tambien.
    #[test]
    fn saving_renames_splash_to_cover() {
        let path = std::env::temp_dir().join(format!("etherm-test-cover-{}.toml", std::process::id()));
        let text = "# mi config\n[font]\nsize = 12.0\n\n# lo de arriba\n[splash]\n# el diseño\ndesign = \"crypt\" # al lado\ngap = 2\n\n[splash.media]\nwidth = 30\n\n[startup]\n# sin nada\nsplash = \"off\" # nunca\nload_time = true\n\n[otra]\nx = 1\n";
        std::fs::write(&path, text).unwrap();
        let (old, _) = parse(text);
        let mut new = old.clone();
        new.cover.gap = Auto::Set(4);
        save_changes(&path, &old, &new).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            out,
            "# mi config\n[font]\nsize = 12.0\n\n# lo de arriba\n[cover]\n# el diseño\ndesign = \"crypt\" # al lado\ngap = 4\n\n[cover.media]\nwidth = 30\n\n[startup]\n# sin nada\ncover = \"off\" # nunca\nload_time = true\n\n[otra]\nx = 1\n"
        );
        let (back, issues) = parse(&out);
        assert!(back == new && issues.len() == 1, "{issues:?}"); // otra.x
        // Sin cambios tambien (guardar es reescribir con los nombres de hoy).
        std::fs::write(&path, text).unwrap();
        save_changes(&path, &old, &old).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(!out.contains("splash") && parse(&out).0 == old, "{out}");
        let _ = std::fs::remove_file(&path);
    }

    /// Con las dos tablas en el archivo, guardar las junta en `[cover]` (gana lo de `[cover]`, como
    /// al leer) y `[splash]` deja de estar.
    #[test]
    fn saving_merges_splash_into_cover() {
        let path = std::env::temp_dir().join(format!("etherm-test-cover-merge-{}.toml", std::process::id()));
        let text = "[splash]\ngap = 2\npadding_top = 3\n[splash.media]\nwidth = 30\n[cover]\ngap = 5\n[startup]\nsplash = \"off\"\ncover = \"auto\"\n";
        let (old, _) = parse(text);
        let mut d = Doc::from_text(&path, text).unwrap();
        assert!(!d.text().contains("splash"), "{}", d.text());
        assert_eq!(d.get("cover.gap"), Some(Value::Int(5)));
        assert_eq!(d.get("cover.padding_top"), Some(Value::Int(3)));
        assert_eq!(d.get("cover.media.width"), Some(Value::Int(30)));
        assert_eq!(d.get("startup.cover"), Some(Value::Str("auto".into())));
        let (back, issues) = parse(&d.text());
        assert!(issues.is_empty() && back == old, "{issues:?}\n{}", d.text());
        // Una tabla en linea o claves con puntos tambien.
        d = Doc::from_text(&path, "splash = { gap = 2 }\nstartup.splash = \"off\"\n").unwrap();
        assert_eq!((d.get("cover.gap"), d.get("startup.cover")), (Some(Value::Int(2)), Some(Value::Str("off".into()))));
        assert!(!d.text().contains("splash"), "{}", d.text());
    }
}
