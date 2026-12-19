//! Rules learned from your approvals, tested against the past.
//!
//! On a host in Approval mode every command waits for a person, and many are the same thing
//! approved again and again (`systemctl restart nginx`) or always refused. `suggest` reads the
//! audit log and proposes, for each group and each host with rules of its own:
//!
//! - an **auto-approve** rule (`Policy::auto_approve`) for what was approved at least
//!   `MIN_APPROVED` times and never refused, as broad as the history allows: `systemctl restart`
//!   if every restart was approved, `systemctl restart nginx` if a restart of something else was
//!   refused;
//! - a **forbidden** rule (`Policy::deny`) for what was refused at least `MIN_REFUSED` times and
//!   never approved.
//!
//! Every proposal, and any rule change the person tries in the rules editor, is backtested
//! (`backtest`): the agent's past commands on the hosts it covers go through the rules again and
//! are compared with what really happened. The report counts the prompts it would have saved
//! and lists what it would have let through that a person refused (or nobody answered), and
//! what it would block that ran or was approved. A suggestion's backtest counts only the
//! requests it can change (those that run one of its programs).
//!
//! A replay uses today's forbidden list and hosts; a sudo request never auto-approves, so it
//! replays the same way. Only `run` requests are replayed, the last `MAX_REPLAY` of them, and
//! only from audit lines whose signature holds (`Audit::verified`): the agent runs on this PC
//! and could write an "approved" line itself.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::audit::Entry;
use crate::broker::Broker;
use crate::model::{Host, Mode, Policy, VaultData};
use crate::policy::{self, Verdict};
use crate::{intent, shell, Error, Result};

/// Approvals needed before an auto-approve rule is proposed.
pub const MIN_APPROVED: usize = 3;
/// Rejections needed before a forbidden rule is proposed.
pub const MIN_REFUSED: usize = 2;
/// Most past requests replayed (the newest).
const MAX_REPLAY: usize = 2000;
/// Most commands listed per kind in a backtest.
const MAX_LISTED: usize = 20;
/// Most suggestions shown at once.
const MAX_SUGGESTIONS: usize = 12;
/// Most rule sets replayed per place and kind, most frequent first.
/// ponytail: bounds the time on a long history; rarer commands are not looked at past it.
const MAX_TRIED: usize = 24;

/// Where a rule goes: a host's own rules or a group's.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Host(String),
    Group(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    AutoApprove,
    Deny,
}

/// A past request, as a backtest lists it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Replay {
    pub ts: String,
    pub host: String,
    pub command: String,
    /// What happened then: approved, rejected, timeout, allowed.
    pub decision: String,
}

/// What a rule change would have done to the agent's past requests.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Backtest {
    /// Requests replayed, and the oldest one's time.
    pub replayed: usize,
    pub since: Option<String>,
    /// A person approved them; with the change they would have run on their own.
    pub saved: usize,
    /// A person refused them or nobody answered; with the change they would have run. The
    /// first `MAX_LISTED`, and how many in all.
    pub let_through: Vec<Replay>,
    pub let_through_total: usize,
    /// They ran or were approved; with the change a rule would have refused them.
    pub blocked: Vec<Replay>,
    pub blocked_total: usize,
    /// A person refused them; with the change a rule refuses them without asking.
    pub caught: usize,
    /// They ran without asking; with the change they would have waited for a person.
    pub more_prompts: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    pub target: Target,
    pub kind: Kind,
    /// The rules to add (one per part of the command that is not just looking).
    pub rules: Vec<String>,
    /// Up to three of the commands it comes from.
    pub examples: Vec<String>,
    pub backtest: Backtest,
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Ran,
    Approved,
    Refused,
}

/// A `run` request of the agent (lines from before `Entry::tool` existed are recognized by shape).
fn is_run(e: &Entry) -> bool {
    match e.tool.as_str() {
        "run" => true,
        "" => {
            e.device != "ui"
                && !e.command.starts_with("download ")
                && !e.command.starts_with("upload ")
                && !e.command.contains("<enter>")
                && e.command != "[console read]"
        }
        _ => false,
    }
}

fn outcome(e: &Entry) -> Option<Outcome> {
    match e.decision.as_str() {
        "approved" => Some(Outcome::Approved),
        // A person opened the inspect window: as good as approving each one.
        "allowed" if e.approved_by.contains("inspect window") => Some(Outcome::Approved),
        "allowed" => Some(Outcome::Ran),
        "rejected" | "timeout" => Some(Outcome::Refused),
        _ => None,
    }
}

/// The hosts whose rules are the target's.
fn hosts_of<'a>(d: &'a VaultData, t: &Target) -> Vec<&'a Host> {
    match t {
        Target::Host(n) => d.hosts.iter().filter(|h| &h.name == n).collect(),
        Target::Group(g) => d.hosts.iter().filter(|h| h.policy.is_none() && h.group.as_ref() == Some(g)).collect(),
    }
}

/// The rules the target has today.
fn current(d: &VaultData, t: &Target) -> Option<Policy> {
    match t {
        Target::Host(n) => d.hosts.iter().find(|h| &h.name == n).map(|h| Broker::effective_policy(d, h)),
        Target::Group(g) => d.groups.iter().find(|x| &x.name == g).map(|x| x.policy.clone()),
    }
}

/// Every place rules live: groups that some host follows, and hosts with rules of their own
/// (or with no group to follow).
fn targets(d: &VaultData) -> Vec<Target> {
    let group_exists = |g: &String| d.groups.iter().any(|x| &x.name == g);
    let mut t: Vec<Target> = d
        .groups
        .iter()
        .filter(|g| d.hosts.iter().any(|h| h.policy.is_none() && h.group.as_ref() == Some(&g.name)))
        .map(|g| Target::Group(g.name.clone()))
        .collect();
    t.extend(d.hosts.iter().filter(|h| h.policy.is_some() || !h.group.as_ref().is_some_and(group_exists)).map(|h| Target::Host(h.name.clone())));
    t
}

/// The newest `run` requests on the target's hosts, oldest first, with their host.
fn runs<'a>(d: &'a VaultData, entries: &'a [Entry], t: &Target) -> Vec<(&'a Entry, &'a Host)> {
    let hosts = hosts_of(d, t);
    let mut v: Vec<(&Entry, &Host)> = entries
        .iter()
        .rev()
        .filter(|e| is_run(e) && outcome(e).is_some())
        .filter_map(|e| hosts.iter().find(|h| h.name == e.host).map(|h| (e, *h)))
        .take(MAX_REPLAY)
        .collect();
    v.reverse();
    v
}

fn replay(runs: &[(&Entry, &Host)], proposed: &Policy, deny: &[String]) -> Backtest {
    let mut bt = Backtest::default();
    let listed = |list: &mut Vec<Replay>, e: &Entry| {
        if list.len() < MAX_LISTED {
            list.push(Replay { ts: e.ts.clone(), host: e.host.clone(), command: e.command.clone(), decision: e.decision.clone() });
        }
    };
    let no_auto = Policy { auto_approve: vec![], ..proposed.clone() };
    // The same commands come back again and again: each is evaluated once (every host of a
    // target follows the same rules; only sudo and the base list of a serial host differ).
    let mut verdicts: HashMap<(&str, bool, bool), Verdict> = HashMap::new();
    for (e, h) in runs {
        let Some(out) = outcome(e) else { continue };
        bt.replayed += 1;
        bt.since.get_or_insert_with(|| e.ts.clone());
        let v = verdicts
            .entry((e.command.as_str(), e.sudo, h.is_serial()))
            .or_insert_with(|| Broker::evaluate(h, &e.command, if e.sudo { &no_auto } else { proposed }, deny));
        match (out, v) {
            (Outcome::Approved, Verdict::Allow) => bt.saved += 1,
            (Outcome::Refused, Verdict::Allow) => {
                bt.let_through_total += 1;
                listed(&mut bt.let_through, e);
            }
            (Outcome::Ran | Outcome::Approved, Verdict::Deny(_)) => {
                bt.blocked_total += 1;
                listed(&mut bt.blocked, e);
            }
            (Outcome::Refused, Verdict::Deny(_)) => bt.caught += 1,
            (Outcome::Ran, Verdict::Ask(_)) => bt.more_prompts += 1,
            _ => {}
        }
    }
    bt
}

/// What `proposed` (the target's rules, changed) would have done to the past requests.
pub fn backtest(d: &VaultData, entries: &[Entry], t: &Target, proposed: &Policy) -> Backtest {
    replay(&runs(d, entries, t), proposed, &d.denylist)
}

/// The rules that would cover `cmd`, broad and narrow: one per part that does not just look.
/// None if no rule could (hidden parts, a write through a redirect, words built at run time).
fn candidates(h: &Host, cmd: &str, pol: &Policy) -> Option<(Vec<String>, Vec<String>)> {
    if shell::suspicious_char(cmd).is_some() {
        return None;
    }
    let cmds = shell::parse(cmd).ok()?;
    let base = if h.is_serial() { policy::default_allowlist_serial() } else { policy::default_allowlist() };
    let (mut broad, mut narrow) = (Vec::new(), Vec::new());
    for c in &cmds {
        if c.hidden.is_some() || c.note.is_some() || intent::redirects_ok(c).is_err() {
            return None;
        }
        if c.argv.is_empty() || c.wrapper || c.func || policy::simple_only_looks(c, pol, &base) {
            continue;
        }
        if c.argv.iter().any(|w| w.dynamic) {
            return None;
        }
        let (b, n) = generalize(c);
        if !broad.contains(&b) {
            broad.push(b);
        }
        if !narrow.contains(&n) {
            narrow.push(n);
        }
    }
    (!broad.is_empty()).then_some((broad, narrow))
}

/// A rule for one command: the program and its subcommand (`systemctl restart`), and the same
/// with the next word (`systemctl restart nginx`). Without a subcommand, the program and its
/// flags (`nginx -t`), which the rule then requires.
fn generalize(c: &shell::Simple) -> (String, String) {
    let plain = |s: &str| s.chars().next().is_some_and(|ch| ch.is_ascii_alphanumeric()) && s.chars().all(|ch| ch.is_ascii_alphanumeric() || "_.:@+-".contains(ch));
    let prog = c.program();
    let pos: Vec<&str> = c.args().iter().map(|a| a.text.as_str()).filter(|t| !t.starts_with('-')).collect();
    match pos.first() {
        Some(sub) if plain(sub) => {
            let broad = format!("{prog} {sub}");
            let narrow = match pos.get(1) {
                Some(n) if plain(n) => format!("{broad} {n}"),
                _ => broad.clone(),
            };
            (broad, narrow)
        }
        _ => {
            let flags = c.args().iter().map(|a| a.text.as_str()).filter(|t| t.len() > 1 && t.starts_with('-') && plain(t.trim_start_matches('-')));
            let r = std::iter::once(prog).chain(flags).collect::<Vec<_>>().join(" ");
            (r.clone(), r)
        }
    }
}

/// Rule proposals from the audit log (see the header).
pub fn suggest(d: &VaultData, entries: &[Entry]) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for t in targets(d) {
        let Some(cur) = current(d, &t).filter(|p| p.mode == Mode::Approval) else { continue };
        let runs = runs(d, entries, &t);
        // The programs each request runs, parsed once: a candidate replays only the requests
        // that run one of its programs, the only ones whose verdict it can change. So a
        // suggestion's backtest is what adding it changes.
        let progs: Vec<Vec<String>> = runs.iter().map(|(e, _)| programs(&e.command)).collect();
        let try_rules = |kind: Kind, rules: &[String]| {
            let mut p = cur.clone();
            match kind {
                Kind::AutoApprove => p.auto_approve.extend_from_slice(rules),
                Kind::Deny => p.deny.extend_from_slice(rules),
            }
            let touched: Vec<&str> = rules.iter().filter_map(|r| r.split_whitespace().next()).map(shell::basename).collect();
            let relevant: Vec<_> =
                runs.iter().zip(&progs).filter(|(_, ps)| ps.is_empty() || ps.iter().any(|p| touched.contains(&p.as_str()))).map(|(r, _)| *r).collect();
            let mut bt = replay(&relevant, &p, &d.denylist);
            bt.replayed = runs.len();
            bt.since = runs.first().map(|(e, _)| e.ts.clone());
            bt
        };
        // Candidate rule sets with the commands they come from: approved ones (never sudo) for
        // auto-approve, rejected ones for forbidden.
        let mut approved: HashMap<(Vec<String>, Vec<String>), Vec<&str>> = HashMap::new();
        let mut rejected: HashMap<(Vec<String>, Vec<String>), Vec<&str>> = HashMap::new();
        for (e, h) in &runs {
            let pick = match (outcome(e), e.decision.as_str()) {
                (Some(Outcome::Approved), _) if !e.sudo => &mut approved,
                (_, "rejected") => &mut rejected,
                _ => continue,
            };
            if let Some(c) = candidates(h, &e.command, &cur) {
                pick.entry(c).or_default().push(e.command.as_str());
            }
        }
        for (kind, found) in [(Kind::AutoApprove, approved), (Kind::Deny, rejected)] {
            let (existing, min) = match kind {
                Kind::AutoApprove => (&cur.auto_approve, MIN_APPROVED),
                Kind::Deny => (&cur.deny, MIN_REFUSED),
            };
            // Commands per broad rule set: one that comes from fewer than the minimum cannot
            // be proposed, broad or narrow.
            let mut per_broad: HashMap<Vec<String>, usize> = HashMap::new();
            for ((broad, _), cmds) in &found {
                *per_broad.entry(broad.clone()).or_default() += cmds.len();
            }
            let mut keyed: Vec<_> = found.into_iter().filter(|((broad, _), _)| per_broad[broad] >= min).collect();
            keyed.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
            let (mut tried, mut proposed): (Vec<Vec<String>>, Vec<Vec<String>>) = (Vec::new(), Vec::new());
            for ((broad, narrow), cmds) in keyed {
                for rules in [broad, narrow] {
                    let new: Vec<String> = rules.iter().filter(|r| !existing.contains(r)).cloned().collect();
                    // Already covered (by a rule the target has or one proposed above).
                    if new.is_empty() || proposed.contains(&new) {
                        break;
                    }
                    // The broad set failed for another command: its narrow one may still do.
                    if tried.contains(&new) {
                        continue;
                    }
                    if tried.len() >= MAX_TRIED {
                        break;
                    }
                    tried.push(new.clone());
                    let bt = try_rules(kind, &new);
                    let good = match kind {
                        Kind::AutoApprove => bt.let_through.is_empty() && bt.saved >= MIN_APPROVED,
                        Kind::Deny => bt.blocked.is_empty() && bt.caught >= MIN_REFUSED,
                    };
                    if good {
                        proposed.push(new.clone());
                        out.push(Suggestion { target: t.clone(), kind, rules: new, examples: examples(&cmds), backtest: bt });
                        break;
                    }
                }
            }
        }
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.backtest.saved + s.backtest.caught));
    out.truncate(MAX_SUGGESTIONS);
    out
}

/// The programs a command runs; empty if it does not parse.
fn programs(cmd: &str) -> Vec<String> {
    shell::parse(cmd).map(|cs| cs.iter().map(|c| c.program().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default()
}

fn examples(cmds: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for c in cmds.iter().rev() {
        if !v.iter().any(|x| x == c) {
            v.push(c.to_string());
        }
        if v.len() == 3 {
            break;
        }
    }
    v
}

/// Adds `rules` to the target. A host that followed its group gets rules of its own, copied
/// from the group's.
pub fn apply(d: &mut VaultData, t: &Target, kind: Kind, rules: &[String]) -> Result<()> {
    let rules: Vec<String> = rules.iter().map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
    if rules.is_empty() || rules.iter().any(|r| r.contains('\n')) {
        return Err(Error::Invalid("give one rule per line".into()));
    }
    let pol = match t {
        Target::Host(n) => {
            let inherited = d.hosts.iter().find(|h| &h.name == n).map(|h| Broker::effective_policy(d, h));
            let h = d.hosts.iter_mut().find(|h| &h.name == n).ok_or_else(|| Error::NotFound(format!("host `{n}`")))?;
            h.policy.get_or_insert_with(|| inherited.unwrap_or_default())
        }
        Target::Group(g) => &mut d.groups.iter_mut().find(|x| &x.name == g).ok_or_else(|| Error::NotFound(format!("group `{g}`")))?.policy,
    };
    let list = match kind {
        Kind::AutoApprove => &mut pol.auto_approve,
        Kind::Deny => &mut pol.deny,
    };
    for r in rules {
        if !list.contains(&r) {
            list.push(r);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Group;

    fn entry(host: &str, cmd: &str, decision: &str) -> Entry {
        Entry { ts: "2026-12-18T14:00:00Z".into(), device: "pc".into(), host: host.into(), command: cmd.into(), decision: decision.into(), tool: "run".into(), ..Default::default() }
    }

    fn vault() -> VaultData {
        let host = |name: &str, group: Option<&str>| Host { name: name.into(), group: group.map(String::from), ..Default::default() };
        VaultData {
            hosts: vec![host("web-1", Some("web")), host("web-2", Some("web")), host("db", None)],
            groups: vec![Group { name: "web".into(), policy: Policy { mode: Mode::Approval, ..Default::default() } }],
            denylist: policy::default_denylist(),
            ..Default::default()
        }
    }

    #[test]
    fn proposes_the_broadest_rule_the_history_allows() {
        let d = vault();
        let mut log = vec![
            entry("web-1", "systemctl restart nginx", "approved"),
            entry("web-2", "systemctl restart nginx && systemctl status nginx | head", "approved"),
            entry("web-1", "systemctl restart nginx", "approved"),
            entry("web-2", "systemctl restart php-fpm", "approved"),
        ];
        let s = suggest(&d, &log);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].target, Target::Group("web".into()));
        assert_eq!(s[0].rules, ["systemctl restart"]);
        assert_eq!(s[0].backtest.saved, 4);
        // Someone refused a restart of sshd: the broad rule would let it through, so the
        // proposal narrows to nginx.
        log.push(entry("web-1", "systemctl restart sshd", "rejected"));
        let s = suggest(&d, &log);
        assert_eq!(s[0].rules, ["systemctl restart nginx"]);
        assert_eq!(s[0].backtest.saved, 3);
        assert!(s[0].backtest.let_through.is_empty());
    }

    #[test]
    fn sudo_read_only_and_unanalyzable_commands_teach_nothing() {
        let d = vault();
        let mut log = Vec::new();
        for _ in 0..5 {
            log.push(Entry { sudo: true, ..entry("web-1", "systemctl restart nginx", "approved") });
            log.push(entry("web-1", "cat /etc/hosts", "approved"));
            log.push(entry("web-1", "echo x > /etc/motd", "approved"));
            log.push(entry("web-1", "systemctl restart $(cat /tmp/u)", "approved"));
            log.push(Entry { tool: "download".into(), ..entry("web-1", "download /etc/hosts", "approved") });
        }
        assert!(suggest(&d, &log).is_empty());
    }

    #[test]
    fn proposes_forbidding_what_is_always_refused() {
        let d = vault();
        let log = vec![
            entry("web-1", "systemctl stop nginx", "rejected"),
            entry("web-2", "systemctl stop nginx", "rejected"),
            entry("web-1", "systemctl restart nginx", "approved"),
        ];
        let s = suggest(&d, &log);
        let deny = s.iter().find(|s| s.kind == Kind::Deny).unwrap();
        assert_eq!(deny.rules, ["systemctl stop"]);
        assert_eq!(deny.backtest.caught, 2);
        assert!(deny.backtest.blocked.is_empty());
    }

    #[test]
    fn backtest_reports_what_a_rule_would_have_changed() {
        let d = vault();
        let log = vec![
            entry("web-1", "docker restart app", "approved"),
            entry("web-1", "docker rm -f app", "rejected"),
            entry("web-2", "docker restart app", "timeout"),
            entry("db", "docker restart app", "approved"),
            Entry { approved_by: "inspect window".into(), ..entry("web-2", "docker ps", "allowed") },
        ];
        let group = Target::Group("web".into());
        let proposed = Policy { mode: Mode::Approval, auto_approve: vec!["docker".into()], ..Default::default() };
        let bt = backtest(&d, &log, &group, &proposed);
        // `db` is not in the group; `docker ps` only looks and was approved by an inspect window.
        assert_eq!(bt.replayed, 4);
        assert_eq!(bt.saved, 2);
        let through: Vec<&str> = bt.let_through.iter().map(|r| r.command.as_str()).collect();
        assert_eq!(through, ["docker rm -f app", "docker restart app"]);
        let deny = Policy { mode: Mode::Approval, deny: vec!["docker restart".into()], ..Default::default() };
        let bt = backtest(&d, &log, &group, &deny);
        assert_eq!(bt.blocked.len(), 1);
        assert_eq!(bt.caught, 1);
    }

    #[test]
    fn apply_adds_rules_where_they_belong() {
        let mut d = vault();
        apply(&mut d, &Target::Group("web".into()), Kind::AutoApprove, &["systemctl restart nginx".into()]).unwrap();
        assert_eq!(d.groups[0].policy.auto_approve, ["systemctl restart nginx"]);
        // A host that followed its group gets its own copy, rule included.
        apply(&mut d, &Target::Host("web-1".into()), Kind::Deny, &["docker rm".into(), "docker rm".into()]).unwrap();
        let own = d.hosts[0].policy.as_ref().unwrap();
        assert_eq!(own.deny, ["docker rm"]);
        assert_eq!(own.auto_approve, ["systemctl restart nginx"]);
        assert!(apply(&mut d, &Target::Host("nope".into()), Kind::Deny, &["x".into()]).is_err());
        assert!(apply(&mut d, &Target::Group("web".into()), Kind::Deny, &[" ".into()]).is_err());
    }
}
