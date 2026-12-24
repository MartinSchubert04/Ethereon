//! Quien esta conectado y en que lugar. Sin red ni reloj propio: la hora se la pasan, asi se prueba entero.
//!
//! El lugar es el primero libre (donde se dibuja cada uno lo decide el cover). A quien
//! se le corta la conexion se le guarda un rato, para que una suspension o un cambio de wifi no lo
//! haga irse y volver. Un cambio de estado se muestra como mucho una vez cada `MOOD_EVERY`: el
//! servicio no deja contar cada comando aunque alguien lo mande.

use std::time::{Duration, Instant};

use crate::{Down, Hello, Mood, No, Person, SLOTS};

/// Lo que se guarda el lugar de quien se corto sin despedirse.
pub const GRACE: Duration = Duration::from_secs(20);
/// Lo minimo entre dos cambios de estado de la misma persona.
pub const MOOD_EVERY: Duration = Duration::from_secs(120);

struct Slot {
    name: String,
    look: u8,
    mood: Mood,
    /// Lo ultimo que dijo, si todavia no se muestra.
    next: Option<Mood>,
    changed: Instant,
    /// La conexion que lo ocupa, y desde cuando no esta.
    conn: u64,
    gone: Option<Instant>,
}

#[derive(Default)]
pub struct Room {
    slots: [Option<Slot>; SLOTS],
    /// Sube con cada cambio que los demas tienen que ver.
    pub version: u64,
}

impl Room {
    pub fn join(&mut self, h: &Hello, conn: u64, now: Instant) -> Result<u8, No> {
        self.tick(now);
        // El que se corto recien vuelve a su lugar.
        if let Some((i, s)) = self.slots.iter_mut().enumerate().find_map(|(i, s)| s.as_mut().filter(|s| s.gone.is_some() && s.name == h.name).map(|s| (i, s))) {
            if s.look != h.look {
                s.look = h.look;
                self.version += 1;
            }
            (s.conn, s.gone, s.next) = (conn, None, Some(h.mood));
            self.tick(now);
            return Ok(i as u8);
        }
        let i = self.slots.iter().position(Option::is_none).or_else(|| {
            // Lleno: antes que decir que no, el lugar de quien hace mas que no esta.
            self.slots.iter().enumerate().filter_map(|(i, s)| Some((s.as_ref()?.gone?, i))).min().map(|(_, i)| i)
        });
        let i = i.ok_or(No::Full)?;
        self.slots[i] = Some(Slot { name: h.name.clone(), look: h.look, mood: h.mood, next: None, changed: now, conn, gone: None });
        self.version += 1;
        Ok(i as u8)
    }

    fn mine(&mut self, slot: u8, conn: u64) -> Option<&mut Slot> {
        self.slots.get_mut(slot as usize)?.as_mut().filter(|s| s.conn == conn && s.gone.is_none())
    }

    pub fn change(&mut self, slot: u8, conn: u64, mood: Mood, now: Instant) {
        if let Some(s) = self.mine(slot, conn) {
            s.next = Some(mood);
        }
        self.tick(now);
    }

    /// Se fue. `clean`: se despidio, y el lugar queda libre ya.
    pub fn leave(&mut self, slot: u8, conn: u64, clean: bool, now: Instant) {
        if self.mine(slot, conn).is_none() {
            return;
        }
        if clean {
            self.slots[slot as usize] = None;
            self.version += 1;
        } else if let Some(s) = self.mine(slot, conn) {
            s.gone = Some(now);
        }
    }

    /// Lo que cambia solo con el tiempo.
    pub fn tick(&mut self, now: Instant) {
        for s in &mut self.slots {
            let Some(p) = s else { continue };
            if p.gone.is_some_and(|g| now.saturating_duration_since(g) >= GRACE) {
                *s = None;
                self.version += 1;
                continue;
            }
            if p.next == Some(p.mood) {
                p.next = None;
            }
            if p.next.is_some() && now.saturating_duration_since(p.changed) >= MOOD_EVERY {
                p.mood = p.next.take().unwrap_or_default();
                p.changed = now;
                self.version += 1;
            }
        }
    }

    pub fn people(&self) -> Vec<Person> {
        self.slots.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| Person { slot: i as u8, look: s.look, mood: s.mood, name: s.name.clone() })).collect()
    }

    /// Lo que se le manda a quien esta en `me`.
    pub fn seen_by(&self, me: u8) -> String {
        Down::People { me, people: self.people() }.write()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(name: &str) -> Hello {
        Hello { name: name.into(), look: 0, mood: Mood::Present, code: String::new() }
    }

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn slots_fill_in_order_and_run_out() {
        let (mut r, t) = (Room::default(), Instant::now());
        for i in 0..SLOTS as u64 {
            assert_eq!(r.join(&hello("same"), i, t), Ok(i as u8), "dos con el mismo apodo son dos");
        }
        assert_eq!(r.join(&hello("late"), 99, t), Err(No::Full));
        r.leave(4, 4, true, t);
        assert_eq!(r.join(&hello("late"), 99, t), Ok(4));
        // Lleno, pero uno se corto recien: entra en ese lugar.
        r.leave(7, 7, false, t);
        assert_eq!(r.join(&hello("later"), 100, t), Ok(7));
    }

    #[test]
    fn a_short_cut_keeps_the_seat() {
        let (mut r, t) = (Room::default(), Instant::now());
        r.join(&hello("a"), 1, t).unwrap();
        r.join(&hello("b"), 2, t).unwrap();
        let v = r.version;
        r.leave(0, 1, false, t);
        r.tick(t + 19 * S);
        assert_eq!((r.version, r.people().len()), (v, 2), "los demas ni se enteran");
        assert_eq!(r.join(&hello("a"), 3, t + 19 * S), Ok(0));
        // La conexion vieja ya no manda sobre ese lugar.
        r.leave(0, 1, true, t + 20 * S);
        assert_eq!(r.people().len(), 2);
        r.leave(0, 3, false, t + 20 * S);
        r.tick(t + 41 * S);
        assert_eq!((r.version, r.people().len()), (v + 1, 1));
    }

    #[test]
    fn moods_show_slowly() {
        let (mut r, t) = (Room::default(), Instant::now());
        r.join(&hello("a"), 1, t).unwrap();
        let v = r.version;
        for i in 0..100 {
            r.change(0, 1, if i % 2 == 0 { Mood::Busy } else { Mood::Present }, t + S * i);
        }
        r.change(0, 1, Mood::Away, t + 100 * S);
        assert_eq!(r.version, v, "cien cambios seguidos no se ven");
        r.tick(t + 121 * S);
        assert_eq!((r.version, r.people()[0].mood), (v + 1, Mood::Away));
        r.change(0, 2, Mood::Busy, t + 900 * S);
        assert_eq!(r.people()[0].mood, Mood::Away, "de otra conexion no");
    }
}
