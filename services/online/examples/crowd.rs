//! Llena el servicio de gente inventada, para probarla sin esperar a nadie:
//!
//! ```text
//! cargo run -p etherm-online --example crowd -- 127.0.0.1:7740 5 "el codigo"
//! ```
//!
//! Llegan de a uno por segundo y cambian de estado cada tanto. Con Ctrl+C se van.

use std::net::TcpStream;
use std::time::Duration;

use etherm_online::tungstenite::{client, Message};
use etherm_online::{Down, Hello, Mood, LOOKS, PATH};

const NAMES: [&str; 8] = ["kestrel", "Moss", "wren_22", "Old Tom", "sable", "Juniper", "Bram", "Isolde"];

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let at = a.first().cloned().unwrap_or_else(|| format!("127.0.0.1:{}", etherm_online::PORT));
    let n: usize = a.get(1).and_then(|n| n.parse().ok()).unwrap_or(5);
    let code = a.get(2).cloned().unwrap_or_default();
    let all: Vec<_> = (0..n)
        .map(|i| {
            let (at, code) = (at.clone(), code.clone());
            let t = std::thread::spawn(move || sit(i, &at, code));
            std::thread::sleep(Duration::from_secs(1));
            t
        })
        .collect();
    for t in all {
        let _ = t.join();
    }
}

fn sit(i: usize, at: &str, code: String) {
    let c = TcpStream::connect(at).expect("no hay nadie en esa direccion");
    let (mut ws, _) = client(format!("ws://{at}{PATH}"), c).expect("no es el servicio");
    let name = if i < NAMES.len() { NAMES[i].to_string() } else { format!("guest-{i}") };
    let mood = [Mood::Present, Mood::Busy, Mood::Away][i % 3];
    ws.send(Message::text(Hello { name: name.clone(), look: (i % LOOKS as usize) as u8, mood, code }.write())).unwrap();
    while let Ok(m) = ws.read() {
        let _ = ws.flush();
        match m {
            Message::Text(t) => match Down::read(&t) {
                Some(Down::People { me, people }) => println!("{name}: slot {me}, {} online", people.len()),
                Some(Down::No(no)) => println!("{name}: refused ({no:?})"),
                None => println!("{name}: not the service"),
            },
            Message::Close(_) => return,
            _ => {}
        }
    }
}
