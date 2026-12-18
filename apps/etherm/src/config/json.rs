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
//!   iguales: si dicen distinto, gana el que se guardo ultimo. El JSON nuevo se pasa al TOML (solo
//!   las claves que cambian, los comentarios quedan); el TOML nuevo reescribe el JSON. Un JSON con
//!   errores no se usa: el aviso dice donde.
//! - Copiar y pegar (settings, la paleta, `--export-config` / `--import-config`): el mismo texto.
//!   Pegar reemplaza todas las opciones (lo que no esta vuelve a su valor por defecto).

use std::path::Path;

use serde_json::{json, Map, Value as J};

use super::file::{is_old, is_table, lookup, Issue};
use super::schema::{Kind, Value};
use super::{sections, Config};

pub const FILE: &str = "etherm.json";
pub const SCHEMA: &str = "etherm.schema.json";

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

/// Escribe `etherm.json` (y su esquema) con `cfg`, si cambio.
pub fn write(dir: &Path, cfg: &Config) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let sp = dir.join(SCHEMA);
    let mut st = serde_json::to_string_pretty(&schema()).unwrap_or_default();
    st.push('\n');
    crate::shell::prompt::write_if_changed(&sp, &st).map_err(|e| io(&sp, e))?;
    let p = dir.join(FILE);
    crate::shell::prompt::write_if_changed(&p, &to_text(cfg)).map(|_| ()).map_err(|e| io(&p, e))
}

/// Si hay `etherm.json`, lo deja al dia con `cfg` (la config que se acaba de guardar en el TOML).
pub fn refresh(dir: &Path, cfg: &Config) {
    if dir.join(FILE).is_file() {
        let _ = write(dir, cfg);
    }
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
    if json_newer {
        if let Err(e) = super::file::save_changes(&tp, toml_cfg, &json_cfg) {
            issues.push(issue(0, 0, format!("could not write {}: {e}", super::file::FILE), true));
            return Some(Synced { cfg: toml_cfg.clone(), issues });
        }
        Some(Synced { cfg: json_cfg, issues })
    } else {
        if let Err(e) = write(dir, toml_cfg) {
            issues.push(issue(0, 0, e, false));
        }
        Some(Synced { cfg: toml_cfg.clone(), issues })
    }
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
