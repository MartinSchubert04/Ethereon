//! `etherm.json`: las mismas opciones que `etherm.toml`, en JSON, para editarlas en cualquier editor
//! y copiarlas de una instalacion a otra (JSON y no YAML: pegado en un chat, un mail o un formulario
//! no depende de la sangria, y todo lo lee).
//!
//! - Forma: una tabla por tabla del TOML (`{"font": {"size": 13}, "prompt": {"show": {"git":
//!   false}}}`), solo lo que difiere del valor por defecto, con `"$schema"` apuntando a
//!   `etherm.schema.json` (al lado, generado del registro): un editor que entiende JSON Schema (VS
//!   Code) completa las claves, muestra la ayuda de cada una y marca los valores que no sirven.
//! - `etherm.toml` sigue siendo la config. `etherm.json` es otra forma de verla y existe solo si se
//!   pidio (settings: "Edit as JSON"). Mientras existe, `sync` (al cargar la config) los mantiene
//!   iguales: si dicen distinto, gana el que se edito. El JSON editado se pasa al TOML (solo las
//!   claves que cambian, los comentarios quedan); el TOML editado reescribe el JSON. Un JSON con
//!   errores no se usa ni se pisa: el aviso dice donde.
//! - Cual se edito lo dice `.etherm.sync.json`, lo ultimo en que coincidieron, y no la fecha: volver
//!   a poner un TOML viejo tambien es editarlo. Con los dos cambiados se juntan opcion por opcion, y
//!   una que falta en el JSON queda: puede ser de una version de Etherm mas nueva que la que lo
//!   escribio (varias versiones andan a la vez: las shells siguen despues de actualizar).
//! - Al reescribir el JSON quedan las claves que esta version no conoce, por lo mismo.
//! - Copiar y pegar (settings, la paleta, `--export-config` / `--import-config`): el mismo texto.
//!   Pegar reemplaza todas las opciones (lo que no esta vuelve a su valor por defecto).

use std::path::Path;

use serde_json::{json, Map, Value as J};

use super::file::{is_old, is_table, lookup, Issue};
use super::schema::{Kind, Value};
use super::{sections, Config};

pub const FILE: &str = "etherm.json";
pub const SCHEMA: &str = "etherm.schema.json";
/// Lo ultimo en que coincidieron `etherm.toml` y `etherm.json` (ver arriba).
const SYNCED: &str = ".etherm.sync.json";

fn to_j(v: &Value) -> J {
    match v {
        Value::Bool(b) => J::Bool(*b),
        Value::Int(i) => J::from(*i),
        // 13 y no 13.0 (se lee igual: las opciones con decimales aceptan enteros).
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => J::from(*f as i64),
        Value::Float(f) => serde_json::Number::from_f64(*f).map(J::Number).unwrap_or(J::Null),
        Value::Str(s) => J::String(s.clone()),
        Value::List(l) => J::Array(l.iter().map(to_j).collect()),
        Value::Table(t) => J::Object(t.iter().map(|(k, v)| (k.clone(), to_j(v))).collect()),
    }
}

pub(crate) fn from_j(v: &J) -> Result<Value, String> {
    Ok(match v {
        J::Null => return Err("null is not a value here (leave the key out for the default)".into()),
        J::Bool(b) => Value::Bool(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().ok_or_else(|| format!("{n} is out of range"))?),
        },
        J::String(s) => Value::Str(s.clone()),
        J::Array(a) => Value::List(a.iter().map(from_j).collect::<Result<_, _>>()?),
        J::Object(o) => Value::Table(o.iter().map(|(k, v)| Ok((k.clone(), from_j(v)?))).collect::<Result<_, String>>()?),
    })
}

/// Pone `v` en `obj` en el camino de la clave (`prompt.show.git`), creando las tablas.
fn put(obj: &mut Map<String, J>, key: &str, v: J) {
    let mut cur = obj;
    let parts: Vec<&str> = key.split('.').collect();
    let (leaf, parents) = parts.split_last().unwrap();
    for p in parents {
        let e = cur.entry(p.to_string()).or_insert_with(|| J::Object(Map::new()));
        if !e.is_object() {
            *e = J::Object(Map::new());
        }
        cur = e.as_object_mut().unwrap();
    }
    cur.insert(leaf.to_string(), v);
}

/// La config como JSON: solo lo que difiere del valor por defecto, en el orden del registro.
pub fn to_json(cfg: &Config) -> J {
    let mut o = Map::new();
    o.insert("$schema".into(), J::String(format!("./{SCHEMA}")));
    for s in sections::all() {
        if !s.is_default(cfg) {
            put(&mut o, s.key, to_j(&(s.get)(cfg)));
        }
    }
    J::Object(o)
}

/// El texto (con sangria y salto de linea al final).
pub fn to_text(cfg: &Config) -> String {
    let mut t = serde_json::to_string_pretty(&to_json(cfg)).unwrap_or_default();
    t.push('\n');
    t
}

fn issue(line: usize, col: usize, message: String, error: bool) -> Issue {
    Issue { line, col, message, error, file: FILE }
}

fn walk(o: &Map<String, J>, prefix: &str, cfg: &mut Config, issues: &mut Vec<Issue>) {
    // Primero los nombres viejos (`"splash"`): si tambien esta el nuevo, gana el nuevo.
    let full = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
    let (old, new): (Vec<_>, Vec<_>) = o.iter().partition(|(k, _)| is_old(&full(k)));
    for (k, v) in old.into_iter().chain(new) {
        if prefix.is_empty() && k == "$schema" {
            continue;
        }
        let key = full(k);
        if let Some(s) = lookup(&key) {
            if let Err(e) = from_j(v).and_then(|val| (s.set)(cfg, &val)) {
                issues.push(issue(0, 0, format!("{key}: {e}"), true));
            }
        } else if let (J::Object(t), true) = (v, is_table(&key)) {
            walk(t, &key, cfg, issues);
        } else {
            issues.push(issue(0, 0, format!("unknown key {key}"), false));
        }
    }
}

/// El texto de un `etherm.json` (o lo que se pego) sobre los valores por defecto. Con algun error
/// no hay que usarlo (ver `Issue::error`).
pub fn parse(text: &str) -> (Config, Vec<Issue>) {
    let mut cfg = Config::default();
    let mut issues = Vec::new();
    match serde_json::from_str::<J>(text.trim_start_matches('\u{feff}')) {
        Ok(J::Object(o)) => walk(&o, "", &mut cfg, &mut issues),
        Ok(_) => issues.push(issue(0, 0, "expected an object: { \"font\": { \"size\": 13 } }".into(), true)),
        Err(e) => issues.push(issue(e.line(), e.column(), e.to_string().split(" at line ").next().unwrap_or("").to_string(), true)),
    }
    (cfg, issues)
}

/// El esquema de una opcion (lo que acepta, su ayuda y su valor por defecto).
fn setting_schema(s: &super::Setting) -> J {
    let auto = s.has_auto();
    let mut base = match s.kind {
        Kind::Bool => json!({ "type": "boolean" }),
        Kind::Int { min, max, .. } => json!({ "type": "integer", "minimum": min, "maximum": max }),
        Kind::Float { min, max, .. } => json!({ "type": "number", "minimum": min, "maximum": max }),
        Kind::Choice(c) => {
            let mut values: Vec<J> = c.iter().map(|(v, _)| J::String(v.to_string())).collect();
            let mut labels: Vec<J> = c.iter().map(|(_, l)| J::String(l.to_string())).collect();
            if auto && !c.iter().any(|(v, _)| *v == "auto") {
                values.insert(0, J::String("auto".into()));
                labels.insert(0, J::String("Auto".into()));
            }
            json!({ "enum": values, "enumDescriptions": labels })
        }
        Kind::FontList | Kind::Features => json!({ "type": "array", "items": { "type": "string" } }),
        Kind::List | Kind::Items(_) => json!({ "type": "array", "items": { "type": "object" } }),
        Kind::Map => json!({ "type": "object" }),
        Kind::Color | Kind::Font | Kind::Scheme | Kind::Text | Kind::Regex | Kind::Path | Kind::Combo => json!({ "type": "string" }),
    };
    if auto && !matches!(s.kind, Kind::Choice(_)) {
        base = json!({ "anyOf": [base, { "const": "auto" }] });
    }
    if let Some(o) = base.as_object_mut() {
        o.insert("description".into(), J::String(format!("{}. {}", s.label, s.help)));
        o.insert("default".into(), to_j(&(s.default)()));
    }
    base
}

/// `etherm.schema.json`: todas las opciones del registro como JSON Schema.
pub fn schema() -> J {
    let mut props = Map::new();
    props.insert("$schema".into(), json!({ "type": "string" }));
    for s in sections::all() {
        let parts: Vec<&str> = s.key.split('.').collect();
        let (leaf, parents) = parts.split_last().unwrap();
        let mut cur = &mut props;
        for p in parents {
            let t = cur.entry(p.to_string()).or_insert_with(|| json!({ "type": "object", "properties": {} }));
            cur = t.get_mut("properties").and_then(J::as_object_mut).unwrap();
        }
        cur.insert(leaf.to_string(), setting_schema(s));
    }
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "Etherm settings",
        "description": "The same settings as etherm.toml. Only what differs from the default is needed.",
        "type": "object",
        "properties": props,
    })
}

/// Las claves de `o` que esta version no conoce, en `out` con su camino.
fn unknown(o: &Map<String, J>, prefix: &str, out: &mut Vec<(Vec<String>, J)>, path: &mut Vec<String>) {
    for (k, v) in o {
        if prefix.is_empty() && k == "$schema" {
            continue;
        }
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        path.push(k.clone());
        if lookup(&key).is_none() {
            match v {
                J::Object(t) if is_table(&key) => unknown(t, &key, out, path),
                _ => out.push((path.clone(), v.clone())),
            }
        }
        path.pop();
    }
}

/// El texto de `cfg` con lo que `old` (el JSON que habia) tiene y esta version no conoce.
fn text_keeping(cfg: &Config, old: Option<&str>) -> String {
    let mut extra = Vec::new();
    if let Some(J::Object(o)) = old.and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()) {
        unknown(&o, "", &mut extra, &mut Vec::new());
    }
    if extra.is_empty() {
        return to_text(cfg);
    }
    let mut j = to_json(cfg);
    for (path, v) in extra {
        let (leaf, parents) = path.split_last().unwrap();
        let mut cur = &mut j;
        for p in parents {
            cur = &mut cur[p.as_str()]; // crea la tabla si falta
        }
        cur[leaf.as_str()] = v;
    }
    let mut t = serde_json::to_string_pretty(&j).unwrap_or_default();
    t.push('\n');
    t
}

/// Lo ultimo en que coincidieron los dos archivos, si se sabe.
fn synced(dir: &Path) -> Option<Config> {
    let (cfg, issues) = parse(&std::fs::read_to_string(dir.join(SYNCED)).ok()?);
    (!issues.iter().any(|i| i.error)).then_some(cfg)
}

/// Los dos archivos dicen `cfg`. Solo escribe si no era eso lo que se sabia.
fn agree(dir: &Path, cfg: &Config) {
    if synced(dir).as_ref() != Some(cfg) {
        let _ = crate::shell::prompt::write_if_changed(&dir.join(SYNCED), &to_text(cfg));
    }
}

/// `etherm.json` tiene algo que todavia no paso al TOML: un cambio que nadie leyo, o uno con errores
/// (a medio escribir). Eso no se pisa.
fn pending(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join(FILE)) else { return false };
    let (cfg, issues) = parse(&text);
    issues.iter().any(|i| i.error) || synced(dir).is_some_and(|s| s != cfg)
}

/// Escribe `etherm.json` (y su esquema) con `cfg`, si cambio.
pub fn write(dir: &Path, cfg: &Config) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let sp = dir.join(SCHEMA);
    let mut st = serde_json::to_string_pretty(&schema()).unwrap_or_default();
    st.push('\n');
    crate::shell::prompt::write_if_changed(&sp, &st).map_err(|e| io(&sp, e))?;
    let p = dir.join(FILE);
    let old = std::fs::read_to_string(&p).ok();
    crate::shell::prompt::write_if_changed(&p, &text_keeping(cfg, old.as_deref())).map_err(|e| io(&p, e))?;
    agree(dir, cfg);
    Ok(())
}

/// Para "Edit as JSON": el archivo con `cfg`, salvo que ya haya uno a medio editar.
pub fn write_to_edit(dir: &Path, cfg: &Config) -> Result<(), String> {
    if pending(dir) {
        return Ok(());
    }
    write(dir, cfg)
}

/// Si hay `etherm.json`, lo deja al dia con `cfg` (la config que se acaba de guardar en el TOML).
/// false: tiene cambios sin leer o errores, y queda como esta (lo resuelve `sync`).
pub fn refresh(dir: &Path, cfg: &Config) -> bool {
    if !dir.join(FILE).is_file() {
        return true;
    }
    !pending(dir) && write(dir, cfg).is_ok()
}

/// Los dos cambiaron desde `base`: de cada opcion, el cambio que haya. Si la cambiaron los dos, la
/// del JSON solo si es el mas nuevo; una que falta en el JSON queda como en el TOML.
fn merge(base: &Config, toml: &Config, json: &Config, json_newer: bool) -> Config {
    let mut out = toml.clone();
    for s in sections::all() {
        let (b, t, j) = ((s.get)(base), (s.get)(toml), (s.get)(json));
        if j != b && !s.is_default(json) && (t == b || json_newer) {
            let _ = (s.set)(&mut out, &j);
        }
    }
    out
}

/// Lo que dejo `sync`.
pub struct Synced {
    /// La config que vale: la del TOML, o la del JSON si era el ultimo y se paso al TOML.
    pub cfg: Config,
    pub issues: Vec<Issue>,
}

/// Con `etherm.json` al lado de `etherm.toml`, los deja iguales (ver el comentario del archivo).
/// `toml_cfg`: lo que dice el TOML (sin errores). `None` si no hay JSON.
pub fn sync(dir: &Path, toml_cfg: &Config) -> Option<Synced> {
    let jp = dir.join(FILE);
    let text = std::fs::read_to_string(&jp).ok()?;
    let (json_cfg, issues) = parse(&text);
    if issues.iter().any(|i| i.error) {
        return Some(Synced { cfg: toml_cfg.clone(), issues });
    }
    if json_cfg == *toml_cfg {
        agree(dir, &json_cfg);
        return Some(Synced { cfg: json_cfg, issues });
    }
    let tp = dir.join(super::file::FILE);
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let json_newer = match (modified(&jp), modified(&tp)) {
        (Some(j), Some(t)) => j > t,
        (Some(_), None) => true,
        _ => false,
    };
    let mut issues = issues;
    let cfg = match synced(dir) {
        // Sin TOML (se borro) y con JSON: se vuelve a armar del JSON.
        _ if !tp.exists() => json_cfg.clone(),
        Some(base) if base == json_cfg => toml_cfg.clone(),
        Some(base) if base == *toml_cfg => json_cfg.clone(),
        Some(base) => merge(&base, toml_cfg, &json_cfg, json_newer),
        // La primera vez (un JSON de una version de antes): el que se guardo ultimo.
        None if json_newer => json_cfg.clone(),
        None => toml_cfg.clone(),
    };
    if cfg != *toml_cfg {
        if let Err(e) = super::file::save_changes(&tp, toml_cfg, &cfg) {
            issues.push(issue(0, 0, format!("could not write {}: {e}", super::file::FILE), true));
            return Some(Synced { cfg: toml_cfg.clone(), issues });
        }
    }
    if cfg == json_cfg {
        agree(dir, &cfg);
    } else if let Err(e) = write(dir, &cfg) {
        issues.push(issue(0, 0, e, false));
    }
    Some(Synced { cfg, issues })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Auto;

    fn sample() -> Config {
        let (cfg, issues) = super::super::file::parse(
            "[font]\nsize = 13.5\nfallback = [\"Consolas\"]\n[startup]\ncover = \"off\"\n[prompt]\nengine = \"off\"\n[prompt.show]\ngit = false\n[keys]\n\"ctrl+shift+t\" = \"new_tab\"\n\"shift+enter\" = { send = \"\\u001b\\r\" }\n[profile.lab]\ncommand = \"ssh lab\"\n[profile.lab.font]\nsize = 14\n[[highlight.rule]]\nregex = 'ERR'\nfg = \"ansi:1\"\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        cfg
    }

    /// De la config al JSON y de vuelta da lo mismo; sin cambios, solo `$schema`.
    #[test]
    fn round_trip() {
        let cfg = sample();
        let text = to_text(&cfg);
        let (back, issues) = parse(&text);
        assert!(issues.is_empty(), "{issues:?}");
        assert!(back == cfg, "{text}");
        let j: J = serde_json::from_str(&text).unwrap();
        assert_eq!(j["font"]["size"], json!(13.5));
        assert_eq!(j["prompt"]["show"]["git"], json!(false));
        assert_eq!(j["profile"]["lab"]["font"]["size"], json!(14));
        assert!(text.contains("\"size\": 14\n"), "{text}");
        assert_eq!(to_text(&Config::default()), "{\n  \"$schema\": \"./etherm.schema.json\"\n}\n");
        // Lo mismo da el TOML que escribe la referencia.
        let (from_toml, _) = super::super::file::parse(&super::super::file::print_config(&cfg, false));
        assert!(from_toml == back);
    }

    #[test]
    fn errors_say_where() {
        let (_, i) = parse("{\n  \"font\": { \"size\": \"big\" }\n}");
        assert!(i.len() == 1 && i[0].error && i[0].to_string().starts_with("etherm.json: font.size"), "{i:?}");
        let (_, i) = parse("{\n  \"font\": { \"size\": 12, }\n}");
        assert!(i.len() == 1 && i[0].error && i[0].line == 2, "{i:?}");
        assert!(i[0].to_string().starts_with("etherm.json:2:"), "{}", i[0]);
        let (c, i) = parse("{\"font\": {\"size\": 12, \"nope\": 1}, \"nada\": 2}");
        assert_eq!(c.font.size, Auto::Set(12.0));
        assert!(i.len() == 2 && i.iter().all(|x| !x.error), "{i:?}");
        let (_, i) = parse("[1, 2]");
        assert!(i[0].error);
        let (_, i) = parse("{\"window\": {\"cols\": null}}");
        assert!(i[0].error && i[0].message.contains("null"), "{i:?}");
    }

    /// El esquema tiene cada opcion en su lugar, con `auto` donde va, y la forma que sale la valida
    /// (las claves y los tipos de los ejemplos).
    #[test]
    fn schema_covers_the_registry() {
        let s = schema();
        for set in sections::all() {
            let mut cur = &s["properties"];
            let parts: Vec<&str> = set.key.split('.').collect();
            for (i, p) in parts.iter().enumerate() {
                cur = &cur[p];
                if i + 1 < parts.len() {
                    cur = &cur["properties"];
                }
            }
            assert!(cur.get("description").is_some() && cur.get("default").is_some(), "{}", set.key);
        }
        assert_eq!(s["properties"]["font"]["properties"]["size"]["anyOf"][1], json!({ "const": "auto" }));
        assert_eq!(s["properties"]["startup"]["properties"]["cover"]["enum"], json!(["auto", "off"]));
        assert_eq!(s["properties"]["prompt"]["properties"]["engine"]["enum"], json!(["athanor", "custom", "file", "off"]));
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-test-json-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// El que se guardo ultimo gana: un JSON nuevo pasa al TOML (sin tocar sus comentarios), un TOML
    /// nuevo reescribe el JSON, y un JSON con errores no cambia nada.
    #[test]
    fn newest_wins() {
        let d = dir("sync");
        let env = crate::config::presets::Env { config: Some(d.clone()), ..Default::default() };
        let tp = d.join(super::super::file::FILE);
        std::fs::write(&tp, "# mio\n[font]\nsize = 12\n").unwrap();
        let toml_cfg = crate::config::load_with(&env, None).cfg;
        assert!(sync(&d, &toml_cfg).is_none());
        write(&d, &toml_cfg).unwrap();
        assert!(d.join(SCHEMA).is_file());
        // El JSON pegado de otra instalacion (mas nuevo).
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join(FILE), "{ \"font\": { \"size\": 15 }, \"startup\": { \"load_time\": true } }").unwrap();
        let l = crate::config::load_with(&env, None);
        assert!(l.issues.is_empty(), "{:?}", l.issues);
        assert_eq!((l.cfg.font.size, l.cfg.startup.load_time), (Auto::Set(15.0), true));
        let t = std::fs::read_to_string(&tp).unwrap();
        assert!(t.starts_with("# mio\n[font]\nsize = 15") && t.contains("load_time = true"), "{t}");
        // Estable: otra carga no escribe nada.
        let before = std::fs::metadata(&tp).unwrap().modified().unwrap();
        let l2 = crate::config::load_with(&env, None);
        assert!(l2.cfg == l.cfg && std::fs::metadata(&tp).unwrap().modified().unwrap() == before);
        // El TOML editado despues reescribe el JSON.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&tp, "[font]\nsize = 11\n").unwrap();
        let l3 = crate::config::load_with(&env, None);
        assert_eq!(l3.cfg.font.size, Auto::Set(11.0));
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains("\"size\": 11"));
        // Un JSON roto: queda el TOML y el aviso lo dice.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join(FILE), "{ \"font\": { \"size\": } }").unwrap();
        let l4 = crate::config::load_with(&env, None);
        assert_eq!(l4.cfg.font.size, Auto::Set(11.0));
        assert!(l4.message().unwrap().starts_with("etherm.json:1:"), "{:?}", l4.message());
        assert_eq!(std::fs::read_to_string(&tp).unwrap(), "[font]\nsize = 11\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Una carpeta con los dos archivos ya iguales (`toml` y su JSON), y como cargarla.
    fn both(name: &str, toml: &str) -> (std::path::PathBuf, impl Fn() -> crate::config::Loaded) {
        let d = dir(name);
        std::fs::write(d.join(super::super::file::FILE), toml).unwrap();
        let env = crate::config::presets::Env { config: Some(d.clone()), ..Default::default() };
        let load = move || crate::config::load_with(&env, None);
        write(&d, &load().cfg).unwrap();
        load();
        (d, load)
    }

    fn read(d: &Path, f: &str) -> String {
        std::fs::read_to_string(d.join(f)).unwrap()
    }

    const TOML: &str = super::super::file::FILE;

    /// Un Etherm de antes (una shell que siguio andando despues de actualizar) guarda una opcion y
    /// reescribe el JSON sin las que no conoce: en el TOML quedan todas.
    #[test]
    fn an_older_etherm_does_not_delete_newer_settings() {
        let (d, load) = both("older", "# mio\n[font]\nsize = 12\n[startup]\nload_time = true # nueva\n");
        std::fs::write(d.join(TOML), "# mio\n[font]\nsize = 14\n[startup]\nload_time = true # nueva\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join(FILE), "{ \"font\": { \"size\": 14 } }").unwrap();
        let l = load();
        assert_eq!((l.cfg.font.size, l.cfg.startup.load_time), (Auto::Set(14.0), true));
        assert!(read(&d, TOML).contains("load_time = true # nueva"));
        assert!(read(&d, FILE).contains("load_time"), "el JSON vuelve a tenerla");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Y esta version no borra del JSON las que no conoce ella.
    #[test]
    fn unknown_keys_survive_a_rewrite() {
        let (d, load) = both("unknown", "[font]\nsize = 12\n");
        std::fs::write(d.join(FILE), "{ \"font\": { \"size\": 12, \"glow\": 3 }, \"future\": { \"a\": [1] }, \"window\": { \"cape\": true } }").unwrap();
        std::fs::write(d.join(TOML), "[font]\nsize = 15\n").unwrap();
        assert_eq!(load().cfg.font.size, Auto::Set(15.0));
        let j: J = serde_json::from_str(&read(&d, FILE)).unwrap();
        assert_eq!((&j["font"]["size"], &j["font"]["glow"], &j["future"]["a"][0], &j["window"]["cape"]), (&json!(15), &json!(3), &json!(1), &json!(true)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Gana el que se edito, no el de fecha mas nueva: un TOML viejo que se vuelve a poner vale.
    #[test]
    fn an_older_toml_put_back_wins() {
        let (d, load) = both("restore", "[font]\nsize = 12\n");
        let tp = d.join(TOML);
        std::fs::write(&tp, "[font]\nsize = 9\n").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(&tp).unwrap().set_modified(old).unwrap();
        assert_eq!(load().cfg.font.size, Auto::Set(9.0));
        assert_eq!(read(&d, TOML), "[font]\nsize = 9\n");
        assert!(read(&d, FILE).contains("\"size\": 9"));
        // Sacar una opcion del JSON la vuelve a su valor por defecto, como siempre.
        std::fs::write(d.join(FILE), "{}").unwrap();
        assert!(load().cfg == Config::default());
        assert!(!read(&d, TOML).contains("size"));
        // Y con el TOML borrado se arma del JSON.
        std::fs::write(d.join(FILE), "{ \"font\": { \"size\": 11 } }").unwrap();
        load();
        std::fs::remove_file(&tp).unwrap();
        assert_eq!(load().cfg.font.size, Auto::Set(11.0));
        assert!(read(&d, TOML).contains("size = 11"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Cambiar algo en settings con el JSON a medio editar no lo pisa; al corregirlo se juntan los
    /// dos cambios.
    #[test]
    fn a_half_edited_json_is_not_overwritten() {
        let (d, load) = both("half", "[font]\nsize = 12\n");
        let half = "{ \"font\": { \"size\": 12 }, \"startup\": { \"load_time\": } }";
        std::fs::write(d.join(FILE), half).unwrap();
        // Lo que hace settings al guardar.
        let was = load().cfg;
        let mut cfg = was.clone();
        cfg.font.size = Auto::Set(16.0);
        super::super::file::save_changes(&d.join(TOML), &was, &cfg).unwrap();
        assert!(!refresh(&d, &cfg));
        write_to_edit(&d, &cfg).unwrap();
        assert_eq!(read(&d, FILE), half);
        assert_eq!(load().cfg.font.size, Auto::Set(16.0));
        std::fs::write(d.join(FILE), half.replace("\"load_time\": }", "\"load_time\": true }")).unwrap();
        let l = load();
        assert_eq!((l.cfg.font.size, l.cfg.startup.load_time), (Auto::Set(16.0), true));
        assert!(refresh(&d, &l.cfg));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `"splash"` (el nombre de antes) se lee igual que `"cover"`; con los dos gana `"cover"`, y al
    /// escribir sale `"cover"`.
    #[test]
    fn old_names_in_json() {
        let (a, ia) = parse(r#"{"splash": {"design": "crypt", "gap": 2, "media": {"width": 30}}, "startup": {"splash": "off"}}"#);
        let (b, ib) = parse(r#"{"cover": {"design": "crypt", "gap": 2, "media": {"width": 30}}, "startup": {"cover": "off"}}"#);
        assert!(ia.is_empty() && ib.is_empty(), "{ia:?} {ib:?}");
        assert!(a == b && a.cover.design == "crypt");
        let (c, _) = parse(r#"{"cover": {"gap": 5}, "splash": {"gap": 2, "padding_top": 3}}"#);
        assert_eq!((c.cover.gap, c.cover.padding_top), (Auto::Set(5), Auto::Set(3)));
        let t = to_text(&a);
        assert!(t.contains("\"cover\"") && !t.contains("splash"), "{t}");
    }
}
