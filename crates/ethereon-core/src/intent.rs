//! Inspect: si un comando solo mira (no cambia nada), por lo que hace y no solo por el
//! nombre del programa. Lo usan el modo Inspect de un host (`policy::evaluate_with`) y la
//! ventana "Allow inspect for N min" de una aprobacion (`broker.rs`).
//!
//! Una linea es de inspeccion si cada comando simple que va a correr lo es (`shell.rs` ya
//! separa pipes, `;`, `$( )`, `for`, asignaciones, `sh -c` y el `exec` dentro de un pod o
//! contenedor) y ninguna redireccion escribe en un archivo. Aca esta lo que no se puede
//! decidir con una regla de texto (`special`):
//!
//! - `oc` / `kubectl`: por verbo (`get`, `describe`, `logs`, `top`, `adm top`,
//!   `rollout status|history`...), con cualquier opcion; nunca secrets ni el token.
//! - `curl`: solo GET o HEAD (datos solo con `-G`), sin escribir archivos salvo /dev/null y
//!   solo http(s). `wget`: solo `--spider` o a la salida.
//! - `redis-cli`: por comando (`info`, `dbsize`, `slowlog len`, `ping`...).
//! - `php -i`, `php-fpm -t`: solo esas opciones (con un archivo, `php` corre un script).
//! - La prueba de puerto `echo > /dev/tcp/HOST/PUERTO`: abre la conexion sin mandar nada.
//!
//! El resto va por la lista base de `policy::default_allowlist`. Es una heuristica: un GET a
//! una API mal hecha puede cambiar algo. Por eso lo prohibido y las reglas `path:` se aplican
//! antes, y `sudo` nunca cuenta como inspeccion.

use crate::shell::{Simple, Word, SHELLS};

/// Envoltorios que no cambian lo que hace el comando de adentro.
pub const SAFE_WRAPPERS: &[&str] = &["timeout", "nice", "ionice", "nohup", "time", "stdbuf", "xargs", "command", "watch", "unbuffer"];

/// Un envoltorio cuyo comando de adentro ya se reviso aparte: un `timeout`, una shell con
/// `-c` que se pudo leer, o el `exec` de oc/kubectl/docker/podman.
pub fn wrapper_ok(c: &Simple) -> bool {
    c.wrapper
        && (SAFE_WRAPPERS.contains(&c.program())
            || SHELLS.contains(&c.program())
            || matches!(c.program(), "oc" | "kubectl" | "kubectl.exe" | "docker" | "podman" | "nerdctl" | "docker-compose"))
}

/// Las redirecciones de `c` no escriben nada: a /dev/null, o la prueba de puerto.
pub fn redirects_ok(c: &Simple) -> Result<(), String> {
    for r in c.redirs.iter().filter(|r| r.writes_file()) {
        if net_dev(&r.target.text) && port_probe(c) {
            continue;
        }
        return Err(format!("writing to `{}` changes something", r.target.text));
    }
    Ok(())
}

fn net_dev(t: &str) -> bool {
    t.starts_with("/dev/tcp/") || t.starts_with("/dev/udp/")
}

/// `echo > /dev/tcp/h/p`, `: > ...`, `true > ...` o `cat < /dev/null > ...`: abre la
/// conexion y no manda nada (o solo un salto de linea).
fn port_probe(c: &Simple) -> bool {
    let args = c.args();
    match c.program() {
        "" | ":" | "true" => true,
        "echo" => args.iter().all(|a| a.text.is_empty() || matches!(a.text.as_str(), "-n" | "-e" | "-ne" | "-en")),
        "cat" => args.is_empty() && c.redirs.iter().any(|r| r.op.starts_with('<') && r.target.text == "/dev/null"),
        _ => false,
    }
}

/// Lo que sabe este modulo de `c`: `Some(Ok)` mira, `Some(Err(motivo))` cambia o muestra un
/// secreto, `None` no es uno de estos programas (decide la lista).
pub fn special(c: &Simple) -> Option<Result<(), String>> {
    let p = c.program();
    Some(match p {
        "oc" | "kubectl" | "kubectl.exe" => kube(c),
        "curl" => curl(c),
        "wget" => wget(c),
        "redis-cli" => redis(c),
        _ if p == "php" || p.starts_with("php") && p[3..].chars().all(|ch| ch.is_ascii_digit() || ch == '.') || p.starts_with("php-fpm") => php(c),
        _ => return None,
    })
}

fn texts(args: &[Word]) -> Vec<&str> {
    args.iter().map(|w| w.text.as_str()).collect()
}

/// Los argumentos sueltos, salteando el valor de las opciones de `with_value` (`-n ns`).
fn positionals<'a>(args: &[&'a str], with_value: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        if a == "--" {
            out.extend(&args[i + 1..]);
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            if !a.contains('=') && with_value.contains(&a) {
                i += 1;
            }
        } else {
            out.push(a);
        }
        i += 1;
    }
    out
}

// ----------------------------------------------------------------------- oc / kubectl

const KUBE_VALUE: &[&str] = &[
    "-n", "--namespace", "--context", "--cluster", "--user", "--kubeconfig", "--server", "-s", "--token", "--as",
    "--as-group", "--as-uid", "--request-timeout", "--certificate-authority", "--client-certificate", "--client-key",
    "--tls-server-name", "-o", "--output", "-l", "--selector", "-c", "--container", "--field-selector", "--sort-by",
    "--since", "--since-time", "--tail", "--template", "-L", "--label-columns", "--chunk-size", "--limit-bytes",
    "--max-log-requests", "--revision", "-f", "--filename", "-k", "--kustomize", "--timeout", "--for", "-v", "--v",
    "--loglevel", "--subresource", "--show-kind", "--api-group", "--resource", "--containers",
];

fn kube(c: &Simple) -> Result<(), String> {
    let p = c.program();
    let args = texts(c.args());
    // Secrets: ni `get secret`, ni `describe secrets/x`, ni `get deploy,secret`.
    if args.iter().any(|a| a.to_ascii_lowercase().contains("secret")) {
        return Err(format!("`{p}` would show secrets"));
    }
    let has = |names: &[&str]| args.iter().any(|a| names.iter().any(|n| a == n || a.starts_with(&format!("{n}="))));
    let pos = positionals(&args, KUBE_VALUE);
    let verb = pos.first().copied().unwrap_or("");
    let sub = pos.get(1).copied().unwrap_or("");
    let ok = match verb {
        "get" | "describe" | "logs" | "top" | "explain" | "api-resources" | "api-versions" | "version" | "events" | "status"
        | "projects" | "wait" => true,
        "cluster-info" => !has(&["--output-directory"]),
        "whoami" => !has(&["-t", "--show-token"]),
        "auth" => matches!(sub, "can-i" | "whoami"),
        "adm" => sub == "top",
        "rollout" => matches!(sub, "status" | "history"),
        "config" => matches!(sub, "view" | "current-context" | "get-contexts" | "get-clusters" | "get-users") && !has(&["--raw"]),
        // Sin nombre muestra el proyecto actual; con nombre lo cambia.
        "project" => pos.len() == 1,
        "image" => sub == "info",
        _ => false,
    };
    if ok {
        Ok(())
    } else if verb == "whoami" || verb == "config" {
        Err(format!("`{p} {verb}` with that option shows a credential"))
    } else {
        Err(format!("`{p} {}` can change something", [verb, sub].join(" ").trim()))
    }
}

// ----------------------------------------------------------------------------- curl

/// Opciones cortas de curl que llevan un valor.
const CURL_SHORT_VALUE: &str = "AbcCdDeEFHKmorTuUwxXyYztQP";
/// Opciones largas de curl que llevan un valor (las que no estan, se toman sin valor).
const CURL_LONG_VALUE: &[&str] = &[
    "header", "user-agent", "user", "data", "data-raw", "data-binary", "data-ascii", "data-urlencode", "json", "form",
    "form-string", "output", "request", "write-out", "max-time", "connect-timeout", "cookie", "cookie-jar", "cacert",
    "capath", "cert", "key", "pass", "cert-type", "key-type", "proxy", "proxy-user", "resolve", "connect-to", "retry",
    "retry-delay", "retry-max-time", "referer", "url", "unix-socket", "abstract-unix-socket", "interface",
    "dns-servers", "limit-rate", "max-filesize", "range", "time-cond", "trace", "trace-ascii", "config",
    "dump-header", "output-dir", "upload-file", "quote", "oauth2-bearer", "aws-sigv4", "ciphers", "proto",
    "proto-redir", "noproxy", "hsts", "alt-svc", "etag-save", "etag-compare", "stderr", "libcurl", "url-query",
    "variable", "max-redirs", "expect100-timeout", "happy-eyeballs-timeout-ms", "keepalive-time", "local-port",
    "tls-max", "ssl-sessions", "preproxy", "socks5", "socks5-hostname", "service-name", "netrc-file", "create-file-mode",
];

fn curl(c: &Simple) -> Result<(), String> {
    let args = texts(c.args());
    let (mut get, mut data) = (false, false);
    let to_nowhere = |v: Option<&str>| matches!(v, Some("/dev/null") | Some("-"));
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        if a == "--" {
            for u in &args[i + 1..] {
                url_ok(u)?;
            }
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (long, None),
            };
            let val = match inline {
                Some(v) => Some(v),
                None if CURL_LONG_VALUE.contains(&name) => {
                    i += 1;
                    args.get(i).copied()
                }
                None => None,
            };
            match name {
                "get" => get = true,
                "data" | "data-raw" | "data-binary" | "data-ascii" | "data-urlencode" => data = true,
                "request" if !method_ok(val) => return Err(format!("`curl --request {}` is not a GET", val.unwrap_or(""))),
                "output" | "dump-header" | "trace" | "trace-ascii" | "stderr" if !to_nowhere(val) => {
                    return Err(format!("`curl --{name}` writes a file"));
                }
                "url" => url_ok(val.unwrap_or(""))?,
                "json" | "form" | "form-string" | "upload-file" | "remote-name" | "remote-name-all" | "remote-header-name"
                | "output-dir" | "config" | "cookie-jar" | "libcurl" | "hsts" | "alt-svc" | "etag-save" | "quote" | "next" => {
                    return Err(format!("`curl --{name}` sends data or writes a file"));
                }
                _ => {}
            }
        } else if a.starts_with('-') && a.len() > 1 {
            let chars: Vec<char> = a[1..].chars().collect();
            for (k, &ch) in chars.iter().enumerate() {
                if CURL_SHORT_VALUE.contains(ch) {
                    let rest: String = chars[k + 1..].iter().collect();
                    let val = if rest.is_empty() {
                        i += 1;
                        args.get(i).copied().map(String::from)
                    } else {
                        Some(rest)
                    };
                    let v = val.as_deref();
                    match ch {
                        'd' => data = true,
                        'X' if !method_ok(v) => return Err(format!("`curl -X {}` is not a GET", v.unwrap_or(""))),
                        'o' | 'D' if !to_nowhere(v) => return Err(format!("`curl -{ch}` writes a file")),
                        'F' | 'T' | 'K' | 'c' | 'Q' => return Err(format!("`curl -{ch}` sends data or writes a file")),
                        _ => {}
                    }
                    break;
                }
                match ch {
                    'G' => get = true,
                    'O' | 'J' | ':' => return Err(format!("`curl -{ch}` writes a file")),
                    _ => {}
                }
            }
        } else {
            url_ok(a)?;
        }
        i += 1;
    }
    if data && !get {
        return Err("curl with data sends a POST (use -G to send it as a GET)".into());
    }
    Ok(())
}

fn method_ok(m: Option<&str>) -> bool {
    m.is_some_and(|m| m.eq_ignore_ascii_case("GET") || m.eq_ignore_ascii_case("HEAD"))
}

/// Una direccion con esquema tiene que ser http o https (no file://, ftp://, smtp://...).
fn url_ok(u: &str) -> Result<(), String> {
    if let Some((scheme, _)) = u.split_once("://") {
        let looks = scheme.chars().next().is_some_and(|ch| ch.is_ascii_alphabetic())
            && scheme.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-'));
        if looks && !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err(format!("`{scheme}://` is not a web request"));
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------------- wget

fn wget(c: &Simple) -> Result<(), String> {
    let args = texts(c.args());
    let mut stdout = false;
    let mut spider = false;
    for (i, a) in args.iter().enumerate() {
        let next = args.get(i + 1).copied();
        if let Some(long) = a.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or(long);
            match name {
                "spider" => spider = true,
                "output-document" => stdout |= *a == "--output-document=-" || (!a.contains('=') && next == Some("-")),
                "post-data" | "post-file" | "method" | "body-data" | "body-file" | "recursive" | "mirror" | "output-file"
                | "append-output" | "directory-prefix" | "page-requisites" | "save-cookies" | "warc-file" => {
                    return Err(format!("`wget --{name}` sends data or writes files"));
                }
                _ => {}
            }
        } else if a.starts_with('-') && a.len() > 1 {
            for (k, ch) in a[1..].char_indices() {
                match ch {
                    // -O lleva el archivo: lo que sigue en el mismo grupo o el proximo argumento.
                    'O' => {
                        let rest = &a[1 + k + 1..];
                        stdout |= rest == "-" || (rest.is_empty() && next == Some("-"));
                        break;
                    }
                    'r' | 'm' | 'o' | 'a' | 'P' | 'p' | 'x' => return Err(format!("`wget -{ch}` writes files")),
                    _ => {}
                }
            }
        } else {
            url_ok(a)?;
        }
    }
    if spider || stdout {
        Ok(())
    } else {
        Err("wget saves a file (use --spider or -O -)".into())
    }
}

// ------------------------------------------------------------------------ redis-cli

const REDIS_VALUE: &[&str] = &[
    "-h", "-p", "-s", "-a", "-u", "-n", "-r", "-i", "-d", "-D", "--user", "--pass", "--sni", "--cacert", "--cacertdir",
    "--cert", "--key", "--tls-ciphers", "--tls-ciphersuites", "--count", "--pattern", "--quoted-pattern",
    "--memkeys-samples", "--intrinsic-latency",
];

fn redis(c: &Simple) -> Result<(), String> {
    let args = texts(c.args());
    if let Some(a) = args.iter().find(|a| {
        matches!(**a, "--eval" | "--rdb" | "--functions-rdb" | "--pipe" | "--replica" | "--slave" | "--cluster" | "--ldb" | "--ldb-sync-mode")
    }) {
        return Err(format!("`redis-cli {a}` can change something or write a file"));
    }
    let pos = positionals(&args, REDIS_VALUE);
    let Some(cmd) = pos.first().map(|s| s.to_ascii_lowercase()) else {
        // Sin comando: un modo que solo mira (`--stat`, `--bigkeys`...) o la consola, que
        // espera lo que se le escriba.
        let modes = ["--stat", "--latency", "--latency-history", "--latency-dist", "--bigkeys", "--memkeys", "--hotkeys", "--scan", "--intrinsic-latency"];
        return if args.iter().any(|a| modes.contains(a)) { Ok(()) } else { Err("redis-cli without a command waits for input".into()) };
    };
    let sub = pos.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let sub = sub.as_str();
    let ok = match cmd.as_str() {
        "info" | "dbsize" | "ping" | "time" | "lastsave" | "role" | "echo" | "ttl" | "pttl" | "type" | "exists" | "scan" | "sscan"
        | "hscan" | "zscan" | "get" | "mget" | "strlen" | "getrange" | "llen" | "lrange" | "lindex" | "hlen" | "hget" | "hmget"
        | "hgetall" | "hkeys" | "hvals" | "hexists" | "scard" | "smembers" | "sismember" | "zcard" | "zrange" | "zscore"
        | "zrank" | "zcount" | "xlen" | "xrange" | "xrevrange" | "xinfo" | "pfcount" | "object" => true,
        "slowlog" => matches!(sub, "get" | "len"),
        "config" => sub == "get",
        "client" => matches!(sub, "list" | "info" | "getname" | "id"),
        "cluster" => matches!(sub, "info" | "nodes" | "slots" | "shards" | "myid" | "countkeysinslot" | "keyslot"),
        "memory" => matches!(sub, "usage" | "stats" | "doctor"),
        "latency" => matches!(sub, "latest" | "history" | "doctor" | "graph"),
        "command" => matches!(sub, "" | "count" | "info" | "docs" | "list"),
        "module" => sub == "list",
        "acl" => matches!(sub, "whoami" | "cat"),
        "pubsub" => matches!(sub, "channels" | "numsub" | "numpat"),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("`redis-cli {}` can change something", [cmd.as_str(), sub].join(" ").trim()))
    }
}

// ----------------------------------------------------------------------------- php

fn php(c: &Simple) -> Result<(), String> {
    let p = c.program();
    let args = texts(c.args());
    let fpm = p.starts_with("php-fpm");
    let mut shows = false;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-i" | "--info" | "-v" | "--version" | "-m" | "--modules" => shows = true,
            "-t" | "-tt" | "--test" if fpm => shows = true,
            "-n" | "--no-php-ini" => {}
            // Un php.ini o una configuracion de php-fpm para leer.
            "-c" | "--php-ini" | "-y" | "--fpm-config" | "-p" | "--prefix" => i += 1,
            a => return Err(format!("`{p} {a}` runs code or a server")),
        }
        i += 1;
    }
    if shows {
        Ok(())
    } else {
        Err(format!("`{p}` without -i, -v or -m runs code"))
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{Mode, Policy};
    use crate::policy::{default_allowlist, default_denylist, evaluate_with, Verdict};

    fn inspects(cmd: &str) -> Verdict {
        let p = Policy { mode: Mode::Inspect, ..Default::default() };
        evaluate_with(cmd, &p, &default_denylist(), &default_allowlist())
    }

    /// Lo que se usa todos los dias para mirar un cluster y sus servidores: pasa.
    #[test]
    fn everyday_inspection_passes() {
        let cmds = [
            // oc / kubectl de consulta, con cualquier opcion
            "oc get pods -o wide",
            "oc --context prod -n web get hpa,deploy",
            "oc get rs -n web --no-headers",
            "oc get pvc,pv -A",
            "oc get csidriver",
            "oc get cronjob -o custom-columns=NAME:.metadata.name,SCHED:.spec.schedule",
            "oc get jobs -l app=x --sort-by=.metadata.creationTimestamp",
            "oc get route thanos-querier -n openshift-monitoring -o jsonpath='{.spec.host}'",
            "oc get events --sort-by=.lastTimestamp --field-selector involvedObject.name=web-1",
            "oc describe job backup-123",
            "oc logs web-1 --since=30m",
            "oc logs deploy/web --since=24h -c php",
            "oc adm top pods -n web",
            "oc adm top nodes",
            "oc rollout status deploy/web",
            "oc rollout history deploy/web",
            "oc whoami",
            "oc version",
            "kubectl get pods -A",
            // exec en el pod con comandos que solo miran
            "oc exec web-1 -- ps aux",
            "oc exec web-1 -c php -- id",
            "oc exec -n web web-1 -- df -h",
            "oc exec web-1 -- stat -c '%A %U %n' /var/www/html/pdfs",
            "oc exec web-1 -- ls -la /var/www",
            "oc exec web-1 -- cat /proc/meminfo",
            "oc exec web-1 -- cat /sys/fs/cgroup/cpu.stat",
            "oc exec web-1 -- cat /etc/php/7.2/fpm/pool.d/www.conf",
            "oc exec web-1 -- find /var/www/html/pdfs -type f",
            "oc exec web-1 -- grep -r pm.max_children /etc/php",
            "oc exec web-1 -- wc -l /var/log/x.log",
            "oc exec redis-0 -- redis-cli info memory",
            "oc exec redis-0 -- redis-cli dbsize",
            "oc exec redis-0 -- redis-cli slowlog len",
            "oc exec redis-0 -- redis-cli -h 127.0.0.1 -p 6379 ping",
            "oc exec web-1 -- curl -s -o /dev/null -w '%{time_total}' http://127.0.0.1:8080/health",
            "oc exec web-1 -- php -i",
            "oc exec web-1 -- php-fpm7.2 -i",
            "oc exec web-1 -- php-fpm7.2 -t",
            "oc exec web-1 -- sh -c 'ls /var/www | wc -l'",
            "docker exec -it web cat /etc/nginx/nginx.conf",
            // red
            "curl -s -o /dev/null -w '%{http_code} %{time_total}' https://example.com/health",
            "curl -sSL https://example.com",
            "curl -I https://example.com",
            "curl -G --data-urlencode 'query=up' https://thanos-querier.example.com/api/v1/query",
            "curl -sG --data-urlencode 'query=rate(x[5m])' --data-urlencode start=1 https://thanos/api/v1/query_range",
            "curl -X GET http://127.0.0.1/status",
            "getent hosts db.internal",
            "timeout 3 bash -c \"echo > /dev/tcp/db.internal/5432\"",
            "timeout 3 bash -c 'cat < /dev/null > /dev/tcp/10.0.0.1/443' && echo open",
            "nc -zv db.internal 5432",
            "wget -qO- http://127.0.0.1/health",
            "wget --spider https://example.com",
            // utilidades en tuberias, for y asignaciones
            "C=\"web-1\"; oc logs $C --since=1h | grep -i error | sort | uniq -c | sort -rn | head",
            "for p in $(oc get pods -o name); do oc logs $p --since=10m | tail -n 5; done",
            "for ns in web api; do echo $ns; oc get pods -n $ns | wc -l; done",
            "date; oc get pods | cut -d' ' -f1 | tr a-z A-Z",
            // nagios
            "/usr/local/nagios/libexec/check_nrpe -H 10.0.0.5 -p 5666 -t 30 -c check_cpu",
            "ls /usr/local/nagios/etc",
            "grep -r check_disk /usr/local/nagios/etc /etc/nagios",
        ];
        for cmd in cmds {
            assert_eq!(inspects(cmd), Verdict::Allow, "should pass: {cmd}");
        }
    }

    /// Lo que cambia algo o muestra un secreto: no pasa.
    #[test]
    fn changes_and_secrets_do_not_pass() {
        let cmds = [
            "oc delete pod web-1",
            "oc scale deploy/web --replicas=0",
            "oc apply -f x.yaml",
            "oc rollout restart deploy/web",
            "oc rollout undo deploy/web",
            "oc adm drain node-1",
            "oc project other",
            "oc get secret",
            "oc get secrets -o yaml",
            "oc get deploy,secret",
            "oc describe secret/db",
            "oc whoami -t",
            "oc whoami --show-token",
            "oc config view --raw",
            "oc get-token",
            "oc exec web-1 -- rm /tmp/x",
            "oc exec web-1 -- sh -c 'echo x > /tmp/y'",
            "oc exec web-1 ls",
            "oc rsh web-1",
            "oc exec redis-0 -- redis-cli flushall",
            "oc exec redis-0 -- redis-cli config set maxmemory 1",
            "oc exec redis-0 -- redis-cli",
            "oc exec redis-0 -- redis-cli keys '*'",
            "docker exec web rm -f /tmp/x",
            "docker exec --weird x web ls",
            "curl -X POST https://example.com/api",
            "curl -XDELETE https://example.com/api/1",
            "curl -d a=1 https://example.com",
            "curl --data-binary @f https://example.com",
            "curl --json '{}' https://example.com",
            "curl -F f=@x https://example.com",
            "curl -T x https://example.com",
            "curl -o /tmp/x https://example.com",
            "curl -sSLo out.html https://example.com",
            "curl -O https://example.com/x.tar",
            "curl file:///etc/passwd",
            "curl -c jar.txt https://example.com",
            "wget https://example.com/x.tar",
            "wget --post-data a=1 -O- https://example.com",
            "php script.php",
            "php -i x.php",
            "php-fpm7.2",
            "bash -c 'echo FLUSHALL > /dev/tcp/redis/6379'",
            "echo hi > /tmp/x",
            "for f in *.log; do rm $f; done",
            "sudo cat /var/log/x",
            "systemctl restart nginx",
        ];
        for cmd in cmds {
            assert!(matches!(inspects(cmd), Verdict::Deny(_)), "should not pass: {cmd} -> {:?}", inspects(cmd));
        }
    }
}
