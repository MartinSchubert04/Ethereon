//! Quienes estan conectados, para los overlays con `"people": true` (`People` de common.hlsl).
//!
//! Hasta `SLOTS` lugares numerados. Una sola tabla para todo el proceso: la llena la conexion con el
//! proceso de la red (online/link.rs) y la leen las pestañas, que nunca esperan a la red. Sin
//! conexion hay una sola persona, uno mismo. De cada una llega nada mas que el apodo (ASCII, ya
//! filtrado), el aspecto y uno de tres estados: a la grilla de la terminal no se escribe nada.

use std::sync::Mutex;
use std::time::Instant;

pub use etherm_online::{Mood, Person, LOOKS, SLOTS};

/// Hace mucho: ya estaba cuando se empezo a mirar.
const LONG: f32 = 86_400.0;
/// Lo que tarda uno en irse caminando: despues de eso el lugar queda libre.
const LEAVE: f32 = 8.0;
/// Segundos en que algo que paso (llego o se fue alguien) pide mas cuadros (`"active"` en el overlay).
const NEWS: f32 = 9.0;

/// Como esta la conexion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Link {
    /// Apagada (de fabrica).
    #[default]
    Off = 0,
    /// Prendida, sin respuesta: el cover sigue, con uno solo.
    Trying = 1,
    On = 2,
}

/// Lo que ve el shader (los ultimos campos de `Globals`).
#[derive(Clone, Copy)]
pub struct Folk {
    /// Cuantos hay, mi lugar, la conexion (`Link`), libre.
    pub online: [u32; 4],
    /// Aspecto (-1: lugar vacio), estado, segundos desde que llego, segundos desde que se fue (-1: esta).
    pub people: [[f32; 4]; SLOTS],
    /// 16 letras ASCII, cuatro por numero.
    pub names: [[u32; 4]; SLOTS],
}

impl Folk {
    const EMPTY: Folk = Folk { online: [0; 4], people: [[-1.0, 0.0, 0.0, -1.0]; SLOTS], names: [[0; 4]; SLOTS] };

    fn put(&mut self, slot: usize, look: u8, mood: Mood, came: f32, left: f32, name: &str) {
        self.people[slot] = [look.min(LOOKS - 1) as f32, mood as u8 as f32, came, left];
        self.names[slot] = letters(name);
        self.online[0] += (left < 0.0) as u32;
    }
}

/// El apodo en 16 letras: solo ASCII que se ve; lo demas queda afuera.
pub fn letters(name: &str) -> [u32; 4] {
    let mut out = [0u32; 4];
    for (i, b) in name.bytes().filter(|b| (0x20..0x7f).contains(b)).take(etherm_online::NAME).enumerate() {
        out[i / 4] |= (b as u32) << (i % 4 * 8);
    }
    out
}

struct Sat {
    who: Person,
    came: Option<Instant>,
    left: Option<Instant>,
}

struct Table {
    link: Link,
    me: usize,
    slots: [Option<Sat>; SLOTS],
    /// Uno mismo cuando no hay conexion.
    look: u8,
    name: String,
    news: Option<Instant>,
}

static TABLE: Mutex<Table> = Mutex::new(Table { link: Link::Off, me: 0, slots: [const { None }; SLOTS], look: 0, name: String::new(), news: None });

fn table() -> std::sync::MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Quien es uno (de la config), para verse sin conexion.
pub fn myself(look: u8, name: &str) {
    let mut c = table();
    (c.look, c.name) = (look, name.to_string());
}

/// Los que estan ahora, segun el servicio. Los que ya estaban al entrar no llegan caminando; los que
/// aparecen despues, si.
pub fn show(all: &[Person], me: usize) {
    let mut c = table();
    let first = c.link != Link::On;
    let now = Instant::now();
    c.link = Link::On;
    c.me = me.min(SLOTS - 1);
    let mut news = false;
    for i in 0..SLOTS {
        let who = all.iter().find(|p| p.slot as usize == i);
        let s = &mut c.slots[i];
        match (who, s.as_mut()) {
            (Some(p), Some(x)) if x.left.is_none() && x.who.name == p.name => x.who = p.clone(),
            (Some(p), _) => {
                *s = Some(Sat { who: p.clone(), came: (!first).then_some(now), left: None });
                news |= !first;
            }
            (None, Some(x)) if x.left.is_none() => {
                x.left = Some(now);
                news = true;
            }
            _ => {}
        }
    }
    if news {
        c.news = Some(now);
    }
}

/// Se corto (o se apago): los demas se van y queda uno solo.
pub fn alone(link: Link) {
    let mut c = table();
    if c.link == Link::On {
        let now = Instant::now();
        let me = c.me;
        for (_, s) in c.slots.iter_mut().enumerate().filter(|(i, _)| *i != me) {
            if let Some(x) = s.as_mut().filter(|x| x.left.is_none()) {
                x.left = Some(now);
            }
        }
        c.news = Some(now);
    }
    c.link = link;
}

/// Paso algo hace poco (alguien llego o se fue).
pub fn news() -> bool {
    table().news.is_some_and(|t| t.elapsed().as_secs_f32() < NEWS)
}

/// Los de ahora. `busy`: en esta pestaña corre un comando (uno mismo se ve al momento, sin
/// esperar lo que se les cuenta a los demas).
pub fn now(busy: bool) -> Folk {
    let c = table();
    let mut f = Folk::EMPTY;
    let ago = |t: Instant| t.elapsed().as_secs_f32();
    for (i, s) in c.slots.iter().enumerate() {
        let Some(s) = s else { continue };
        let left = s.left.map_or(-1.0, ago);
        if left > LEAVE || i == c.me {
            continue;
        }
        f.put(i, s.who.look, s.who.mood, s.came.map_or(LONG, ago), left, &s.who.name);
    }
    let mood = if busy { Mood::Busy } else { Mood::Present };
    f.put(c.me, c.look, mood, LONG, -1.0, &c.name);
    (f.online[1], f.online[2]) = (c.me as u32, c.link as u32);
    f
}

/// Gente inventada, para `--check-design --people n`: uno llega a los 2 segundos y otro se va a
/// los 9, el resto ya estaba.
pub fn pretend(n: usize, t: f64) -> Folk {
    const NAMES: [&str; 12] = ["you", "kestrel", "Moss", "wren_22", "Old Tom", "sable", "Juniper", "ash", "Bram", "nettle", "Isolde", "quill"];
    let n = n.clamp(1, SLOTS);
    let mut f = Folk::EMPTY;
    for i in 0..n {
        let mood = [Mood::Present, Mood::Busy, Mood::Present, Mood::Away, Mood::Present][(i * 3 + 1) % 5];
        let (mut came, mut left) = (LONG, -1.0);
        if i == n - 1 && n > 1 {
            came = t as f32 - 2.0;
            if came < 0.0 {
                continue;
            }
        } else if i == 1 && n > 3 && t > 9.0 {
            left = t as f32 - 9.0;
            if left > LEAVE {
                continue;
            }
        }
        let name = if i < NAMES.len() { NAMES[i].to_string() } else { format!("guest-{i}") };
        f.put(i, [0, 2, 3, 1, 5, 4][i % 6], if i == 0 { Mood::Present } else { mood }, came, left, &name);
    }
    f.online[2] = if n > 1 { Link::On as u32 } else { 0 };
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_letters() {
        assert_eq!(letters("ab"), [0x6261, 0, 0, 0]);
        // Lo que no es ASCII a la vista no llega al shader, y no pasa de 16.
        assert_eq!(letters("\x1b[2Ja\u{202e}b"), letters("[2Jab"));
        assert_eq!(letters("0123456789abcdefXYZ"), letters("0123456789abcdef"));
    }

    /// La tabla es una para todo el proceso: una sola prueba la recorre entera.
    #[test]
    fn people_come_and_go() {
        let p = |slot, name: &str| Person { slot, look: 9, mood: Mood::Away, name: name.into() };
        myself(2, "me");
        let f = now(true);
        assert_eq!((f.online, f.people[0][0], f.people[0][1]), ([1, 0, 0, 0], 2.0, 1.0), "sin conexion, uno solo y ocupado");
        show(&[p(3, "me"), p(5, "kes")], 3);
        let f = now(false);
        assert_eq!(f.online, [2, 3, 2, 0]);
        // Uno mismo sale de la config, y un aspecto que no existe es el ultimo.
        assert_eq!((f.people[3][0], f.people[5][0]), (2.0, 5.0));
        assert_eq!((f.people[5][2], f.people[0][0]), (LONG, -1.0), "ya estaba: no entra caminando");
        show(&[p(3, "me"), p(5, "kes"), p(6, "new")], 3);
        assert!(now(false).people[6][2] < 1.0 && news());
        show(&[p(3, "me"), p(6, "new")], 3);
        let f = now(false);
        assert!((0.0..1.0).contains(&f.people[5][3]) && f.online[0] == 2, "se va caminando y ya no cuenta");
        alone(Link::Trying);
        let f = now(false);
        assert_eq!((f.online[0], f.online[2]), (1, 1));
        alone(Link::Off);
    }

    #[test]
    fn a_pretend_group_has_who_it_says() {
        assert_eq!(pretend(1, 0.0).online[0], 1);
        assert_eq!(pretend(10, 5.0).online[0], 10);
        assert_eq!(pretend(24, 5.0).online[0], 24);
        assert_eq!(pretend(10, 0.0).online[0], 9, "el ultimo llega a los 2 segundos");
    }
}
