//! Resaltado de la salida, el mismo de la terminal de Ethereon (src/lib/highlight.ts): IPs, MACs,
//! URLs, errores, avisos, exitos, horas, rutas, los prompts de PowerShell y bash y, con el perfil
//! de red, lo de los switches y routers (prompts de equipo, syslog de IOS, estados de interfaz,
//! contadores, lineas de configuracion).
//!
//! Solo pinta texto que llego sin color propio (letra y fondo por defecto): lo que ya trae colores
//! (ls --color, git, el prompt de oh-my-posh, lo que escribe PSReadLine) no se toca, ni la pantalla
//! alternativa (vim, htop, less). No cambia el texto: lo copiado sigue siendo texto plano.
//!
//! La config (`[highlight]`, config/sections/terminal.rs) elige el perfil, prende o apaga cada
//! grupo de reglas, cambia el color de cada tono y agrega reglas propias (antes de las de
//! siempre, con letra, fondo, negrita, cursiva y subrayado). Sin config: las reglas y colores de
//! etherm-v0.3.0, en el mismo orden.

use regex::{Regex, RegexSet};

use crate::config::sections::terminal::{has_capitals, Case, HlProfile, Ink, Underline};
use crate::config::{ColorRef, Config, Palette};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Dim,
}

const TONES: [Tone; 7] = [Tone::Red, Tone::Green, Tone::Yellow, Tone::Blue, Tone::Magenta, Tone::Cyan, Tone::Dim];

/// Grupos de reglas incorporadas (`[highlight.groups]`): una regla va si todos los suyos estan
/// prendidos.
mod g {
    pub const PROMPT: u32 = 1;
    pub const ERROR: u32 = 2;
    pub const WARNING: u32 = 4;
    pub const SUCCESS: u32 = 8;
    pub const IP: u32 = 16;
    pub const MAC: u32 = 32;
    pub const URL: u32 = 64;
    pub const TIME: u32 = 128;
    pub const PATH: u32 = 256;
    pub const PING: u32 = 512;
    pub const IFACE: u32 = 1024;
    pub const SYSTEMD: u32 = 2048;
    pub const PERMS: u32 = 4096;
    pub const LOGLEVEL: u32 = 8192;
    pub const NETWORK: u32 = 16384;
}

/// Los grupos prendidos en la config.
fn groups(cfg: &Config) -> u32 {
    let h = &cfg.highlight_groups;
    let pairs = [
        (h.prompt, g::PROMPT),
        (h.error, g::ERROR),
        (h.warning, g::WARNING),
        (h.success, g::SUCCESS),
        (h.ip, g::IP),
        (h.mac, g::MAC),
        (h.url, g::URL),
        (h.time, g::TIME),
        (h.path, g::PATH),
        (h.ping, g::PING),
        (h.iface, g::IFACE),
        (h.systemd, g::SYSTEMD),
        (h.perms, g::PERMS),
        (h.loglevel, g::LOGLEVEL),
        (h.network, g::NETWORK),
    ];
    pairs.iter().filter(|p| p.0).fold(0, |a, p| a | p.1)
}

/// Como se pinta un rango: los 7 primeros son los tonos (solo la letra); despues, las reglas del
/// usuario.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    pub fg: Option<Ink>,
    pub bg: Option<Ink>,
    /// `render::BOLD | render::ITALIC`.
    pub style: u8,
    /// Bits de subrayado de `render::flag`.
    pub ul: u32,
}

struct Rule {
    re: Regex,
    paint: u16,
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
    cache: std::cell::RefCell<std::collections::HashMap<String, Vec<(usize, usize, u16)>>>,
    pub paints: Vec<Paint>,
    /// `[highlight.tones]`: el color de cada tono (None: el de siempre, ver `tone_color`).
    pub tones: [Option<ColorRef>; 7],
    /// Apagado (`[highlight] enabled = false`): no pinta nada y no compila nada.
    pub off: bool,
}

const CACHE: usize = 1024;

/// El resaltado de una pestaña con la shell `shell` (el nombre de `pty::Shell`) y la config. Es
/// el unico lugar donde se arman (al arrancar en otro hilo, pestaña nueva, Ctrl+Shift+H, recarga).
pub fn for_shell(shell: &str, cfg: &Config) -> Highlighter {
    build(shell, cfg, cfg.highlight.enabled)
}

/// Ctrl+Shift+H: apaga el de la pestaña o lo prende (aunque la config lo tenga apagado).
pub fn toggle(cur: &mut Option<Highlighter>, shell: &str, cfg: &Config) {
    *cur = match cur {
        Some(h) if !h.off => None,
        _ => Some(build(shell, cfg, true)),
    };
}

/// Perfil de cada shell: bash y WSL son Linux; PowerShell, cmd y el resto, Windows.
pub fn profile(shell: &str) -> Profile {
    match shell {
        "bash" | "wsl" => Profile::Linux,
        _ => Profile::Windows,
    }
}

/// Perfil: Windows (PowerShell, cmd), Linux (bash, WSL) o equipos de red.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Profile {
    Windows,
    Linux,
    Network,
}

/// Una regla incorporada antes de compilar: fuente, tono, sin mayusculas, grupo de captura, si
/// tiene que tener un digito y sus grupos de la config.
struct Src {
    src: &'static str,
    tone: Tone,
    ci: bool,
    group: usize,
    digit: bool,
    groups: u32,
}

const fn s(src: &'static str, tone: Tone, ci: bool, groups: u32) -> Src {
    Src { src, tone, ci, group: 0, digit: false, groups }
}

const fn sg(src: &'static str, tone: Tone, ci: bool, group: usize, groups: u32) -> Src {
    Src { src, tone, ci, group, digit: false, groups }
}

use Tone::*;

const WINDOWS: &[Src] = &[
    s(r"^PS [A-Za-z]:\\[^>]*>|^[A-Za-z]:\\[^>]*>", Green, false, g::PROMPT),
    s(r"\b\w*(?:Exception|Error)\b|Access is denied|Acceso denegado|CategoryInfo|FullyQualifiedErrorId|is not recognized|Cannot find|does not exist|No se encuentra|no existe", Red, true, g::ERROR),
    s(r"^\s*\+\s*~+.*$|^\s*At line:\d+.*$", Dim, false, g::ERROR),
    s(r"Request timed out|Destination host unreachable|General failure|Media disconnected|Tiempo de espera agotado|Host de destino inaccesible|Medios desconectados", Red, true, g::PING),
    s(r"Reply from|Respuesta desde", Green, true, g::PING),
    s(r"\bTTL=\d+|\btime[=<]\d+ms|\btiempo[=<]\d+ms", Cyan, true, g::PING),
    s(r#"\b[A-Za-z]:\\[^\s"'<>|*?:)]*"#, Blue, false, g::PATH),
];

const LINUX: &[Src] = &[
    s(r"^[\w.\-]+@[\w.\-]+:[^\s$#]*#", Red, false, g::PROMPT),
    s(r"^[\w.\-]+@[\w.\-]+:[^\s$#]*\$", Green, false, g::PROMPT),
    s(r"\b(?:ERROR|ERR|CRIT(?:ICAL)?|FATAL|EMERG|ALERT|PANIC)\b", Red, false, g::LOGLEVEL),
    s(r"\bWARN(?:ING)?\b", Yellow, false, g::LOGLEVEL),
    s(r"\bINFO\b|\bNOTICE\b", Green, false, g::LOGLEVEL),
    s(r"\bDEBUG\b|\bTRACE\b", Dim, false, g::LOGLEVEL),
    s(r"^\s*(?:Loaded|Active|Main PID|Tasks|Memory|CPU|CGroup|Docs):", Dim, false, g::SYSTEMD),
    s(r"active \(running\)|active \(exited\)", Green, false, g::SYSTEMD),
    s(r"inactive \(dead\)", Yellow, false, g::SYSTEMD),
    s(r"^[-dlcbps][rwxsStT-]{9}[.+@]?", Dim, false, g::PERMS),
    s(r"\b(?:eth|ens|enp\w*|eno|wlan|wlp\w*|docker|br|veth\w*|bond|tun|tap|wg|tailscale)\d+\b|\blo\b", Magenta, true, g::IFACE),
    sg(r#"(?:^|[\s="'(])(/(?:[\w.\-@+]+/?)+)"#, Blue, false, 1, g::PATH),
];

/// Los equipos de red, de Ethereon (`NETWORK` en highlight.ts).
const NETWORK: &[Src] = &[
    // Prompt de equipo: Switch#, Router(config-if)#, AP>, <Huawei>, [MikroTik] >
    s(r"^\s*(?:[\w.\-/@:]+(?:\([\w\-./]+\))?[#>]|<[\w.\-]+>|\[[\w.\-@ ]+\]\s?>)", Green, false, g::NETWORK | g::PROMPT),
    // Syslog de IOS: %LINK-3-UPDOWN; severidad 0-3 rojo, 4 amarillo, 5-7 azul.
    s(r"%[A-Z0-9_]+-[0-3]-[A-Z0-9_]+", Red, false, g::NETWORK | g::LOGLEVEL),
    s(r"%[A-Z0-9_]+-4-[A-Z0-9_]+", Yellow, false, g::NETWORK | g::LOGLEVEL),
    s(r"%[A-Z0-9_]+-[5-7]-[A-Z0-9_]+", Blue, false, g::NETWORK | g::LOGLEVEL),
    // Errores de la CLI: "% Invalid input detected", "% Incomplete command".
    s(r"^\s*%\s.*$", Red, false, g::NETWORK | g::ERROR),
    // Separadores y comentarios de configuracion.
    s(r"^\s*!.*$", Dim, false, g::NETWORK),
    // Contadores en cero: atenuados (los distintos de cero van en rojo, mas abajo).
    s(r"\b0\s+(?:input |output )?(?:errors|crc|runts|giants|throttles|collisions|interface resets|drops?|discards?|overruns?|ignored|late collision|frame|abort|underruns)\b", Dim, true, g::NETWORK),
    s(r"administratively down", Yellow, true, g::NETWORK),
    s(r"\b(?:down|notconnect|not connected|err-disabled|errdisable|blocking|inactive|suspended|lost|flapping|mismatch|collisions?|crc)\b", Red, true, g::NETWORK),
    s(r"\b(?:up|forwarding|full|full-duplex|a-full|learning|designated)\b", Green, true, g::NETWORK),
    s(r"\b(?:half|half-duplex|a-half|listening|init|exstart|exchange|loading|active|idle|connect)\b", Yellow, true, g::NETWORK),
    s(r"\b[1-9]\d*\s+(?:input errors|output errors|crc|runts|giants|throttles|collisions|interface resets|drops?|discards?|overruns?|ignored|late collision)\b", Red, true, g::NETWORK),
    // Interfaces: Gi1/0/24, GigabitEthernet0/1, Te1/1/1, Po10, Vlan20, Lo0, ge-0/0/0, ether1.
    s(r"\b(?:(?:Gi(?:gabitEthernet)?|Fa(?:stEthernet)?|Te(?:nGigabitEthernet)?|Twe(?:ntyFiveGigE)?|Fo(?:rtyGigabitEthernet)?|Hu(?:ndredGigE)?|Eth(?:ernet)?|Po(?:rt-channel)?|Vl(?:an)?|Lo(?:opback)?|Tu(?:nnel)?|Se(?:rial)?|BDI|BVI|Dot11Radio|mgmt|Null|Wlan-GigabitEthernet)\s?\d+(?:[/:.]\d+)*|(?:ge|xe|et|ae)-\d+(?:/\d+)*(?:\.\d+)?|(?:ether|sfp-sfpplus|bridge|wlan)\d+)\b", Magenta, true, g::NETWORK | g::IFACE),
    // Lineas de configuracion: lo que va al principio (sin (?i): "Interface" de un encabezado no cuenta).
    sg(r"^\s*(no\s+shutdown)\b", Green, false, 1, g::NETWORK),
    sg(r"^\s*(shutdown)\s*$", Red, false, 1, g::NETWORK),
    sg(r"^\s*((?:no\s+)?(?:interface|router|vlan|ip|ipv6|hostname|line|username|snmp-server|logging|ntp|spanning-tree|switchport|channel-group|access-list|route-map|prefix-list|aaa|crypto|banner|service|enable|network|neighbor|address-family|vrf|class-map|policy-map|object-group|exit-address-family|end|exit))\b", Blue, false, 1, g::NETWORK),
    sg(r"^\s*description\s+(.+)$", Yellow, true, 1, g::NETWORK),
];

const COMMON: &[Src] = &[
    s(r#"https?://[^\s"'<>]+"#, Blue, true, g::URL),
    s(r"\b[0-9a-f]{2}(?:[:-][0-9a-f]{2}){5}\b|\b[0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4}\b", Magenta, true, g::MAC),
    s(r"\b(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3}(?:/\d{1,2})?\b", Cyan, true, g::IP),
    Src { digit: true, ..s(r"\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b|\b(?:[0-9a-f]{1,4}:){1,6}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*)?(?:/\d{1,3})?", Cyan, true, g::IP) },
    s(r"\b(?:error|errors|fail(?:ed|ure|ing)?|denied|refused|invalid|fatal|critical|unreachable|timed? ?out|not found|no such|unknown host|bad|corrupt(?:ed)?|abort(?:ed)?)\b", Red, true, g::ERROR),
    s(r"\b(?:warn(?:ing)?|deprecated|retry(?:ing)?|degraded|disabled|expir(?:ed|es|ing))\b", Yellow, true, g::WARNING),
    s(r"\b(?:ok|success(?:ful(?:ly)?)?|succeeded|connected|established|enabled|healthy|passed|done|complete(?:d)?|reachable)\b", Green, true, g::SUCCESS),
    s(r"\b\d{1,2}:\d{2}:\d{2}(?:\.\d+)?\b", Dim, false, g::TIME),
];

/// Las reglas incorporadas de un perfil, en orden: las de la shell, las de red (si van) y las
/// comunes.
fn builtins(p: Profile, network: bool) -> impl Iterator<Item = &'static Src> {
    let shell: &[Src] = match p {
        Profile::Windows => WINDOWS,
        Profile::Linux => LINUX,
        Profile::Network => &[],
    };
    let net: &[Src] = if network || p == Profile::Network { NETWORK } else { &[] };
    shell.iter().chain(net).chain(COMMON)
}

fn build(shell: &str, cfg: &Config, on: bool) -> Highlighter {
    use crate::render::{flag, BOLD, ITALIC};
    let paints: Vec<Paint> = TONES.iter().map(|t| Paint { fg: Some(Ink::Tone(*t)), bg: None, style: 0, ul: 0 }).collect();
    let h = &cfg.highlight_tones;
    let tones = [h.red, h.green, h.yellow, h.blue, h.magenta, h.cyan, h.dim].map(|t| t.get().copied());
    let mut hl = Highlighter { rules: Vec::new(), set: RegexSet::empty(), cache: Default::default(), paints, tones, off: !on };
    if !on {
        return hl;
    }
    let mut srcs: Vec<String> = Vec::new();
    // Las del usuario, primero.
    let mine = |u: &&crate::config::sections::terminal::HlRule| u.enabled && (u.shells.is_empty() || u.shells.iter().any(|s| s.eq_ignore_ascii_case(shell)));
    for u in cfg.highlight.rule.0.iter().filter(mine) {
        let ul = match u.underline {
            Underline::Off => 0,
            Underline::Single => flag::UNDERLINE,
            Underline::Double => flag::DOUBLE,
            Underline::Curl => flag::CURL,
            Underline::Dotted => flag::DOTTED,
            Underline::Dashed => flag::DASHED,
        };
        let style = if u.bold { BOLD } else { 0 } | if u.italic { ITALIC } else { 0 };
        hl.paints.push(Paint { fg: u.fg, bg: u.bg, style, ul });
        // El conjunto no ve las opciones con que se compilo la regla: el caso va en la fuente.
        let ci = match u.case {
            Case::Smart => !has_capitals(&u.regex),
            Case::Sensitive => false,
            Case::Insensitive => true,
        };
        srcs.push(if ci { format!("(?i:{})", u.regex) } else { u.regex.clone() });
        hl.rules.push(Rule { re: u.re.clone(), paint: (hl.paints.len() - 1) as u16, group: u.group, digit: false });
    }
    let p = match cfg.highlight.profile {
        HlProfile::Auto => profile(shell),
        HlProfile::Windows => Profile::Windows,
        HlProfile::Linux => Profile::Linux,
        HlProfile::Network => Profile::Network,
    };
    let on_groups = groups(cfg);
    // En el perfil de red sus reglas van aunque el grupo "network" este apagado.
    let needs = |gr: u32| if p == Profile::Network { gr & !g::NETWORK } else { gr };
    for b in builtins(p, on_groups & g::NETWORK != 0) {
        if needs(b.groups) & !on_groups != 0 {
            continue;
        }
        let src = if b.ci { format!("(?i){}", b.src) } else { b.src.to_string() };
        let re = Regex::new(&src).expect("regla de resaltado");
        hl.rules.push(Rule { re, paint: TONES.iter().position(|t| *t == b.tone).unwrap() as u16, group: b.group, digit: b.digit });
        srcs.push(src);
    }
    hl.set = RegexSet::new(&srcs).unwrap_or_else(|_| RegexSet::empty());
    hl
}

/// El color de un tono: el de `[highlight.tones]` o el de siempre (los brillantes sobre fondo
/// oscuro, los normales sobre claro; el gris es ansi:8).
pub fn tone_color(t: Tone, pal: &Palette, tones: &[Option<ColorRef>; 7]) -> u32 {
    let i = TONES.iter().position(|x| *x == t).unwrap_or(0);
    if let Some(c) = &tones[i] {
        return crate::config::resolve_color(c, pal);
    }
    let o = if crate::view::luma(pal.bg) < 0.5 { 8 } else { 0 };
    match t {
        Tone::Dim => pal.ansi[8],
        _ => pal.ansi[1 + i + o],
    }
}

/// Un color de una regla con la paleta de ahora.
pub fn ink_color(i: &Ink, pal: &Palette, tones: &[Option<ColorRef>; 7]) -> u32 {
    match i {
        Ink::Tone(t) => tone_color(*t, pal, tones),
        Ink::Color(c) => crate::config::resolve_color(c, pal),
    }
}

/// Un rango ya resuelto (para el probador de reglas de la interfaz de settings).
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct Span {
    /// Bytes de la linea.
    pub start: usize,
    pub end: usize,
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    /// Bits de subrayado de `render::flag`.
    pub underline: u32,
}

/// Los rangos que pinta la config en `line` para la shell `shell` (el probador de reglas del
/// paquete A2). Arma un `Highlighter` por llamada: para probar muchas lineas, `Highlighter::test`.
#[allow(dead_code)]
pub fn test_spans(cfg: &Config, shell: &str, pal: &Palette, line: &str) -> Vec<Span> {
    build(shell, cfg, true).test(line, pal)
}

impl Highlighter {
    #[cfg(test)]
    pub fn new(profile: Profile) -> Self {
        let mut cfg = Config::default();
        cfg.highlight.profile = match profile {
            Profile::Windows => HlProfile::Windows,
            Profile::Linux => HlProfile::Linux,
            Profile::Network => HlProfile::Network,
        };
        build("", &cfg, true)
    }

    /// Los rangos de `line`, resueltos con la paleta.
    #[allow(dead_code)]
    pub fn test(&self, line: &str, pal: &Palette) -> Vec<Span> {
        let mut out = Vec::new();
        self.spans(line, &mut out);
        out.iter()
            .map(|&(s, e, p)| {
                let p = &self.paints[p as usize];
                Span {
                    start: s,
                    end: e,
                    fg: p.fg.map(|i| ink_color(&i, pal, &self.tones)),
                    bg: p.bg.map(|i| ink_color(&i, pal, &self.tones)),
                    bold: p.style & crate::render::BOLD != 0,
                    italic: p.style & crate::render::ITALIC != 0,
                    underline: p.ul,
                }
            })
            .collect()
    }

    /// Rangos (en bytes de `text`) a pintar, con su `Paint`: no se pisan, gana la primera regla.
    pub fn spans(&self, text: &str, out: &mut Vec<(usize, usize, u16)>) {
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

    fn spans_uncached(&self, text: &str, out: &mut Vec<(usize, usize, u16)>) {
        out.clear();
        if self.off || text.trim().is_empty() {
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
                out.push((s, e, rule.paint));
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
    use crate::config::file::parse;

    fn tone(h: &Highlighter, p: u16) -> Option<Tone> {
        match h.paints[p as usize].fg {
            Some(Ink::Tone(t)) if p < 7 => Some(t),
            _ => None,
        }
    }

    fn got<'a>(h: &Highlighter, t: &'a str) -> Vec<(&'a str, Option<Tone>)> {
        let mut out = vec![];
        h.spans(t, &mut out);
        out.iter().map(|&(s, e, p)| (&t[s..e], tone(h, p))).collect()
    }

    #[test]
    fn finds_common_things() {
        let h = Highlighter::new(Profile::Windows);
        let g = got(&h, "Reply from 192.168.1.10: bytes=32 time<1ms TTL=64");
        let words: Vec<&str> = g.iter().map(|x| x.0).collect();
        assert!(words.contains(&"Reply from"));
        assert!(words.contains(&"192.168.1.10"));
        assert!(words.contains(&"TTL=64"));
        assert!(got(&h, "Get-Item: Cannot find path 'C:\\nada' because it does not exist.").iter().any(|s| s.1 == Some(Tone::Red)));
        assert!(!got(&h, "[IO.Path]::Bad::Combine").iter().any(|s| s.1 == Some(Tone::Cyan)));
    }

    /// Sin config: las reglas de etherm-v0.3.0, las mismas fuentes en el mismo orden.
    #[test]
    fn defaults_are_the_old_rules() {
        let cfg = Config::default();
        let w = for_shell("pwsh", &cfg);
        let l = for_shell("bash", &cfg);
        assert_eq!(w.rules.len(), 7 + 8);
        assert_eq!(l.rules.len(), 12 + 8);
        let srcs = |h: &Highlighter| h.rules.iter().map(|r| r.re.as_str().to_string()).collect::<Vec<_>>();
        let ws = srcs(&w);
        assert_eq!(ws[0], r"^PS [A-Za-z]:\\[^>]*>|^[A-Za-z]:\\[^>]*>");
        assert!(ws[1].starts_with(r"(?i)\b\w*(?:Exception|Error)\b"));
        assert_eq!(ws[7], r#"(?i)https?://[^\s"'<>]+"#);
        assert_eq!(ws[14], r"\b\d{1,2}:\d{2}:\d{2}(?:\.\d+)?\b");
        let ls = srcs(&l);
        assert_eq!(ls[11], r#"(?:^|[\s="'(])(/(?:[\w.\-@+]+/?)+)"#);
        assert_eq!(l.rules[11].group, 1);
        assert!(w.rules[10].digit && w.rules.iter().filter(|r| r.digit).count() == 1);
        // Los tonos: los de siempre.
        let pal = crate::config::load().1.palette;
        assert_eq!(tone_color(Tone::Red, &pal, &w.tones), pal.ansi[9]);
        assert_eq!(tone_color(Tone::Dim, &pal, &w.tones), pal.ansi[8]);
    }

    #[test]
    fn groups_profile_and_tones() {
        let (cfg, issues) = parse("[highlight.groups]\nip = false\nnetwork = true\n[highlight.tones]\nred = '#ff0000'\n");
        assert!(issues.is_empty(), "{issues:?}");
        let h = for_shell("pwsh", &cfg);
        assert!(!got(&h, "ping 10.0.0.1").iter().any(|s| s.0 == "10.0.0.1"));
        let g = got(&h, "GigabitEthernet1/0/24 is up, line protocol is down");
        assert!(g.contains(&("GigabitEthernet1/0/24", Some(Tone::Magenta))), "{g:?}");
        assert!(g.contains(&("up", Some(Tone::Green))) && g.contains(&("down", Some(Tone::Red))), "{g:?}");
        let pal = crate::config::load().1.palette;
        assert_eq!(tone_color(Tone::Red, &pal, &h.tones), 0xff0000);
        // Sin el grupo de red, "up" no es nada en PowerShell.
        assert!(got(&for_shell("pwsh", &Config::default()), "Gi1/0/1 is up").is_empty());
    }

    #[test]
    fn network_profile() {
        let mut cfg = Config::default();
        cfg.highlight.profile = HlProfile::Network;
        let h = for_shell("pwsh", &cfg);
        let g = got(&h, "Switch(config-if)# shutdown");
        assert_eq!(g[0], ("Switch(config-if)#", Some(Tone::Green)));
        let g = got(&h, "*Mar  1 00:01:02: %LINK-3-UPDOWN: Interface Gi0/1, changed state to down");
        assert!(g.contains(&("%LINK-3-UPDOWN", Some(Tone::Red))), "{g:?}");
        assert!(g.contains(&("00:01:02", Some(Tone::Dim))), "{g:?}");
        // Como en Ethereon: la palabra "crc" (roja) gana al contador entero.
        let g = got(&h, "     0 input errors, 12 CRC, 0 frame");
        assert!(g.contains(&("0 input errors", Some(Tone::Dim))) && g.contains(&("CRC", Some(Tone::Red))), "{g:?}");
        assert_eq!(got(&h, " shutdown"), vec![("shutdown", Some(Tone::Red))]);
        assert_eq!(got(&h, " description Uplink to core"), vec![("Uplink to core", Some(Tone::Yellow))]);
        assert_eq!(got(&h, "% Invalid input detected at '^' marker."), vec![("% Invalid input detected at '^' marker.", Some(Tone::Red))]);
        // Sin las de la shell: el prompt de PowerShell no es de este perfil.
        assert!(!got(&h, "PS C:\\Users> ").iter().any(|s| s.0.starts_with("PS")));
    }

    #[test]
    fn user_rules_first_with_style_and_shells() {
        let text = "[[highlight.rule]]\nregex = 'prod-\\w+'\nbg = 'red'\nbold = true\nunderline = 'curl'\n\n[[highlight.rule]]\nregex = 'vlan (\\d+)'\ngroup = 1\nfg = '#123456'\nshells = ['bash']\n";
        let (cfg, issues) = parse(text);
        assert!(issues.is_empty(), "{issues:?}");
        let h = for_shell("pwsh", &cfg);
        let mut out = vec![];
        // "error" tambien es una regla de siempre: gana la del usuario, que va antes.
        h.spans("PROD-error vlan 20", &mut out);
        assert_eq!(out[0], (0, 10, 7));
        assert_eq!(h.paints[7].style, crate::render::BOLD);
        assert_eq!(h.paints[7].ul, crate::render::flag::CURL);
        // La de vlan es solo para bash.
        assert!(!out.iter().any(|s| s.0 == 16));
        let b = for_shell("bash", &cfg);
        b.spans("vlan 20", &mut out);
        assert_eq!(out, vec![(5, 7, 8)]);
        let pal = crate::config::load().1.palette;
        let t = b.test("vlan 20", &pal);
        assert_eq!(t[0].fg, Some(0x123456));
        // Sensible a mayusculas cuando la expresion las tiene.
        let (cfg, _) = parse("[[highlight.rule]]\nregex = 'Prod'\nfg = 'red'\n");
        let h = for_shell("pwsh", &cfg);
        h.spans("prod", &mut out);
        assert!(out.is_empty());
        h.spans("Prod", &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn off_and_toggle() {
        let (cfg, _) = parse("[highlight]\nenabled = false\n");
        let mut h = Some(for_shell("pwsh", &cfg));
        assert!(h.as_ref().unwrap().off && h.as_ref().unwrap().rules.is_empty());
        toggle(&mut h, "pwsh", &cfg);
        assert!(h.as_ref().is_some_and(|h| !h.off && !h.rules.is_empty()));
        toggle(&mut h, "pwsh", &cfg);
        assert!(h.is_none());
    }

    /// Lo que cuesta una linea nueva (sin cache) con las reglas de siempre: `cargo test --release
    /// -p etherm bench_spans -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_spans() {
        let lines = [
            "Reply from 192.168.1.10: bytes=32 time<1ms TTL=64",
            "2026-12-11 10:42:07 ERROR connection refused to https://api.example.com/v1",
            "drwxr-xr-x  2 root root 4096 Dec 11 10:42 /var/log/nginx",
            "Get-ChildItem C:\\Users\\Martin\\Desktop -Recurse | Where-Object Length -gt 1MB",
            "the quick brown fox jumps over the lazy dog and nothing else here at all",
        ];
        for (name, cfg) in [("default", Config::default()), ("network", parse("[highlight.groups]\nnetwork = true\n").0)] {
            let h = for_shell("pwsh", &cfg);
            let mut out = vec![];
            let n = 20_000;
            let t = std::time::Instant::now();
            for i in 0..n {
                // Distintas cada vez: sin cache.
                let l = format!("{} {i}", lines[i % lines.len()]);
                h.spans(&l, &mut out);
            }
            println!("{name}: {:.2} us por linea", t.elapsed().as_secs_f64() * 1e6 / n as f64);
        }
    }
}
