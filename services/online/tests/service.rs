//! El servicio de verdad, en un puerto suelto de esta maquina: lleno de gente, cortes, codigos y
//! mensajes hechos para molestar.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use etherm_online::{Down, Hello, Mood, No, Person, SLOTS};
use tungstenite::{Message, WebSocket};

fn start(code: &'static str) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || etherm_online::serve::run(l, code));
    at
}

fn dial(at: SocketAddr) -> WebSocket<TcpStream> {
    let c = TcpStream::connect(at).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    tungstenite::client(format!("ws://{at}{}", etherm_online::PATH), c).unwrap().0
}

fn hello(name: &str, code: &str) -> String {
    Hello { name: name.into(), look: 2, mood: Mood::Present, code: code.into() }.write()
}

fn sit(at: SocketAddr, name: &str) -> WebSocket<TcpStream> {
    let mut ws = dial(at);
    ws.send(Message::text(hello(name, ""))).unwrap();
    ws
}

fn next(ws: &mut WebSocket<TcpStream>) -> Option<Down> {
    loop {
        match ws.read().ok()? {
            Message::Text(t) => return Some(Down::read(&t).expect("un mensaje que cumple las reglas")),
            Message::Close(_) => return None,
            _ => {}
        }
    }
}

/// Lee hasta que haya `n`.
fn until(ws: &mut WebSocket<TcpStream>, n: usize) -> (u8, Vec<Person>) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30) {
        if let Some(Down::People { me, people }) = next(ws) {
            if people.len() == n {
                return (me, people);
            }
        }
    }
    panic!("nunca fueron {n}");
}

#[test]
fn a_full_house_sees_itself() {
    let at = start("");
    let mut all: Vec<_> = (0..SLOTS).map(|i| sit(at, &format!("friend-{i}"))).collect();
    let mut slots = std::collections::HashSet::new();
    for (i, ws) in all.iter_mut().enumerate() {
        let (me, people) = until(ws, SLOTS);
        assert_eq!(people.iter().find(|p| p.slot == me).unwrap().name, format!("friend-{i}"));
        slots.insert(me);
    }
    assert_eq!(slots.len(), SLOTS);
    // El 25 no entra, y se le dice por que.
    let mut late = sit(at, "late");
    assert_eq!(next(&mut late), Some(Down::No(No::Full)));
    // Uno se despide: los demas lo ven al momento y el lugar queda libre.
    let mut out = all.pop().unwrap();
    out.close(None).unwrap();
    while out.read().is_ok() {}
    assert_eq!(until(&mut all[0], SLOTS - 1).1.len(), SLOTS - 1);
    let mut late = sit(at, "late");
    assert_eq!(until(&mut late, SLOTS).1.len(), SLOTS);
}

#[test]
fn a_cut_line_comes_back_to_its_seat() {
    let at = start("");
    let (mut a, b) = (sit(at, "a"), sit(at, "b"));
    until(&mut a, 2);
    let mut b = b;
    let (slot, _) = until(&mut b, 2);
    // Sin despedirse.
    b.get_mut().shutdown(std::net::Shutdown::Both).unwrap();
    drop(b);
    std::thread::sleep(Duration::from_millis(900));
    let mut b = sit(at, "b");
    assert_eq!(until(&mut b, 2).0, slot);
    // A `a` no le llego nada: para el, `b` nunca se levanto.
    a.get_ref().set_read_timeout(Some(Duration::from_millis(900))).unwrap();
    assert!(a.read().is_err());
}

#[test]
fn the_code_is_asked() {
    let at = start("oak and ash");
    for bad in ["", "oak", "oak and ash ", "OAK AND ASH"] {
        let mut ws = dial(at);
        ws.send(Message::text(hello("a", bad))).unwrap();
        assert_eq!(next(&mut ws), Some(Down::No(No::Code)), "{bad:?}");
    }
    let mut ws = dial(at);
    ws.send(Message::text(hello("a", "oak and ash"))).unwrap();
    assert_eq!(until(&mut ws, 1).1.len(), 1);
}

#[test]
fn trouble_is_shown_the_door() {
    let at = start("");
    let mut calm = sit(at, "calm");
    until(&mut calm, 1);
    // Saludos que no son.
    for m in [
        Message::text("{}"),
        Message::text("x".repeat(5000)),
        Message::text(r#"{"v":1,"name":"a","look":3,"mood":"busy","host":"secret"}"#),
        Message::text(r#"{"v":1,"name":"\u001b[2J","look":3,"mood":"busy"}"#),
        Message::binary(vec![0u8; 64]),
    ] {
        let mut ws = dial(at);
        let _ = ws.send(m);
        assert!(!matches!(next(&mut ws), Some(Down::People { .. })));
    }
    // Ya adentro, un mensaje raro o demasiados lo sacan.
    let mut ws = sit(at, "odd");
    until(&mut ws, 2);
    ws.send(Message::text(r#"{"mood":"busy","title":"vim secrets.txt"}"#)).unwrap();
    assert_eq!(next(&mut ws), Some(Down::No(No::Message)));
    let mut ws = sit(at, "loud");
    until(&mut ws, 2);
    for _ in 0..40 {
        let _ = ws.send(Message::text(r#"{"mood":"busy"}"#));
    }
    let mut last = None;
    while let Some(d) = next(&mut ws) {
        last = Some(d);
    }
    assert!(!matches!(last, Some(Down::People { ref people, .. }) if people.iter().any(|p| p.mood == Mood::Busy)));
    // Una pagina web (manda Origin), otra ruta y algo que ni es HTTP.
    let raw = |text: String| {
        let mut c = TcpStream::connect(at).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(12))).unwrap();
        c.write_all(text.as_bytes()).unwrap();
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    };
    let ask = |path: &str, more: &str| format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n{more}\r\n");
    assert!(raw(ask("/online", "Origin: https://example.com\r\n")).starts_with("HTTP/1.1 403"));
    assert!(raw(ask("/", "")).starts_with("HTTP/1.1 403"));
    assert!(!raw("\0\0\0\0\r\n\r\n".into()).contains("101"));
    // Y el que estaba tranquilo sigue ahi.
    let mut b = sit(at, "b");
    assert!(until(&mut b, 2).1.iter().any(|p| p.name == "calm"));
}
