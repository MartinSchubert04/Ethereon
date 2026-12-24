//! `[online]`: verse con amigos en un cover online (online/, docs/etherm-online.md). Vale para
//! cualquier diseño con `"people": true`; que cover se usa se elige en Cover, como siempre.
//! Apagado de fabrica y sin ninguna direccion: hasta que se prende y se escribe una, Etherm no abre
//! ninguna conexion ni el proceso que la tiene.

use crate::config::schema::settings;

settings! {
    /// [online]
    pub struct Online in online, section Online {
        on: bool = false, Kind::Bool, apply NONE,
            "Connect with friends", "Connects to your group's server over Tailscale, so covers that draw people show who is online. It sends your nickname, your look and one of three states (here, busy, away), with a delay. Never commands, folders, titles, hosts or your user name.", since "0.23.0";
        address: String = String::new(), Kind::Text, apply NONE,
            "Server", "The Tailscale name or address of the server, as the friend who runs it gave it to you. The port is 7740 unless you add another (name:port).", since "0.23.0";
        code: String = String::new(), Kind::Text, apply NONE,
            "Group code", "Only if the server asks for one. It is saved as plain text in etherm.toml: do not use a password you use elsewhere.", since "0.23.0";
        name: String = String::new(), Kind::Text, apply NONE,
            "Nickname", "What the others read: up to 16 plain letters, numbers, spaces, dots, dashes or underscores.", since "0.23.0";
        look: u8 = 1, Kind::Int { min: 1, max: 6, step: 1, unit: "" }, apply NONE,
            "Look", "Which figure you are. Each cover draws its own six.", since "0.23.0";
        hide: String = String::new(), Kind::Text, apply NONE,
            "Hide", "Nicknames you do not want to see, separated by commas. Only on this PC; they are not told.", since "0.23.0";
    }
}

impl Online {
    /// Desde 0, como viaja y como lo ve el shader.
    pub fn look_index(&self) -> u8 {
        self.look.clamp(1, etherm_online::LOOKS) - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_are_the_ones_of_the_service() {
        let s = SETTINGS.iter().flat_map(|s| s.iter()).find(|s| s.key == "online.look").unwrap();
        assert!(matches!(s.kind, crate::config::schema::Kind::Int { min: 1, max, .. } if max == etherm_online::LOOKS as i64));
        let look = |look| Online { look, ..Default::default() }.look_index();
        assert_eq!((look(0), look(1), look(6), look(99)), (0, 0, 5, 5));
    }

    #[test]
    fn off_and_empty_by_default() {
        let p = Online::default();
        assert!(!p.on && p.address.is_empty() && p.code.is_empty() && p.name.is_empty());
    }
}
