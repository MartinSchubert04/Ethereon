//! Los covers online: lo que se mandan Etherm y el servicio, y las reglas de cada campo.
//!
//! El servicio dice quien esta conectado y nada mas: no sabe de covers. Como se ve cada uno (sentado a
//! una fogata, en una nave) lo decide el cover que cada Etherm tenga puesto.
//!
//! Un mensaje es un JSON en un frame de texto. Todo lo que viaja de una persona es su apodo, su
//! aspecto, uno de tres estados y el codigo del grupo; un campo que no se conoce es un error,
//! asi nada mas se cuela por accidente. Los dos lados revisan lo que reciben: un servicio ajeno no
//! puede poner en una terminal nada que no sea esto.
//!
//! - De la persona: `Hello` una vez y despues `Change` cuando cambia de estado.
//! - Del servicio: `People` (la lista entera, cada vez que cambia) o `No` y corta.

pub use tungstenite;

pub mod room;
pub mod serve;

use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const PORT: u16 = 7740;
pub const PATH: &str = "/online";
/// Los que entran a la vez.
pub const SLOTS: usize = 24;
/// Letras del apodo y del codigo.
pub const NAME: usize = 16;
pub const CODE: usize = 64;
/// Lo mas largo que puede ser un mensaje de una persona, y uno del servicio.
pub const MAX_UP: usize = 512;
pub const MAX_DOWN: usize = 8 * 1024;
/// Cuantos aspectos hay para elegir (de 0 a `LOOKS - 1`): que figura es cada uno lo decide el cover.
pub const LOOKS: u8 = 6;

/// En que anda cada uno: es todo lo que se cuenta de lo que hace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Mood {
    #[default]
    Present = 0,
    Busy = 1,
    Away = 2,
}

/// Alguien conectado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub slot: u8,
    pub look: u8,
    pub mood: Mood,
    pub name: String,
}

/// Por que no se puede entrar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum No {
    /// El codigo no es ese (o falta).
    Code,
    /// No quedan lugares.
    Full,
    /// Un Etherm de otra version del mensaje.
    Version,
    /// Un mensaje que no se entiende o un apodo que no vale.
    Message,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireHello {
    v: u32,
    name: String,
    look: u8,
    mood: Mood,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    code: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireChange {
    mood: Mood,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePerson {
    slot: u8,
    look: u8,
    mood: Mood,
    name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePeople {
    me: u8,
    people: Vec<WirePerson>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireNo {
    no: No,
}

/// Lo que dice alguien al llegar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub name: String,
    pub look: u8,
    pub mood: Mood,
    pub code: String,
}

/// Lo que llega del servicio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Down {
    People { me: u8, people: Vec<Person> },
    No(No),
}

/// El apodo como se va a ver: letras y numeros ASCII, espacio, `_`, `-` y `.`; sin espacios de mas y
/// hasta `NAME` letras. `None` si no queda ninguna letra ni numero.
pub fn clean_name(s: &str) -> Option<String> {
    let ok: String = s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| c.is_ascii_alphanumeric() || " _-.".contains(*c)).collect();
    let one = ok.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let cut: String = one.chars().take(NAME).collect();
    let cut = cut.trim_end().to_string();
    cut.chars().any(|c| c.is_ascii_alphanumeric()).then_some(cut)
}

fn known(look: u8) -> Option<u8> {
    (look < LOOKS).then_some(look)
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

impl Hello {
    pub fn write(&self) -> String {
        json(&WireHello { v: VERSION, name: self.name.clone(), look: self.look, mood: self.mood, code: self.code.clone() })
    }

    /// Un apodo que no esta limpio no se arregla aca: lo limpia quien lo manda.
    pub fn read(s: &str) -> Result<Hello, No> {
        if s.len() > MAX_UP {
            return Err(No::Message);
        }
        let w: WireHello = match serde_json::from_str(s) {
            Ok(w) => w,
            Err(_) => {
                // De otra version, con campos que esta no conoce: que se entienda por que.
                let v = serde_json::from_str::<serde_json::Value>(s).ok().and_then(|j| j.get("v")?.as_u64());
                return Err(if v.is_some_and(|v| v != VERSION as u64) { No::Version } else { No::Message });
            }
        };
        if w.v != VERSION {
            return Err(No::Version);
        }
        let name = clean_name(&w.name).filter(|n| *n == w.name).ok_or(No::Message)?;
        let look = known(w.look).ok_or(No::Message)?;
        if w.code.len() > CODE {
            return Err(No::Code);
        }
        Ok(Hello { name, look, mood: w.mood, code: w.code })
    }
}

pub fn write_change(mood: Mood) -> String {
    json(&WireChange { mood })
}

pub fn read_change(s: &str) -> Option<Mood> {
    (s.len() <= MAX_UP).then(|| serde_json::from_str::<WireChange>(s).ok().map(|w| w.mood)).flatten()
}

impl Down {
    pub fn write(&self) -> String {
        match self {
            Down::No(no) => json(&WireNo { no: *no }),
            Down::People { me, people } => {
                let people = people.iter().map(|p| WirePerson { slot: p.slot, look: p.look, mood: p.mood, name: p.name.clone() }).collect();
                json(&WirePeople { me: *me, people })
            }
        }
    }

    /// Lo que no cumple las reglas se descarta entero: la lista llega bien o no llega.
    pub fn read(s: &str) -> Option<Down> {
        if s.len() > MAX_DOWN {
            return None;
        }
        if let Ok(w) = serde_json::from_str::<WireNo>(s) {
            return Some(Down::No(w.no));
        }
        let w: WirePeople = serde_json::from_str(s).ok()?;
        if w.me as usize >= SLOTS || w.people.len() > SLOTS {
            return None;
        }
        let mut used = [false; SLOTS];
        let mut people = Vec::with_capacity(w.people.len());
        for p in w.people {
            let slot = used.get_mut(p.slot as usize).filter(|u| !**u)?;
            *slot = true;
            let name = clean_name(&p.name).filter(|n| *n == p.name)?;
            people.push(Person { slot: p.slot, look: known(p.look)?, mood: p.mood, name });
        }
        used[w.me as usize].then_some(Down::People { me: w.me, people })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_out_clean() {
        for (a, b) in [
            ("Moss", Some("Moss")),
            ("  Old   Tom ", Some("Old Tom")),
            ("\x1b[31mred\x07", Some("31mred")),
            ("a\u{202e}b\u{200b}c", Some("abc")),
            ("\u{0430}dmin", Some("dmin")),
            ("0123456789abcdefXYZ", Some("0123456789abcdef")),
            ("0123456789abcde fgh", Some("0123456789abcde")),
            ("<b>&\"'", Some("b")),
            ("...", None),
            ("", None),
            ("\u{1f525}", None),
        ] {
            assert_eq!(clean_name(a).as_deref(), b, "{a:?}");
        }
    }

    #[test]
    fn a_hello_goes_and_comes_back() {
        let h = Hello { name: "Moss".into(), look: 3, mood: Mood::Busy, code: "oak".into() };
        assert_eq!(h.write(), r#"{"v":1,"name":"Moss","look":3,"mood":"busy","code":"oak"}"#);
        assert_eq!(Hello::read(&h.write()), Ok(h));
        let mut open = Hello { name: "Moss".into(), look: 0, mood: Mood::Present, code: String::new() }.write();
        assert!(!open.contains("code"));
        assert!(Hello::read(&open).is_ok());
        open = open.replace("\"v\":1", "\"v\":2");
        assert_eq!(Hello::read(&open), Err(No::Version));
    }

    #[test]
    fn a_bad_hello_is_refused() {
        let long = format!(r#"{{"v":1,"name":"a","look":3,"mood":"busy","code":"{}"}}"#, "x".repeat(65));
        for (s, no) in [
            ("", No::Message),
            ("[]", No::Message),
            ("null", No::Message),
            (r#"{"v":1}"#, No::Message),
            // Un campo de mas (una carpeta, un titulo) no pasa.
            (r#"{"v":1,"name":"a","look":3,"mood":"busy","cwd":"C:/x"}"#, No::Message),
            (r#"{"v":1,"name":"a","name":"b","look":3,"mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"\u001b[2J","look":3,"mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"a ","look":3,"mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"","look":3,"mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"a","look":6,"mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"a","look":"3","mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"a","look":-1,"mood":"busy"}"#, No::Message),
            (r#"{"v":1,"name":"a","look":3,"mood":"sudo"}"#, No::Message),
            (r#"{"v":1,"name":["a"],"look":3,"mood":"busy"}"#, No::Message),
            (r#"{"v":-1,"name":"a","look":3,"mood":"busy"}"#, No::Message),
            (r#"{"v":9,"name":"a","hat":"big"}"#, No::Version),
            (long.as_str(), No::Code),
        ] {
            assert_eq!(Hello::read(s), Err(no), "{s}");
        }
        assert_eq!(Hello::read(&format!("{{\"v\":1{}}}", " ".repeat(MAX_UP))), Err(No::Message));
        assert_eq!(read_change(r#"{"mood":"away"}"#), Some(Mood::Away));
        assert_eq!(read_change(&write_change(Mood::Busy)), Some(Mood::Busy));
        for s in ["{}", r#"{"mood":"x"}"#, r#"{"mood":"busy","title":"vim"}"#, &"9".repeat(600)] {
            assert_eq!(read_change(s), None, "{s}");
        }
    }

    #[test]
    fn a_strange_service_puts_nothing_on_the_screen() {
        let p = |slot, name: &str| Person { slot, look: 1, mood: Mood::Present, name: name.into() };
        let c = Down::People { me: 0, people: vec![p(0, "a"), p(23, "b c")] };
        assert_eq!(Down::read(&c.write()), Some(c));
        assert_eq!(Down::read(&Down::No(No::Full).write()), Some(Down::No(No::Full)));
        let one = |slot: &str, name: &str| format!(r#"{{"me":0,"people":[{{"slot":0,"look":3,"mood":"busy","name":"me"}},{{"slot":{slot},"look":3,"mood":"busy","name":"{name}"}}]}}"#);
        assert!(Down::read(&one("1", "ok")).is_some());
        for s in [
            one("24", "ok"),
            one("0", "twice"),
            one("-1", "ok"),
            one("1", "\\u001b]0;x\\u0007"),
            one("1", "seventeen-letters"),
            one("1", ""),
            r#"{"me":3,"people":[]}"#.into(),
            r#"{"me":99,"people":[]}"#.into(),
            r#"{"run":"calc"}"#.into(),
            format!(r#"{{"me":0,"people":[{}]}}"#, vec![r#"{"slot":0,"look":3,"mood":"busy","name":"a"}"#; 200].join(",")),
            "[".repeat(5000),
        ] {
            assert_eq!(Down::read(&s), None, "{s:.80}");
        }
        // La lista llena entra en un mensaje.
        let full = Down::People { me: 5, people: (0..SLOTS as u8).map(|i| p(i, "0123456789abcdef")).collect() };
        assert!(full.write().len() < MAX_DOWN / 2);
    }
}
