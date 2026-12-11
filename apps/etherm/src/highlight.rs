//! Resaltado de la salida, el mismo de la terminal de Ethereon (src/lib/highlight.ts): IPs, MACs,
//! URLs, errores, avisos, exitos, horas, rutas y los prompts de PowerShell y bash.
//!
//! Solo pinta texto que llego sin color propio (letra y fondo por defecto): lo que ya trae colores
//! (ls --color, git, el prompt de oh-my-posh, lo que escribe PSReadLine) no se toca, ni la pantalla
//! alternativa (vim, htop, less). No cambia el texto: lo copiado sigue siendo texto plano.

use regex::{Regex, RegexSet};

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Dim,
}

struct Rule {
    re: Regex,
    tone: Tone,
    /// Pintar solo este grupo.
    group: usize,
    /// La coincidencia tiene que tener algun digito (para que "Bad::" no parezca una IPv6).
    digit: bool,
}

pub struct Highlighter {
    rules: Vec<Rule>,
    /// Todas las reglas juntas: una sola pasada dice cuales aparecen en la linea (casi siempre
    /// ninguna o una o dos), y solo esas se buscan de verdad.
    set: RegexSet,
    /// Rangos ya calculados por texto de linea: entre un cuadro y el siguiente cambian una o dos
    /// lineas y pasar las reglas por las 44 costaba ~3 ms por cuadro (docs/etherm-perf.md). Se
    /// vacia cuando junta `CACHE` lineas.
    cache: std::cell::RefCell<std::collections::HashMap<String, Vec<(usize, usize, Tone)>>>,
}

const CACHE: usize = 1024;

/// El resaltado de una pestaña con la shell `shell` (el nombre de `pty::Shell`). Hoy solo depende
/// de la shell; la config (`[highlight]`) la agrega el paquete C.
pub fn for_shell(shell: &str, _cfg: &crate::config::Config) -> Highlighter {
    Highlighter::new(profile(shell))
}

/// Perfil de cada shell: bash y WSL son Linux; PowerShell, cmd y el resto, Windows.
pub fn profile(shell: &str) -> Profile {
    match shell {
        "bash" | "wsl" => Profile::Linux,
        _ => Profile::Windows,
    }
}

/// Perfil: Windows (PowerShell, cmd) o Linux (bash, WSL).
#[derive(Clone, Copy, PartialEq)]
pub enum Profile {
    Windows,
    Linux,
}

fn r(src: &str, tone: Tone, ci: bool) -> Rule {
    let src = if ci { format!("(?i){src}") } else { src.to_string() };
    Rule { re: Regex::new(&src).expect("regla de resaltado"), tone, group: 0, digit: false }
}

fn rg(src: &str, tone: Tone, ci: bool, group: usize) -> Rule {
    Rule { group, ..r(src, tone, ci) }
}

impl Highlighter {
    pub fn new(profile: Profile) -> Self {
        use Tone::*;
        let mut rules = match profile {
            Profile::Windows => vec![
                r(r"^PS [A-Za-z]:\\[^>]*>|^[A-Za-z]:\\[^>]*>", Green, false),
                r(r"\b\w*(?:Exception|Error)\b|Access is denied|Acceso denegado|CategoryInfo|FullyQualifiedErrorId|is not recognized|Cannot find|does not exist|No se encuentra|no existe", Red, true),
                r(r"^\s*\+\s*~+.*$|^\s*At line:\d+.*$", Dim, false),
                r(r"Request timed out|Destination host unreachable|General failure|Media disconnected|Tiempo de espera agotado|Host de destino inaccesible|Medios desconectados", Red, true),
                r(r"Reply from|Respuesta desde", Green, true),
                r(r"\bTTL=\d+|\btime[=<]\d+ms|\btiempo[=<]\d+ms", Cyan, true),
                r(r#"\b[A-Za-z]:\\[^\s"'<>|*?:)]*"#, Blue, false),
            ],
            Profile::Linux => vec![
                r(r"^[\w.\-]+@[\w.\-]+:[^\s$#]*#", Red, false),
                r(r"^[\w.\-]+@[\w.\-]+:[^\s$#]*\$", Green, false),
                r(r"\b(?:ERROR|ERR|CRIT(?:ICAL)?|FATAL|EMERG|ALERT|PANIC)\b", Red, false),
                r(r"\bWARN(?:ING)?\b", Yellow, false),
                r(r"\bINFO\b|\bNOTICE\b", Green, false),
                r(r"\bDEBUG\b|\bTRACE\b", Dim, false),
                r(r"^\s*(?:Loaded|Active|Main PID|Tasks|Memory|CPU|CGroup|Docs):", Dim, false),
                r(r"active \(running\)|active \(exited\)", Green, false),
                r(r"inactive \(dead\)", Yellow, false),
                r(r"^[-dlcbps][rwxsStT-]{9}[.+@]?", Dim, false),
                r(r"\b(?:eth|ens|enp\w*|eno|wlan|wlp\w*|docker|br|veth\w*|bond|tun|tap|wg|tailscale)\d+\b|\blo\b", Magenta, true),
                rg(r#"(?:^|[\s="'(])(/(?:[\w.\-@+]+/?)+)"#, Blue, false, 1),
            ],
        };
        rules.extend([
            r(r#"https?://[^\s"'<>]+"#, Blue, true),
            r(r"\b[0-9a-f]{2}(?:[:-][0-9a-f]{2}){5}\b|\b[0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4}\b", Magenta, true),
            r(r"\b(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3}(?:/\d{1,2})?\b", Cyan, true),
            Rule { digit: true, ..r(r"\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b|\b(?:[0-9a-f]{1,4}:){1,6}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*)?(?:/\d{1,3})?", Cyan, true) },
            r(r"\b(?:error|errors|fail(?:ed|ure|ing)?|denied|refused|invalid|fatal|critical|unreachable|timed? ?out|not found|no such|unknown host|bad|corrupt(?:ed)?|abort(?:ed)?)\b", Red, true),
            r(r"\b(?:warn(?:ing)?|deprecated|retry(?:ing)?|degraded|disabled|expir(?:ed|es|ing))\b", Yellow, true),
            r(r"\b(?:ok|success(?:ful(?:ly)?)?|succeeded|connected|established|enabled|healthy|passed|done|complete(?:d)?|reachable)\b", Green, true),
            r(r"\b\d{1,2}:\d{2}:\d{2}(?:\.\d+)?\b", Dim, false),
        ]);
        let set = RegexSet::new(rules.iter().map(|r| r.re.as_str())).expect("reglas de resaltado");
        Self { rules, set, cache: Default::default() }
    }

    /// Rangos (en bytes de `text`) a pintar: no se pisan, gana la primera regla.
    pub fn spans(&self, text: &str, out: &mut Vec<(usize, usize, Tone)>) {
        let mut cache = self.cache.borrow_mut();
        if let Some(hit) = cache.get(text) {
            out.clear();
            out.extend_from_slice(hit);
            return;
        }
        self.spans_uncached(text, out);
        if cache.len() >= CACHE {
            cache.clear();
        }
        cache.insert(text.to_string(), out.clone());
    }

    fn spans_uncached(&self, text: &str, out: &mut Vec<(usize, usize, Tone)>) {
        out.clear();
        if text.trim().is_empty() {
            return;
        }
        let hits = self.set.matches(text);
        if !hits.matched_any() {
            return;
        }
        for i in hits.iter() {
            let rule = &self.rules[i];
            let mut push = |s: usize, e: usize, m: &str| {
                if e <= s || (rule.digit && !m.bytes().any(|b| b.is_ascii_digit())) || out.iter().any(|&(a, b, _)| s < b && a < e) {
                    return;
                }
                out.push((s, e, rule.tone));
            };
            if rule.group == 0 {
                for m in rule.re.find_iter(text) {
                    push(m.start(), m.end(), m.as_str());
                }
            } else {
                for caps in rule.re.captures_iter(text) {
                    if let Some(m) = caps.get(rule.group) {
                        push(m.start(), m.end(), m.as_str());
                    }
                }
            }
            if out.len() >= 24 {
                out.truncate(24);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_common_things() {
        let h = Highlighter::new(Profile::Windows);
        let mut out = vec![];
        let t = "Reply from 192.168.1.10: bytes=32 time<1ms TTL=64";
        h.spans(t, &mut out);
        let got: Vec<&str> = out.iter().map(|&(s, e, _)| &t[s..e]).collect();
        assert!(got.contains(&"Reply from"));
        assert!(got.contains(&"192.168.1.10"));
        assert!(got.contains(&"TTL=64"));
        h.spans("Get-Item: Cannot find path 'C:\\nada' because it does not exist.", &mut out);
        assert!(out.iter().any(|s| s.2 == Tone::Red));
        h.spans("[IO.Path]::Bad::Combine", &mut out);
        assert!(!out.iter().any(|s| s.2 == Tone::Cyan));
    }
}
