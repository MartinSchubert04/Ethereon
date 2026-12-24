//! Verse con amigos en un cover online (`[online]`, docs/etherm-online.md).
//!
//! Dos partes, para que la red nunca este en el proceso de una terminal:
//!
//! - `etherm --online` (host.rs): uno por PC, sin ventana. Tiene la unica conexion con el servicio
//!   (services/online) y un pipe local. Lo abre la primera ventana que lo necesita y se cierra solo
//!   cuando no queda ninguna, o al apagar la opcion. No abre shells ni conoce lo que corre en ellas.
//! - En cada ventana, link.rs: un hilo que habla por ese pipe. Dice una sola cosa, si hay un comando
//!   corriendo o no, y recibe quienes estan (cover/people.rs).
//!
//! Lo que sale de la PC: apodo, aspecto, estado y codigo (`etherm_online::Hello`). El estado se dice tarde y
//! pocas veces (tell.rs).

mod host;
pub mod link;
mod pipe;
mod tell;

use std::net::{IpAddr, SocketAddr};

use crate::config::sections::online::Online;

pub use host::run;

/// Lo que hace falta para conectarse.
#[derive(Clone, Debug, PartialEq)]
struct Want {
    host: String,
    port: u16,
    code: String,
    name: String,
    look: u8,
}

/// Lo que falta o esta mal, dicho para settings. `Ok(None)`: apagado.
fn want(p: &Online) -> Result<Option<Want>, &'static str> {
    if !p.on {
        return Ok(None);
    }
    if p.address.trim().is_empty() {
        return Err("Server is empty: write the address your friend gave you");
    }
    let (host, port) = address(&p.address).ok_or("Server is not an address: use name or name:port")?;
    let name = etherm_online::clean_name(&p.name).ok_or("Nickname is empty: write how the others will read you")?;
    if p.code.trim().len() > etherm_online::CODE {
        return Err("Group code is too long");
    }
    Ok(Some(Want { host, port, code: p.code.trim().to_string(), name, look: p.look_index() }))
}

/// `nombre`, `nombre:puerto`, `1.2.3.4:puerto` o `[ipv6]:puerto`.
fn address(s: &str) -> Option<(String, u16)> {
    let s = s.trim();
    let s = s.strip_prefix("ws://").unwrap_or(s).trim_end_matches('/');
    if let Some((h, rest)) = s.strip_prefix('[').and_then(|r| r.split_once(']')) {
        h.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if rest.is_empty() { etherm_online::PORT } else { rest.strip_prefix(':')?.parse().ok()? };
        return Some((h.to_string(), port));
    }
    let (h, port) = match s.split_once(':') {
        Some((h, p)) => (h, p.parse().ok().filter(|p| *p != 0)?),
        None => (s, etherm_online::PORT),
    };
    let ok = !h.is_empty() && h.len() <= 253 && h.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c));
    ok.then(|| (h.to_string(), port))
}

/// Solo la red de Tailscale (y esta misma PC): ahi el camino va cifrado, y una direccion mal escrita no
/// le manda el codigo a cualquiera de internet.
fn reachable(a: &SocketAddr) -> bool {
    match a.ip() {
        IpAddr::V4(i) => i.is_loopback() || (i.octets()[0] == 100 && i.octets()[1] & 0xc0 == 64),
        IpAddr::V6(i) => i.is_loopback() || i.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// Como va, para settings y para las ventanas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Off,
    Trying,
    On,
    /// El nombre no lleva a la red de Tailscale (o Tailscale esta apagado).
    NotTailscale,
    Refused(etherm_online::No),
}

impl State {
    const ALL: [(State, &'static str); 8] = [
        (State::Off, "off"),
        (State::Trying, "trying"),
        (State::On, "on"),
        (State::NotTailscale, "not-tailscale"),
        (State::Refused(etherm_online::No::Code), "code"),
        (State::Refused(etherm_online::No::Full), "full"),
        (State::Refused(etherm_online::No::Version), "version"),
        (State::Refused(etherm_online::No::Message), "message"),
    ];

    fn word(self) -> &'static str {
        Self::ALL.iter().find(|(s, _)| *s == self).map_or("trying", |(_, w)| w)
    }

    fn parse(w: &str) -> Option<State> {
        Self::ALL.iter().find(|(_, x)| *x == w).map(|(s, _)| *s)
    }

    /// Para settings. Con ": " va en color de aviso (settings/draw.rs).
    pub fn say(self, people: usize) -> String {
        match self {
            State::Off => "Off. Etherm opens no connection.".into(),
            State::Trying => "No answer from the server yet. Etherm keeps trying on its own, less and less often.".into(),
            State::On if people < 2 => "Connected. Nobody else is online right now.".into(),
            State::On => format!("Connected. {people} online."),
            State::NotTailscale => "Not connected: that name does not lead to your Tailscale network. Is Tailscale on?".into(),
            State::Refused(etherm_online::No::Code) => "Not connected: the server did not take the group code.".into(),
            State::Refused(etherm_online::No::Full) => "Not connected: it is full. Etherm tries again on its own.".into(),
            State::Refused(etherm_online::No::Version) => "Not connected: the server is for another version of Etherm.".into(),
            State::Refused(etherm_online::No::Message) => "Not connected: the server did not understand Etherm.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (s, w) in [
            ("online-host", Some(("online-host", 7740))),
            (" host.example.ts.net:7000 ", Some(("host.example.ts.net", 7000))),
            ("ws://host:1/", Some(("host", 1))),
            ("127.0.0.1:9", Some(("127.0.0.1", 9))),
            ("[::1]:9", Some(("::1", 9))),
            ("[::1]", Some(("::1", 7740))),
            ("", None),
            ("host:0", None),
            ("host:99999", None),
            ("host/../x", None),
            ("user@host", None),
            ("host\r\nHost: x", None),
            ("https://host", None),
        ] {
            assert_eq!(address(s), w.map(|(h, p)| (h.to_string(), p)), "{s:?}");
        }
    }

    #[test]
    fn only_tailscale_and_this_pc() {
        for (a, ok) in [("100.64.0.1:1", true), ("100.127.255.1:1", true), ("127.0.0.1:1", true), ("[fd7a:115c:a1e0::1]:1", true), ("[::1]:1", true), ("100.128.0.1:1", false), ("100.63.0.1:1", false), ("192.168.1.9:1", false), ("8.8.8.8:1", false), ("[2001:db8::1]:1", false)] {
            assert_eq!(reachable(&a.parse().unwrap()), ok, "{a}");
        }
    }

    #[test]
    fn off_or_incomplete_wants_nothing() {
        let mut p = Online::default();
        assert_eq!(want(&p), Ok(None));
        p.on = true;
        assert!(want(&p).is_err());
        p.address = "host".into();
        assert!(want(&p).unwrap_err().contains("Nickname"));
        p.name = "  M\u{f6}ss! ".into();
        assert_eq!(want(&p).unwrap().unwrap().name, "Mss");
        for (s, w) in State::ALL {
            assert_eq!((State::parse(w), s.word()), (Some(s), w));
        }
    }
}
