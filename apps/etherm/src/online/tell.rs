//! Que estado se les cuenta a los demas, y cuando: tarde y pocas veces. Nadie de afuera puede saber
//! cuando empezo o termino un comando.

use std::time::{Duration, Instant};

use etherm_online::Mood;

/// Lo que tiene que durar un estado para contarlo.
const HOLD: Duration = Duration::from_secs(60);
/// Lo minimo entre dos avisos.
const EVERY: Duration = Duration::from_secs(180);
/// Sin tocar la PC en este tiempo, uno no esta.
pub const AWAY: Duration = Duration::from_secs(600);

pub struct Tell {
    told: Mood,
    told_at: Option<Instant>,
    now: Mood,
    since: Instant,
}

impl Tell {
    pub fn new(now: Instant) -> Self {
        Tell { told: Mood::Present, told_at: None, now: Mood::Present, since: now }
    }

    /// Lo que se conto por ultima vez (lo que va en el saludo al volver a conectarse).
    pub fn told(&self) -> Mood {
        self.told
    }

    /// `Some`: contarlo ya.
    pub fn look(&mut self, mood: Mood, now: Instant) -> Option<Mood> {
        if mood != self.now {
            (self.now, self.since) = (mood, now);
        }
        let held = now.saturating_duration_since(self.since) >= HOLD;
        let due = self.told_at.is_none_or(|t| now.saturating_duration_since(t) >= EVERY);
        if self.now == self.told || !held || !due {
            return None;
        }
        (self.told, self.told_at) = (self.now, Some(now));
        Some(self.told)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_little_and_late() {
        let t = Instant::now();
        let s = |n| t + Duration::from_secs(n);
        let mut k = Tell::new(t);
        // Comandos cortos todo el tiempo: no se cuenta nada.
        for i in 0..600 {
            assert_eq!(k.look(if i / 20 % 2 == 0 { Mood::Busy } else { Mood::Present }, s(i)), None);
        }
        assert_eq!(k.look(Mood::Busy, s(600)), None);
        assert_eq!(k.look(Mood::Busy, s(659)), None);
        assert_eq!(k.look(Mood::Busy, s(660)), Some(Mood::Busy));
        assert_eq!(k.look(Mood::Busy, s(661)), None);
        // Termina enseguida: recien se sabe a los tres minutos del aviso anterior.
        assert_eq!(k.look(Mood::Present, s(670)), None);
        assert_eq!(k.look(Mood::Present, s(800)), None);
        assert_eq!(k.look(Mood::Present, s(840)), Some(Mood::Present));
        assert_eq!(k.told(), Mood::Present);
    }
}
