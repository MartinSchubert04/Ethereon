//! Change capsules: what an agent command changes on a server, kept so it can be undone.
//!
//! Before an agent command that writes files runs (redirects, `sed -i`, `perl -i`, `tee`, the
//! target of `cp`/`mv`/`install`, `rm` without -r, `truncate`, `touch`, `chmod`/`chown`,
//! `dd of=`) or an upload replaces one, Ethereon copies those files on the server into a
//! private folder (`/var/tmp/ethereon-<id>`, mode 700), as the same user and with the same sudo
//! as the command. After it runs, it diffs each one there and keeps the masked diff; for an
//! hour (`UNDO_FOR`) the person can undo it from Approvals → Changes. Undo refuses when a file
//! changed again since, unless forced. The folder goes when the change is undone or nothing
//! changed; the next capsule on that server, as that user, sweeps the ones older than a day.
//!
//! Commands that can cut the access Ethereon itself uses (firewall, network, sshd config, the
//! ssh service) run "commit confirmed", like Juniper: before the command, the revert is armed
//! on the server (a detached `sleep N` that then restores those files and the saved firewall
//! rules, and reloads what needs it), and Ethereon cancels it only after a fresh SSH login
//! works. If it can't log in, the server reverts on its own and Ethereon checks again later.
//!
//! Everything runs on the server through `sh` (`Broker` builds the calls): file contents never
//! travel to this PC, only the diff, masked like any output. What it can't follow is listed
//! without an undo: paths built at run time (`> $f`), symbolic links (`sed -i` replaces the
//! link with a file), recursive changes, `/proc` and `/sys`, and files over `MAX_FILE`.

use serde::Serialize;
use std::time::Duration;

use crate::shell::{Simple, Word};
use crate::ssh::sh_quote;

/// How long a change can be undone.
pub const UNDO_FOR: Duration = Duration::from_secs(60 * 60);
/// Bigger files are not copied (no undo for them).
pub const MAX_FILE: u64 = 8 * 1024 * 1024;
/// Most files one command can track.
const MAX_TARGETS: usize = 16;
/// Most diff text kept per file, and per change.
const MAX_DIFF_FILE: usize = 32 * 1024;
pub const MAX_DIFF: usize = 64 * 1024;
/// Lines of context around a change in a diff made here (`unified`).
const CONTEXT: usize = 3;

/// What a command writes, from its parsed form.
#[derive(Debug, Default, PartialEq)]
pub struct Writes {
    /// Paths, as the shell would read them from the login folder: `/abs`, `~/x` or `rel`.
    /// `true`: it may be a folder (the target of `cp`); then it is skipped quietly.
    pub paths: Vec<(String, bool)>,
    /// What it writes that can't be followed, as written.
    pub unknown: Vec<String>,
}

impl Writes {
    /// The paths to show the person: without the guesses inside a `cp`/`mv` target that may be a
    /// folder (`b/a` for `cp a b`), which only matter if `b` turns out to be one.
    pub fn shown(&self) -> Vec<String> {
        let dirs: Vec<&str> = self.paths.iter().filter(|(_, d)| *d).map(|(p, _)| p.as_str()).collect();
        self.paths
            .iter()
            .filter(|(p, _)| !dirs.iter().any(|d| p.strip_prefix(d).is_some_and(|rest| rest.starts_with('/'))))
            .map(|(p, _)| p.clone())
            .collect()
    }
}

/// A command that can cut the access Ethereon uses, and how to put it back.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Lockout {
    /// Why, for the person and the audit.
    pub why: Vec<String>,
    /// Save the firewall rules before, and restore them on revert.
    pub firewall: bool,
    /// Shell lines run after restoring files and rules (reload sshd, start a stopped service).
    #[serde(skip)]
    pub reapply: Vec<String>,
}

impl Lockout {
    /// Something can be put back automatically besides the files.
    pub fn revertible(&self) -> bool {
        self.firewall || !self.reapply.is_empty()
    }
}

const FIREWALL: &[&str] = &[
    "iptables", "ip6tables", "iptables-restore", "ip6tables-restore", "iptables-legacy", "iptables-nft", "ip6tables-legacy",
    "ip6tables-nft", "nft", "ufw", "firewall-cmd",
];
/// Services that carry the SSH access.
const ACCESS_UNITS: &[&str] = &["ssh", "sshd", "networking", "network", "NetworkManager", "systemd-networkd", "systemd-resolved", "firewalld", "ufw", "nftables", "iptables", "netfilter-persistent"];
/// Config that decides who can log in or reach the host.
const ACCESS_PATHS: &[&str] = &[
    "/etc/ssh/", "/etc/network/", "/etc/netplan/", "/etc/sysconfig/network-scripts/", "/etc/NetworkManager/", "/etc/hosts.allow",
    "/etc/hosts.deny", "/etc/pam.d/", "/etc/security/access.conf", "/etc/nftables.conf", "/etc/iptables/", "/etc/ufw/", "/etc/firewalld/",
];

const RELOAD_SSHD: &str = "if command -v systemctl >/dev/null 2>&1 && systemctl is-active --quiet ssh 2>/dev/null; then systemctl reload ssh; \
elif command -v systemctl >/dev/null 2>&1 && systemctl is-active --quiet sshd 2>/dev/null; then systemctl reload sshd; \
elif [ -s /run/sshd.pid ]; then kill -HUP \"$(cat /run/sshd.pid)\"; \
elif [ -s /var/run/sshd.pid ]; then kill -HUP \"$(cat /var/run/sshd.pid)\"; fi";

// ------------------------------------------------------------------ what a command writes

/// The files `cmds` writes (see the header for which commands it knows).
pub fn writes(cmds: &[Simple]) -> Writes {
    let mut w = Writes::default();
    // Where relative paths point: "" = the login folder; None = unknown (`cd $X`).
    let mut cwd: Option<String> = Some(String::new());
    for c in cmds {
        for r in c.redirs.iter().filter(|r| r.writes_file()) {
            add(&mut w, &cwd, &r.target, false);
        }
        if c.argv.is_empty() || c.wrapper {
            continue;
        }
        let args = c.args();
        let flag = |a: &Word| a.text.starts_with('-') && a.text.len() > 1;
        match c.program() {
            "cd" => {
                let dir = args.iter().find(|a| !flag(a));
                cwd = match dir {
                    None => Some(String::new()),
                    Some(d) if d.dynamic || d.glob || d.text == "-" => None,
                    Some(d) if d.text.starts_with('/') || d.text.starts_with('~') => Some(d.text.clone()),
                    Some(d) => cwd.as_ref().map(|base| join(base, &d.text)),
                };
            }
            "tee" => args.iter().filter(|a| !flag(a)).for_each(|a| add(&mut w, &cwd, a, false)),
            "sed" | "perl" => {
                let in_place = args.iter().any(|a| a.text.starts_with("--in-place") || (short(&a.text) && a.text[1..].contains('i')));
                if in_place {
                    for a in script_files(args) {
                        add(&mut w, &cwd, a, false);
                    }
                }
            }
            "cp" | "mv" | "install" => {
                let (sources, dest, into) = copy_parts(args, c.program() == "install");
                if let Some(d) = &dest {
                    if !into {
                        add(&mut w, &cwd, d, true);
                    }
                    for s in &sources {
                        if !d.dynamic && !s.dynamic && !s.glob {
                            let inside = Word { text: join(&d.text, base(&s.text)), ..Default::default() };
                            add(&mut w, &cwd, &inside, true);
                        }
                    }
                }
                if c.program() == "mv" {
                    sources.iter().for_each(|s| add(&mut w, &cwd, s, false));
                }
            }
            "rm" | "unlink" => {
                if args.iter().any(|a| a.text == "--recursive" || (short(&a.text) && a.text[1..].contains(['r', 'R']))) {
                    w.unknown.push(show(c));
                } else {
                    args.iter().filter(|a| !flag(a)).for_each(|a| add(&mut w, &cwd, a, false));
                }
            }
            "truncate" | "touch" => {
                for a in positional(args, &["-s", "--size", "-d", "--date", "-t", "-r", "--reference"]) {
                    add(&mut w, &cwd, a, false);
                }
            }
            "chmod" | "chown" | "chgrp" => {
                if args.iter().any(|a| a.text == "--recursive" || (short(&a.text) && a.text[1..].contains('R'))) {
                    w.unknown.push(show(c));
                } else {
                    let pos = positional(args, &[]);
                    let skip = usize::from(!args.iter().any(|a| a.text.starts_with("--reference")));
                    pos.into_iter().skip(skip).for_each(|a| add(&mut w, &cwd, a, false));
                }
            }
            "dd" => {
                for a in args {
                    if let Some(p) = a.text.strip_prefix("of=") {
                        add(&mut w, &cwd, &Word { text: p.into(), ..a.clone() }, false);
                    }
                }
            }
            _ => {}
        }
    }
    if w.paths.len() > MAX_TARGETS {
        let extra = w.paths.split_off(MAX_TARGETS);
        w.unknown.extend(extra.into_iter().map(|(p, _)| p));
    }
    w
}

fn show(c: &Simple) -> String {
    c.argv.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
}

fn short(a: &str) -> bool {
    a.starts_with('-') && !a.starts_with("--") && a.len() > 1
}

fn base(p: &str) -> &str {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p)
}

fn join(base: &str, rel: &str) -> String {
    if rel.starts_with('/') || rel.starts_with('~') || base.is_empty() {
        rel.to_string()
    } else {
        format!("{}/{rel}", base.trim_end_matches('/'))
    }
}

/// Arguments that are not options nor the value of one of `with_value`.
fn positional<'a>(args: &'a [Word], with_value: &[&str]) -> Vec<&'a Word> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if std::mem::take(&mut skip) {
            continue;
        }
        if with_value.contains(&a.text.as_str()) {
            skip = true;
        } else if !(a.text.starts_with('-') && a.text.len() > 1) {
            out.push(a);
        }
    }
    out
}

/// The files of `sed -i` / `perl -i`: the arguments after the script. The script is the first
/// argument unless one came with `-e` / `-f` (also at the end of a cluster like `-ne`).
fn script_files(args: &[Word]) -> Vec<&Word> {
    let mut files = Vec::new();
    let mut script = false;
    let mut skip = false;
    for a in args {
        if std::mem::take(&mut skip) {
            continue;
        }
        let t = a.text.as_str();
        if t == "--expression" || t == "--file" || (short(t) && t.ends_with(['e', 'f']) && !t.contains('=')) {
            script = true;
            skip = true;
        } else if t.starts_with("--expression=") || t.starts_with("--file=") {
            script = true;
        } else if t.starts_with('-') && t.len() > 1 {
        } else {
            files.push(a);
        }
    }
    if !script && !files.is_empty() {
        files.remove(0);
    }
    files
}

/// `cp`/`mv`/`install`: the sources, the destination, and whether the destination is a folder
/// given with `-t`.
fn copy_parts(args: &[Word], install: bool) -> (Vec<Word>, Option<Word>, bool) {
    let mut with_value = vec!["-S", "--suffix"];
    if install {
        with_value.extend(["-m", "--mode", "-o", "--owner", "-g", "--group"]);
    }
    let mut target: Option<Word> = None;
    let mut rest: Vec<Word> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let t = args[i].text.as_str();
        if t == "-t" || t == "--target-directory" {
            target = args.get(i + 1).cloned();
            i += 1;
        } else if let Some(v) = t.strip_prefix("--target-directory=") {
            target = Some(Word { text: v.into(), ..args[i].clone() });
        } else if with_value.contains(&t) {
            i += 1;
        } else if !(t.starts_with('-') && t.len() > 1) {
            rest.push(args[i].clone());
        }
        i += 1;
    }
    match target {
        Some(t) => (rest, Some(t), true),
        None if rest.len() >= 2 => {
            let dest = rest.pop();
            (rest, dest, false)
        }
        None => (vec![], None, false),
    }
}

fn add(w: &mut Writes, cwd: &Option<String>, word: &Word, maybe_dir: bool) {
    let t = word.text.as_str();
    if t.is_empty() || t == "/dev/null" || t.starts_with("/dev/std") || t.starts_with("/dev/fd/") || t.starts_with("/dev/tcp/") || t.starts_with("/dev/udp/") {
        return;
    }
    if word.dynamic || (word.glob && !word.quoted) || t.starts_with("/proc/") || t.starts_with("/sys/") || t.starts_with("/dev/") {
        w.unknown.push(t.to_string());
        return;
    }
    let path = if t.starts_with('/') || t.starts_with('~') {
        t.to_string()
    } else {
        match cwd {
            Some(base) => join(base, t),
            None => {
                w.unknown.push(t.to_string());
                return;
            }
        }
    };
    if !w.paths.iter().any(|(p, _)| p == &path) && !w.unknown.contains(&path) {
        w.paths.push((path, maybe_dir));
    }
}

// --------------------------------------------------------------------- lockout risk

/// Whether `cmds` can cut the SSH access, and what a revert has to do besides restoring the
/// files in `writes`.
pub fn lockout(cmds: &[Simple], writes: &Writes) -> Option<Lockout> {
    let mut l = Lockout::default();
    let words = |c: &Simple| c.args().iter().filter(|a| !a.text.starts_with('-')).map(|a| a.text.clone()).collect::<Vec<_>>();
    let unit_ok = |u: &str| !u.is_empty() && u.chars().all(|ch| ch.is_ascii_alphanumeric() || "@._-".contains(ch));
    let access = |u: &str| ACCESS_UNITS.contains(&u.trim_end_matches(".service"));
    for c in cmds.iter().filter(|c| !c.argv.is_empty() && !c.wrapper) {
        let p = c.program();
        let w = words(c);
        let has = |x: &str| w.iter().any(|a| a == x);
        if FIREWALL.contains(&p) {
            l.firewall = true;
            push(&mut l.why, "changes the firewall rules".into());
        } else if p == "ip" {
            let obj = w.first().map(String::as_str).unwrap_or("");
            let link_down = matches!(obj, "link" | "l") && has("set") && has("down");
            let addr = matches!(obj, "addr" | "address" | "a") && (has("del") || has("delete") || has("flush"));
            let route = matches!(obj, "route" | "r" | "ro") && (has("del") || has("delete") || has("flush") || has("replace") || has("change"));
            if link_down || addr || route {
                push(&mut l.why, "changes the network setup".into());
            }
            if link_down {
                // `ip link set [dev] NAME down` comes back with `up`.
                let dev = w.iter().skip_while(|a| *a != "set").nth(1).filter(|d| *d != "dev").or_else(|| w.iter().skip_while(|a| *a != "dev").nth(1));
                if let Some(d) = dev.filter(|d| unit_ok(d)) {
                    l.reapply.push(format!("ip link set dev {} up", sh_quote(d)));
                }
            }
        } else if matches!(p, "ifdown" | "ifconfig" | "nmcli" | "netplan" | "dhclient") {
            let risky = match p {
                "ifdown" => true,
                "ifconfig" => has("down"),
                "nmcli" => has("down") || has("delete") || has("modify") || has("disconnect"),
                "netplan" => has("apply") || has("try"),
                _ => c.args().iter().any(|a| a.text == "-r"),
            };
            if risky {
                push(&mut l.why, "changes the network setup".into());
            }
        } else if p == "systemctl" || p == "service" {
            let (action, units): (&str, Vec<&String>) = if p == "systemctl" {
                (w.first().map(String::as_str).unwrap_or(""), w.iter().skip(1).collect())
            } else {
                (w.get(1).map(String::as_str).unwrap_or(""), w.first().into_iter().collect())
            };
            let stops = matches!(action, "stop" | "kill" | "mask" | "disable");
            let restarts = matches!(action, "restart" | "reload" | "try-restart" | "reload-or-restart" | "force-reload");
            for u in units.into_iter().filter(|u| access(u) && unit_ok(u)) {
                if stops {
                    push(&mut l.why, format!("stops `{u}`"));
                    l.reapply.push(format!("systemctl unmask {q} 2>/dev/null; systemctl start {q} 2>/dev/null || service {q} start", q = sh_quote(u)));
                } else if restarts {
                    push(&mut l.why, format!("restarts `{u}`"));
                }
            }
        }
    }
    for (path, _) in &writes.paths {
        if let Some(dir) = ACCESS_PATHS.iter().find(|d| path.starts_with(**d) || path == d.trim_end_matches('/')) {
            push(&mut l.why, format!("changes {dir}"));
            let fix = match *dir {
                "/etc/ssh/" | "/etc/pam.d/" => Some(RELOAD_SSHD.to_string()),
                "/etc/netplan/" => Some("command -v netplan >/dev/null 2>&1 && netplan apply".into()),
                "/etc/network/" => Some("command -v systemctl >/dev/null 2>&1 && systemctl restart networking".into()),
                _ => None,
            };
            if let Some(f) = fix {
                push(&mut l.reapply, f);
            }
        }
    }
    (!l.why.is_empty()).then_some(l)
}

fn push(v: &mut Vec<String>, s: String) {
    if !v.contains(&s) {
        v.push(s);
    }
}

// ------------------------------------------------------------------- server scripts

/// The private folder of a capsule on the server. `tag` is random, so the name can't be guessed
/// (or reused by a capsule from an earlier run).
pub fn dir(tag: &str) -> String {
    format!("/var/tmp/ethereon-{tag}")
}

/// A path for the shell: `~/x` stays relative to the home of whoever runs it (as in the command).
fn sh_path(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", sh_quote(rest)),
        None if p == "~" => "\"$HOME\"".into(),
        None => sh_quote(p),
    }
}

/// Hash (or kind) of what is at `$1` now: what `diff_script` records and `undo_script` compares.
const CUR: &str = "cur() { if [ -L \"$1\" ]; then echo link; elif [ -f \"$1\" ]; then (sha256sum < \"$1\" || cksum < \"$1\") 2>/dev/null | cut -d' ' -f1; \
elif [ -e \"$1\" ]; then echo other; else echo absent; fi; }\n\
meta() { stat -c '%a %u %g' \"$1\" 2>/dev/null || ls -ldn \"$1\" 2>/dev/null | awk '{print $1, $3, $4}'; }\n";

/// Copies each path into the folder. Prints `@@E <i> <kind> [meta]` per path; kinds as `Before`.
pub fn snapshot_script(tag: &str, paths: &[(String, bool)]) -> String {
    let d = dir(tag);
    let mut s = format!(
        "umask 077\nd={d}\n\
         find /var/tmp -maxdepth 1 -name 'ethereon-*' -type d -mmin +1440 -exec rm -rf {{}} + 2>/dev/null\n\
         mkdir -p \"$d\" || {{ echo '@@NODIR'; exit 0; }}\n{CUR}\
         snap() {{\n\
           if [ -L \"$2\" ]; then echo \"@@E $1 link\"\n\
           elif [ -d \"$2\" ]; then if [ \"$3\" = 1 ]; then echo \"@@E $1 skip\"; else echo \"@@E $1 dir\"; fi\n\
           elif [ -f \"$2\" ]; then\n\
             n=$(wc -c < \"$2\" 2>/dev/null | tr -d ' ')\n\
             if [ -z \"$n\" ]; then echo \"@@E $1 unreadable\"\n\
             elif [ \"$n\" -gt {MAX_FILE} ]; then echo \"@@E $1 big\"\n\
             elif cp -p \"$2\" \"$d/$1\" 2>/dev/null; then echo \"@@E $1 file $(meta \"$2\")\"\n\
             else echo \"@@E $1 unreadable\"; fi\n\
           elif [ -e \"$2\" ]; then echo \"@@E $1 other\"\n\
           else echo \"@@E $1 absent\"; fi\n\
         }}\n"
    );
    for (i, (p, maybe)) in paths.iter().enumerate() {
        s.push_str(&format!("snap {i} {} {}\n", sh_path(p), u8::from(*maybe)));
    }
    s
}

/// What a path was before the command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Before {
    /// A regular file, copied: it can be restored.
    File,
    /// Nothing there: undo removes what the command created.
    Absent,
    /// Not followed (no undo): too big, a symbolic link, a folder, something else, unreadable.
    Big,
    Link,
    Dir,
    Other,
    Unreadable,
}

impl Before {
    pub fn undoable(self) -> bool {
        matches!(self, Before::File | Before::Absent)
    }
}

/// One line per path of `snapshot_script`'s output: (index, kind, meta). `skip` (a folder that
/// may be the target of `cp`) is left out. None if the folder could not be made.
pub fn parse_snapshot(out: &str) -> Option<Vec<(usize, Before, String)>> {
    if out.contains("@@NODIR") {
        return None;
    }
    let mut v = Vec::new();
    for l in out.lines() {
        let Some(rest) = l.strip_prefix("@@E ") else { continue };
        let mut it = rest.splitn(3, ' ');
        let (Some(i), Some(kind)) = (it.next().and_then(|x| x.parse().ok()), it.next()) else { continue };
        let b = match kind {
            "file" => Before::File,
            "absent" => Before::Absent,
            "big" => Before::Big,
            "link" => Before::Link,
            "dir" => Before::Dir,
            "skip" => continue,
            "other" => Before::Other,
            _ => Before::Unreadable,
        };
        v.push((i, b, it.next().unwrap_or("").trim().to_string()));
    }
    Some(v)
}

/// After the command: per path, `@@F <i> <hash or kind> <meta>`, then its diff against the copy.
pub fn diff_script(tag: &str, paths: &[(usize, String, Before)]) -> String {
    let mut s = format!("d={}\n{CUR}", dir(tag));
    s.push_str(&format!(
        "one() {{\n\
           echo \"@@F $1 $(cur \"$2\") $(meta \"$2\")\"\n\
           if [ \"$3\" = file ] && [ -f \"$2\" ]; then diff -u \"$d/$1\" \"$2\" 2>&1 | head -c {MAX_DIFF_FILE}\n\
           elif [ \"$3\" = file ]; then diff -u \"$d/$1\" /dev/null 2>&1 | head -c {MAX_DIFF_FILE}\n\
           elif [ -f \"$2\" ]; then diff -u /dev/null \"$2\" 2>&1 | head -c {MAX_DIFF_FILE}; fi\n\
         }}\n"
    ));
    for (i, p, b) in paths {
        let kind = if *b == Before::File { "file" } else { "absent" };
        s.push_str(&format!("one {i} {} {kind}\n", sh_path(p)));
    }
    s
}

/// One path after the command, from `diff_script`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct After {
    /// Hash of the file, or `absent` / `link` / `other`.
    pub state: String,
    pub meta: String,
    /// The diff without its two header lines (they name the copy in the private folder).
    pub diff: String,
}

pub fn parse_diff(out: &str) -> Vec<(usize, After)> {
    let mut v: Vec<(usize, After)> = Vec::new();
    // Header lines (`--- `, `+++ `) still to skip in the current diff.
    let mut header = 0;
    for l in out.lines() {
        if let Some(rest) = l.strip_prefix("@@F ") {
            let mut it = rest.splitn(3, ' ');
            let Some(i) = it.next().and_then(|x| x.parse().ok()) else { continue };
            let state = it.next().unwrap_or("").to_string();
            v.push((i, After { state, meta: it.next().unwrap_or("").trim().to_string(), diff: String::new() }));
            header = 2;
            continue;
        }
        let Some((_, a)) = v.last_mut() else { continue };
        if header > 0 && (l.starts_with("--- ") || l.starts_with("+++ ")) {
            header -= 1;
            continue;
        }
        header = 0;
        if a.diff.is_empty() && !(l.starts_with("@@ ") || l.starts_with([' ', '-', '+', '\\'])) {
            // Not a diff (no `diff` on the server, a binary file): kept as a note.
            a.diff.push_str(&format!("# {l}\n"));
            continue;
        }
        a.diff.push_str(l);
        a.diff.push('\n');
    }
    v
}

/// `+` and `-` lines of a diff.
pub fn counts(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(a, r), l| match l.as_bytes().first() {
        Some(b'+') if !l.starts_with("+++") => (a + 1, r),
        Some(b'-') if !l.starts_with("---") => (a, r + 1),
        _ => (a, r),
    })
}

/// A tracked path, as the undo and the revert see it.
#[derive(Clone, Debug)]
pub struct Tracked {
    pub index: usize,
    pub path: String,
    pub before: Before,
    /// What `diff_script` saw after the command (to notice a later change).
    pub after: String,
}

/// Puts files and firewall rules back as they were, then runs `reapply` (shared by the undo and
/// the automatic revert). Expects `$d`.
fn restore_body(files: &[Tracked], lockout: Option<&Lockout>) -> String {
    let mut s = String::new();
    for f in files {
        let p = sh_path(&f.path);
        match f.before {
            Before::File => s.push_str(&format!("cp -p \"$d/{}\" {p} && echo \"@@R {}\" || echo \"@@X {}\"\n", f.index, f.index, f.index)),
            Before::Absent => s.push_str(&format!(
                "if [ -f {p} ] || [ -L {p} ]; then rm -f -- {p} && echo \"@@R {i}\" || echo \"@@X {i}\"; else echo \"@@R {i}\"; fi\n",
                i = f.index
            )),
            _ => {}
        }
    }
    s.push_str(
        "if [ -f \"$d/nft\" ]; then nft flush ruleset && nft -f \"$d/nft\" && echo '@@FW nft'; fi\n\
         if [ -f \"$d/fw4\" ]; then iptables-restore < \"$d/fw4\" && echo '@@FW iptables'; fi\n\
         if [ -f \"$d/fw6\" ]; then ip6tables-restore < \"$d/fw6\" && echo '@@FW ip6tables'; fi\n",
    );
    for line in lockout.map(|l| l.reapply.as_slice()).unwrap_or_default() {
        s.push_str(line);
        s.push('\n');
    }
    s
}

/// The person's undo. Unless `force`, it first checks that every file is still what the
/// command left, and stops with `@@CHANGED <path>` lines if not. Ends with `@@DONE`.
pub fn undo_script(tag: &str, files: &[Tracked], lockout: Option<&Lockout>, force: bool) -> String {
    let mut s = format!("d={}\n{CUR}[ -d \"$d\" ] || {{ echo '@@GONE'; exit 0; }}\nok=1\n", dir(tag));
    if !force {
        for f in files {
            s.push_str(&format!(
                "[ \"$(cur {p})\" = {a} ] || {{ echo \"@@CHANGED {i}\"; ok=0; }}\n",
                p = sh_path(&f.path),
                a = sh_quote(&f.after),
                i = f.index
            ));
        }
    }
    s.push_str("[ $ok = 1 ] || exit 0\nrm -f \"$d/armed\"\n");
    s.push_str(&restore_body(files, lockout));
    s.push_str("rm -rf \"$d\"\necho '@@DONE'\n");
    s
}

/// Before a command that can cut access: saves the firewall rules (if it touches them), writes
/// the revert next to the copies and starts it detached: in `secs` seconds it restores
/// everything unless `$d/armed` is gone by then. Prints `@@ARMED`.
pub fn arm_script(tag: &str, files: &[Tracked], lockout: &Lockout, secs: u64) -> String {
    let d = dir(tag);
    let mut s = format!("umask 077\nd={d}\n[ -d \"$d\" ] || mkdir -p \"$d\" || exit 0\n");
    if lockout.firewall {
        s.push_str(
            "if command -v nft >/dev/null 2>&1; then nft list ruleset > \"$d/nft\" 2>/dev/null || rm -f \"$d/nft\"; fi\n\
             if command -v iptables-save >/dev/null 2>&1; then iptables-save > \"$d/fw4\" 2>/dev/null || rm -f \"$d/fw4\"; fi\n\
             if command -v ip6tables-save >/dev/null 2>&1; then ip6tables-save > \"$d/fw6\" 2>/dev/null || rm -f \"$d/fw6\"; fi\n",
        );
    }
    s.push_str(&format!("cat > \"$d/revert\" <<'ETHEREON_REVERT'\nd={d}\n{}ETHEREON_REVERT\n", restore_body(files, Some(lockout))));
    s.push_str(&format!(
        ": > \"$d/armed\"\n\
         job='sleep {secs}; [ -f \"$0/armed\" ] || exit 0; rm -f \"$0/armed\"; sh \"$0/revert\" > \"$0/reverted\" 2>&1'\n\
         if command -v setsid >/dev/null 2>&1; then setsid sh -c \"$job\" \"$d\" > /dev/null 2>&1 < /dev/null &\n\
         else nohup sh -c \"$job\" \"$d\" > /dev/null 2>&1 < /dev/null & fi\n\
         echo '@@ARMED'\n"
    ));
    s
}

/// After a fresh login: cancels the armed revert. Prints `@@DISARMED`, or `@@GONE` if it
/// already ran.
pub fn disarm_script(tag: &str) -> String {
    format!("d={}\nif [ -f \"$d/armed\" ]; then rm -f \"$d/armed\" && echo '@@DISARMED'; else echo '@@GONE'; fi\n", dir(tag))
}

/// Once an unconfirmed revert was due: prints `@@REVERTED` and what it did (then removes the
/// folder), `@@ARMED` if it has not run yet, or `@@GONE`.
pub fn status_script(tag: &str) -> String {
    format!(
        "d={}\nif [ -f \"$d/reverted\" ]; then echo '@@REVERTED'; cat \"$d/reverted\"; rm -rf \"$d\"; \
         elif [ -f \"$d/armed\" ]; then echo '@@ARMED'; else echo '@@GONE'; fi\n",
        dir(tag)
    )
}

// ------------------------------------------------------------------- a diff made here

/// A unified diff of two texts, with one hunk around everything that changed (for the
/// approval card of an upload, before anything is written). Empty if they are equal.
pub fn unified(old: &str, new: &str, path: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    if am.is_empty() && bm.is_empty() {
        return String::new();
    }
    let start = pre.saturating_sub(CONTEXT);
    let (a_end, b_end) = ((a.len() - suf + CONTEXT).min(a.len()), (b.len() - suf + CONTEXT).min(b.len()));
    let mut out = format!("--- a{path}\n+++ b{path}\n@@ -{},{} +{},{} @@\n", start + 1, a_end - start, start + 1, b_end - start);
    for l in &a[start..pre] {
        out.push_str(&format!(" {l}\n"));
    }
    // Longest common subsequence of the middle, so moved lines read as such. Too big: all out, all in.
    if am.len().saturating_mul(bm.len()) <= 4_000_000 {
        let mut t = vec![vec![0u32; bm.len() + 1]; am.len() + 1];
        for i in (0..am.len()).rev() {
            for j in (0..bm.len()).rev() {
                t[i][j] = if am[i] == bm[j] { t[i + 1][j + 1] + 1 } else { t[i + 1][j].max(t[i][j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < am.len() || j < bm.len() {
            if i < am.len() && j < bm.len() && am[i] == bm[j] {
                out.push_str(&format!(" {}\n", am[i]));
                i += 1;
                j += 1;
            } else if i < am.len() && (j == bm.len() || t[i + 1][j] >= t[i][j + 1]) {
                out.push_str(&format!("-{}\n", am[i]));
                i += 1;
            } else {
                out.push_str(&format!("+{}\n", bm[j]));
                j += 1;
            }
        }
    } else {
        am.iter().for_each(|l| out.push_str(&format!("-{l}\n")));
        bm.iter().for_each(|l| out.push_str(&format!("+{l}\n")));
    }
    for l in &a[a.len() - suf..a_end] {
        out.push_str(&format!(" {l}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::parse;

    fn w(cmd: &str) -> Writes {
        writes(&parse(cmd).unwrap())
    }
    fn paths(cmd: &str) -> Vec<String> {
        w(cmd).paths.into_iter().map(|(p, _)| p).collect()
    }

    #[test]
    fn finds_what_a_command_writes() {
        assert_eq!(paths("echo 'x' > /etc/app.conf"), ["/etc/app.conf"]);
        assert_eq!(paths("echo x >> notes.txt 2>/dev/null"), ["notes.txt"]);
        assert_eq!(paths("sed -i 's/a/b/' /etc/a.conf /etc/b.conf"), ["/etc/a.conf", "/etc/b.conf"]);
        assert_eq!(paths("sed -i.bak -e 's/a/b/' -e 's/c/d/' f.txt"), ["f.txt"]);
        assert_eq!(paths("sed -ne 's/a/b/p' f.txt"), Vec::<String>::new());
        assert_eq!(paths("perl -pi -e 's/a/b/' /srv/x.ini"), ["/srv/x.ini"]);
        assert_eq!(paths("cat a | sudo tee -a /etc/hosts > /dev/null"), ["/etc/hosts"]);
        assert_eq!(paths("cp /etc/a.conf /etc/a.conf.bak"), ["/etc/a.conf.bak", "/etc/a.conf.bak/a.conf"]);
        assert_eq!(paths("mv -f old.txt new.txt"), ["new.txt", "new.txt/old.txt", "old.txt"]);
        // The person sees the target, not the guess inside it.
        assert_eq!(w("cp /etc/a.conf /etc/a.conf.bak").shown(), ["/etc/a.conf.bak"]);
        assert_eq!(w("mv -f old.txt new.txt").shown(), ["new.txt", "old.txt"]);
        assert_eq!(w("cp -t /srv a.txt").shown(), ["/srv/a.txt"]);
        assert_eq!(paths("install -m 644 build/app.service -t /etc/systemd/system"), ["/etc/systemd/system/app.service"]);
        assert_eq!(paths("rm -f /tmp/a /tmp/b"), ["/tmp/a", "/tmp/b"]);
        assert_eq!(paths("truncate -s 0 /var/log/app.log"), ["/var/log/app.log"]);
        assert_eq!(paths("chmod 600 ~/notes.txt"), ["~/notes.txt"]);
        assert_eq!(paths("chown www-data:www-data /srv/a /srv/b"), ["/srv/a", "/srv/b"]);
        assert_eq!(paths("dd if=/dev/zero of=/srv/blob bs=1k count=1"), ["/srv/blob"]);
        // cd moves relative paths; a dynamic cd makes them unknown.
        assert_eq!(paths("cd /etc/nginx && sed -i 's/80/8080/' nginx.conf"), ["/etc/nginx/nginx.conf"]);
        assert_eq!(paths("cd conf.d; echo x > a.conf"), ["conf.d/a.conf"]);
        let u = w("cd $DIR && echo x > a.conf");
        assert!(u.paths.is_empty() && u.unknown == ["a.conf"]);
        // Not followed: paths built at run time, recursive changes, /proc.
        assert_eq!(w("echo x > $OUT").unknown, ["$OUT"]);
        assert_eq!(w("chmod -R 700 /srv").unknown, ["chmod -R 700 /srv"]);
        assert_eq!(w("echo 1 > /proc/sys/net/ipv4/ip_forward").unknown, ["/proc/sys/net/ipv4/ip_forward"]);
        // Reading is not writing.
        assert!(w("cat /etc/hosts; grep x /etc/a > /dev/null; ls -la").paths.is_empty());
    }

    #[test]
    fn knows_what_can_cut_access() {
        let lo = |c: &str| {
            let cmds = parse(c).unwrap();
            lockout(&cmds, &writes(&cmds))
        };
        let fw = lo("iptables -I INPUT -p tcp --dport 22 -j DROP").unwrap();
        assert!(fw.firewall && fw.revertible());
        let sshd = lo("echo 'DenyUsers bob' >> /etc/ssh/sshd_config && systemctl reload ssh").unwrap();
        assert!(sshd.why.iter().any(|w| w.contains("/etc/ssh/")));
        assert!(sshd.reapply.iter().any(|r| r.contains("kill -HUP")));
        let stop = lo("sudo systemctl stop ssh").unwrap();
        assert!(stop.reapply[0].contains("systemctl start 'ssh'"));
        let down = lo("ip link set dev eth0 down").unwrap();
        assert_eq!(down.reapply, ["ip link set dev 'eth0' up"]);
        assert!(lo("ufw deny 22").unwrap().firewall);
        assert!(lo("netplan apply").is_some());
        for safe in ["systemctl restart nginx", "ip a", "ip route show", "echo x > /etc/motd", "cat /etc/ssh/sshd_config"] {
            assert_eq!(lo(safe), None, "{safe}");
        }
    }

    #[test]
    fn parses_what_the_scripts_print() {
        let snap = parse_snapshot("@@E 0 file 644 0 0\n@@E 1 absent\n@@E 2 skip\n@@E 3 big\n").unwrap();
        assert_eq!(snap, vec![(0, Before::File, "644 0 0".into()), (1, Before::Absent, String::new()), (3, Before::Big, String::new())]);
        assert_eq!(parse_snapshot("@@NODIR\n"), None);
        let out = "@@F 0 ab12 644 0 0\n--- /var/tmp/ethereon-7/0\n+++ /etc/app.conf\n@@ -1 +1 @@\n-a\n+b\n@@F 1 absent \n";
        let d = parse_diff(out);
        assert_eq!(d[0].1.state, "ab12");
        assert_eq!(d[0].1.diff, "@@ -1 +1 @@\n-a\n+b\n");
        assert_eq!(counts(&d[0].1.diff), (1, 1));
        assert_eq!(d[1].1.state, "absent");
        let nodiff = parse_diff("@@F 0 ab12 644 0 0\nsh: diff: not found\n");
        assert_eq!(nodiff[0].1.diff, "# sh: diff: not found\n");
    }

    #[test]
    fn scripts_quote_paths_and_keep_home_relative() {
        let s = snapshot_script("t7", &[("~/it's.txt".into(), false), ("/etc/a b".into(), true)]);
        assert!(s.contains("snap 0 \"$HOME\"/'it'\\''s.txt' 0"));
        assert!(s.contains("snap 1 '/etc/a b' 1"));
        let files = [Tracked { index: 0, path: "/etc/app.conf".into(), before: Before::File, after: "ab12".into() }];
        let u = undo_script("t7", &files, None, false);
        assert!(u.contains("[ \"$(cur '/etc/app.conf')\" = 'ab12' ]"));
        assert!(u.contains("cp -p \"$d/0\" '/etc/app.conf'"));
        assert!(!undo_script("t7", &files, None, true).contains("@@CHANGED"));
        let arm = arm_script("t7", &files, &Lockout { why: vec!["x".into()], firewall: true, reapply: vec!["echo again".into()] }, 30);
        assert!(arm.contains("iptables-save") && arm.contains("sleep 30") && arm.contains("echo again\nETHEREON_REVERT"));
    }

    #[test]
    fn unified_diff_of_two_texts() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\ni\n";
        let d = unified(old, new, "/etc/x");
        assert!(d.starts_with("--- a/etc/x\n+++ b/etc/x\n@@ -2,7 +2,8 @@\n"), "{d}");
        assert!(d.contains("-e\n+E\n") && d.ends_with(" h\n+i\n"), "{d}");
        assert_eq!(counts(&d), (2, 1));
        assert_eq!(unified("same\n", "same\n", "/x"), "");
        assert_eq!(counts(&unified("", "one\ntwo\n", "/new")), (2, 0));
    }
}
