//! El servicio: un WebSocket por persona, un hilo por conexion (son 24) y la lista en memoria.
//!
//! No escribe a disco ni anota apodos: en el registro solo queda cuantos hay. Limites: tamaño y ritmo
//! de los mensajes, conexiones a la vez, tiempo para saludar, y nada de paginas web (un pedido con
//! `Origin` es de un navegador: cualquier pagina podria abrir un WebSocket hacia la red privada de quien
//! la mira).

use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error, Message, WebSocket};

use crate::room::Room;
use crate::{read_change, Down, Hello, No, MAX_UP, PATH};

/// Conexiones a la vez (los 24, los que vuelven y los que todavia no saludaron).
const CONNS: usize = 64;
/// Cada cuanto se mira si hay algo para mandar.
const LOOK: Duration = Duration::from_millis(400);
/// Lo que hay para conectar y saludar.
const GREET: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(20);
/// Sin una señal en este tiempo, no esta.
const SILENCE: Duration = Duration::from_secs(50);
/// Mensajes de alguien en cada `PING` (contando los pong).
const TALK: u32 = 12;

struct Shared {
    room: Mutex<Room>,
    code: String,
    conns: AtomicUsize,
    next: AtomicU64,
    wrong: Mutex<Option<Instant>>,
}

impl Shared {
    fn room(&self) -> MutexGuard<'_, Room> {
        self.room.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Compara sin cortar en la primera letra distinta.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut d = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        d |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as usize;
    }
    d == 0
}

/// Atiende para siempre. `code` vacio: entra cualquiera que llegue hasta aca.
pub fn run(listener: TcpListener, code: &str) {
    let s = Arc::new(Shared { room: Mutex::default(), code: code.trim().into(), conns: AtomicUsize::new(0), next: AtomicU64::new(1), wrong: Mutex::new(None) });
    for c in listener.incoming() {
        let Ok(c) = c else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if s.conns.fetch_add(1, Ordering::AcqRel) >= CONNS {
            s.conns.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let mine = s.clone();
        let t = std::thread::Builder::new().name("online-conn".into()).stack_size(256 * 1024).spawn(move || {
            talk(&mine, c);
            mine.conns.fetch_sub(1, Ordering::AcqRel);
        });
        if t.is_err() {
            s.conns.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

#[allow(clippy::result_large_err)]
fn door(req: &Request, res: Response) -> Result<Response, ErrorResponse> {
    if req.headers().contains_key("origin") || req.uri().path() != PATH {
        let mut no = ErrorResponse::new(None);
        *no.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
        return Err(no);
    }
    Ok(res)
}

fn waiting(e: &Error) -> bool {
    matches!(e, Error::Io(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted))
}

fn refuse(ws: &mut WebSocket<TcpStream>, no: No) {
    let _ = ws.send(Message::text(Down::No(no).write()));
    let _ = ws.close(None);
    let _ = ws.flush();
}

fn talk(s: &Shared, c: TcpStream) {
    let _ = c.set_nodelay(true);
    let _ = c.set_read_timeout(Some(GREET));
    let _ = c.set_write_timeout(Some(Duration::from_secs(5)));
    let cfg = WebSocketConfig::default().max_message_size(Some(MAX_UP)).max_frame_size(Some(MAX_UP)).read_buffer_size(4096).write_buffer_size(0).max_write_buffer_size(64 * 1024);
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(c, door, Some(cfg)) else { return };

    let hello = match ws.read() {
        Ok(Message::Text(t)) => Hello::read(&t),
        Ok(Message::Close(_)) => {
            let _ = ws.flush();
            return;
        }
        Err(e) if !matches!(e, Error::Capacity(_)) => return,
        _ => Err(No::Message),
    };
    let hello = match hello {
        Ok(h) => h,
        Err(no) => return refuse(&mut ws, no),
    };
    if !s.code.is_empty() && !same(&s.code, &hello.code) {
        // De a un intento por segundo entre todos: probar codigos no sirve.
        let wait = {
            let mut w = s.wrong.lock().unwrap_or_else(|e| e.into_inner());
            let at = w.map_or(Instant::now(), |t| t.max(Instant::now())) + Duration::from_secs(1);
            *w = Some(at);
            at.saturating_duration_since(Instant::now())
        };
        std::thread::sleep(wait.min(Duration::from_secs(20)));
        return refuse(&mut ws, No::Code);
    }
    let conn = s.next.fetch_add(1, Ordering::Relaxed);
    let slot = match s.room().join(&hello, conn, Instant::now()) {
        Ok(i) => i,
        Err(no) => return refuse(&mut ws, no),
    };
    eprintln!("online: {} connected", s.room().people().len());
    let clean = sit(s, &mut ws, slot, conn);
    s.room().leave(slot, conn, clean, Instant::now());
}

/// La charla de alguien que ya entro; `true` si se despidio.
fn sit(s: &Shared, ws: &mut WebSocket<TcpStream>, slot: u8, conn: u64) -> bool {
    let _ = ws.get_ref().set_read_timeout(Some(LOOK));
    let (mut seen, mut heard, mut pinged, mut talk) = (u64::MAX, Instant::now(), Instant::now(), 0);
    loop {
        let news = {
            let mut r = s.room();
            r.tick(Instant::now());
            (r.version != seen).then(|| (r.version, r.seen_by(slot)))
        };
        if let Some((v, text)) = news {
            seen = v;
            if ws.send(Message::text(text)).is_err() {
                return false;
            }
        }
        if pinged.elapsed() >= PING {
            (pinged, talk) = (Instant::now(), 0);
            if ws.send(Message::Ping(Default::default())).is_err() {
                return false;
            }
        }
        match ws.read() {
            Ok(m) => {
                heard = Instant::now();
                talk += 1;
                if talk > TALK {
                    refuse(ws, No::Message);
                    return true;
                }
                match m {
                    Message::Text(t) => match read_change(&t) {
                        Some(mood) => s.room().change(slot, conn, mood, Instant::now()),
                        None => {
                            refuse(ws, No::Message);
                            return true;
                        }
                    },
                    Message::Close(_) => {
                        let _ = ws.flush();
                        return true;
                    }
                    Message::Binary(_) => {
                        refuse(ws, No::Message);
                        return true;
                    }
                    _ => {}
                }
            }
            Err(e) if waiting(&e) => {
                if heard.elapsed() > SILENCE {
                    return false;
                }
            }
            Err(Error::Capacity(_)) => {
                refuse(ws, No::Message);
                return true;
            }
            Err(_) => return false,
        }
    }
}
