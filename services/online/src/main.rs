//! `etherm-online`: el servicio de los covers online. Se configura con dos variables:
//!
//! - `ONLINE_BIND`: donde escucha. De fabrica solo esta maquina; afuera lo publica `tailscale serve`.
//! - `ONLINE_CODE`: el codigo del grupo, opcional.
//!
//! `etherm-online --health` pregunta si anda (el healthcheck del contenedor).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_string()
}

fn main() {
    let bind = Some(var("ONLINE_BIND")).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("127.0.0.1:{}", etherm_online::PORT));
    if std::env::args().nth(1).as_deref() == Some("--health") {
        let port = bind.rsplit(':').next().unwrap_or_default().to_string();
        std::process::exit(if health(&port).is_some() { 0 } else { 1 });
    }
    let code = var("ONLINE_CODE");
    if code.len() > etherm_online::CODE {
        eprintln!("online: ONLINE_CODE is longer than {} letters", etherm_online::CODE);
        std::process::exit(2);
    }
    let l = match TcpListener::bind(&bind) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("online: cannot listen on {bind}: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("online: listening on {bind}, {}", if code.is_empty() { "no code" } else { "with a code" });
    etherm_online::serve::run(l, &code);
}

/// Un pedido a una ruta que no existe: si contesta "403", el servicio atiende.
fn health(port: &str) -> Option<()> {
    let mut c = TcpStream::connect(format!("127.0.0.1:{port}")).ok()?;
    c.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    c.write_all(b"GET /health HTTP/1.1\r\nHost: online\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n\r\n").ok()?;
    let mut buf = [0u8; 12];
    c.read_exact(&mut buf).ok()?;
    (&buf == b"HTTP/1.1 403").then_some(())
}
