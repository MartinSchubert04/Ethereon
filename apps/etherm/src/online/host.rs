//! `etherm --online`: la conexion con el servicio, una sola para toda la PC.
//!
//! Tres clases de hilos: el de la red (el principal), el que acepta ventanas en el pipe y uno por
//! ventana. Se comparten `Desk`. Se va cuando se apaga la opcion o cuando no queda ninguna ventana.
//!
//! Hacia las ventanas va una linea cada vez que algo cambia: `<estado>` o `on <lista>` (la lista, tal
//! como la escribe `etherm_online::Down`, ya revisada). De ellas viene `busy` o `idle`.

use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use etherm_online::tungstenite::{self, Message, WebSocket};
use etherm_online::{Down, Hello, Mood, No};

use super::pipe::{self, Pipe};
use super::tell::{Tell, AWAY};
use super::{reachable, want, State, Want};
use crate::config;

/// Sin ventanas en este tiempo, se cierra.
const ALONE: Duration = Duration::from_secs(20);
/// Cada cuanto se mira el pipe, la red y la config.
const LOOK: Duration = Duration::from_millis(400);
/// Sin una señal del servicio en este tiempo, se corto.
const SILENCE: Duration = Duration::from_secs(50);
/// El primer reintento y el ultimo: cada uno el doble del anterior.
const FIRST: Duration = Duration::from_secs(4);
const LAST: Duration = Duration::from_secs(600);

#[derive(Default)]
struct Desk {
    /// Las ventanas conectadas, y si en cada una corre algo.
    windows: HashMap<u64, bool>,
    next: u64,
    line: String,
    version: u64,
    quit: bool,
}

type Shared = Arc<Mutex<Desk>>;

fn lock(d: &Shared) -> MutexGuard<'_, Desk> {
    d.lock().unwrap_or_else(|e| e.into_inner())
}

fn publish(d: &Shared, line: String) {
    let mut d = lock(d);
    if d.line != line {
        d.line = line;
        d.version += 1;
    }
}

/// Todo el proceso. Vuelve cuando no hace falta mas.
pub fn run() {
    let name = pipe::name();
    // Ya hay uno: listo.
    let Some(first) = Pipe::listen(&name, true) else { return };
    let desk: Shared = Arc::new(Mutex::new(Desk { line: State::Trying.word().into(), ..Default::default() }));
    let d = desk.clone();
    let _ = std::thread::Builder::new().name("online-pipe".into()).spawn(move || accept(&d, first, &name));
    Host { desk: desk.clone(), alone: Instant::now(), tell: Tell::new(Instant::now()), stamp: None, want: None, looked: None }.work();
    lock(&desk).quit = true;
    // Que las ventanas lean lo ultimo antes de que se cierre el pipe.
    std::thread::sleep(LOOK * 2);
}

fn accept(d: &Shared, first: Pipe, name: &str) {
    let mut p = first;
    loop {
        if p.accept() {
            let mine = d.clone();
            let _ = std::thread::Builder::new().name("online-window".into()).stack_size(128 * 1024).spawn(move || window(&mine, p));
        }
        // El siguiente (con todas las puntas ocupadas, en un rato).
        p = loop {
            match Pipe::listen(name, false) {
                Some(p) => break p,
                None => std::thread::sleep(Duration::from_secs(2)),
            }
        };
    }
}

fn window(d: &Shared, mut p: Pipe) {
    let id = {
        let mut d = lock(d);
        d.next += 1;
        let id = d.next;
        d.windows.insert(id, false);
        id
    };
    let mut seen = u64::MAX;
    loop {
        let Some(lines) = p.lines() else { break };
        let news = {
            let mut d = lock(d);
            for l in lines {
                match l.as_str() {
                    "busy" => d.windows.insert(id, true),
                    "idle" => d.windows.insert(id, false),
                    _ => None,
                };
            }
            if d.quit {
                break;
            }
            (d.version != seen).then(|| (d.version, d.line.clone()))
        };
        if let Some((v, line)) = news {
            seen = v;
            if !p.send(&line) {
                break;
            }
        }
        std::thread::sleep(LOOK);
    }
    lock(d).windows.remove(&id);
}

/// Hace cuanto que nadie toca el teclado ni el mouse de la PC.
fn untouched() -> Duration {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut i = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut i).as_bool() {
            return Duration::ZERO;
        }
        Duration::from_millis(GetTickCount().wrapping_sub(i.dwTime) as u64)
    }
}

/// El proximo reintento: el doble, con un poco de azar para que no vuelvan todos juntos.
fn backoff(n: u32) -> Duration {
    let base = FIRST.saturating_mul(1 << n.min(10)).min(LAST);
    let salt = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    base.mul_f64(0.85 + 0.3 * (salt % 1000) as f64 / 1000.0)
}

struct Host {
    desk: Shared,
    alone: Instant,
    tell: Tell,
    stamp: Option<(config::Watch, Vec<Option<std::time::SystemTime>>)>,
    want: Option<Want>,
    looked: Option<Instant>,
}

/// Por que se dejo de esperar o de hablar.
enum Stop {
    /// La opcion se apago, o no quedan ventanas.
    Quit,
    /// Cambio la direccion, el apodo...
    Changed,
    Lost,
    No(No),
}

impl Host {
    fn work(&mut self) {
        let mut tries = 0;
        loop {
            if let Some(Stop::Quit) = self.check() {
                return;
            }
            let Some(w) = self.want.clone() else { return };
            let (stop, state) = match dial(&w) {
                Ok(mut ws) => {
                    let t = Instant::now();
                    let stop = self.sit(&mut ws, &w);
                    // Aguanto un rato: la proxima vez se empieza de nuevo a contar.
                    if t.elapsed() > Duration::from_secs(60) {
                        tries = 0;
                    }
                    (stop, State::Trying)
                }
                Err(s) => (Stop::Lost, s),
            };
            let (state, wait) = match stop {
                Stop::Quit => return,
                Stop::Changed => {
                    tries = 0;
                    continue;
                }
                Stop::Lost => (state, backoff(tries)),
                // El codigo o la version no se arreglan solos: despacio.
                Stop::No(n) => (State::Refused(n), if n == No::Full { backoff(tries.max(3)) } else { LAST }),
            };
            tries += 1;
            publish(&self.desk, state.word().into());
            let until = Instant::now() + wait;
            while Instant::now() < until {
                match self.check() {
                    Some(Stop::Quit) => return,
                    Some(_) => {
                        tries = 0;
                        break;
                    }
                    None => std::thread::sleep(LOOK),
                }
            }
        }
    }

    /// La config (cada dos segundos) y las ventanas. `None`: todo sigue igual.
    fn check(&mut self) -> Option<Stop> {
        if lock(&self.desk).windows.is_empty() {
            if self.alone.elapsed() > ALONE {
                return Some(Stop::Quit);
            }
        } else {
            self.alone = Instant::now();
        }
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return None;
        }
        self.looked = Some(Instant::now());
        if self.stamp.as_ref().is_some_and(|(w, s)| w.stamp() == *s) {
            return None;
        }
        let l = config::load_all(None);
        let stamp = l.watch.stamp();
        let bad = l.has_error();
        self.stamp = Some((l.watch, stamp));
        if bad && self.want.is_some() {
            // Un archivo a medio escribir: lo de antes.
            return None;
        }
        let new = want(&l.cfg.online).ok().flatten();
        if new.is_none() {
            return Some(Stop::Quit);
        }
        (new != self.want).then(|| {
            self.want = new;
            Stop::Changed
        })
    }

    fn mood(&self) -> Mood {
        if untouched() > AWAY {
            Mood::Away
        } else if lock(&self.desk).windows.values().any(|b| *b) {
            Mood::Busy
        } else {
            Mood::Present
        }
    }

    /// Adentro: hasta que algo cambie.
    fn sit(&mut self, ws: &mut WebSocket<TcpStream>, w: &Want) -> Stop {
        let hello = Hello { name: w.name.clone(), look: w.look, mood: self.tell.told(), code: w.code.clone() };
        if ws.send(Message::text(hello.write())).is_err() {
            return Stop::Lost;
        }
        let _ = ws.get_ref().set_read_timeout(Some(LOOK));
        let mut heard = Instant::now();
        loop {
            match ws.read() {
                Ok(m) => {
                    heard = Instant::now();
                    match m {
                        Message::Text(t) => match Down::read(&t) {
                            Some(Down::No(n)) => return Stop::No(n),
                            Some(all @ Down::People { .. }) => publish(&self.desk, format!("{} {}", State::On.word(), all.write())),
                            // Algo que no se entiende: no es el servicio.
                            None => return Stop::No(No::Message),
                        },
                        Message::Close(_) => return Stop::Lost,
                        Message::Binary(_) => return Stop::No(No::Message),
                        // Contesta el ping.
                        _ => {
                            let _ = ws.flush();
                        }
                    }
                }
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    if heard.elapsed() > SILENCE {
                        return Stop::Lost;
                    }
                }
                Err(_) => return Stop::Lost,
            }
            if let Some(stop) = self.check() {
                bye(ws);
                return stop;
            }
            let mood = self.mood();
            if let Some(m) = self.tell.look(mood, Instant::now()) {
                if ws.send(Message::text(etherm_online::write_change(m))).is_err() {
                    return Stop::Lost;
                }
            }
        }
    }
}

/// Se despide, para que el lugar quede libre ya.
fn bye(ws: &mut WebSocket<TcpStream>) {
    let _ = ws.close(None);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        match ws.read() {
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
            Ok(_) => {}
        }
    }
}

fn dial(w: &Want) -> Result<WebSocket<TcpStream>, State> {
    let all: Vec<_> = (w.host.as_str(), w.port).to_socket_addrs().map_err(|_| State::Trying)?.collect();
    let at: Vec<_> = all.iter().filter(|a| reachable(a)).collect();
    if at.is_empty() {
        return Err(State::NotTailscale);
    }
    let c = at.iter().find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(8)).ok()).ok_or(State::Trying)?;
    let _ = c.set_nodelay(true);
    let _ = c.set_read_timeout(Some(Duration::from_secs(8)));
    let _ = c.set_write_timeout(Some(Duration::from_secs(8)));
    let cfg = tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(etherm_online::MAX_DOWN)).max_frame_size(Some(etherm_online::MAX_DOWN));
    let host = if w.host.contains(':') { format!("[{}]", w.host) } else { w.host.clone() };
    tungstenite::client::client_with_config(format!("ws://{host}:{}{}", w.port, etherm_online::PATH), c, Some(cfg)).map(|(ws, _)| ws).map_err(|_| State::Trying)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_longer_each_time() {
        for (n, s) in [(0, 4.0), (1, 8.0), (4, 64.0), (8, 600.0), (4_000_000, 600.0)] {
            let b = backoff(n).as_secs_f64();
            assert!((s * 0.84..=s * 1.16).contains(&b), "{n}: {b}");
        }
    }

    /// Una ventana por el pipe: dice si esta ocupada y recibe la lista; al irse, se borra.
    #[test]
    fn a_window_talks_through_the_pipe() {
        let name = format!(r"\\.\pipe\etherm-online-test-{}", std::process::id());
        let d: Shared = Arc::new(Mutex::new(Desk { line: "trying".into(), ..Default::default() }));
        let first = Pipe::listen(&name, true).unwrap();
        assert!(Pipe::listen(&name, true).is_none(), "hay uno solo por PC");
        let (d2, n2) = (d.clone(), name.clone());
        std::thread::spawn(move || accept(&d2, first, &n2));
        let mut w = Pipe::dial(&name).unwrap();
        assert!(w.send("busy"));
        let wait = |f: &mut dyn FnMut() -> bool| {
            let t = Instant::now();
            while !f() {
                assert!(t.elapsed() < Duration::from_secs(8));
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(&mut || lock(&d).windows.values().any(|b| *b));
        let mut got = Vec::new();
        wait(&mut || {
            got.extend(w.lines().unwrap());
            !got.is_empty()
        });
        assert_eq!(got, ["trying"]);
        // La lista mas larga pasa entera.
        let people = (0..etherm_online::SLOTS as u8).map(|i| etherm_online::Person { slot: i, look: 5, mood: Mood::Present, name: "0123456789abcdef".into() }).collect();
        let long = format!("on {}", Down::People { me: 1, people }.write());
        publish(&d, long.clone());
        got.clear();
        wait(&mut || {
            got.extend(w.lines().unwrap());
            !got.is_empty()
        });
        assert_eq!(got, [long]);
        // Otra ventana entra al lado, y la primera se va.
        let _two = {
            let mut p = None;
            wait(&mut || {
                p = Pipe::dial(&name);
                p.is_some()
            });
            p
        };
        drop(w);
        wait(&mut || lock(&d).windows.len() == 1 && !lock(&d).windows.values().any(|b| *b));
    }
}
