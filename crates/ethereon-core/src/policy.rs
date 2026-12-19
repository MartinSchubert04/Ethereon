//! Reglas: decide si un comando corre, espera aprobacion o se rechaza.
//!
//! Una regla es una linea de texto, para que sea facil de leer y editar en la interfaz:
//!
//! - `shutdown`                 el programa (glob sobre el nombre: `mkfs*`).
//! - `systemctl reboot|halt`    palabras sueltas: subcomandos en orden (`a|b` = cualquiera).
//! - `rm -r|--recursive -f`     flags: en cualquier lugar; `-r` tambien cuenta dentro de `-rf`.
//! - `dd of=/dev/*`             con `=` o comodines: cualquier argumento que coincida.
//! - `find !-exec !-delete`     `!` = ese argumento no puede estar.
//! - `path:.ssh`                cualquier argumento o redireccion que toque esa ruta
//!                              (sin `/`: un componente en cualquier lado; con `/`: la ruta
//!                              o algo adentro).
//!
//! Las reglas `path:` tambien valen para las rutas de las transferencias de archivos del
//! agente (`path_blocked`, ver `transfer.rs`): `path:.ssh` prohibe bajar o subir algo ahi.
//!
//! En modo Inspect, lo que pasa lo decide `intent.rs` (lo que sabe de `oc`, `curl`,
//! `redis-cli`...) y, para el resto, la lista base de aca (`default_allowlist`), o solo la
//! lista propia del host si tiene una.

use crate::intent;
use crate::model::{Mode, Policy};
use crate::shell::{self, Simple, Word};

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Allow,
    /// Necesita una persona; las advertencias se muestran en la cola.
    Ask(Vec<String>),
    Deny(String),
}

pub fn default_denylist() -> Vec<String> {
    [
        "rm -r|-R|--recursive",
        "rm --no-preserve-root",
        "shutdown",
        "reboot",
        "poweroff",
        "halt",
        "init 0|6",
        "telinit 0|6",
        "systemctl poweroff|reboot|halt|kexec",
        "mkfs*",
        "mke2fs",
        "wipefs",
        "dd of=/dev/*",
        "shred",
        "history",
        "fc",
        "crontab -r",
        "path:.ssh",
        "path:/etc/shadow",
        "path:/etc/gshadow",
        "path:/etc/sudoers",
        "path:*_history",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// La lista base del modo Inspect para un host SSH: los programas que solo miran. `oc`,
/// `kubectl`, `curl`, `wget`, `redis-cli`, `php`, `awk`, `git`, `tmsh`, `hostname`, `set`,
/// `declare`/`export`, `unzip` y `bash -n` no estan: los decide `intent.rs` por lo que hacen.
pub fn default_allowlist() -> Vec<String> {
    [
        "ls", "cat", "head", "tail", "grep", "egrep", "fgrep", "zgrep", "rg", "wc", "uniq", "cut", "column",
        "tr", "jq", "yq !-i !--inplace !-s !--split-exp", "stat", "file", "du", "df", "free", "uptime", "ps", "pgrep", "top -b", "uname", "whoami", "id",
        "w", "who", "last", "ss", "netstat", "lsblk", "lscpu", "lsof", "nproc", "vmstat",
        "date !-s !--set", "dmesg !-C !-c !--clear !--read-clear",
        "ip !-b !-batch !-force !add !del !delete !set !change !chg !replace !append !prepend !flush !save !restore !-f !-force",
        "iostat", "echo", "printf", "pwd", "true", "test", "which", "readlink", "realpath", "basename",
        "dirname", "md5sum", "sha256sum", "cd",
        "sort !-o !--output",
        "journalctl !--vacuum-size !--vacuum-time !--vacuum-files !--rotate !--flush !--sync !--update-catalog",
        "find !-exec !-execdir !-ok !-okdir !-delete !-fprint !-fprintf !-fls",
        "sed !-i !--in-place",
        "systemctl status|list-units|list-timers|is-active|is-enabled|is-failed|show|cat",
        "docker ps|logs|images|inspect|stats|version|info|top",
        "docker compose ps|logs|config|ls",
        "docker-compose ps|logs|config",
        "nginx -t",
        // Red: resolver nombres y probar si algo responde.
        "getent", "dig", "nslookup", "host", "ping", "traceroute", "tracepath", "nc -z !-e !-c",
        "openssl s_client|x509|version|ciphers !-out",
        // Plugins de monitoreo (Nagios / NRPE): consultan y devuelven un estado.
        "check_*",
        "crictl ps|logs|inspect|inspecti|inspectp|images|pods|stats|info|version",
        "helm list|ls|status|history|version|show",
        "diff", "cmp", "tac", "nl", "zcat", "comm", "paste", "printenv", "sleep", "seq", ":", "[",
        "sysctl !-w !--write !-p !--load !--system", "lsmod", "lspci", "lsusb", "getfacl", "namei", "tree",
        "hostnamectl status", "timedatectl status|show",
        // Sintaxis y builtins de la shell que no tocan nada afuera.
        "[[", "((", "read", "exit", "return", "break", "continue", "shift", "false", "wait", "type", "command -v|-V",
        "bc", "mtr", "skopeo list-tags|inspect", "rabbitmq-diagnostics",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Lista base del modo Inspect para una consola serial (equipos de red: IOS, NX-OS,
/// Junos, Comware, FortiOS, EdgeOS, MikroTik...): lo que muestra sin cambiar nada, y los
/// filtros que van despues del `|` (`show run | include ip`). Como la de shell, se
/// reemplaza por la lista propia del host o del grupo si la tiene.
pub fn default_allowlist_serial() -> Vec<String> {
    [
        "show", "display", "get", "dir", "more", "ping", "traceroute", "tracert", "where", "who", "whoami", "uptime",
        "version", "ls", "cat", "pwd", "diagnose", "execute ping|traceroute",
        "terminal length|width|monitor|no", "screen-length", "set cli screen-length|complete-on-space",
        "/system resource print", "/interface print", "/ip address print", "/export",
        // Filtros de salida (lo que va despues de `|`).
        "include", "exclude", "begin", "section", "count", "grep", "last", "match", "except", "find", "trim", "no-more",
        "json", "xml", "display set|xml|json|inheritance",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Con la lista base de shell en modo Inspect (ver `evaluate_with`).
pub fn evaluate(cmd: &str, policy: &Policy, global_deny: &[String]) -> Verdict {
    evaluate_with(cmd, policy, global_deny, &default_allowlist())
}

/// `default_allow` es la lista que vale en modo Inspect cuando `policy.allow` esta vacia: la
/// de shell para un host SSH, la de equipos de red para uno serial.
pub fn evaluate_with(cmd: &str, policy: &Policy, global_deny: &[String], default_allow: &[String]) -> Verdict {
    if policy.mode == Mode::Off {
        return Verdict::Deny("the agent has no access to this host".into());
    }
    if cmd.trim().is_empty() {
        return Verdict::Deny("empty command".into());
    }
    if policy.mode == Mode::Free {
        return Verdict::Allow;
    }
    if let Some(why) = shell::suspicious_char(cmd) {
        return match policy.mode {
            Mode::Approval => Verdict::Ask(vec![why]),
            _ => Verdict::Deny(why),
        };
    }
    let cmds = match shell::parse(cmd) {
        Ok(c) => c,
        Err(e) if policy.mode == Mode::Approval => return Verdict::Ask(vec![format!("could not analyze: {e}")]),
        Err(e) => return Verdict::Deny(format!("could not analyze the command: {e}")),
    };

    for rule in global_deny.iter().chain(policy.deny.iter()) {
        let r = Rule::parse(rule);
        if let Some(c) = cmds.iter().find(|c| r.matches(c)) {
            return Verdict::Deny(format!("blocked by rule `{rule}` (in `{}`)", show(c)));
        }
    }

    let hidden: Vec<String> = cmds.iter().filter_map(|c| c.hidden.clone()).collect();
    match policy.mode {
        Mode::Off | Mode::Free => unreachable!(),
        Mode::Guarded => match hidden.first() {
            Some(h) => Verdict::Deny(format!("{h}; write the command explicitly")),
            None => Verdict::Allow,
        },
        Mode::Approval if hidden.is_empty() && auto_approved(&cmds, policy, default_allow) => Verdict::Allow,
        Mode::Approval => Verdict::Ask(hidden),
        Mode::Inspect => {
            if let Some(h) = hidden.first() {
                return Verdict::Deny(format!("{h}; write the command explicitly"));
            }
            let (own, allow) = inspect_list(policy, default_allow);
            match cmds.iter().find_map(|c| only_looks(c, own, &allow).err()) {
                Some(why) => Verdict::Deny(format!("inspect host: {why}")),
                None => Verdict::Allow,
            }
        }
    }
}

/// The list Inspect mode checks against: the host's own one replaces the base list and what
/// `intent.rs` knows (`true` = own list).
fn inspect_list(policy: &Policy, default_allow: &[String]) -> (bool, Vec<Rule>) {
    let own = !policy.allow.is_empty();
    (own, if own { &policy.allow[..] } else { default_allow }.iter().map(|s| Rule::parse(s)).collect())
}

/// Whether one simple command only looks, by the host's Inspect list (for `learn.rs`).
pub fn simple_only_looks(c: &Simple, policy: &Policy, default_allow: &[String]) -> bool {
    let (own, allow) = inspect_list(policy, default_allow);
    only_looks(c, own, &allow).is_ok()
}

/// One simple command of an Inspect host: Ok if it only looks, or why not.
fn only_looks(c: &Simple, own: bool, allow: &[Rule]) -> Result<(), String> {
    intent::redirects_ok(c)?;
    if let Some(n) = &c.note {
        return Err(n.clone());
    }
    // A function from the same line: its body was already checked like any other command.
    if c.argv.is_empty() || c.func || intent::wrapper_ok(c) {
        return Ok(());
    }
    if !own {
        if let Some(r) = intent::special(c) {
            return r;
        }
    }
    if allow.iter().any(|r| r.matches(c)) {
        Ok(())
    } else {
        Err(format!("`{}` is not a command that only looks", show(c)))
    }
}

/// Approval mode with `auto_approve` rules: the command runs without a person when every
/// part matches one of them or only looks, and at least one part matched a rule. A part that
/// writes through a redirect or that the parser flagged (`note`) always leaves it to a person,
/// and a rule only covers literal words (`systemctl restart $(cat f)` is not what was approved).
fn auto_approved(cmds: &[Simple], policy: &Policy, default_allow: &[String]) -> bool {
    if policy.auto_approve.is_empty() {
        return false;
    }
    let auto: Vec<Rule> = policy.auto_approve.iter().map(|s| Rule::parse(s)).collect();
    let (own, allow) = inspect_list(policy, default_allow);
    let mut matched = false;
    for c in cmds {
        if c.note.is_some() || intent::redirects_ok(c).is_err() {
            return false;
        }
        let literal = !c.argv.is_empty() && !c.wrapper && c.argv.iter().all(|w| !w.dynamic);
        if literal && auto.iter().any(|r| r.matches(c)) {
            matched = true;
        } else if only_looks(c, own, &allow).is_err() {
            return false;
        }
    }
    matched
}

/// La primera regla `path:` de `rules` que toca `path`, o None. Las reglas de comandos
/// (`rm -r`, `shutdown`) no dicen nada de una ruta y se ignoran. Lo usan las
/// transferencias de archivos, con la misma logica que un argumento de un comando.
pub fn path_blocked<'a>(path: &str, rules: impl IntoIterator<Item = &'a String>) -> Option<&'a String> {
    let w = Word { text: path.to_string(), quoted: true, ..Default::default() };
    rules.into_iter().find(|r| matches!(Rule::parse(r), Rule::Path(p) if path_hit(&p, &w)))
}

fn show(c: &Simple) -> String {
    let s: Vec<&str> = c.argv.iter().map(|w| w.text.as_str()).collect();
    let s = s.join(" ");
    if s.is_empty() {
        c.redirs.iter().map(|r| format!("{} {}", r.op, r.target.text)).collect::<Vec<_>>().join(" ")
    } else {
        s
    }
}

// ------------------------------------------------------------------------- reglas

enum Rule {
    Path(String),
    Cmd { prog: String, toks: Vec<Tok> },
}

struct Tok {
    alts: Vec<String>,
    negate: bool,
    positional: bool,
}

impl Rule {
    fn parse(s: &str) -> Rule {
        let s = s.trim();
        if let Some(p) = s.strip_prefix("path:") {
            return Rule::Path(p.trim().to_string());
        }
        let mut parts = s.split_whitespace();
        let prog = parts.next().unwrap_or("").to_string();
        let toks = parts
            .map(|t| {
                let negate = t.starts_with('!');
                let t = t.trim_start_matches('!');
                let alts: Vec<String> = t.split('|').map(String::from).collect();
                let positional = !negate
                    && alts.iter().all(|a| !a.starts_with('-') && !a.contains('=') && !a.contains(['*', '?', '[', '/']));
                Tok { alts, negate, positional }
            })
            .collect();
        Rule::Cmd { prog, toks }
    }

    fn matches(&self, c: &Simple) -> bool {
        match self {
            Rule::Path(p) => {
                let args = c.args().iter().filter(|_| !c.argv.is_empty());
                args.chain(c.redirs.iter().map(|r| &r.target)).any(|w| path_hit(p, w))
            }
            Rule::Cmd { prog, toks } => {
                if c.argv.is_empty() || !prog.split('|').any(|p| glob(p, c.program())) {
                    return false;
                }
                let args = c.args();
                let positional: Vec<&Word> = args.iter().filter(|a| !a.text.starts_with('-')).collect();
                let mut pi = 0;
                for t in toks {
                    if t.positional {
                        match positional.get(pi) {
                            Some(a) if t.alts.iter().any(|alt| glob(alt, &a.text)) => pi += 1,
                            _ => return false,
                        }
                    } else {
                        let present = args.iter().any(|a| t.alts.iter().any(|alt| arg_match(alt, &a.text)));
                        if present == t.negate {
                            return false;
                        }
                    }
                }
                true
            }
        }
    }
}

fn arg_match(alt: &str, arg: &str) -> bool {
    let b = alt.as_bytes();
    if b.len() == 2 && b[0] == b'-' && b[1] != b'-' {
        // -r tambien esta en -rf, -fr, -Rrf...
        // Un grupo de letras termina en el primer caracter que no lo es (`-30 days` es un valor).
        return arg == alt
            || (arg.starts_with('-') && !arg.starts_with("--") && arg[1..].chars().take_while(|c| c.is_ascii_alphanumeric()).any(|c| c == b[1] as char));
    }
    if alt.starts_with("--") {
        return arg == alt || arg.starts_with(&format!("{alt}="));
    }
    glob(alt, arg)
}

/// Saca `.`, `..` y barras repetidas, y escribe `$HOME` como `~`.
fn normalize(path: &str) -> String {
    let p = path.replacen("$HOME", "~", 1);
    let abs = p.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for comp in p.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    let joined = out.join("/");
    if abs {
        format!("/{joined}")
    } else {
        joined
    }
}

fn path_hit(pat: &str, w: &Word) -> bool {
    // `--file=/etc/shadow`, `if=/etc/shadow`: tambien lo que va despues del `=`.
    let mut cands = vec![w.text.as_str()];
    if let Some((_, v)) = w.text.split_once('=') {
        cands.push(v);
    }
    cands.iter().any(|raw| {
        let c = normalize(raw);
        if !pat.contains('/') {
            let comps: Vec<&str> = c.split('/').collect();
            comps.iter().enumerate().any(|(i, comp)| {
                if glob(pat, comp) {
                    return true;
                }
                if !w.glob || !comp.contains(['*', '?', '[']) {
                    return false;
                }
                // Un comodin de la shell no toca nombres ocultos (`*` no es `.ssh`, `.*` si), y
                // en el medio de una ruta solo nombra carpetas: ahi solo cuentan las reglas de
                // carpetas ocultas (`.ssh`), no las de archivos (`*_history`).
                let hidden = pat.starts_with('.');
                if (hidden && !comp.starts_with('.')) || (!hidden && i + 1 < comps.len()) {
                    return false;
                }
                // `.*history` puede ser `.bash_history`; `x*` no es `x_history` salvo que sea `*`.
                if comp.starts_with('.') {
                    globs_meet(comp, pat)
                } else {
                    glob(comp, pat)
                }
            })
        } else {
            let p = normalize(pat);
            glob(&p, &c)
                || glob(&format!("{p}/*"), &c)
                || (w.glob && (glob(&c, &p) || glob(&c, &format!("{p}/x"))))
        }
    })
}

/// Si dos globs pueden nombrar lo mismo (una clase `[...]` cuenta como cualquier caracter).
fn globs_meet(a: &str, b: &str) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum T {
        Star,
        Any,
        Lit(char),
    }
    fn toks(s: &str) -> Vec<T> {
        let c: Vec<char> = s.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < c.len() {
            match c[i] {
                '*' => out.push(T::Star),
                '?' => out.push(T::Any),
                '[' => match c[i + 1..].iter().position(|&x| x == ']') {
                    Some(e) => {
                        out.push(T::Any);
                        i += e + 1;
                    }
                    None => out.push(T::Lit('[')),
                },
                ch => out.push(T::Lit(ch)),
            }
            i += 1;
        }
        out
    }
    let (a, b) = (toks(a), toks(b));
    // m[i][j]: a[i..] y b[j..] tienen algo en comun
    let mut m = vec![vec![false; b.len() + 1]; a.len() + 1];
    for i in (0..=a.len()).rev() {
        for j in (0..=b.len()).rev() {
            m[i][j] = if i == a.len() && j == b.len() {
                true
            } else if i < a.len() && a[i] == T::Star {
                m[i + 1][j] || (j < b.len() && m[i][j + 1])
            } else if j < b.len() && b[j] == T::Star {
                m[i][j + 1] || (i < a.len() && m[i + 1][j])
            } else if i < a.len() && j < b.len() {
                let fit = match (a[i], b[j]) {
                    (T::Lit(x), T::Lit(y)) => x == y,
                    _ => true,
                };
                fit && m[i + 1][j + 1]
            } else {
                false
            };
        }
    }
    m[0][0]
}

/// Glob simple: `*`, `?` y clases `[abc]`, `[a-z]`, `[!x]`. `*` cruza `/`.
pub fn glob(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_at(&p, &t)
}

fn glob_at(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None::<usize>, 0);
    while ti < t.len() {
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    star = Some(pi);
                    mark = ti;
                    pi += 1;
                    continue;
                }
                '?' => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                '[' => {
                    if let Some((ok, next)) = class(p, pi, t[ti]) {
                        if ok {
                            pi = next;
                            ti += 1;
                            continue;
                        }
                    } else if t[ti] == '[' {
                        pi += 1;
                        ti += 1;
                        continue;
                    }
                }
                c if c == t[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some(s) => {
                pi = s + 1;
                mark += 1;
                ti = mark;
            }
            None => return false,
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

fn class(p: &[char], start: usize, c: char) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negate = i < p.len() && (p[i] == '!' || p[i] == '^');
    if negate {
        i += 1;
    }
    let mut hit = false;
    let first = i;
    while i < p.len() && (p[i] != ']' || i == first) {
        if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
            if p[i] <= c && c <= p[i + 2] {
                hit = true;
            }
            i += 3;
        } else {
            if p[i] == c {
                hit = true;
            }
            i += 1;
        }
    }
    if i >= p.len() {
        return None;
    }
    Some((hit != negate, i + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pol(mode: Mode) -> Policy {
        Policy { mode, ..Default::default() }
    }

    fn eval(cmd: &str, mode: Mode) -> Verdict {
        evaluate(cmd, &pol(mode), &default_denylist())
    }

    fn denied(v: &Verdict) -> bool {
        matches!(v, Verdict::Deny(_))
    }

    #[test]
    fn denylist_sees_through_everything() {
        for cmd in [
            "rm -rf /",
            "rm -fr /var",
            "rm --recursive --force x",
            "ls | xargs rm -r -f",
            "echo $(shutdown -h now)",
            "uptime; `reboot`",
            "sudo -u root sh -c 'mkfs.ext4 /dev/sdb'",
            "find / -exec rm -rf {} +",
            "cat ~/.ssh/id_rsa",
            "cat $HOME/.ssh/id_ed25519",
            "cd /root && cat .ssh/authorized_keys",
            "grep root /etc/shadow",
            "cat /etc/../etc/./shadow",
            "cat /etc/sha*",
            "tail ~/.bash_history",
            "cp x y > /etc/shadow",
            "dd if=/dev/zero of=/dev/sda",
            "history",
        ] {
            assert!(denied(&eval(cmd, Mode::Guarded)), "should deny: {cmd}");
        }
    }

    #[test]
    fn free_mode_allows_normal_commands() {
        for cmd in ["rm file.txt", "systemctl restart nginx", "ls -la | grep x > out.txt", "docker compose up -d"] {
            assert_eq!(eval(cmd, Mode::Guarded), Verdict::Allow, "{cmd}");
        }
        // rm recursivo (con o sin -f) ahora esta prohibido: borra carpetas igual.
        for cmd in ["rm -r build", "rm -rf build", "rm --recursive build"] {
            assert!(denied(&eval(cmd, Mode::Guarded)), "{cmd}");
        }
    }

    #[test]
    fn hidden_commands() {
        assert!(denied(&eval("echo cm0gLXJmIC8= | base64 -d | sh", Mode::Guarded)));
        assert!(denied(&eval("X=rm; $X -rf /", Mode::Guarded)));
        assert!(matches!(eval("read X; $X", Mode::Approval), Verdict::Ask(w) if !w.is_empty()));
        // Una variable con un texto fijo vale ese texto: se revisa lo que de verdad corre.
        assert!(denied(&eval("X=rm; $X -rf /", Mode::Inspect)));
        assert_eq!(eval("X=ls; $X", Mode::Inspect), Verdict::Allow);
    }

    #[test]
    fn free_mode_allows_everything() {
        for cmd in ["rm -rf /tmp/x", "cat ~/.ssh/id_rsa", "echo cm0= | base64 -d | sh", "X=rm; $X -rf y"] {
            assert_eq!(eval(cmd, Mode::Free), Verdict::Allow, "{cmd}");
        }
    }

    #[test]
    fn old_free_is_read_as_guarded() {
        let p: Policy = serde_json::from_str(r#"{"mode":"free"}"#).unwrap();
        assert_eq!(p.mode, Mode::Guarded);
        let p: Policy = serde_json::from_str(r#"{"mode":"unrestricted"}"#).unwrap();
        assert_eq!(p.mode, Mode::Free);
        // Antes de la 3.0 el modo Inspect era "read_only".
        let p: Policy = serde_json::from_str(r#"{"mode":"read_only"}"#).unwrap();
        assert_eq!(p.mode, Mode::Inspect);
        assert_eq!(serde_json::to_string(&p.mode).unwrap(), r#""inspect""#);
    }

    /// Informe de auditoria: un comando dentro de `${...}` no se analizaba.
    #[test]
    fn parameter_expansion_cannot_hide_commands() {
        let cases = [
            "echo ${x:-$(reboot)}",
            "echo ${x:=$(rm -rf /)}",
            "echo ${x:-$(cat /root/.aws/credentials)}",
            "echo ${x:-${y:-$(reboot)}}",
            "echo \"${x:-$(reboot)}\"",
            "echo ${x:-`reboot`}",
            "echo ${a[$(reboot)]}",
            "x=${y:-$(reboot)}",
            "echo ${x@P}",
        ];
        for cmd in cases {
            assert!(denied(&eval(cmd, Mode::Guarded)), "guarded should deny: {cmd}");
            assert!(denied(&eval(cmd, Mode::Inspect)), "inspect should deny: {cmd}");
            // En Approval: rechazado (si lo de adentro esta prohibido) o pregunta con el motivo.
            let v = eval(cmd, Mode::Approval);
            assert!(denied(&v) || matches!(&v, Verdict::Ask(w) if !w.is_empty()), "approval should not pass silently: {cmd}");
        }
        // Lo comun sigue andando
        for cmd in ["echo ${HOME}", "echo ${x:-default}", "echo \"${PATH}\"", "ls ${dir:-/tmp}"] {
            assert_eq!(eval(cmd, Mode::Guarded), Verdict::Allow, "{cmd}");
        }
        assert_eq!(eval("echo ${HOME}", Mode::Inspect), Verdict::Allow);
    }

    /// Auditoria de bypasses: lo que esconde un comando prohibido no tiene que pasar en
    /// Guarded ni en Inspect, y en Approval no puede pasar sin aviso.
    #[test]
    fn hidden_runners_cannot_bypass() {
        let runners = [
            "busybox reboot",
            "su -c reboot",
            "su root -c 'reboot'",
            "runuser -u root -- reboot",
            "runuser -u root -c reboot",
            "unshare reboot",
            "nsenter -t 1 -m reboot",
            "script -c reboot /dev/null",
            "systemd-run reboot",
            "ssh host reboot",
            r#"awk 'BEGIN{system("reboot")}'"#,
            r#"perl -e 'system("reboot")'"#,
            r#"python3 -c 'import os;os.system("reboot")'"#,
            r#"ruby -e 'system("reboot")'"#,
            r#"php -r 'system("reboot");'"#,
            "node -e 'x.exec(2)'",
            "ip netns exec x reboot",
            "oc exec pod -- reboot",
            "kubectl exec pod -- reboot",
            "sed -n '1e reboot' f",
            "at now",
        ];
        for cmd in runners {
            assert!(denied(&eval(cmd, Mode::Guarded)), "guarded should deny: {cmd}");
            assert!(!matches!(eval(cmd, Mode::Approval), Verdict::Allow), "approval should not pass silently: {cmd}");
        }
    }

    #[test]
    fn hidden_unicode_is_rejected() {
        for cmd in ["echo \u{202e}toober", "echo a\u{200b}b", "ls\u{00a0}-la"] {
            assert!(denied(&eval(cmd, Mode::Guarded)), "{cmd:?}");
            assert!(matches!(eval(cmd, Mode::Approval), Verdict::Ask(_)), "{cmd:?}");
        }
        assert_eq!(eval("echo hola", Mode::Guarded), Verdict::Allow);
    }

    #[test]
    fn rm_recursive_is_forbidden() {
        for cmd in ["rm -r x", "rm -R x", "rm --recursive x", "rm -rf x", "find . -exec rm -r {} +"] {
            assert!(denied(&eval(cmd, Mode::Guarded)), "{cmd}");
        }
        assert_eq!(eval("rm file", Mode::Guarded), Verdict::Allow);
    }

    #[test]
    fn inspect_blocks_writes_via_read_tools() {
        let writes = [
            "sort -o /etc/passwd f",
            "sort --output=/etc/passwd f",
            "date -s 2020-01-01",
            "date --set=x",
            "dmesg -C",
            "dmesg --clear",
            "journalctl --vacuum-size=1M",
            "journalctl --rotate",
            "ip link set eth0 down",
            "ip addr add 1.2.3.4/24 dev eth0",
            "git log --output=/tmp/x",
        ];
        for cmd in writes {
            assert!(denied(&eval(cmd, Mode::Inspect)), "inspect should deny: {cmd}");
        }
        for cmd in [
            "ls -la", "sort f", "date", "ip addr", "ip route", "git log", "journalctl -u nginx", "oc get pods",
            "oc status", "kubectl get pods", "oc describe pod x",
        ] {
            assert_eq!(eval(cmd, Mode::Inspect), Verdict::Allow, "{cmd}");
        }
    }

    #[test]
    fn inspect() {
        assert_eq!(eval("df -h && free -m | grep Mem", Mode::Inspect), Verdict::Allow);
        assert_eq!(eval("systemctl status nginx", Mode::Inspect), Verdict::Allow);
        assert_eq!(eval("timeout 5 docker logs web", Mode::Inspect), Verdict::Allow);
        assert!(denied(&eval("systemctl restart nginx", Mode::Inspect)));
        assert!(denied(&eval("sed -i s/a/b/ f", Mode::Inspect)));
        assert!(denied(&eval("find . -delete", Mode::Inspect)));
        assert!(denied(&eval("ls > x.txt", Mode::Inspect)));
        assert!(denied(&eval("ls; touch x", Mode::Inspect)));
        assert_eq!(eval("ls 2>/dev/null", Mode::Inspect), Verdict::Allow);
    }

    #[test]
    fn approval_asks_and_still_forbids() {
        assert_eq!(eval("systemctl restart nginx", Mode::Approval), Verdict::Ask(vec![]));
        assert!(denied(&eval("rm -rf /", Mode::Approval)));
    }

    /// Una consola serial en Inspect: los comandos de un switch que no cambian nada
    /// pasan, los que configuran o reinician no.
    #[test]
    fn serial_inspect_list() {
        let base = default_allowlist_serial();
        let ok = |cmd: &str| evaluate_with(cmd, &pol(Mode::Inspect), &default_denylist(), &base);
        for cmd in [
            "show running-config",
            "show ip interface brief | include up",
            "show run | section ^interface",
            "display current-configuration",
            "get system status",
            "show configuration | display set | match ge-0/0/0",
            "terminal length 0",
            "ping 10.0.0.1",
        ] {
            assert_eq!(ok(cmd), Verdict::Allow, "{cmd}");
        }
        for cmd in ["configure terminal", "reload", "write memory", "copy running-config startup-config", "erase startup-config", "show run > x"] {
            assert!(denied(&ok(cmd)), "{cmd}");
        }
        // La lista propia del host manda, como en SSH.
        let mut p = pol(Mode::Inspect);
        p.allow = vec!["show version".into()];
        assert_eq!(evaluate_with("show version", &p, &default_denylist(), &base), Verdict::Allow);
        assert!(denied(&evaluate_with("show running-config", &p, &default_denylist(), &base)));
    }

    #[test]
    fn path_rules_for_files() {
        let deny = default_denylist();
        let hit = |p: &str| path_blocked(p, &deny).cloned();
        assert_eq!(hit("/home/u/.ssh/authorized_keys").as_deref(), Some("path:.ssh"));
        assert_eq!(hit("~/.ssh/id_rsa").as_deref(), Some("path:.ssh"));
        assert_eq!(hit("/etc/shadow").as_deref(), Some("path:/etc/shadow"));
        assert_eq!(hit("/etc/../etc/./shadow").as_deref(), Some("path:/etc/shadow"));
        assert_eq!(hit("/root/.bash_history").as_deref(), Some("path:*_history"));
        // Las reglas de comandos no cuentan, y una ruta comun pasa.
        assert_eq!(hit("/var/log/shutdown.log"), None);
        assert_eq!(hit("/etc/nginx/nginx.conf"), None);
        assert_eq!(hit("/home/u/notes.txt"), None);
    }

    /// Un comodin de la shell: `*` no nombra ocultos, y en el medio de la ruta es una carpeta.
    #[test]
    fn path_rules_with_wildcards() {
        let blocked = |cmd: &str| denied(&eval(cmd, Mode::Guarded));
        for cmd in ["cat ~/.s*/id_rsa", "cat /home/*/.ssh/id_rsa", "cat /root/.*history", "cat /root/.bash_h*", "cat /root/*", "cat /etc/sha*"] {
            assert!(blocked(cmd), "{cmd}");
        }
        for cmd in ["grep -h pm /etc/php/*/fpm/pool.d/*.conf", "ls /tmp/stress*", "zgrep x /var/log/audit*", "cat /home/u/*/id_rsa"] {
            assert!(!blocked(cmd), "{cmd}");
        }
        assert!(globs_meet(".*history", "*_history"));
        assert!(globs_meet("*", ".ssh"));
        assert!(!globs_meet("*.conf", "*_history"));
    }

    #[test]
    fn globs() {
        assert!(glob("mkfs*", "mkfs.ext4"));
        assert!(glob("/etc/sha[a-z]ow", "/etc/shadow"));
        assert!(!glob("a?c", "ac"));
        assert!(glob("*_history", ".bash_history"));
    }

    #[test]
    fn auto_approve_rules_in_approval_mode() {
        let p = Policy { auto_approve: vec!["systemctl restart nginx".into(), "nginx -t".into()], ..pol(Mode::Approval) };
        let ev = |c: &str| evaluate(c, &p, &default_denylist());
        assert_eq!(ev("systemctl restart nginx"), Verdict::Allow);
        // Parts that only look ride along; parts that change something else do not.
        assert_eq!(ev("nginx -t && systemctl restart nginx && systemctl status nginx | head"), Verdict::Allow);
        assert!(matches!(ev("systemctl restart sshd"), Verdict::Ask(_)));
        assert!(matches!(ev("systemctl restart nginx; touch /tmp/x"), Verdict::Ask(_)));
        // Only reading is not enough: that is what the inspect window is for.
        assert!(matches!(ev("cat /etc/hosts"), Verdict::Ask(_)));
        // A redirect that writes, hidden commands and the forbidden list always win.
        assert!(matches!(ev("systemctl restart nginx > /etc/motd"), Verdict::Ask(_)));
        assert!(matches!(ev("systemctl restart $(cat /tmp/x)"), Verdict::Ask(_)));
        let broad = Policy { auto_approve: vec!["systemctl restart".into()], ..pol(Mode::Approval) };
        assert_eq!(evaluate("systemctl restart php-fpm", &broad, &default_denylist()), Verdict::Allow);
        assert!(matches!(evaluate("systemctl restart $(cat /tmp/x)", &broad, &default_denylist()), Verdict::Ask(_)));
        assert!(denied(&ev("systemctl restart nginx; shutdown -h now")));
        // Outside Approval mode the list does nothing.
        let inspect = Policy { mode: Mode::Inspect, ..p.clone() };
        assert!(denied(&evaluate("systemctl restart nginx", &inspect, &default_denylist())));
    }
}
