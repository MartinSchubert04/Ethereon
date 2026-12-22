//! Las opciones de los programas donde importa cual es la primera palabra suelta: el comando
//! que corre un envoltorio (`sudo -u x CMD`) o el subcomando (`docker --log-level info rm`).
//!
//! Para saberlo hay que saber que opciones llevan un valor aparte. Una que no esta en la tabla
//! no se adivina: quien pregunta decide (el comando queda oculto, o no cuenta como inspeccion).

use crate::shell::Word;

/// Opciones cortas por letra y largas por nombre, separadas por espacios.
pub struct Opts {
    /// Cortas con valor (`-n 5` o `-n5`).
    short_val: &'static str,
    /// Cortas sin valor (se juntan: `-it`), o con un valor que solo va pegado.
    short: &'static str,
    /// Largas con valor aparte (`--user x`). Con `=` no hace falta conocerlas.
    long_val: &'static str,
    long: &'static str,
}

impl Opts {
    /// Cuantos argumentos ocupa la opcion `args[i]` (1, o 2 con su valor), o None si no se sabe.
    pub fn len(&self, args: &[Word], i: usize) -> Option<usize> {
        let w = &args[i];
        let t = w.text.as_str();
        if let Some(name) = t.strip_prefix("--") {
            let known = |list: &str| list.split(' ').any(|n| n == name);
            return if name.contains('=') || known(self.long) {
                Some(1)
            } else if known(self.long_val) {
                Some(2)
            } else {
                None
            };
        }
        let letters = &t[1..];
        for (k, c) in letters.char_indices() {
            if self.short_val.contains(c) {
                return Some(if k + c.len_utf8() == letters.len() { 2 } else { 1 });
            }
            if !self.short.contains(c) {
                return None;
            }
        }
        // `-$X`: con un valor que se sabe al correr puede ser cualquier cosa.
        (!w.dynamic).then_some(1)
    }

    /// El indice de la primera palabra suelta desde `i`, salteando opciones. `Err` con la opcion
    /// que no se conoce.
    pub fn first(&self, args: &[Word], mut i: usize) -> Result<usize, String> {
        while i < args.len() && is_opt(&args[i]) {
            if args[i].text == "--" {
                return Ok(i + 1);
            }
            i += self.len(args, i).ok_or_else(|| args[i].text.clone())?;
        }
        Ok(i.min(args.len()))
    }
}

pub fn is_opt(w: &Word) -> bool {
    w.text.len() > 1 && w.text.starts_with('-')
}

macro_rules! opts {
    ($sv:literal, $s:literal, $lv:literal, $l:literal) => {
        &Opts { short_val: $sv, short: $s, long_val: $lv, long: $l }
    };
}

/// Los envoltorios: corren el comando que les sigue. El numero es cuantas palabras van antes
/// (`timeout DURACION cmd`).
pub fn wrapper(prog: &str) -> Option<(&'static Opts, usize)> {
    Some(match prog {
        "sudo" => (
            opts!("ugpCUrtTDRh", "ABbEeHiKklnPSsvVN", "user group prompt close-from other-user role type command-timeout chdir chroot host",
                "askpass background bell preserve-env edit set-home help login remove-timestamp reset-timestamp list no-update non-interactive preserve-groups stdin shell validate version"),
            0,
        ),
        "doas" => (opts!("uC", "Lns", "", ""), 0),
        "pkexec" => (opts!("", "", "user", "disable-internal-agent keep-cwd"), 0),
        "gosu" | "su-exec" => (opts!("", "", "", ""), 1),
        "fakeroot" => (opts!("lsifb", "uhv", "lib faked save-file load-file fd-base", "unknown-is-real help version"), 0),
        "env" => (opts!("uCaPS", "0iv", "unset chdir argv0 split-string", "null ignore-environment debug list-signal-handling block-signal default-signal ignore-signal"), 0),
        "nice" => (opts!("n", "0123456789", "adjustment", ""), 0),
        "ionice" => (opts!("cnpPu", "t", "class classdata pid pgid uid", "ignore"), 0),
        "timeout" => (opts!("sk", "vfp", "signal kill-after", "foreground preserve-status verbose"), 1),
        "stdbuf" => (opts!("ioe", "", "input output error", ""), 0),
        "exec" => (opts!("a", "cl", "", ""), 0),
        "xargs" => (
            opts!("InPLdEsaJR", "0rtpxoe{}il123456789", "arg-file delimiter max-args max-procs max-chars process-slot-var",
                "null no-run-if-empty verbose interactive exit open-tty show-limits max-lines replace eof"),
            0,
        ),
        "watch" => (opts!("nqs", "dbcCegprtwxfhv", "interval equexit shotsdir", "beep color no-color differences errexit chgexit precise no-rerun no-title no-wrap exec follow"), 0),
        "strace" | "ltrace" => (opts!("eopsuaEIOSXPUbAn", "cCdfFhikqrtTvVxyzZwD", "", ""), 0),
        "nohup" | "builtin" => (opts!("", "", "", ""), 0),
        "command" | "unbuffer" => (opts!("", "p", "", ""), 0),
        "setsid" => (opts!("", "cfw", "", "ctty fork wait"), 0),
        "time" => (opts!("fo", "apvq", "format output", "append portability verbose quiet"), 0),
        "chrt" => (opts!("TPD", "abdfimoprRv", "sched-runtime sched-period sched-deadline", "all-tasks batch deadline fifo idle max other pid reset-on-fork rr verbose"), 1),
        "taskset" => (opts!("", "apc", "", "all-tasks pid cpu-list"), 1),
        "flock" => (opts!("wE", "sxeunoFv", "timeout wait conflict-exit-code", "shared exclusive unlock nonblock nb close no-fork verbose"), 1),
        "chroot" => (opts!("", "", "userspec groups", "skip-chdir"), 1),
        "busybox" => (opts!("", "", "", ""), 0),
        _ => return None,
    })
}

/// Las opciones que van antes del subcomando. `docker compose` tiene las suyas.
pub fn global(prog: &str) -> Option<&'static Opts> {
    Some(match prog {
        "docker" | "podman" | "nerdctl" => opts!("cHlan", "Dvr",
            "config context host log-level tlscacert tlscert tlskey connection identity root runroot url namespace address storage-driver cgroup-manager tmpdir",
            "debug tls tlsverify version help remote insecure-registry"),
        "docker compose" | "docker-compose" => opts!("fp", "vh", "file project-name profile env-file project-directory ansi progress parallel",
            "all-resources compatibility dry-run verbose version help no-ansi"),
        "systemctl" => opts!("ptHMnosP", "alqrfiTh",
            "property type state host machine lines output signal kill-who kill-whom job-mode root image timestamp what when preset-mode boot-loader-entry reboot-argument check-inhibitors legend",
            "all full failed quiet no-pager no-legend plain recursive reverse after before show-types show-transaction with-dependencies force now runtime global user system value no-wall no-block wait no-ask-password no-warn no-reload help version"),
        "hostnamectl" | "timedatectl" => opts!("HMpP", "ah", "host machine property json", "no-pager all value monitor no-ask-password adjust-system-clock static transient pretty help version"),
        "crictl" => opts!("cirt", "Dhv", "config image-endpoint runtime-endpoint timeout", "debug help version"),
        "helm" => opts!("n", "h",
            "namespace kube-context kubeconfig kube-apiserver kube-as-user kube-as-group kube-ca-file kube-tls-server-name kube-token registry-config repository-cache repository-config burst-limit qps",
            "debug help kube-insecure-skip-tls-verify"),
        "skopeo" => opts!("", "hv", "policy registries.d tmpdir override-arch override-os override-variant command-timeout registries-conf user-agent-prefix", "debug insecure-policy help version"),
        _ => return None,
    })
}

/// Las opciones globales de kubectl / oc que no llevan valor.
const KUBE_FLAGS: &[&str] = &[
    "-h", "--help", "--insecure-skip-tls-verify", "--match-server-version", "--warnings-as-errors", "--disable-compression",
    "--logtostderr", "--alsologtostderr", "--one-output", "--skip-headers", "--skip-log-headers", "--add-dir-header",
];

/// Donde esta el verbo (o subverbo) de kubectl / oc a partir de `i`. Una opcion que no conoce
/// en ese punto se lleva la palabra que sigue: es lo que hace kubectl (`kubectl --cache-dir get
/// delete pod x` borra).
pub fn kube_verb(args: &[Word], mut i: usize) -> usize {
    while i < args.len() && is_opt(&args[i]) && args[i].text != "--" {
        let t = args[i].text.as_str();
        let alone = t.contains('=') || KUBE_FLAGS.contains(&t) || (!t.starts_with("--") && t.len() > 2);
        i += if alone { 1 } else { 2 };
    }
    i.min(args.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<Word> {
        s.split(' ').map(|t| Word { text: t.into(), ..Default::default() }).collect()
    }

    #[test]
    fn finds_the_first_loose_word() {
        let at = |prog: &str, s: &str| wrapper(prog).unwrap().0.first(&words(s), 0);
        assert_eq!(at("sudo", "-n -u root ls"), Ok(3));
        assert_eq!(at("sudo", "-nu root ls"), Ok(2));
        assert_eq!(at("xargs", "-0rn1 --max-procs=4 ls"), Ok(2));
        assert_eq!(at("xargs", "--process-slot-var X ls"), Ok(2));
        assert_eq!(at("nice", "-n5 -- ls"), Ok(2));
        assert_eq!(at("xargs", "--new-option X ls"), Err("--new-option".into()));
        assert_eq!(kube_verb(&words("--cache-dir get delete pod web"), 0), 2);
        assert_eq!(kube_verb(&words("-nweb --context=a -v 6 get pods"), 0), 4);
        let docker = global("docker").unwrap();
        assert_eq!(docker.first(&words("--log-level info rm -f web"), 0), Ok(2));
    }
}
