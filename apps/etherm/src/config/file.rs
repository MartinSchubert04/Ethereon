//! `etherm.toml`: leerlo (con linea y columna de cada problema), escribirlo sin tocar mas que la
//! clave que cambia (los comentarios, el orden y las claves desconocidas quedan) y la referencia
//! comentada de `etherm --print-config`.
//!
//! - Leer usa el parser de `toml` con posiciones (rapido: sin `toml_edit` al arrancar). Cada clave
//!   se busca en el registro y se guarda con su `set`; una que no esta es un aviso, un valor que no
//!   sirve (o un error de sintaxis) es un error: quien carga se queda con la config anterior.
//! - Escribir (`Doc`) usa `toml_edit`: solo se guarda lo que difiere del valor por defecto
//!   (`set` con el valor por defecto borra la clave) y se escribe en `etherm.toml.tmp` y despues
//!   se reemplaza (atomico: la recarga nunca lee medio archivo).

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

/// Una opcion del registro por su clave.
pub fn lookup(key: &str) -> Option<&'static Setting> {
    static MAP: OnceLock<HashMap<&'static str, &'static Setting>> = OnceLock::new();
    MAP.get_or_init(|| sections::all().map(|s| (s.key, s)).collect()).get(key).copied()
}

/// Hay alguna opcion debajo de esta tabla.
pub(crate) fn is_table(prefix: &str) -> bool {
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
    for (k, v) in table.iter() {
        let key = if prefix.is_empty() { k.get_ref().to_string() } else { format!("{prefix}.{}", k.get_ref()) };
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

    pub fn from_text(path: &Path, text: &str) -> Result<Doc, String> {
        let doc = text.parse::<toml_edit::DocumentMut>().map_err(|e| format!("{FILE}: {}", e.message()))?;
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

    /// Guarda: a `etherm.toml.tmp` y despues reemplaza el archivo.
    pub fn save(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = self.path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.doc.to_string()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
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
}
