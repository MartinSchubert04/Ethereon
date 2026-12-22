//! Enmascarado de la salida antes de que llegue al agente o a la auditoria.
//!
//! Dos pasadas: primero cada secreto del vault (tal cual y en base64), despues patrones
//! conocidos (claves privadas, JWT, `password=`, cabeceras Authorization, cadenas de
//! conexion con contrasena y prefijos de tokens comunes).
//!
//! Para lo que el agente sube por SFTP (`transfer.rs`) no se enmascara (romperia el archivo):
//! `secret_hits` y `has_private_key` dicen si lleva un secreto del vault o una clave, y en
//! ese caso no sale.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use regex::Regex;
use std::sync::OnceLock;
use zeroize::Zeroizing;

use crate::model::VaultData;

pub const MASK: &str = "***";
/// Desde cuantos caracteres el principio de un secreto cuenta como tal (menos coincidiria con
/// cualquier cosa).
const PARTIAL: usize = 4;

pub struct Masker {
    /// Ordenados de mas largo a mas corto: un secreto que contiene a otro se tapa entero.
    secrets: Vec<Zeroizing<String>>,
}

impl Masker {
    pub fn from_vault(v: &VaultData) -> Masker {
        let mut secrets: Vec<Zeroizing<String>> = Vec::new();
        let mut add = |s: &str| {
            let s = s.trim();
            // Algo de 3 letras taparia media salida; esos los cubren los patrones.
            if s.chars().count() >= 4 && !secrets.iter().any(|x| x.as_str() == s) {
                secrets.push(Zeroizing::new(s.to_string()));
            }
        };
        for c in &v.credentials {
            add(&c.passphrase);
            if c.secret.contains("-----BEGIN") || c.secret.contains("PuTTY-User-Key") {
                // Una clave: cada linea del cuerpo, por si se ve un pedazo.
                for line in c.secret.lines().filter(|l| l.len() >= 16 && !l.starts_with("-----")) {
                    add(line);
                }
            } else {
                add(&c.secret);
                // En base64, tambien con el salto de linea que le agrega `echo` antes de codificar.
                if c.secret.len() >= 6 {
                    add(&B64.encode(c.secret.as_bytes()));
                    add(&B64.encode(format!("{}\n", c.secret)));
                }
            }
        }
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        Masker { secrets }
    }

    pub fn mask(&self, text: &str) -> (String, usize) {
        let mut out = text.to_string();
        let mut hits = 0;
        for s in &self.secrets {
            let n = out.matches(s.as_str()).count();
            if n > 0 {
                hits += n;
                out = out.replace(s.as_str(), MASK);
            }
        }
        let (out, n) = mask_patterns(&out);
        (out, hits + n)
    }

    /// Enmascara `new` sabiendo lo que venia antes: un secreto que empieza en `before` y termina
    /// en `new` se tapa igual (quien lee por partes elige donde cortar). Devuelve solo lo nuevo;
    /// si lo nuevo cambia una linea que ya se habia visto, esa linea entera.
    pub fn mask_after(&self, before: &str, all: &str) -> (String, usize) {
        let (old, n_old) = self.mask(before);
        let (full, n) = self.mask(all);
        // `Username: ` pierde el espacio del final cuando termina la linea: no es un cambio.
        let new = match full.strip_prefix(old.as_str()).or_else(|| full.strip_prefix(old.trim_end_matches(' '))) {
            Some(new) => new.to_string(),
            None => {
                let same = old.bytes().zip(full.bytes()).take_while(|(a, b)| a == b).count();
                let line = full.as_bytes()[..same].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
                full[line..].to_string()
            }
        };
        (new, n.saturating_sub(n_old))
    }

    /// Cuantos bytes del final de `data` son el principio de un secreto que todavia no llego
    /// entero (o que quedo cortado): sueltos no se reconocen, asi que no se muestran.
    pub fn partial_tail(&self, data: &[u8]) -> usize {
        self.secrets
            .iter()
            .filter_map(|s| {
                let s = s.as_bytes();
                (PARTIAL..s.len()).rev().find(|&n| data.ends_with(&s[..n]))
            })
            .max()
            .unwrap_or(0)
    }

    /// Cuantas veces aparece un secreto del vault (tal cual o en base64) en `data`. Sobre
    /// bytes: sirve tambien para un archivo binario.
    pub fn secret_hits(&self, data: &[u8]) -> usize {
        self.secrets
            .iter()
            .map(|s| {
                let n = s.as_bytes();
                data.windows(n.len()).filter(|w| *w == n).count()
            })
            .sum()
    }
}

/// Tiene una clave privada (PEM, OpenSSH o PuTTY).
pub fn has_private_key(text: &str) -> bool {
    patterns()[..2].iter().any(|p| p.re.is_match(text))
}

struct Pat {
    re: Regex,
    rep: &'static str,
}

fn patterns() -> &'static [Pat] {
    static P: OnceLock<Vec<Pat>> = OnceLock::new();
    P.get_or_init(|| {
        let p = |re: &str, rep: &'static str| Pat { re: Regex::new(re).unwrap(), rep };
        vec![
            p(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)", "***PRIVATE KEY***"),
            p(r"PuTTY-User-Key-File-\d[^\n]*(?:\n[^\n]*){0,40}?Private-MAC:[^\n]*", "***PRIVATE KEY***"),
            p(r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", "***"),
            p(r"(?i)(authorization\s*:\s*)(?:(?:bearer|basic|token|digest)\s+)?[^\s]+", "${1}***"),
            p(r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}", "${1}***"),
            // El usuario puede faltar: `redis://:clave@host`.
            p(r"([A-Za-z][A-Za-z0-9+.-]*://[^:/\s@]*:)[^@\s/]+@", "${1}***@"),
            p(
                r#"(?i)\b([a-z0-9_.-]*(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key)[a-z0-9_.-]*["']?\s*[=:]\s*)("[^"\n]*"|'[^'\n]*'|[^\s,;&"']+)"#,
                "${1}***",
            ),
            // `DB_PASS=x`. Solo en mayusculas y despues de un `_` (o sola): `bypass: x` no es un secreto.
            p(r#"\b((?:[A-Z0-9_]*_)?(?:PASS|PASSPHRASE)["']?\s*[=:]\s*)("[^"\n]*"|'[^'\n]*'|[^\s,;&"']+)"#, "${1}***"),
            // El entorno de un contenedor en YAML o JSON: el nombre y el valor van en lineas distintas.
            p(
                r#"(?i)(["']?\bname["']?\s*:\s*["']?[a-z0-9_.-]*(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|_pass|passphrase)[a-z0-9_.-]*["']?\s*,?[ \t]*\r?\n?\s*["']?value["']?\s*:\s*)("[^"\n]*"|'[^'\n]*'|[^\s,}]+)"#,
                "${1}***",
            ),
            // Cisco y parecidos, en una linea de configuracion: `enable secret 5 $1$...`,
            // `username x privilege 15 password 7 0822455D0A16`, `key 7 ...`, comunidades SNMP.
            p(r"(?im)^(.*\b(?:secret|password|key)[ \t]+[05-9][ \t]+)\S+", "${1}***"),
            p(r"(?im)^([ \t]*(?:enable[ \t]+(?:secret|password)|snmp-server[ \t]+community)[ \t]+)\S+", "${1}***"),
            p(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}", "***"),
            p(r"\bgithub_pat_[A-Za-z0-9_]{20,}", "***"),
            p(r"\bsk-[A-Za-z0-9_-]{20,}", "***"),
            p(r"\bxox[abprs]-[A-Za-z0-9-]{10,}", "***"),
            p(r"\bAKIA[0-9A-Z]{16}\b", "***"),
            p(r"\bglpat-[A-Za-z0-9_-]{20,}", "***"),
            p(r"\bAIza[0-9A-Za-z_-]{35}", "***"),
        ]
    })
}

pub fn mask_patterns(text: &str) -> (String, usize) {
    let mut out = text.to_string();
    let mut hits = 0;
    for p in patterns() {
        let new = p.re.replace_all(&out, |c: &regex::Captures| {
            let mut to = String::new();
            c.expand(p.rep, &mut to);
            // Lo que ya estaba tapado no se cuenta dos veces.
            hits += (to != c[0]) as usize;
            to
        });
        if let std::borrow::Cow::Owned(new) = new {
            out = new;
        }
    }
    (out, hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Credential, CredentialKind};

    fn cred(secret: &str) -> Credential {
        Credential {
            id: "x".into(),
            kind: CredentialKind::Password,
            username: String::new(),
            secret: secret.into(),
            passphrase: String::new(),
            certificate: String::new(),
            note: String::new(),
        }
    }

    #[test]
    fn masks_vault_secrets() {
        let mut v = VaultData::default();
        v.credentials.push(cred("hunter2-very-secret"));
        let m = Masker::from_vault(&v);
        let (out, n) = m.mask("DB_PASS line: hunter2-very-secret\nother");
        assert_eq!(out, "DB_PASS line: ***\nother");
        assert_eq!(n, 1);
        let b64 = B64.encode("hunter2-very-secret");
        assert!(!m.mask(&b64).0.contains(&b64));
        // `echo secreto | base64` le suma un salto de linea.
        let b64 = B64.encode("hunter2-very-secret\n");
        assert_eq!(m.mask(&b64).0, MASK);
    }

    #[test]
    fn a_secret_cut_in_two_reads_is_still_masked() {
        let mut v = VaultData::default();
        v.credentials.push(cred("hunter2-very-secret"));
        let m = Masker::from_vault(&v);
        let after = |a: &str, b: &str| m.mask_after(a, &format!("{a}{b}")).0;
        assert_eq!(after("pw hunter2-ve", "ry-secret\nok"), "pw ***\nok");
        assert_eq!(after("one\ntwo ", "three\n"), "three\n");
        assert_eq!(after("a hunter2-very-secret b", " c"), " c");
        // Lo que llego hasta ahora es el principio del secreto: se guarda.
        assert_eq!(m.partial_tail(b"pw hunter2-ve"), 10);
        assert_eq!(m.partial_tail(b"pw hunter2-very-secret"), 0);
        assert_eq!(m.partial_tail(b"the hun"), 0);
    }

    #[test]
    fn finds_secrets_in_bytes() {
        let mut v = VaultData::default();
        v.credentials.push(cred("hunter2-very-secret"));
        let m = Masker::from_vault(&v);
        assert_eq!(m.secret_hits(b"\x00\x01hunter2-very-secret\xff"), 1);
        assert_eq!(m.secret_hits(B64.encode("hunter2-very-secret").as_bytes()), 1);
        assert_eq!(m.secret_hits(b"nothing here"), 0);
        assert!(has_private_key("x\n-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----"));
        assert!(!has_private_key("ssh-ed25519 AAAAC3Nza user@pc"));
    }

    #[test]
    fn masks_patterns() {
        for (input, leak) in [
            ("password=abc123xyz", "abc123xyz"),
            ("DB_PASSWORD: 'p@ss w0rd'", "p@ss w0rd"),
            ("Authorization: Bearer abcdefghijklmnop", "abcdefghijklmnop"),
            ("postgres://app:s3cr3tpass@db:5432/x", "s3cr3tpass"),
            ("token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abcdefghijk", "eyJzdWIiOiIxMjM0In0"),
            ("-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n-----END OPENSSH PRIVATE KEY-----", "b3BlbnNzaC1rZXk"),
            // Sin usuario.
            ("redis://:r3dispass@cache:6379/0", "r3dispass"),
            ("DB_PASS=abc123xyz", "abc123xyz"),
            ("export MYSQL_PASS='p@ss w0rd'", "p@ss w0rd"),
            // Kubernetes: nombre y valor en lineas distintas, en YAML y en JSON.
            ("    - name: DB_PASSWORD\n      value: abc123xyz\n", "abc123xyz"),
            ("{ \"name\": \"API_TOKEN\",\n  \"value\": \"abc123xyz\" }", "abc123xyz"),
            // Configuracion de switches y routers.
            ("enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0", "$1$mERr"),
            ("enable password abc123xyz", "abc123xyz"),
            ("username admin privilege 15 password 7 0822455D0A16", "0822455D0A16"),
            (" tacacs-server host 10.0.0.1 key 7 0822455D0A16", "0822455D0A16"),
            ("snmp-server community pr1vate RO", "pr1vate"),
            ("key ghp_abcdefghijklmnopqrstuvwxyz0123", "ghp_abcdefghijklmnopqrstuvwxyz0123"),
        ] {
            let (out, n) = mask_patterns(input);
            assert!(!out.contains(leak), "leaked {leak} in {out}");
            assert!(n > 0);
        }
        // Lo que se parece y no es un secreto queda como esta.
        for same in [
            "bypass: yes, compass=north",
            "    - name: LOG_LEVEL\n      value: debug",
            "    - name: DB_PASSWORD\n      valueFrom:\n        secretKeyRef:",
            "key 3 of 10, password for tester: ",
            "http://web:8080/a@b",
            "enable\nshow snmp-server status",
        ] {
            assert_eq!(mask_patterns(same).0, same);
        }
        assert_eq!(mask_patterns("total 48\ndrwxr-xr-x 2 root").0, "total 48\ndrwxr-xr-x 2 root");
    }
}
