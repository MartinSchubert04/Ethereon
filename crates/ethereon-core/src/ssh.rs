//! Conexiones SSH: saltos por bastion, varias direcciones por host (gana la primera que
//! contesta con la huella confirmada), verificacion de la clave del host, login y
//! ejecucion de comandos con limites de tiempo y de tamano. Cada paso de la conexion (y lo
//! que diga el servidor al loguear) va a un registro que solo ve la persona.

use russh::client::{self, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{decode_secret_key, Certificate, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::ChannelMsg;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use crate::model::{addr_key, Credential, CredentialKind};

/// Un salto de la cadena (el ultimo es el host de destino).
#[derive(Clone)]
pub struct Hop {
    pub name: String,
    /// Por donde se llega: la direccion principal primero, despues las alternativas.
    pub targets: Vec<Target>,
    pub user: String,
    pub cred: Credential,
}

/// Una direccion de un salto, con la huella que tiene que mostrar.
#[derive(Clone)]
pub struct Target {
    pub hostname: String,
    pub port: u16,
    /// Huella confirmada; None = todavia no la confirmo nadie.
    pub expected: Option<String>,
}

impl Target {
    pub fn addr(&self) -> String {
        addr_key(&self.hostname, self.port)
    }
}

impl Hop {
    /// La direccion principal: ahi se guarda la huella que vale para todas.
    pub fn addr(&self) -> String {
        self.targets[0].addr()
    }
}

#[derive(Debug, Clone, serde::Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SshError {
    #[error("host key for {addr} is not confirmed yet ({fingerprint}); confirm it in Ethereon")]
    HostKeyUnknown { host: String, addr: String, fingerprint: String, algorithm: String },
    #[error("HOST KEY CHANGED for {addr}: expected {expected}, got {got}. Connection blocked")]
    HostKeyChanged { host: String, addr: String, expected: String, got: String },
    #[error("authentication failed for {user}@{host}: {detail}")]
    Auth { host: String, user: String, detail: String },
    #[error("could not connect to {host}: {detail}")]
    Connect { host: String, detail: String },
}

type Seen = Arc<Mutex<Option<(String, String)>>>;

/// Donde va cada paso de una conexion, para que la persona vea en que quedo (por ejemplo,
/// el link que manda Tailscale SSH para autorizar el login). Solo para la interfaz: lleva
/// direcciones y lo que diga el servidor, nunca tiene que llegar al agente.
pub type Log = Arc<dyn Fn(String) + Send + Sync>;

/// Un registro que no va a ningun lado.
pub fn no_log() -> Log {
    Arc::new(|_| {})
}

pub struct Client {
    expected: Option<String>,
    seen: Seen,
    log: Log,
    /// "direccion: " delante de cada linea del registro cuando se prueban varias a la vez.
    tag: String,
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, k: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let key = match k {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::new(c.public_key().clone(), ""),
        };
        let fp = fingerprint(&key);
        let ok = self.expected.as_deref() == Some(fp.as_str());
        let tag = &self.tag;
        (self.log)(match &self.expected {
            _ if ok => format!("{tag}Host key {fp} matches"),
            None => format!("{tag}Host key {fp} is not confirmed yet"),
            Some(exp) => format!("{tag}Host key changed: expected {exp}, got {fp}"),
        });
        *self.seen.lock().unwrap() = Some((fp, key.algorithm().to_string()));
        Ok(ok)
    }

    // El mensaje que el servidor muestra antes del login. Tailscale SSH en modo "check" manda
    // aca el link para autorizar, y no deja entrar hasta que alguien lo abre.
    async fn auth_banner(&mut self, banner: &str, _: &mut client::Session) -> Result<(), Self::Error> {
        let text = banner.trim();
        if !text.is_empty() {
            (self.log)(format!("Server says:\n{text}"));
        }
        Ok(())
    }
}

/// Una conexion abierta. Se guardan todos los saltos: si se suelta un bastion, se cae
/// el tunel que lleva al siguiente.
pub struct Conn {
    handles: Vec<Handle<Client>>,
    pub last_used: Mutex<Instant>,
}

impl Conn {
    pub fn target(&self) -> &Handle<Client> {
        self.handles.last().unwrap()
    }
    pub fn is_closed(&self) -> bool {
        self.handles.iter().any(|h| h.is_closed())
    }
    pub fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        inactivity_timeout: Some(Duration::from_secs(900)),
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        preferred: russh::Preferred { kex: kex_order().into(), ..russh::Preferred::DEFAULT },
        ..Default::default()
    })
}

/// Los intercambios de claves de russh mas ECDH con curvas NIST (`ecdh-sha2-nistp*`), que
/// russh no ofrece pero OpenSSH si, en el mismo lugar que OpenSSH: despues de curve25519.
/// Hay equipos (los F5, por ejemplo) que no aceptan otra cosa fuera de los de SHA-1, y esos
/// siguen afuera. El cliente elige por su orden, asi que un servidor moderno sigue usando
/// mlkem o curve25519.
fn kex_order() -> Vec<russh::kex::Name> {
    use russh::kex;
    let mut order = russh::Preferred::DEFAULT.kex.to_vec();
    let at = order.iter().position(|k| *k == kex::DH_GEX_SHA256).unwrap_or(order.len());
    order.splice(at..at, [kex::ECDH_SHA2_NISTP256, kex::ECDH_SHA2_NISTP384, kex::ECDH_SHA2_NISTP521]);
    order
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// El login puede quedar esperando a una persona (Tailscale SSH en modo "check" no contesta
/// hasta que alguien abre su link), asi que tiene su propio limite, mas largo.
const AUTH_TIMEOUT: Duration = Duration::from_secs(120);
/// Desde cuando se avisa en el registro que el login sigue esperando.
const AUTH_SLOW: Duration = Duration::from_secs(4);

pub async fn connect(hops: &[Hop], log: &Log) -> Result<Conn, SshError> {
    let mut handles: Vec<Handle<Client>> = Vec::new();
    for (i, hop) in hops.iter().enumerate() {
        let at = hop.targets.iter().map(Target::addr).collect::<Vec<_>>().join(", ");
        log(match i {
            0 => format!("Connecting to {} at {at}", hop.name),
            _ => format!("Connecting to {} at {at} through {}", hop.name, hops[i - 1].name),
        });
        let mut h = reach(hop, handles.last(), log).await?;
        log(format!("Logging in as {}", hop.user));
        {
            let login = auth(&mut h, hop, log);
            tokio::pin!(login);
            let done = tokio::select! {
                r = &mut login => Some(r),
                _ = tokio::time::sleep(AUTH_SLOW) => None,
            };
            match done {
                Some(r) => r,
                None => {
                    log("Still waiting for the server to accept the login".into());
                    tokio::time::timeout(AUTH_TIMEOUT - AUTH_SLOW, login).await.unwrap_or_else(|_| {
                        Err(SshError::Auth {
                            host: hop.name.clone(),
                            user: hop.user.clone(),
                            detail: "the server never answered the login".into(),
                        })
                    })
                }
            }
        }?;
        log(format!("Logged in to {}", hop.name));
        handles.push(h);
    }
    Ok(Conn { handles, last_used: Mutex::new(Instant::now()) })
}

/// Por que no se pudo llegar por una direccion.
enum Fail {
    /// Contesto con una huella que no es la confirmada (o no hay ninguna confirmada).
    Key { fp: String, alg: String },
    Other(String),
}

/// Llega a un salto probando todas sus direcciones a la vez (la de la LAN y la de Tailscale,
/// por ejemplo) y se queda con la primera que muestra la huella confirmada: en la practica,
/// la mas rapida de las que andan. Una que no responde no hace esperar a las demas, y una
/// maquina que no es (otra red con la misma IP de LAN) no gana, porque su huella no coincide.
async fn reach(hop: &Hop, prev: Option<&Handle<Client>>, log: &Log) -> Result<Handle<Client>, SshError> {
    let many = hop.targets.len() > 1;
    let tries = hop.targets.iter().enumerate().map(|(i, t)| Box::pin(async move { (i, attempt(t, prev, many, log).await) })).collect();
    // Sin ninguna huella confirmada no puede ganar nadie: con la primera que llega ya se
    // puede pedir que la confirmen.
    let none_known = hop.targets.iter().all(|t| t.expected.is_none());
    let done = |r: &(usize, Result<Handle<Client>, Fail>)| match &r.1 {
        Ok(_) => true,
        Err(Fail::Key { .. }) => none_known,
        Err(Fail::Other(_)) => false,
    };
    let mut fails = match race(tries, done).await {
        Ok((i, Ok(h))) => {
            if many {
                log(format!("Reached {} at {}", hop.name, hop.targets[i].addr()));
            }
            return Ok(h);
        }
        Ok(other) => vec![other],
        Err(all) => all,
    };
    // Si alguna contesto con otra huella, eso es lo que hay que mostrar.
    if let Some(pos) = fails.iter().position(|f| matches!(f.1, Err(Fail::Key { .. }))) {
        let (i, r) = fails.swap_remove(pos);
        let Err(Fail::Key { fp, alg }) = r else { unreachable!() };
        let t = &hop.targets[i];
        return Err(match &t.expected {
            // Se confirma en la direccion principal, y vale para todas.
            None => SshError::HostKeyUnknown { host: hop.name.clone(), addr: hop.addr(), fingerprint: fp, algorithm: alg },
            // Confirmarla la guarda solo para esta direccion.
            Some(exp) => SshError::HostKeyChanged { host: hop.name.clone(), addr: t.addr(), expected: exp.clone(), got: fp },
        });
    }
    fails.sort_by_key(|f| f.0);
    let why = |r: &Result<Handle<Client>, Fail>| match r {
        Err(Fail::Other(d)) => d.clone(),
        _ => String::new(),
    };
    let detail = match &fails[..] {
        [(_, r)] => why(r),
        _ => fails.iter().map(|(i, r)| format!("{}: {}", hop.targets[*i].addr(), why(r))).collect::<Vec<_>>().join("; "),
    };
    Err(SshError::Connect { host: hop.name.clone(), detail })
}

/// Una sola direccion: conexion y huella, sin login.
async fn attempt(t: &Target, prev: Option<&Handle<Client>>, many: bool, log: &Log) -> Result<Handle<Client>, Fail> {
    let seen: Seen = Arc::new(Mutex::new(None));
    let tag = if many { format!("{}: ", t.addr()) } else { String::new() };
    let handler = Client { expected: t.expected.clone(), seen: seen.clone(), log: log.clone(), tag: tag.clone() };
    let fut = async {
        match prev {
            None => client::connect(config(), (t.hostname.as_str(), t.port), handler).await,
            Some(prev) => {
                let ch = prev.channel_open_direct_tcpip(t.hostname.clone(), t.port as u32, "127.0.0.1", 0).await?;
                client::connect_stream(config(), ch.into_stream(), handler).await
            }
        }
    };
    let fail = match tokio::time::timeout(CONNECT_TIMEOUT, fut).await {
        Ok(Ok(h)) => return Ok(h),
        Err(_) => Fail::Other("timed out".into()),
        // Si fallo por la huella, se dice cual.
        Ok(Err(e)) => match seen.lock().unwrap().clone() {
            Some((fp, alg)) if t.expected.as_deref() != Some(fp.as_str()) => Fail::Key { fp, alg },
            _ => Fail::Other(e.to_string()),
        },
    };
    if let (true, Fail::Other(d)) = (many, &fail) {
        log(format!("{tag}{d}"));
    }
    Err(fail)
}

/// Corre todos a la vez. Devuelve el primero que termina y cumple `done`, o, si ninguno,
/// todos los resultados en el orden en que terminaron. Los que siguen corriendo se sueltan.
async fn race<F: Future + Unpin>(mut futs: Vec<F>, done: impl Fn(&F::Output) -> bool) -> Result<F::Output, Vec<F::Output>> {
    let mut rest = Vec::new();
    let found = std::future::poll_fn(|cx| {
        let mut i = 0;
        while i < futs.len() {
            match Pin::new(&mut futs[i]).poll(cx) {
                Poll::Ready(v) => {
                    futs.remove(i);
                    if done(&v) {
                        return Poll::Ready(Some(v));
                    }
                    rest.push(v);
                }
                Poll::Pending => i += 1,
            }
        }
        if futs.is_empty() {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    })
    .await;
    found.ok_or(rest)
}

/// Solo la huella del primer salto que todavia no esta confirmado (para mostrarla).
pub async fn probe(hops: &[Hop], log: &Log) -> Result<Option<SshError>, SshError> {
    match connect(hops, log).await {
        Ok(_) => Ok(None),
        Err(e @ (SshError::HostKeyUnknown { .. } | SshError::HostKeyChanged { .. })) => Ok(Some(e)),
        Err(e) => Err(e),
    }
}

async fn auth(h: &mut Handle<Client>, hop: &Hop, log: &Log) -> Result<(), SshError> {
    let fail = |d: String| SshError::Auth { host: hop.name.clone(), user: hop.user.clone(), detail: d };
    let c = &hop.cred;
    let ok = match c.kind {
        CredentialKind::Password => {
            let r = h.authenticate_password(&hop.user, c.secret.as_str()).await.map_err(|e| fail(e.to_string()))?;
            r.success() || {
                log("Password not accepted, trying keyboard-interactive".into());
                keyboard_interactive(h, &hop.user, &c.secret, log).await.map_err(|e| fail(e.to_string()))?
            }
        }
        CredentialKind::PrivateKey | CredentialKind::Certificate => {
            let pass = (!c.passphrase.is_empty()).then_some(c.passphrase.as_str());
            let key = decode_secret_key(&c.secret, pass).map_err(|e| fail(format!("could not read the key: {e}")))?;
            if !c.certificate.trim().is_empty() {
                let cert = Certificate::from_openssh(c.certificate.trim()).map_err(|e| fail(format!("bad certificate: {e}")))?;
                h.authenticate_openssh_cert(&hop.user, Arc::new(key), cert).await.map_err(|e| fail(e.to_string()))?.success()
            } else {
                let hash = h.best_supported_rsa_hash().await.ok().flatten().flatten();
                let k = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                h.authenticate_publickey(&hop.user, k).await.map_err(|e| fail(e.to_string()))?.success()
            }
        }
        CredentialKind::SudoPassword | CredentialKind::ApiToken => {
            return Err(fail(format!("credential `{}` can't be used to log in", c.id)));
        }
    };
    if ok {
        Ok(())
    } else {
        Err(fail("rejected by the server".into()))
    }
}

async fn keyboard_interactive(h: &mut Handle<Client>, user: &str, password: &str, log: &Log) -> Result<bool, russh::Error> {
    let mut r = h.authenticate_keyboard_interactive_start(user, None).await?;
    for _ in 0..5 {
        match r {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                // Lo que pregunta el servidor (sin las respuestas, que son la contraseña).
                let said: Vec<&str> =
                    [name.trim(), instructions.trim()].into_iter().chain(prompts.iter().map(|p| p.prompt.trim())).filter(|s| !s.is_empty()).collect();
                if !said.is_empty() {
                    log(format!("Server asks:\n{}", said.join("\n")));
                }
                let answers = prompts.iter().map(|_| password.to_string()).collect();
                r = h.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    Ok(false)
}

#[derive(Debug, Default)]
pub struct ExecResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub truncated: bool,
    pub timed_out: bool,
}

/// Cuanto se espera a que una conexion ya abierta acepte un comando.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// Lo menos que tiene que mandar un comando para cortarlo por escribir sin parar.
const FLOOD: usize = 64 << 20;

/// Corre `command` en el destino. `stdin` (la contrasena de sudo) se escribe por la
/// entrada estandar y despues se cierra: nunca va en la linea de comando.
pub async fn exec(
    conn: &Conn,
    command: &str,
    stdin: Option<Zeroizing<String>>,
    timeout: Duration,
    max_bytes: usize,
) -> Result<ExecResult, russh::Error> {
    conn.touch();
    // Una conexion que se corto sin avisar no contesta: se da por caida enseguida, y como el
    // comando todavia no salio, quien llama puede probar con una nueva.
    let mut ch = tokio::time::timeout(OPEN_TIMEOUT, conn.target().channel_open_session()).await.map_err(|_| russh::Error::ConnectionTimeout)??;
    ch.exec(true, command).await?;
    // Desde aca el comando pudo haber arrancado: si la conexion se cae no es un error que
    // quien llama reintente (correria dos veces), sino un comando sin codigo de salida.
    if let Some(s) = stdin {
        let line = Zeroizing::new(format!("{}\n", s.as_str()).into_bytes());
        let _ = ch.data(&line[..]).await;
    }
    let _ = ch.eof().await;

    let mut r = ExecResult::default();
    let mut got = 0;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let msg = match tokio::time::timeout_at(deadline, ch.wait()).await {
            Ok(m) => m,
            Err(_) => {
                r.timed_out = true;
                let _ = ch.close().await;
                break;
            }
        };
        if let Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) = &msg {
            got += data.len();
        }
        match msg {
            Some(ChannelMsg::Data { data }) => push(&mut r.stdout, &data, max_bytes, &mut r.truncated),
            Some(ChannelMsg::ExtendedData { data, .. }) => push(&mut r.stderr, &data, max_bytes, &mut r.truncated),
            Some(ChannelMsg::ExitStatus { exit_status }) => r.exit_code = Some(exit_status as i32),
            Some(ChannelMsg::ExitSignal { signal_name, .. }) => r.signal = Some(format!("{signal_name:?}")),
            Some(ChannelMsg::Close) | None => break,
            Some(_) => {}
        }
        // Mucho mas de lo que se va a devolver: no tiene sentido seguir bajando. El tope es alto
        // porque cerrar corta el comando, y una instalacion que escribe mucho tiene que terminar.
        if got >= max_bytes.saturating_mul(2).max(FLOOD) && r.truncated {
            let _ = ch.close().await;
            break;
        }
    }
    conn.touch();
    Ok(r)
}

fn push(buf: &mut Vec<u8>, data: &[u8], max: usize, truncated: &mut bool) {
    let room = max.saturating_sub(buf.len());
    if data.len() > room {
        *truncated = true;
    }
    buf.extend_from_slice(&data[..data.len().min(room)]);
}

/// Comillas simples para la shell remota.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Envuelve el comando para sudo: la contrasena se lee de stdin (`-S`), sin prompt
/// (`-p ''`), y `-k` fuerza a pedirla aunque se haya usado hace poco. Con NOPASSWD sudo no la
/// lee igual y quedaria en la entrada del comando (`cat` la mostraria): por eso adentro
/// primero se tira lo que haya quedado y el comando arranca con la entrada vacia.
pub fn sudo_wrap(command: &str) -> String {
    format!("sudo -k -S -p '' -- sh -c {}", sh_quote(&format!("cat >/dev/null 2>&1; exec </dev/null; {command}")))
}

/// Shell interactiva con PTY, para la terminal de la interfaz.
pub async fn open_shell(conn: &Conn, cols: u32, rows: u32) -> Result<russh::Channel<client::Msg>, russh::Error> {
    conn.touch();
    let ch = conn.target().channel_open_session().await?;
    ch.request_pty(true, "xterm-256color", cols, rows, 0, 0, &[]).await?;
    ch.request_shell(true).await?;
    Ok(ch)
}

/// Pregunta que sistema es. Linux contesta con /etc/os-release; los demas (BSD, macOS) con
/// `uname -s`. Aparte, el modelo de la placa: Raspberry Pi OS dice `ID=debian`, pero la placa
/// dice "Raspberry Pi".
pub const OS_PROBE: &str = "cat /etc/os-release 2>/dev/null || uname -s; \
    printf '\\nMODEL=%s\\n' \"$(tr -d '\\000' 2>/dev/null < /proc/device-tree/model)\"";

/// Sube cuando `OS_PROBE` aprende algo nuevo: los hosts detectados con una version anterior
/// se vuelven a preguntar una vez.
pub const OS_PROBE_REV: u32 = 2;

/// La respuesta de `OS_PROBE` en pocas palabras: el `ID` de os-release seguido de su `ID_LIKE`
/// ("pop ubuntu debian"), o el nombre de `uname` en minusculas ("freebsd"). En una Raspberry
/// Pi va primero "raspbian". La interfaz usa la primera que conoce para el icono. Solo letras,
/// numeros, puntos y guiones.
pub fn parse_os(out: &str) -> Option<String> {
    let clean = |s: &str| -> String {
        s.trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '))
            .collect()
    };
    let field = |k: &str| out.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix('=').map(clean));
    let pi = field("MODEL").is_some_and(|m| m.contains("raspberry pi"));
    let words = match field("ID") {
        Some(id) => format!("{id} {}", field("ID_LIKE").unwrap_or_default()),
        None => clean(out.lines().find(|l| !l.trim().is_empty() && !l.starts_with("MODEL="))?),
    };
    let words = if pi { format!("raspbian {words}") } else { words };
    let words: Vec<&str> = words.split_whitespace().take(4).collect();
    (!words.is_empty()).then(|| words.join(" ").chars().take(64).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn race_takes_the_first_that_qualifies() {
        let after = |ms: u64, v: i32| Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            v
        });
        // El lento que sirve le gana al rapido que no sirve, sin esperar al que no termina.
        let t = Instant::now();
        let r = race(vec![after(5, -1), after(40, 2), after(10_000, 3)], |v| *v > 0).await;
        assert_eq!(r, Ok(2));
        assert!(t.elapsed() < Duration::from_secs(5));
        // Si ninguno sirve, vuelven todos en el orden en que terminaron.
        assert_eq!(race(vec![after(30, -1), after(5, -2)], |v| *v > 0).await, Err(vec![-2, -1]));
    }

    #[test]
    fn kex_offers_nist_ecdh_after_curve25519_and_no_sha1() {
        use russh::kex;
        let o = kex_order();
        let at = |n| o.iter().position(|k| *k == n).unwrap();
        assert!(at(kex::CURVE25519) < at(kex::ECDH_SHA2_NISTP256));
        assert!(at(kex::ECDH_SHA2_NISTP521) < at(kex::DH_GEX_SHA256));
        assert!(!o.contains(&kex::DH_G14_SHA1) && !o.contains(&kex::DH_GEX_SHA1) && !o.contains(&kex::DH_G1_SHA1));
    }

    #[test]
    fn os_from_probe() {
        let pop = "NAME=\"Pop!_OS\"\nVERSION_ID=\"22.04\"\nID=pop\nID_LIKE=\"ubuntu debian\"\n";
        assert_eq!(parse_os(pop).as_deref(), Some("pop ubuntu debian"));
        assert_eq!(parse_os("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"").as_deref(), Some("rocky rhel centos fedora"));
        assert_eq!(parse_os("PRETTY_NAME=x\nID=debian\n").as_deref(), Some("debian"));
        assert_eq!(parse_os("FreeBSD\n\nMODEL=\n").as_deref(), Some("freebsd"));
        assert_eq!(parse_os("\n  \n\nMODEL=\n"), None);
        // Raspberry Pi OS se presenta como Debian; la placa la delata.
        let pi = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nVERSION_ID=\"13\"\nID=debian\n\nMODEL=Raspberry Pi 5 Model B Rev 1.0\n";
        assert_eq!(parse_os(pi).as_deref(), Some("raspbian debian"));
        assert_eq!(parse_os("ID=$(rm -rf /);<b>").as_deref(), Some("rm -rf b"));
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sudo_wrap("ls /root"), "sudo -k -S -p '' -- sh -c 'cat >/dev/null 2>&1; exec </dev/null; ls /root'");
    }
}
