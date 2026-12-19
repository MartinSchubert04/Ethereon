//! El broker: tiene el vault abierto, abre las conexiones, aplica las reglas, pide
//! aprobaciones y anota todo. La interfaz y el servidor MCP solo hablan con esto.
//!
//! Lo que puede pedir un agente esta en `agent_*`: `agent_list_hosts`, `agent_run` y, si
//! el host lo tiene prendido en sus reglas (`Policy::files`), `agent_download` y
//! `agent_upload` por SFTP (los chequeos propios de un archivo estan en `transfer.rs`).
//! Todo lo demas (desbloquear, editar, exportar) lo llama solo la interfaz, que corre en
//! el mismo proceso.
//!
//! Ventana de inspeccion: en un host con aprobacion, la persona puede aprobar un pedido que
//! solo mira con "Allow inspect for N min" (`Decision::ApproveInspect`). Durante esos
//! minutos, lo que pasaria el modo Inspect del host (`intent.rs`, sin sudo) y las descargas
//! corren sin preguntar; lo que cambia algo, las subidas y lo que se escribe en una consola
//! siguen esperando a la persona. Vive en memoria y se borra al bloquear.
//!
//! Taint guard (`taint.rs`): what the agent reads is remembered per device, and a request that
//! uses an address or SSH key that first came from a server's output waits for a person, with
//! where it came from on the card. Change capsules (`capsule.rs`): on an SSH host, the files a
//! command or upload changes are copied on the server first and diffed after, so the person can
//! undo it from Approvals; a command that can cut access runs as commit confirmed. Learned rules
//! (`learn.rs`): proposals from the audit log, backtested against it.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::audit::{self, Audit, Entry};
use crate::mask::Masker;
use crate::model::*;
use crate::policy::{self, Verdict};
use crate::serial;
use crate::ssh::{self, Conn, Hop, SshError, Target};
use crate::taint::{self, TaintHit};
use crate::transfer::{self, Direction, DownloadResult, FileRequest, UploadResult};
use crate::{capsule, diag, files, learn, remote, shell, vault, Error, Result};

/// Como avisa el broker a quien lo aloja (la app de escritorio o el servidor).
pub trait Notifier: Send + Sync {
    /// Evento para la interfaz: "vault", "approvals", "inspect_windows", "alerts", "activity",
    /// "data", "connlog".
    fn event(&self, name: &str, payload: serde_json::Value);
    /// Notificacion del sistema (escritorio). Tocarla trae la app adelante mostrando `view`
    /// ("approvals") o lo que hubiera ("": los avisos se ven en cualquier vista). Sin tocarla
    /// no se le saca el foco a nadie.
    fn notify(&self, title: &str, body: &str, view: &str);
    /// Un sonido ("approval"), con volumen de 0 a 100. Quien no tiene parlantes no hace nada.
    fn sound(&self, _name: &str, _volume: u8) {}
}

/// Quien pide: un dispositivo (token) y, si se sabe, la sesion MCP.
#[derive(Clone, Debug)]
pub struct AgentCtx {
    pub device_id: String,
    pub device_name: String,
    pub client: String,
    pub session: String,
}

#[derive(Debug, Serialize)]
pub struct RunResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    /// Cuantos secretos se taparon con ***.
    pub masked: usize,
    /// Si una persona cambio el comando antes de aprobarlo, el que corrio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited_command: Option<String>,
    /// En una consola serial no hay codigo de salida: en su lugar, el prompt con el que
    /// termino el equipo (`Switch#`). None si vencio el tiempo sin verlo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// What Ethereon tells the agent about this result: output that reads like instructions to
    /// an AI, or how a commit confirmed went.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

/// Lo que el agente escribe en una consola serial (`console_send`): texto y teclas, en orden.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConsoleInput {
    pub parts: Vec<ConsolePart>,
    /// Si una persona lo cambio al aprobar, como lo dejo.
    pub edited: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConsolePart {
    /// Se escribe tal cual; un salto de linea es un Enter.
    Text(String),
    /// Una tecla por nombre (ver `serial::key`).
    Key(String),
}

/// El texto como lo manda el teclado: cada salto de linea es un Enter (`\r`).
fn typed(t: &str) -> String {
    t.replace("\r\n", "\r").replace('\n', "\r")
}

impl ConsoleInput {
    /// `text` primero y despues `keys`, como los pide la herramienta.
    pub fn new(text: &str, keys: &[String]) -> ConsoleInput {
        let mut parts = Vec::new();
        if !text.is_empty() {
            parts.push(ConsolePart::Text(text.to_string()));
        }
        parts.extend(keys.iter().map(|k| ConsolePart::Key(k.trim().to_lowercase())));
        ConsoleInput { parts, edited: None }
    }

    /// Lee lo que muestra `display` (lo que una persona edito al aprobar): `<nombre>` es una
    /// tecla si el nombre existe; todo lo demas es texto.
    pub fn parse(s: &str) -> ConsoleInput {
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut rest = s;
        while let Some(open) = rest.find('<') {
            let after = &rest[open + 1..];
            match after.find('>').map(|close| &after[..close]).filter(|name| serial::key(name).is_some()) {
                Some(name) => {
                    text.push_str(&rest[..open]);
                    if !text.is_empty() {
                        parts.push(ConsolePart::Text(std::mem::take(&mut text)));
                    }
                    parts.push(ConsolePart::Key(name.trim().to_lowercase()));
                    rest = &after[name.len() + 1..];
                }
                None => {
                    text.push_str(&rest[..=open]);
                    rest = after;
                }
            }
        }
        text.push_str(rest);
        if !text.is_empty() {
            parts.push(ConsolePart::Text(text));
        }
        ConsoleInput { parts, edited: None }
    }

    /// Para la persona (aprobaciones, auditoria): el texto, y las teclas y los Enter como
    /// `<enter>`.
    pub fn display(&self) -> String {
        self.parts
            .iter()
            .map(|p| match p {
                ConsolePart::Text(t) => typed(t).replace('\r', "<enter>"),
                ConsolePart::Key(k) => format!("<{k}>"),
            })
            .collect()
    }

    /// Que haya algo y que todas las teclas existan.
    fn check(&self) -> Result<()> {
        if self.parts.is_empty() {
            return Err(Error::Invalid("give `text`, `keys`, or both".into()));
        }
        for p in &self.parts {
            if let ConsolePart::Key(k) = p {
                if serial::key(k).is_none() {
                    return Err(Error::Invalid(format!("unknown key `{k}`; use one of: {}", serial::KEY_NAMES)));
                }
            }
        }
        Ok(())
    }

    fn is_enter(p: &ConsolePart) -> bool {
        matches!(p, ConsolePart::Key(k) if serial::key(k) == Some(serial::Key::Bytes(b"\r".to_vec())))
    }

    /// Las lineas que quedan escritas, como las veria el equipo: los retrocesos borran, el
    /// espacio y el tab siguen la linea, y Enter (o cualquier otra tecla) la corta. Es lo
    /// que se revisa contra las reglas.
    fn lines(&self) -> Vec<String> {
        let mut all = String::new();
        for p in &self.parts {
            match p {
                ConsolePart::Text(t) => all.push_str(&typed(t)),
                ConsolePart::Key(k) => match k.as_str() {
                    "backspace" | "bs" | "delete" | "del" => {
                        if !all.ends_with('\r') {
                            all.pop();
                        }
                    }
                    "space" => all.push(' '),
                    "tab" => {}
                    _ => all.push('\r'),
                },
            }
        }
        all.split('\r').map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
    }

    /// Solo despierta la consola: Enter, o texto en blanco.
    fn only_enter(&self) -> bool {
        self.parts.iter().all(|p| match p {
            ConsolePart::Text(t) => t.trim().is_empty(),
            p => Self::is_enter(p),
        })
    }

    fn has_break(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, ConsolePart::Key(k) if serial::key(k) == Some(serial::Key::Break)))
    }
}

/// Lo que vuelve de `console_read` / `console_send`.
#[derive(Debug, Serialize)]
pub struct ConsoleResult {
    /// Lo que aparecio en la consola, como se ve en pantalla, con los secretos tapados.
    pub output: String,
    /// Para seguir leyendo desde aca (`console_read` con este `cursor`).
    pub cursor: u64,
    /// Se perdio salida entre el cursor pedido y lo que vino (era vieja o mucha).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
    pub masked: usize,
    /// Si una persona cambio lo que se iba a escribir antes de aprobarlo, lo que se escribio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edited_text: Option<String>,
    /// As in `RunResult`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

/// Cuanto devuelve `console_read` sin cursor: lo ultimo de la pantalla.
const SCREEN: usize = 4 * 1024;
/// La consola "termino de contestar" cuando pasa esto sin que llegue nada.
const CONSOLE_QUIET: Duration = Duration::from_millis(700);

#[derive(Clone, Debug, Serialize)]
pub struct ApprovalView {
    pub id: u64,
    pub host: String,
    pub env: Env,
    pub command: String,
    pub sudo: bool,
    pub reason: String,
    pub device: String,
    pub warnings: Vec<String>,
    pub created: String,
    /// Un pedido de archivo (`download` / `upload`): que archivo, en que direccion y de que
    /// tamano. En ese caso `command` es solo un resumen y no se puede editar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<FileRequest>,
    /// Solo mira: pasaria el modo Inspect del host sin sudo, o es una descarga. Se puede
    /// aprobar abriendo una ventana de inspeccion (`Decision::ApproveInspect`).
    pub inspect: bool,
    /// Addresses or SSH keys in the request that first came from a server's output (taint
    /// guard), with where they came from.
    pub taint: Vec<TaintHit>,
    /// The files the command will change: copied first, so the change can be undone.
    pub writes: Vec<String>,
    /// What it writes that Ethereon can't follow (no undo for these).
    pub untracked: Vec<String>,
    /// Why it can cut access: it runs as commit confirmed.
    pub lockout: Vec<String>,
    /// An upload that replaces a text file: what changes in it (masked).
    pub diff: Option<String>,
}

impl ApprovalView {
    fn new(id: u64, h: &Host, command: String, sudo: bool, reason: &str, device: &str, warnings: Vec<String>) -> ApprovalView {
        ApprovalView {
            id,
            host: h.name.clone(),
            env: h.env,
            command,
            sudo,
            reason: reason.into(),
            device: device.into(),
            warnings,
            created: now(),
            file: None,
            inspect: false,
            taint: vec![],
            writes: vec![],
            untracked: vec![],
            lockout: vec![],
            diff: None,
        }
    }
}

/// A change an agent command or upload made on an SSH host, kept so the person can see it and
/// undo it (see `capsule.rs`). In memory; only the interface sees it.
#[derive(Clone, Debug, Serialize)]
pub struct Change {
    pub id: u64,
    pub host: String,
    /// The command, or `upload <path>`.
    pub command: String,
    pub device: String,
    pub sudo: bool,
    /// When it ran, and until when it can be undone (RFC 3339).
    pub ts: String,
    pub undo_until: String,
    pub files: Vec<ChangedFile>,
    /// What it wrote that Ethereon could not follow.
    pub untracked: Vec<String>,
    /// Commit confirmed: why the command could cut access. Empty for an ordinary change.
    pub lockout: Vec<String>,
    pub state: ChangeState,
    /// While `Reverting`: when the server puts it back (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revert_at: Option<String>,
    #[serde(skip)]
    tag: String,
    #[serde(skip)]
    tracked: Vec<capsule::Tracked>,
    #[serde(skip)]
    guard: Option<capsule::Lockout>,
    #[serde(skip)]
    until: Instant,
    #[serde(skip)]
    revert_when: Option<Instant>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub before: capsule::Before,
    /// `modified`, `created`, `deleted`, `unchanged`, or what is there now (`link`, `other`).
    pub now: String,
    /// The masked unified diff, without its header lines.
    pub diff: String,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeState {
    /// It can be undone.
    Open,
    /// Commit confirmed: Ethereon could not log in again, so the server puts it back on its
    /// own at `revert_at`.
    Reverting,
    /// The server put it back on its own.
    Reverted,
    /// The person undid it.
    Undone,
    /// Past `capsule::UNDO_FOR`, or its copies on the server are gone.
    Expired,
}

/// What an undo did.
#[derive(Debug, Default, Serialize)]
pub struct UndoResult {
    pub done: bool,
    /// Files that changed again since (nothing was undone; `force` undoes it anyway).
    pub changed_since: Vec<String>,
    /// Files that could not be put back.
    pub failed: Vec<String>,
}

/// Most changes kept in the list.
const MAX_CHANGES: usize = 100;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Decision {
    Approve,
    Reject { note: Option<String> },
    /// Aprobar con el comando cambiado.
    ApproveEdited { command: String },
    /// Aprobar un pedido que solo mira y dejar pasar lo que solo mira en ese host por
    /// `minutes` minutos (ver la cabecera). Quien espera lo recibe como un Approve.
    ApproveInspect { minutes: u32 },
}

/// Una ventana de inspeccion abierta, para la interfaz.
#[derive(Clone, Debug, Serialize)]
pub struct InspectWindow {
    pub host: String,
    /// Hasta cuando (RFC 3339).
    pub until: String,
}

/// Lo mas larga que puede ser una ventana de inspeccion: un dia.
pub const MAX_INSPECT_WINDOW_MINUTES: u32 = 24 * 60;

struct Pending {
    view: ApprovalView,
    tx: oneshot::Sender<Decision>,
}

/// Saca una aprobacion de la lista al soltarse, termine como termine la espera.
struct Withdraw<'a> {
    b: &'a Broker,
    id: u64,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        if self.b.approvals.lock().unwrap().remove(&self.id).is_some() {
            self.b.emit_approvals();
        }
    }
}

struct Open {
    vault: vault::Unlocked,
    data: VaultData,
    masker: Arc<Masker>,
}

/// Una huella pendiente o un cambio de clave, para mostrar en la interfaz.
#[derive(Clone, Debug, Serialize)]
pub struct Alert {
    pub id: u64,
    pub ts: String,
    pub error: SshError,
}

pub struct Broker {
    dir: PathBuf,
    open: Mutex<Option<Open>>,
    audit: Audit,
    pool: tokio::sync::Mutex<HashMap<String, Arc<Conn>>>,
    /// Puertos serie abiertos, por host. Uno solo por puerto: lo comparten la terminal y
    /// el agente.
    serial_pool: Mutex<HashMap<String, Arc<serial::Conn>>>,
    approvals: Mutex<HashMap<u64, Pending>>,
    /// Ventanas de inspeccion por host: hasta cuando, y lo mismo para mostrar.
    inspect_windows: Mutex<HashMap<String, (Instant, String)>>,
    rate:Mutex<HashMap<String, VecDeque<Instant>>>,
    alerts: Mutex<Vec<Alert>>,
    last_ui: Mutex<Instant>,
    /// Hasta cuando se pueden ver secretos sin volver a pedir la contrasena maestra
    /// (`reveal`). Se borra al bloquear.
    reveal_until: Mutex<Option<Instant>>,
    seq: AtomicU64,
    /// Comandos del agente corriendo ahora (para no actualizar en el medio).
    running: AtomicUsize,
    /// Cuantas veces se bloqueo el vault. Lo que se abrio antes de un bloqueo (por ejemplo
    /// una sesion SFTP) no vuelve a servir despues de desbloquear.
    locks: AtomicUsize,
    /// What each agent device read (taint guard). Kept across locks (see taint.rs).
    taint: taint::Tracker,
    /// Changes that can be undone, newest first. They survive a lock (the undo needs the vault).
    changes: Mutex<Vec<Change>>,
    notifier: Arc<dyn Notifier>,
}

/// Cuenta un comando en curso mientras vive.
struct RunGuard<'a>(&'a AtomicUsize);
impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Un pedido rechazado por las reglas: queda como "denied" en la auditoria.
fn denied(entry: &mut Entry, msg: String) -> Error {
    entry.decision = "denied".into();
    Error::Invalid(msg)
}

/// Two notes for the audit's `detail`, joined.
fn join_detail(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.into()
    } else {
        format!("{a}; {b}")
    }
}

/// The audit's note for a request that used something that came from an output.
fn taint_note(hits: &[TaintHit]) -> String {
    let list: Vec<String> = hits.iter().map(|t| format!("{} (from `{}`: {})", t.indicator.chars().take(40).collect::<String>(), t.host, t.source)).collect();
    format!("taint guard: {}", list.join("; "))
}

/// What a command writes and whether it can cut access, from its text alone. None if it
/// writes nothing Ethereon knows of (or does not parse).
fn capsule_plan(command: &str) -> Option<(capsule::Writes, Option<capsule::Lockout>)> {
    let cmds = shell::parse(command).ok()?;
    let w = capsule::writes(&cmds);
    let l = capsule::lockout(&cmds, &w);
    (!w.paths.is_empty() || !w.unknown.is_empty() || l.is_some()).then_some((w, l))
}

/// A capsule while its command runs: what was copied before, and the armed revert.
struct Capsule {
    tag: String,
    tracked: Vec<capsule::Tracked>,
    /// Mode and owner of each copied file before (`stat`), by index.
    meta: HashMap<usize, String>,
    untracked: Vec<String>,
    guard: Option<capsule::Lockout>,
    /// Commit confirmed: when the server reverts unless Ethereon disarms it.
    revert_when: Option<Instant>,
}

/// How long one capsule script may take on the server.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);

fn too_big(size: u64, pol: &Policy, host: &str) -> String {
    format!(
        "rejected: the file is {}, more than the {} limit for `{host}` (the user can raise it in the host's agent rules)",
        transfer::human_size(size),
        transfer::human_size(pol.max_file_kb.max(1) as u64 * 1024)
    )
}

/// Corta una operacion de archivos al llegar el limite de tiempo del host.
async fn timed<T>(deadline: tokio::time::Instant, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout_at(deadline, f).await.unwrap_or_else(|_| Err(Error::Invalid("the file transfer timed out".into())))
}

/// Cuanto espera el login de una consola serial antes de abrir su terminal igual.
const SERIAL_OPEN_WAIT: Duration = Duration::from_secs(6);

/// Cuanto dura la contrasena maestra para ver secretos (`Broker::reveal`).
pub const REVEAL_GRACE: Duration = Duration::from_secs(5 * 60);

/// Una credencial en claro (ver `Broker::reveal`). Se borra de memoria al soltarla.
#[derive(Clone, Debug, Serialize, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
pub struct Revealed {
    pub username: String,
    pub secret: String,
    pub passphrase: String,
    pub certificate: String,
}

fn token_hash(token: &str) -> String {
    audit::sha256_hex(token.as_bytes())
}

impl Broker {
    pub fn new(dir: PathBuf, notifier: Arc<dyn Notifier>) -> Arc<Broker> {
        let _ = std::fs::create_dir_all(&dir);
        Arc::new(Broker {
            audit: Audit::open(dir.join("audit.jsonl")),
            dir,
            open: Mutex::new(None),
            pool: Default::default(),
            serial_pool: Default::default(),
            approvals: Default::default(),
            inspect_windows: Default::default(),
            rate:Default::default(),
            alerts: Default::default(),
            last_ui: Mutex::new(Instant::now()),
            reveal_until: Mutex::new(None),
            seq: AtomicU64::new(1),
            running: AtomicUsize::new(0),
            locks: AtomicUsize::new(0),
            taint: Default::default(),
            changes: Default::default(),
            notifier,
        })
    }

    fn vault_path(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    pub fn dir(&self) -> &PathBuf {
        &self.dir
    }

    fn next_id(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    // ------------------------------------------------------------------ vault

    pub fn vault_exists(&self) -> bool {
        vault::exists(&self.vault_path())
    }

    pub fn is_unlocked(&self) -> bool {
        self.open.lock().unwrap().is_some()
    }

    /// Guarda como estaba la interfaz (antes de actualizar). Solo para la interfaz.
    pub fn set_ui_session(&self, v: serde_json::Value) -> Result<()> {
        self.write(|d| {
            d.ui_session = Some(v);
            Ok(())
        })
    }

    /// Lo que guardo la interfaz antes de actualizar, una sola vez (despues se borra).
    pub fn take_ui_session(&self) -> Result<Option<serde_json::Value>> {
        if self.read(|d| d.ui_session.is_none())? {
            return Ok(None);
        }
        self.write(|d| Ok(d.ui_session.take()))
    }

    pub fn create(&self, password: &str) -> Result<()> {
        if self.vault_exists() {
            return Err(Error::Invalid("a vault already exists".into()));
        }
        let data = VaultData { denylist: policy::default_denylist(), ..Default::default() };
        let v = vault::create(&self.vault_path(), password, data.clone())?;
        let (_, data) = vault::open(&self.vault_path(), password)?;
        self.set_open(v, data);
        Ok(())
    }

    pub fn unlock(&self, password: &str) -> Result<()> {
        let (v, data) = vault::open(&self.vault_path(), password)?;
        self.set_open(v, data);
        Ok(())
    }

    /// Desbloquea con la clave que paso la version anterior al actualizarse.
    pub fn unlock_with_key(&self, key: vault::Key) -> Result<()> {
        let (v, data) = vault::open_with_key(&self.vault_path(), key)?;
        self.set_open(v, data);
        Ok(())
    }

    /// La clave del vault abierto, para pasarsela a la version nueva al actualizar sin pedir
    /// la contrasena otra vez, o guardarla si la persona eligio no pedirla al arrancar. Solo
    /// la usa la app: nada del agente (`mcp.rs`, `agent_*`) llega aca.
    pub fn handoff_key(&self) -> Option<vault::Key> {
        self.open.lock().unwrap().as_ref().map(|o| o.vault.key())
    }

    fn set_open(&self, vault: vault::Unlocked, data: VaultData) {
        let masker = Arc::new(Masker::from_vault(&data));
        *self.open.lock().unwrap() = Some(Open { vault, data, masker });
        self.touch_ui();
        self.notifier.event("vault", serde_json::json!({ "unlocked": true }));
    }

    /// Bloquea: suelta la clave y los secretos, corta las conexiones y rechaza lo que
    /// estaba esperando aprobacion.
    pub async fn lock(&self) {
        let was = self.open.lock().unwrap().take().is_some();
        *self.reveal_until.lock().unwrap() = None;
        self.locks.fetch_add(1, Ordering::SeqCst);
        self.pool.lock().await.clear();
        self.close_serial(|_| true);
        for (_, p) in self.approvals.lock().unwrap().drain() {
            let _ = p.tx.send(Decision::Reject { note: Some("the vault was locked".into()) });
        }
        self.inspect_windows.lock().unwrap().clear();
        if was {
            self.notifier.event("vault", serde_json::json!({ "unlocked": false }));
            self.notifier.event("approvals", serde_json::json!([]));
            self.notifier.event("inspect_windows", serde_json::json!([]));
        }
    }

    pub fn verify_password(&self, password: &str) -> Result<()> {
        vault::open(&self.vault_path(), password).map(|_| ())
    }

    pub fn change_password(&self, old: &str, new: &str) -> Result<()> {
        self.verify_password(old)?;
        let mut g = self.open.lock().unwrap();
        let o = g.as_mut().ok_or(Error::Locked)?;
        let data = o.data.clone();
        o.vault.rekey(&self.vault_path(), new, &data)
    }

    /// Una credencial en claro, para verla o copiarla desde la interfaz (como Bitwarden).
    /// Pide la contrasena maestra salvo que se haya dado hace menos de `REVEAL_GRACE`.
    /// Solo la llama un comando de la interfaz: nada del agente (`mcp.rs`, `agent_*`) llega
    /// aca, y queda en la auditoria.
    pub fn reveal(&self, id: &str, password: Option<&str>) -> Result<Revealed> {
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        let fresh = self.reveal_until.lock().unwrap().is_some_and(|t| Instant::now() < t);
        if !fresh {
            self.verify_password(password.unwrap_or(""))?;
            *self.reveal_until.lock().unwrap() = Some(Instant::now() + REVEAL_GRACE);
        }
        let r = self.read(|d| {
            d.credentials.iter().find(|c| c.id == id).map(|c| Revealed {
                username: c.username.clone(),
                secret: c.secret.clone(),
                passphrase: c.passphrase.clone(),
                certificate: c.certificate.clone(),
            })
        })?;
        let r = r.ok_or_else(|| Error::Invalid(format!("credential `{id}` does not exist")))?;
        self.log(Entry {
            device: "ui".into(),
            command: format!("reveal credential `{id}`"),
            reason: "viewed or copied in the app".into(),
            decision: "allowed".into(),
            ..Default::default()
        });
        Ok(r)
    }

    /// Si `reveal` puede responder sin pedir la contrasena maestra ahora.
    pub fn reveal_unlocked(&self) -> bool {
        self.reveal_until.lock().unwrap().is_some_and(|t| Instant::now() < t)
    }

    /// Marca uso de la interfaz (posterga el autobloqueo). El agente no lo posterga.
    pub fn touch_ui(&self) {
        *self.last_ui.lock().unwrap() = Instant::now();
    }

    /// Lee el vault abierto.
    pub fn read<T>(&self, f: impl FnOnce(&VaultData) -> T) -> Result<T> {
        let g = self.open.lock().unwrap();
        g.as_ref().map(|o| f(&o.data)).ok_or(Error::Locked)
    }

    /// Cambia el vault abierto y lo guarda. Si algo falla, no queda nada a medias.
    pub fn write<T>(&self, f: impl FnOnce(&mut VaultData) -> Result<T>) -> Result<T> {
        let out = {
            let mut g = self.open.lock().unwrap();
            let o = g.as_mut().ok_or(Error::Locked)?;
            let mut data = o.data.clone();
            let out = f(&mut data)?;
            o.vault.save(&self.vault_path(), &data)?;
            o.masker = Arc::new(Masker::from_vault(&data));
            o.data = data;
            out
        };
        self.touch_ui();
        self.notifier.event("data", serde_json::json!({}));
        Ok(out)
    }

    /// Despues de cambiar hosts, credenciales o huellas: las conexiones abiertas ya no valen.
    pub fn lock_count(&self) -> usize {
        self.locks.load(Ordering::SeqCst)
    }

    pub async fn drop_connections(&self) {
        self.pool.lock().await.clear();
        // Un puerto serie es exclusivo: si una terminal lo esta usando, se queda; si no,
        // se suelta para que la proxima conexion lo abra con los datos nuevos.
        self.close_serial(|c| !c.in_use());
    }

    /// Cierra el puerto serie de un host, aunque una terminal lo este usando (el host se
    /// edito o se borro).
    pub fn drop_serial(&self, name: &str) {
        if let Some(c) = self.serial_pool.lock().unwrap().remove(name) {
            c.close();
        }
    }

    /// Cierra los puertos serie que cumplen `which` y los saca del pool.
    fn close_serial(&self, which: impl Fn(&serial::Conn) -> bool) {
        let mut pool = self.serial_pool.lock().unwrap();
        pool.retain(|_, c| {
            let go = which(c);
            if go {
                c.close();
            }
            !go
        });
    }

    /// Respaldo cifrado: el archivo del vault tal cual.
    pub fn backup_to(&self, to: &std::path::Path) -> Result<()> {
        std::fs::copy(self.vault_path(), to)?;
        Ok(())
    }

    pub fn settings(&self) -> Result<Settings> {
        self.read(|d| d.settings.clone())
    }

    pub fn agent_enabled(&self) -> bool {
        self.read(|d| d.settings.agent_enabled).unwrap_or(false)
    }

    pub fn set_agent_enabled(&self, on: bool) -> Result<()> {
        self.write(|d| {
            d.settings.agent_enabled = on;
            Ok(())
        })?;
        if !on {
            for (_, p) in self.approvals.lock().unwrap().drain() {
                let _ = p.tx.send(Decision::Reject { note: Some("agent access was turned off".into()) });
            }
            self.inspect_windows.lock().unwrap().clear();
            self.notifier.event("approvals", serde_json::json!([]));
            self.notifier.event("inspect_windows", serde_json::json!([]));
        }
        Ok(())
    }

    // ------------------------------------------------------------- dispositivos

    /// Crea un token nuevo. Es la unica vez que se ve entero.
    pub fn create_device(&self, name: &str, expires_days: Option<u32>, hosts: Vec<String>) -> Result<(Device, String)> {
        let token = format!("eth_{}", hex::encode(vault::random::<24>()));
        let dev = Device {
            id: hex::encode(vault::random::<6>()),
            name: name.trim().to_string(),
            token_hash: token_hash(&token),
            created: now(),
            expires: expires_days.map(|d| {
                (chrono::Utc::now() + chrono::Duration::days(d as i64)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            }),
            hosts,
            revoked: false,
        };
        if dev.name.is_empty() {
            return Err(Error::Invalid("the device needs a name".into()));
        }
        let d2 = dev.clone();
        self.write(move |d| {
            d.devices.push(d2);
            Ok(())
        })?;
        Ok((dev, token))
    }

    /// Valida un token del agente. Con el vault bloqueado no se puede ni saber quien es.
    pub fn authenticate(&self, token: &str, client: &str, session: &str) -> Result<AgentCtx> {
        let h = token_hash(token);
        self.read(|d| {
            let dev = d.devices.iter().find(|x| x.token_hash == h).ok_or(Error::Invalid("unknown device token".into()))?;
            if dev.revoked {
                return Err(Error::Invalid("this device token was revoked".into()));
            }
            if let Some(exp) = &dev.expires {
                if chrono::DateTime::parse_from_rfc3339(exp).map(|e| e < chrono::Utc::now()).unwrap_or(true) {
                    return Err(Error::Invalid("this device token expired".into()));
                }
            }
            Ok(AgentCtx { device_id: dev.id.clone(), device_name: dev.name.clone(), client: client.into(), session: session.into() })
        })?
    }

    // ------------------------------------------------------------------ agente

    fn device_allows(&self, ctx: &AgentCtx, host: &str) -> bool {
        self.read(|d| {
            d.devices.iter().find(|x| x.id == ctx.device_id).is_some_and(|x| x.hosts.is_empty() || x.hosts.iter().any(|h| h == host))
        })
        .unwrap_or(false)
    }

    pub fn effective_policy(d: &VaultData, h: &Host) -> Policy {
        if let Some(p) = &h.policy {
            return p.clone();
        }
        h.group.as_ref().and_then(|g| d.groups.iter().find(|x| &x.name == g)).map(|g| g.policy.clone()).unwrap_or_default()
    }

    /// Las reglas se aplican igual por SSH que por serial; lo unico que cambia es la lista
    /// base del modo Inspect cuando el host no tiene la suya: en un equipo de red los
    /// comandos que no cambian nada son `show`, `display`, `get`...
    pub fn evaluate(h: &Host, command: &str, pol: &Policy, deny: &[String]) -> Verdict {
        let base = if h.is_serial() { policy::default_allowlist_serial() } else { policy::default_allowlist() };
        policy::evaluate_with(command, pol, deny, &base)
    }

    /// El comando solo mira: pasaria el modo Inspect del host (su lista o lo que decide
    /// `intent.rs`), y no lleva sudo.
    fn inspects(h: &Host, command: &str, sudo: bool, pol: &Policy, deny: &[String]) -> bool {
        !sudo && Self::evaluate(h, command, &Policy { mode: Mode::Inspect, ..pol.clone() }, deny) == Verdict::Allow
    }

    pub fn agent_list_hosts(&self, ctx: &AgentCtx) -> Result<Vec<AgentHostView>> {
        self.check_agent()?;
        let list = self.read(|d| {
            d.hosts
                .iter()
                .map(|h| {
                    let p = Self::effective_policy(d, h);
                    AgentHostView {
                        name: h.name.clone(),
                        transport: h.transport,
                        group: h.group.clone(),
                        env: h.env,
                        tags: h.tags.clone(),
                        description: h.description.clone(),
                        mode: p.mode,
                        sudo: p.allow_sudo && h.sudo_credential.is_some() && !h.is_serial(),
                        files: p.files && !h.is_serial(),
                    }
                })
                .filter(|v| v.mode != Mode::Off)
                .collect::<Vec<_>>()
        })?;
        Ok(list.into_iter().filter(|v| self.device_allows(ctx, &v.name)).collect())
    }

    fn check_agent(&self) -> Result<()> {
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        if !self.agent_enabled() {
            return Err(Error::Invalid("agent access is turned off in Ethereon".into()));
        }
        Ok(())
    }

    fn rate_ok(&self, key: &str, max: u32) -> bool {
        let mut r = self.rate.lock().unwrap();
        let q = r.entry(key.to_string()).or_default();
        let cutoff = Instant::now() - Duration::from_secs(60);
        while q.front().is_some_and(|t| *t < cutoff) {
            q.pop_front();
        }
        if q.len() as u32 >= max {
            return false;
        }
        q.push_back(Instant::now());
        true
    }

    /// Hay comandos del agente corriendo o esperando aprobacion.
    pub fn busy(&self) -> bool {
        self.running.load(Ordering::Relaxed) > 0 || !self.approvals.lock().unwrap().is_empty()
    }

    pub async fn agent_run(&self, ctx: &AgentCtx, host: &str, command: &str, sudo: bool, reason: &str) -> Result<RunResult> {
        self.running.fetch_add(1, Ordering::Relaxed);
        let _guard = RunGuard(&self.running);
        let mut entry = Entry {
            device: ctx.device_name.clone(),
            client: ctx.client.clone(),
            host: host.into(),
            command: command.into(),
            sudo,
            reason: reason.into(),
            tool: "run".into(),
            ..Default::default()
        };
        match self.agent_run_inner(ctx, host, command, sudo, reason, &mut entry).await {
            Ok(r) => Ok(r),
            Err(e) => {
                if entry.decision.is_empty() {
                    entry.decision = if matches!(e, Error::Locked) { "locked".into() } else { "error".into() };
                }
                if entry.detail.is_empty() {
                    entry.detail = e.to_string();
                }
                self.log(entry);
                Err(e)
            }
        }
    }

    fn log(&self, e: Entry) {
        let key = self.read(|d| hex::decode(&d.audit_key).ok()).ok().flatten();
        self.audit.append(e.clone(), key.as_deref());
        self.notifier.event("activity", serde_json::to_value(&e).unwrap());
    }

    async fn agent_run_inner(
        &self,
        ctx: &AgentCtx,
        host: &str,
        command: &str,
        sudo: bool,
        reason: &str,
        entry: &mut Entry,
    ) -> Result<RunResult> {
        self.check_agent()?;
        if !self.device_allows(ctx, host) {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("this device has no access to `{host}`")));
        }
        let (h, pol, deny, settings) = self.read(|d| {
            let h = d.hosts.iter().find(|x| x.name == host).cloned();
            let pol = h.as_ref().map(|h| Self::effective_policy(d, h));
            (h, pol, d.denylist.clone(), d.settings.clone())
        })?;
        let (Some(h), Some(pol)) = (h, pol) else {
            return Err(Error::NotFound(format!("host `{host}` (use list_hosts)")));
        };
        if sudo && h.is_serial() {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("`{host}` is a serial console: there is no sudo, use the device's own commands")));
        }
        if sudo && (!pol.allow_sudo || h.sudo_credential.is_none()) {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("sudo is not enabled for `{host}`")));
        }
        if !self.rate_ok(&format!("{}/{}", ctx.device_id, host), pol.max_per_minute) {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("rate limit: more than {} commands per minute on `{host}`", pol.max_per_minute)));
        }

        let mut command = command.to_string();
        let mut edited = None;
        // Taint guard: what the command uses that first came from an output. Free mode never
        // asks, but the audit notes it.
        let trusted = self.trusted();
        let hits = if settings.taint_guard { self.taint.check(&ctx.device_id, &command, &trusted) } else { vec![] };
        self.taint.remember_own(&ctx.device_id, &command);
        let escalate = !hits.is_empty() && pol.mode != Mode::Free;
        if !hits.is_empty() {
            entry.detail = taint_note(&hits);
        }
        // Rules that skip the prompt never cover sudo (see `Policy::auto_approve`).
        let eval_pol = if sudo { Policy { auto_approve: vec![], ..pol.clone() } } else { pol.clone() };
        let verdict = match Self::evaluate(&h, &command, &eval_pol, &deny) {
            Verdict::Allow if escalate => Verdict::Ask(vec![]),
            v => v,
        };
        match verdict {
            Verdict::Deny(why) => {
                entry.decision = "denied".into();
                return Err(Error::Invalid(format!("rejected: {why}")));
            }
            Verdict::Allow => entry.decision = "allowed".into(),
            Verdict::Ask(_) if !escalate && self.inspect_window_open(host) && Self::inspects(&h, &command, sudo, &pol, &deny) => {
                entry.decision = "allowed".into();
                entry.approved_by = "inspect window".into();
            }
            Verdict::Ask(warnings) => {
                let mut view = ApprovalView::new(self.next_id(), &h, command.clone(), sudo, reason, &ctx.device_name, warnings);
                // A tainted request is approved on its own, never by an inspect window.
                view.inspect = !escalate && Self::inspects(&h, &command, sudo, &pol, &deny);
                view.taint = hits.clone();
                if !h.is_serial() {
                    if let Some(plan) = capsule_plan(&command) {
                        view.writes = plan.0.shown();
                        view.untracked = plan.0.unknown;
                        view.lockout = plan.1.map(|l| l.why).unwrap_or_default();
                    }
                }
                let decision = self.wait_approval(view, &settings).await;
                let by = match &decision {
                    Some(Decision::ApproveInspect { minutes }) => format!("ui ({minutes} min inspect window)"),
                    _ => "ui".into(),
                };
                match decision {
                    Some(Decision::Approve) | Some(Decision::ApproveInspect { .. }) => {}
                    Some(Decision::ApproveEdited { command: c }) => {
                        // Lo prohibido sigue prohibido aunque lo escriba una persona.
                        let free = Policy { mode: Mode::Guarded, ..pol.clone() };
                        if let Verdict::Deny(why) = Self::evaluate(&h, &c, &free, &deny) {
                            entry.decision = "rejected".into();
                            return Err(Error::Invalid(format!("the edited command was rejected: {why}")));
                        }
                        entry.detail = join_detail(&entry.detail, &format!("edited from: {command}"));
                        command = c.clone();
                        entry.command = c.clone();
                        edited = Some(c);
                    }
                    Some(Decision::Reject { note }) => {
                        entry.decision = "rejected".into();
                        let note = note.filter(|n| !n.trim().is_empty()).map(|n| format!(": {n}")).unwrap_or_default();
                        return Err(Error::Invalid(format!("a person rejected this command{note}")));
                    }
                    None => {
                        entry.decision = "timeout".into();
                        return Err(Error::Invalid("nobody approved the command in time".into()));
                    }
                }
                entry.decision = "approved".into();
                entry.approved_by = by;
                // A person saw where they came from: they stop counting for this device.
                self.taint.clear(&ctx.device_id, &hits);
            }
        }

        // Change capsule (SSH only): copy what the command writes, and arm the revert of a
        // command that can cut access. Whatever happens to the command, the capsule is closed.
        let cap = match capsule_plan(&command).filter(|_| !h.is_serial()) {
            Some((w, guard)) => self.capsule_open(&h, w, guard, sudo, &pol, &settings, entry).await,
            None => None,
        };
        let res = self.exec(&h, &command, sudo, &pol, &settings).await;
        let mut notices = match cap {
            Some(c) => self.capsule_close(&h, c, ctx, &command, sudo, entry).await,
            None => vec![],
        };
        let (r, raw_hash, masked_text) = res?;
        if settings.taint_guard {
            if let Some(phrase) = self.taint.observe(&ctx.device_id, host, &command, &masked_text, &trusted) {
                notices.push(taint::injection_notice(&phrase));
                entry.detail = join_detail(&entry.detail, &format!("output reads like instructions to an AI: \"{phrase}\""));
            }
        }
        entry.exit_code = r.exit_code;
        entry.duration_ms = Some(r.duration_ms);
        entry.output_sha256 = raw_hash;
        entry.masked = r.masked;
        if settings.audit_output {
            entry.output = Some(masked_text);
        }
        self.log(entry.clone());
        Ok(RunResult { edited_command: edited, notices, ..r })
    }

    async fn wait_approval(&self, view: ApprovalView, settings: &Settings) -> Option<Decision> {
        let timeout_secs = settings.approval_timeout_secs;
        let (tx, rx) = oneshot::channel();
        let id = view.id;
        let title = match view.env {
            Env::Unset => format!("Approve on {}", view.host),
            e => format!("Approve on {} ({})", view.host, e.as_str()),
        };
        let body = match &view.file {
            Some(f) => format!("{} {} ({})", if f.direction == Direction::Download { "Download" } else { "Upload" }, f.path, transfer::human_size(f.size)),
            None => view.command.clone(),
        };
        let body = body.chars().take(180).collect::<String>();
        self.approvals.lock().unwrap().insert(id, Pending { view, tx });
        self.notifier.notify(&title, &body, "approvals");
        self.notifier.sound("approval", settings.sound_volume);
        self.emit_approvals();
        // Si el agente se va antes (corta la conexion y este future se suelta), la
        // aprobacion se retira igual: si no, queda en la lista para siempre.
        let _withdraw = Withdraw { b: self, id };
        tokio::time::timeout(Duration::from_secs(timeout_secs.max(10)), rx).await.ok().and_then(|r| r.ok())
    }

    fn emit_approvals(&self) {
        self.notifier.event("approvals", serde_json::to_value(self.approvals()).unwrap());
    }

    pub fn approvals(&self) -> Vec<ApprovalView> {
        let mut v: Vec<ApprovalView> = self.approvals.lock().unwrap().values().map(|p| p.view.clone()).collect();
        v.sort_by_key(|a| a.id);
        v
    }

    pub fn resolve(&self, id: u64, d: Decision) -> Result<()> {
        self.touch_ui();
        if let Decision::ApproveInspect { minutes } = d {
            return self.open_inspect_window(id, minutes);
        }
        let p =self.approvals.lock().unwrap().remove(&id).ok_or(Error::NotFound("that request is no longer waiting".into()))?;
        let _ = p.tx.send(d);
        self.emit_approvals();
        Ok(())
    }

    /// Aprueba el pedido `id` (tiene que ser de los que solo miran) y abre una ventana de
    /// inspeccion en su host por `minutes`. Tambien aprueba lo que solo mira y ya esperaba en
    /// ese host, y recuerda los minutos para la proxima.
    fn open_inspect_window(&self, id: u64, minutes: u32) -> Result<()> {
        let host = {
            let a = self.approvals.lock().unwrap();
            let p = a.get(&id).ok_or(Error::NotFound("that request is no longer waiting".into()))?;
            if !p.view.inspect {
                return Err(Error::Invalid("this request changes something: it can only be approved on its own".into()));
            }
            p.view.host.clone()
        };
        self.start_inspect_windows(&[host], minutes)
    }

    /// La persona abre la ventana de inspeccion desde la cola sin que haya un pedido: en los
    /// `hosts` nombrados, o en todos los que estan en modo Approval si la lista viene vacia.
    /// Solo hosts en Approval (en los demas no cambiaria nada). Devuelve en cuales se abrio.
    pub fn open_inspect_windows(&self, hosts: &[String], minutes: u32) -> Result<Vec<String>> {
        self.touch_ui();
        let targets = self.read(|d| -> Result<Vec<String>> {
            let approval = |h: &Host| Self::effective_policy(d, h).mode == Mode::Approval;
            if hosts.is_empty() {
                return Ok(d.hosts.iter().filter(|h| approval(h)).map(|h| h.name.clone()).collect());
            }
            hosts
                .iter()
                .map(|name| {
                    let h = d.hosts.iter().find(|h| &h.name == name).ok_or_else(|| Error::NotFound(format!("host `{name}`")))?;
                    if !approval(h) {
                        return Err(Error::Invalid(format!("`{name}` is not in Approval mode: there is nothing to skip")));
                    }
                    Ok(name.clone())
                })
                .collect()
        })??;
        if targets.is_empty() {
            return Err(Error::Invalid("no host is in Approval mode".into()));
        }
        self.start_inspect_windows(&targets, minutes)?;
        Ok(targets)
    }

    /// Abre (o alarga) la ventana en cada host, aprueba lo que solo mira y ya esperaba en
    /// ellos y recuerda los minutos.
    fn start_inspect_windows(&self, hosts: &[String], minutes: u32) -> Result<()> {
        let minutes = minutes.clamp(1, MAX_INSPECT_WINDOW_MINUTES);
        if self.read(|d| d.settings.inspect_window_minutes)? != minutes {
            self.write(|d| {
                d.settings.inspect_window_minutes = minutes;
                Ok(())
            })?;
        }
        let until = chrono::Utc::now() + chrono::Duration::minutes(minutes as i64);
        let until = (Instant::now() + Duration::from_secs(minutes as u64 * 60), until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        {
            let mut w = self.inspect_windows.lock().unwrap();
            for h in hosts {
                w.insert(h.clone(), until.clone());
            }
        }
        let ready: Vec<Pending> = {
            let mut a = self.approvals.lock().unwrap();
            let ids: Vec<u64> = a.iter().filter(|(_, p)| hosts.contains(&p.view.host) && p.view.inspect).map(|(k, _)| *k).collect();
            ids.iter().filter_map(|k| a.remove(k)).collect()
        };
        for p in ready {
            let _ = p.tx.send(Decision::ApproveInspect { minutes });
        }
        self.emit_approvals();
        self.emit_inspect_windows();
        Ok(())
    }

    fn inspect_window_open(&self, host: &str) -> bool {
        self.inspect_windows.lock().unwrap().get(host).is_some_and(|(until, _)| Instant::now() < *until)
    }

    /// Las ventanas de inspeccion abiertas (las vencidas se borran aca).
    pub fn inspect_windows(&self) -> Vec<InspectWindow> {
        let mut w = self.inspect_windows.lock().unwrap();
        let now = Instant::now();
        w.retain(|_, (until, _)| now < *until);
        let mut v: Vec<InspectWindow> = w.iter().map(|(host, (_, until))| InspectWindow { host: host.clone(), until: until.clone() }).collect();
        v.sort_by(|a, b| a.host.cmp(&b.host));
        v
    }

    /// Cierra la ventana de inspeccion de un host: lo proximo vuelve a preguntar.
    pub fn close_inspect_window(&self, host: &str) {
        self.touch_ui();
        if self.inspect_windows.lock().unwrap().remove(host).is_some() {
            self.emit_inspect_windows();
        }
    }

    fn emit_inspect_windows(&self) {
        self.notifier.event("inspect_windows", serde_json::to_value(self.inspect_windows()).unwrap());
    }

    /// Arma la cadena de saltos con credenciales y huellas.
    fn hops(&self, h: &Host) -> Result<Vec<Hop>> {
        self.read(|d| {
            let mut chain: Vec<&Host> = Vec::new();
            for j in &h.jump {
                let jh = d.hosts.iter().find(|x| &x.name == j).ok_or(Error::NotFound(format!("jump host `{j}`")))?;
                chain.push(jh);
            }
            chain.push(h);
            chain
                .into_iter()
                .map(|x| {
                    let cred = d
                        .credentials
                        .iter()
                        .find(|c| c.id == x.credential)
                        .cloned()
                        .ok_or(Error::NotFound(format!("credential `{}` of host `{}`", x.credential, x.name)))?;
                    // Cada direccion usa su propia huella si tiene una confirmada; si no, la de
                    // la direccion principal (es la misma maquina).
                    let known = |host: &str, port: u16| {
                        let addr = addr_key(host, port);
                        d.known_hosts.iter().find(|k| k.addr == addr).map(|k| k.fingerprint.clone())
                    };
                    let main = known(&x.hostname, x.port);
                    let targets = x
                        .addrs()
                        .into_iter()
                        .map(|(hostname, port)| Target { expected: known(&hostname, port).or_else(|| main.clone()), hostname, port })
                        .collect();
                    let user = d.user_of(x);
                    if user.is_empty() {
                        return Err(Error::Invalid(format!("host `{}` has no user, and its credential has none either", x.name)));
                    }
                    Ok(Hop { name: x.name.clone(), targets, user, cred })
                })
                .collect()
        })?
    }

    pub async fn connection(&self, h: &Host) -> Result<Arc<Conn>> {
        if h.is_serial() {
            return Err(Error::Invalid(format!("`{}` is a serial console: it has no SSH connection", h.name)));
        }
        let mut pool = self.pool.lock().await;
        if let Some(c) = pool.get(&h.name) {
            if !c.is_closed() {
                return Ok(c.clone());
            }
            pool.remove(&h.name);
        }
        let hops = self.hops(h)?;
        let log = self.conn_log(&h.name);
        let conn = match ssh::connect(&hops, &log).await {
            Ok(c) => Arc::new(c),
            Err(e) => {
                log(e.to_string());
                if matches!(e, SshError::HostKeyUnknown { .. } | SshError::HostKeyChanged { .. }) {
                    self.raise_alert(e.clone());
                }
                return Err(e.into());
            }
        };
        pool.insert(h.name.clone(), conn.clone());
        Ok(conn)
    }

    /// El puerto serie de un host, abierto si hacia falta. El nombre del puerto y los
    /// parametros van al registro de conexion (solo la persona lo ve).
    pub fn serial_connection(&self, h: &Host) -> Result<Arc<serial::Conn>> {
        if !h.is_serial() {
            return Err(Error::Invalid(format!("`{}` is not a serial console", h.name)));
        }
        let mut pool = self.serial_pool.lock().unwrap();
        if let Some(c) = pool.get(&h.name) {
            if !c.is_closed() {
                return Ok(c.clone());
            }
            pool.remove(&h.name);
        }
        let log = self.conn_log(&h.name);
        let s = &h.serial;
        let parity = match s.parity {
            Parity::None => 'N',
            Parity::Even => 'E',
            Parity::Odd => 'O',
        };
        let which = if s.port.trim().is_empty() { "the USB serial adapter (Automatic)".to_string() } else { s.port.clone() };
        log(format!("Opening {which} at {} {}{}{}", s.baud, s.data_bits, parity, s.stop_bits));
        let opened = serial::open(s).map_err(|e| {
            log(format!("Could not open {which}: {e}"));
            Error::Invalid(format!("could not open the serial port of `{}`: {e}", h.name))
        })?;
        if !opened.note.is_empty() {
            log(opened.note.clone());
        }
        let conn = serial::Conn::new(opened.link).map_err(|e| Error::Invalid(format!("could not open the serial port of `{}`: {e}", h.name)))?;
        log(format!("Port {} open", opened.port));
        let conn = Arc::new(conn);
        pool.insert(h.name.clone(), conn.clone());
        Ok(conn)
    }

    /// Usa `conn` como el puerto de `name` en vez de abrirlo: para probar el flujo completo
    /// con un puerto falso, sin hardware.
    pub fn add_serial_connection(&self, name: &str, conn: serial::Conn) {
        self.serial_pool.lock().unwrap().insert(name.into(), Arc::new(conn));
    }

    /// Las credenciales de la consola serial de `h`: usuario, contrasena de login y de `enable`.
    fn serial_login(&self, h: &Host) -> Result<serial::Login> {
        self.read(|d| {
            let secret = |id: &str| d.credentials.iter().find(|c| c.id == id).map(|c| Zeroizing::new(c.secret.clone()));
            let user = d.user_of(h);
            serial::Login {
                user: (!user.is_empty()).then_some(user),
                password: (!h.credential.is_empty()).then(|| secret(&h.credential)).flatten(),
                enable: h.serial.enable_credential.as_deref().and_then(secret),
            }
        })
    }

    /// Despierta la consola serial y la deja en el prompt (login y `enable` incluidos). En
    /// otro hilo: el puerto es bloqueante. `cap` acorta la espera (al abrir una terminal:
    /// la persona ve la consola y puede loguearse a mano, no tiene que esperar el timeout
    /// entero del host, que es para los comandos del agente); con `cap` ademas se abandona
    /// si el equipo no manda ni un byte (`serial::SILENT`).
    async fn serial_ready(&self, h: &Host, conn: Arc<serial::Conn>, cap: Option<Duration>) -> std::io::Result<String> {
        let prompt = Regex::new(&h.serial.prompt).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_string()))?;
        let login = self.serial_login(h).map_err(|e| std::io::Error::other(e.to_string()))?;
        let full = Duration::from_secs(h.serial.timeout_secs.clamp(1, 60));
        let timeout = cap.map_or(full, |c| c.min(full));
        tokio::task::spawn_blocking(move || serial::ready(&conn, &prompt, &login, timeout, cap.map(|_| serial::SILENT)))
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))?
    }

    fn raise_alert(&self, e: SshError) {
        let mut a = self.alerts.lock().unwrap();
        let key = |x: &SshError| match x {
            SshError::HostKeyUnknown { addr, .. } | SshError::HostKeyChanged { addr, .. } => addr.clone(),
            _ => String::new(),
        };
        a.retain(|x| key(&x.error) != key(&e));
        if let SshError::HostKeyChanged { host, .. } = &e {
            self.notifier.notify(&format!("Host key changed: {host}"), "The connection was blocked. Check it in Ethereon.", "");
        }
        a.push(Alert { id: self.next_id(), ts: now(), error: e });
        self.notifier.event("alerts", serde_json::to_value(&*a).unwrap());
    }

    pub fn alerts(&self) -> Vec<Alert> {
        self.alerts.lock().unwrap().clone()
    }

    pub fn dismiss_alert(&self, id: u64) {
        let mut a = self.alerts.lock().unwrap();
        a.retain(|x| x.id != id);
        self.notifier.event("alerts", serde_json::to_value(&*a).unwrap());
    }

    /// Confirma la huella de una direccion (desde la interfaz).
    pub async fn trust_host_key(&self, addr: &str, fingerprint: &str, algorithm: &str) -> Result<()> {
        self.write(|d| {
            d.known_hosts.retain(|k| k.addr != addr);
            d.known_hosts.push(KnownHost { addr: addr.into(), fingerprint: fingerprint.into(), algorithm: algorithm.into() });
            Ok(())
        })?;
        self.alerts.lock().unwrap().retain(|x| match &x.error {
            SshError::HostKeyUnknown { addr: a, .. } | SshError::HostKeyChanged { addr: a, .. } => a != addr,
            _ => true,
        });
        self.notifier.event("alerts", serde_json::to_value(self.alerts()).unwrap());
        self.drop_connections().await;
        Ok(())
    }

    /// Prueba la conexion a un host. Si hay que confirmar una huella, la devuelve.
    pub async fn test_host(&self, name: &str) -> Result<Option<SshError>> {
        self.touch_ui();
        let h = self.read(|d| d.hosts.iter().find(|x| x.name == name).cloned())?.ok_or(Error::NotFound(name.into()))?;
        let log = self.conn_log(&h.name);
        if h.is_serial() {
            // Lo que falla es no poder abrir el puerto. Que el equipo no conteste (apagado,
            // arrancando) o no acepte el login se anota, pero la terminal se abre igual: la
            // persona puede querer ver el arranque o loguearse a mano.
            let conn = self.serial_connection(&h)?;
            match self.serial_ready(&h, conn, Some(SERIAL_OPEN_WAIT)).await {
                Ok(p) => log(format!("Console ready at prompt {p}")),
                Err(e) => log(format!("No prompt yet: {e}. The terminal opens anyway; press Enter to wake the device")),
            }
            return Ok(None);
        }
        let hops = self.hops(&h)?;
        let res = ssh::probe(&hops, &log).await;
        match &res {
            Ok(Some(e)) | Err(e) => log(e.to_string()),
            Ok(None) => {}
        }
        Ok(res?)
    }

    /// Los pasos de una conexion a `host` van a la interfaz (evento "connlog"), que los muestra
    /// en la terminal que esta conectando. Solo a la interfaz: el agente nunca los ve.
    fn conn_log(&self, host: &str) -> ssh::Log {
        let notifier = self.notifier.clone();
        let host = host.to_string();
        Arc::new(move |line: String| {
            notifier.event("connlog", serde_json::json!({ "host": host, "line": line, "ts": now() }));
        })
    }

    /// Corre el comando por el transporte del host. Devuelve el resultado enmascarado, el
    /// hash de la salida cruda y el texto enmascarado para la auditoria.
    async fn exec(&self, h: &Host, command: &str, sudo: bool, pol: &Policy, s: &Settings) -> Result<(RunResult, String, String)> {
        if h.is_serial() {
            self.exec_serial(h, command, pol).await
        } else {
            self.exec_ssh(h, command, sudo, pol, s).await
        }
    }

    /// Por el cable de consola: despierta la linea (login si hace falta), manda el comando
    /// y lee hasta el prompt. Lo que falle al abrir el puerto va al registro de conexion;
    /// al agente le llega un error sin el nombre del puerto.
    async fn exec_serial(&self, h: &Host, command: &str, pol: &Policy) -> Result<(RunResult, String, String)> {
        let started = Instant::now();
        let max = pol.max_output_kb.max(1) * 1024;
        let timeout = Duration::from_secs(pol.timeout_secs.max(1));
        let prompt = Regex::new(&h.serial.prompt).map_err(|e| Error::Invalid(format!("bad prompt pattern on `{}`: {e}", h.name)))?;
        let generic = |what: &str| Error::Invalid(format!("serial console of `{}`: {what} (details in the connection log in Ethereon)", h.name));
        let mut attempt = 0;
        let out = loop {
            let conn = self.serial_connection(h).map_err(|_| generic("could not open the port"))?;
            let res: std::io::Result<serial::ExecOut> = async {
                self.serial_ready(h, conn.clone(), None).await?;
                let (c, cmd, p) = (conn.clone(), command.to_string(), prompt.clone());
                tokio::task::spawn_blocking(move || serial::exec(&c, &cmd, &p, timeout, max)).await.map_err(|e| std::io::Error::other(e.to_string()))?
            }
            .await;
            match res {
                Ok(o) => break o,
                // El puerto se cerro debajo (se desenchufo el cable): una vez mas con uno nuevo.
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe && attempt == 0 => {
                    self.drop_serial(&h.name);
                    attempt += 1;
                }
                Err(e) => {
                    self.conn_log(&h.name)(format!("Command failed: {e}"));
                    return Err(match e.kind() {
                        std::io::ErrorKind::PermissionDenied => generic("the console asked for a login that the host does not have"),
                        std::io::ErrorKind::TimedOut => generic("the device did not show a prompt"),
                        _ => generic("the port failed"),
                    });
                }
            }
        };
        let masker = self.masker()?;
        let raw_hash = audit::sha256_hex(out.output.as_bytes());
        let (stdout, masked) = masker.mask(&out.output);
        let joined = stdout.clone();
        Ok((
            RunResult {
                stdout,
                stderr: String::new(),
                exit_code: None,
                duration_ms: started.elapsed().as_millis() as u64,
                truncated: out.truncated,
                timed_out: out.timed_out,
                masked,
                edited_command: None,
                prompt: out.prompt.map(|p| masker.mask(&p).0),
                notices: vec![],
            },
            raw_hash,
            joined,
        ))
    }

    // ------------------------------------------------------- consola serial en vivo
    //
    // `console_read` / `console_send`: el agente sigue la consola como la ve la persona, sin
    // esperar un prompt (un equipo arrancando, ROMMON, un login que el host no tiene). Leer
    // vale en cualquier modo; escribir sigue las reglas del host: Inspect no escribe,
    // Guarded revisa cada linea contra lo prohibido, Approval le pregunta a la persona (un
    // Enter solo no) y Free deja pasar. Todo queda en la auditoria y la salida va enmascarada.

    pub async fn agent_console(
        &self,
        ctx: &AgentCtx,
        host: &str,
        send: Option<ConsoleInput>,
        cursor: Option<u64>,
        wait_ms: Option<u64>,
        reason: &str,
    ) -> Result<ConsoleResult> {
        self.running.fetch_add(1, Ordering::Relaxed);
        let _guard = RunGuard(&self.running);
        let mut entry = Entry {
            device: ctx.device_name.clone(),
            client: ctx.client.clone(),
            host: host.into(),
            command: send.as_ref().map(|s| s.display()).unwrap_or_else(|| "[console read]".into()),
            reason: reason.into(),
            tool: "console".into(),
            ..Default::default()
        };
        match self.agent_console_inner(ctx, host, send, cursor, wait_ms, reason, &mut entry).await {
            Ok(r) => Ok(r),
            Err(e) => {
                if entry.decision.is_empty() {
                    entry.decision = if matches!(e, Error::Locked) { "locked".into() } else { "error".into() };
                }
                if entry.detail.is_empty() {
                    entry.detail = e.to_string();
                }
                self.log(entry);
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn agent_console_inner(
        &self,
        ctx: &AgentCtx,
        host: &str,
        mut send: Option<ConsoleInput>,
        cursor: Option<u64>,
        wait_ms: Option<u64>,
        reason: &str,
        entry: &mut Entry,
    ) -> Result<ConsoleResult> {
        self.check_agent()?;
        if !self.device_allows(ctx, host) {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("this device has no access to `{host}`")));
        }
        let (h, pol, deny, settings) = self.read(|d| {
            let h = d.hosts.iter().find(|x| x.name == host).cloned();
            let pol = h.as_ref().map(|h| Self::effective_policy(d, h));
            (h, pol, d.denylist.clone(), d.settings.clone())
        })?;
        let (Some(h), Some(pol)) = (h, pol) else {
            return Err(Error::NotFound(format!("host `{host}` (use list_hosts)")));
        };
        if !h.is_serial() {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("`{host}` is not a serial console: use run")));
        }
        if pol.mode == Mode::Off {
            entry.decision = "denied".into();
            return Err(Error::Invalid("the agent has no access to this host".into()));
        }
        if !self.rate_ok(&format!("{}/{}", ctx.device_id, host), pol.max_per_minute.max(1) * 2) {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("rate limit: too many console calls per minute on `{host}`")));
        }

        if let Some(s) = send.as_mut() {
            // Las teclas, antes de pedir nada: un nombre mal escrito no llega a la persona.
            s.check()?;
            self.console_rules(&h, s, &pol, &deny, &settings, ctx, reason, entry).await?;
        } else {
            entry.decision = "allowed".into();
        }

        let started = Instant::now();
        let max = pol.max_output_kb.max(1) * 1024;
        let generic = |what: &str| Error::Invalid(format!("serial console of `{}`: {what} (details in the connection log in Ethereon)", h.name));
        let conn = self.serial_connection(&h).map_err(|_| generic("could not open the port"))?;
        // Por defecto: escribir espera la respuesta unos segundos; leer devuelve lo que hay.
        let wait = Duration::from_millis(wait_ms.unwrap_or(if send.is_some() { 3000 } else { 0 }).min(60_000));
        let (c, input) = (conn.clone(), send.clone());
        let res = tokio::task::spawn_blocking(move || -> std::io::Result<serial::Since> {
            let from = match (&input, cursor) {
                (Some(_), _) => c.cursor(),
                (None, Some(at)) => at,
                // Sin cursor: lo ultimo que hay en pantalla.
                (None, None) => c.cursor().saturating_sub(SCREEN as u64),
            };
            if let Some(i) = &input {
                for p in &i.parts {
                    match p {
                        ConsolePart::Text(t) => c.write(typed(t).as_bytes())?,
                        ConsolePart::Key(k) => match serial::key(k) {
                            Some(serial::Key::Bytes(b)) => c.write(&b)?,
                            Some(serial::Key::Break) => c.send_break(serial::BREAK)?,
                            None => {}
                        },
                    }
                }
            }
            if wait.is_zero() {
                c.touch();
                Ok(c.read_since(Some(from), max))
            } else {
                serial::listen(&c, from, wait, CONSOLE_QUIET, max)
            }
        })
        .await
        .map_err(|e| Error::Invalid(e.to_string()))?;
        let got = match res {
            Ok(g) => g,
            Err(e) => {
                self.conn_log(&h.name)(format!("Console failed: {e}"));
                if e.kind() == std::io::ErrorKind::BrokenPipe {
                    self.drop_serial(&h.name);
                }
                return Err(match e.kind() {
                    std::io::ErrorKind::Unsupported => generic("this port can't send a break"),
                    _ => generic("the port failed"),
                });
            }
        };
        // Que la persona lo vea: la interfaz abre la terminal de este host si no estaba.
        if !conn.in_use() {
            self.notifier.event("console", serde_json::json!({ "host": h.name }));
        }
        let text = serial::console_text(&got.data);
        let masker = self.masker()?;
        let (output, masked) = masker.mask(&text);
        let mut notices = Vec::new();
        if settings.taint_guard {
            if let Some(phrase) = self.taint.observe(&ctx.device_id, &h.name, "console", &output, &self.trusted()) {
                notices.push(taint::injection_notice(&phrase));
            }
        }
        entry.duration_ms = Some(started.elapsed().as_millis() as u64);
        entry.output_sha256 = audit::sha256_hex(&got.data);
        entry.masked = masked;
        if settings.audit_output && send.is_some() {
            entry.output = Some(output.clone());
        }
        self.log(entry.clone());
        Ok(ConsoleResult { output, cursor: got.cursor, skipped: got.skipped, masked, edited_text: send.and_then(|s| s.edited), notices })
    }

    /// Si el agente puede escribir esto en la consola, segun el modo del host. Puede cambiar
    /// el texto (una persona lo edito al aprobar).
    #[allow(clippy::too_many_arguments)]
    async fn console_rules(
        &self,
        h: &Host,
        s: &mut ConsoleInput,
        pol: &Policy,
        deny: &[String],
        settings: &Settings,
        ctx: &AgentCtx,
        reason: &str,
        entry: &mut Entry,
    ) -> Result<()> {
        // Lo prohibido sigue prohibido en cualquier modo que escriba.
        let forbidden = |s: &ConsoleInput| {
            let free = Policy { mode: Mode::Guarded, ..pol.clone() };
            s.lines().into_iter().find_map(|l| match Self::evaluate(h, &l, &free, deny) {
                Verdict::Deny(why) => Some(format!("`{l}`: {why}")),
                _ => None,
            })
        };
        if pol.mode == Mode::Inspect {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!(
                "rejected: `{}` is in inspect mode. You can read its console (console_read) and run commands that only look, but not type in it",
                h.name
            )));
        }
        if let Some(why) = forbidden(s) {
            entry.decision = "denied".into();
            return Err(Error::Invalid(format!("rejected: {why}")));
        }
        // Taint guard: in Guarded mode too, typing an address or key from an output waits for a person.
        let hits = if settings.taint_guard { self.taint.check(&ctx.device_id, &s.display(), &self.trusted()) } else { vec![] };
        self.taint.remember_own(&ctx.device_id, &s.display());
        if !hits.is_empty() {
            entry.detail = taint_note(&hits);
        }
        let ask = match pol.mode {
            // Despertar la consola con un Enter no cambia nada: no se pregunta.
            Mode::Approval => !s.only_enter() || !hits.is_empty(),
            Mode::Guarded => !hits.is_empty(),
            _ => false,
        };
        if !ask {
            entry.decision = "allowed".into();
            return Ok(());
        }
        let warnings = if s.has_break() {
            vec!["sends a Break: on many devices this stops the boot and enters the ROM monitor".into()]
        } else {
            vec!["typed into the console as is".into()]
        };
        // Lo que se escribe en una consola va tal cual, sea cual sea el estado del equipo (un
        // Enter en un [confirm] confirma): siempre lo ve una persona, nunca una ventana de inspeccion.
        let mut view = ApprovalView::new(self.next_id(), h, s.display(), false, reason, &ctx.device_name, warnings);
        view.taint = hits.clone();
        match self.wait_approval(view, settings).await {
            Some(Decision::Approve) | Some(Decision::ApproveInspect { .. }) => {}
            Some(Decision::ApproveEdited { command }) => {
                // Lo editado se lee igual que se mostro: texto y `<tecla>`.
                let edited = ConsoleInput::parse(&command);
                if let Some(why) = forbidden(&edited) {
                    entry.decision = "rejected".into();
                    return Err(Error::Invalid(format!("the edited text was rejected: {why}")));
                }
                entry.detail = join_detail(&entry.detail, &format!("edited from: {}", s.display()));
                *s = ConsoleInput { edited: Some(command), ..edited };
                entry.command = s.display();
            }
            Some(Decision::Reject { note }) => {
                entry.decision = "rejected".into();
                let note = note.filter(|n| !n.trim().is_empty()).map(|n| format!(": {n}")).unwrap_or_default();
                return Err(Error::Invalid(format!("a person rejected this{note}")));
            }
            None => {
                entry.decision = "timeout".into();
                return Err(Error::Invalid("nobody approved it in time".into()));
            }
        }
        entry.decision = "approved".into();
        entry.approved_by = "ui".into();
        self.taint.clear(&ctx.device_id, &hits);
        Ok(())
    }

    /// The host's sudo password, for stdin.
    fn sudo_password(&self, h: &Host) -> Result<Zeroizing<String>> {
        let id = h.sudo_credential.clone().unwrap_or_default();
        self.read(|d| d.credentials.iter().find(|c| c.id == id).map(|c| Zeroizing::new(c.secret.clone())))?
            .ok_or(Error::NotFound(format!("sudo credential `{id}`")))
    }

    async fn exec_ssh(&self, h: &Host, command: &str, sudo: bool, pol: &Policy, _s: &Settings) -> Result<(RunResult, String, String)> {
        let stdin = if sudo { Some(self.sudo_password(h)?) } else { None };
        let real = if sudo { ssh::sudo_wrap(command) } else { command.to_string() };
        let started = Instant::now();
        let max = pol.max_output_kb.max(1) * 1024;
        let timeout = Duration::from_secs(pol.timeout_secs.max(1));
        let mut attempt = 0;
        let out = loop {
            let conn = self.connection(h).await?;
            match ssh::exec(&conn, &real, stdin.clone(), timeout, max).await {
                Ok(o) => break o,
                // La conexion guardada se cayo: una vez mas con una nueva.
                Err(_) if attempt == 0 => {
                    self.pool.lock().await.remove(&h.name);
                    attempt += 1;
                }
                Err(e) => return Err(Error::Invalid(format!("ssh error: {e}"))),
            }
        };
        let masker = self.masker()?;
        let raw_hash = {
            let mut all = out.stdout.clone();
            all.extend_from_slice(&out.stderr);
            audit::sha256_hex(&all)
        };
        let (stdout, n1) = masker.mask(&String::from_utf8_lossy(&out.stdout));
        let (stderr, n2) = masker.mask(&String::from_utf8_lossy(&out.stderr));
        let joined = format!("{stdout}{}{stderr}", if stderr.is_empty() { "" } else { "\n--- stderr ---\n" });
        Ok((
            RunResult {
                stdout,
                stderr,
                exit_code: out.exit_code,
                duration_ms: started.elapsed().as_millis() as u64,
                truncated: out.truncated,
                timed_out: out.timed_out,
                masked: n1 + n2,
                edited_command: None,
                prompt: None,
                notices: vec![],
            },
            raw_hash,
            joined,
        ))
    }

    // ------------------------------------------------------- change capsules
    //
    // See `capsule.rs`. The scripts run on the server with `sh`, as the command did (with sudo
    // or not); file contents never come here, only diffs, masked like any output.

    /// The addresses of the vault's hosts: the taint guard never counts them.
    fn trusted(&self) -> HashSet<String> {
        let addrs: Vec<String> = self.read(|d| d.hosts.iter().flat_map(|h| h.addrs()).map(|(a, _)| a).collect()).unwrap_or_default();
        taint::trusted(addrs.iter().map(String::as_str))
    }

    /// Runs one of `capsule.rs`'s scripts on `conn` and returns what it printed.
    async fn script(&self, conn: &Conn, h: &Host, script: &str, sudo: bool) -> Result<String> {
        let (cmd, stdin) = if sudo { (ssh::sudo_wrap(script), Some(self.sudo_password(h)?)) } else { (format!("sh -c {}", ssh::sh_quote(script)), None) };
        let out = ssh::exec(conn, &cmd, stdin, SCRIPT_TIMEOUT, 2 * 1024 * 1024).await.map_err(|e| Error::Invalid(format!("ssh error: {e}")))?;
        if out.timed_out {
            return Err(Error::Invalid("the capsule script timed out".into()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Before a command (or upload) that writes files or can cut access: copies those files on
    /// the server and, for the latter, arms the revert (commit confirmed). None if there is
    /// nothing to follow or the copy failed: the command still runs, and the audit says so.
    #[allow(clippy::too_many_arguments)]
    async fn capsule_open(
        &self,
        h: &Host,
        w: capsule::Writes,
        guard: Option<capsule::Lockout>,
        sudo: bool,
        pol: &Policy,
        s: &Settings,
        entry: &mut Entry,
    ) -> Option<Capsule> {
        let conn = self.connection(h).await.ok()?;
        let tag = hex::encode(vault::random::<8>());
        let (mut tracked, mut meta) = (Vec::new(), HashMap::new());
        if !w.paths.is_empty() {
            let out = self.script(&conn, h, &capsule::snapshot_script(&tag, &w.paths), sudo).await;
            let Some(snap) = out.ok().as_deref().and_then(capsule::parse_snapshot) else {
                entry.detail = join_detail(&entry.detail, "no undo: could not copy the files first");
                return None;
            };
            for (i, before, m) in snap {
                tracked.push(capsule::Tracked { index: i, path: w.paths[i].0.clone(), before, after: String::new() });
                meta.insert(i, m);
            }
        }
        let mut revert_when = None;
        if let Some(g) = guard.as_ref().filter(|_| s.confirm_revert_secs > 0) {
            // The revert must not fire while the command can still be running.
            let secs = s.confirm_revert_secs + pol.timeout_secs.max(1);
            let files: Vec<capsule::Tracked> = tracked.iter().filter(|t| t.before.undoable()).cloned().collect();
            if g.revertible() || !files.is_empty() {
                let armed_at = Instant::now();
                match self.script(&conn, h, &capsule::arm_script(&tag, &files, g, secs), sudo).await {
                    Ok(out) if out.contains("@@ARMED") => revert_when = Some(armed_at + Duration::from_secs(secs)),
                    _ => entry.detail = join_detail(&entry.detail, "commit confirmed could not be armed"),
                }
            }
        }
        if tracked.is_empty() && w.unknown.is_empty() && revert_when.is_none() {
            return None;
        }
        Some(Capsule { tag, tracked, meta, untracked: w.unknown, guard, revert_when })
    }

    /// After the command (whatever happened to it): confirms access over a new login (commit
    /// confirmed), diffs what was copied and keeps the change for the person. Returns what to
    /// tell the agent.
    #[allow(clippy::too_many_arguments)]
    async fn capsule_close(&self, h: &Host, mut c: Capsule, ctx: &AgentCtx, command: &str, sudo: bool, entry: &mut Entry) -> Vec<String> {
        let mut notices = Vec::new();
        let mut state = ChangeState::Open;
        if let Some(when) = c.revert_when {
            let why = c.guard.as_ref().map(|g| g.why.join(", ")).unwrap_or_default();
            if self.confirm_access(h, &c.tag, sudo).await {
                c.revert_when = None;
                notices.push(format!(
                    "Ethereon ran this as commit confirmed ({why}): it logged in to `{}` again over a new connection, so the change stays.",
                    h.name
                ));
                entry.detail = join_detail(&entry.detail, "commit confirmed: a new login worked");
            } else {
                state = ChangeState::Reverting;
                let secs = when.saturating_duration_since(Instant::now()).as_secs();
                notices.push(format!(
                    "Ethereon could not log in to `{}` again after this command ({why}), so the server will put it back on its own in about {secs} s. Tell the user.",
                    h.name
                ));
                entry.detail = join_detail(&entry.detail, "commit confirmed: a new login failed, the server reverts it");
                self.notifier.notify(&format!("Reverting on {}", h.name), &format!("A new login failed after: {}", command.chars().take(150).collect::<String>()), "approvals");
            }
        }
        let undoable: Vec<(usize, String, capsule::Before)> = c.tracked.iter().filter(|t| t.before.undoable()).map(|t| (t.index, t.path.clone(), t.before)).collect();
        let mut after: HashMap<usize, capsule::After> = HashMap::new();
        if !undoable.is_empty() {
            if let Ok(conn) = self.connection(h).await {
                if let Ok(out) = self.script(&conn, h, &capsule::diff_script(&c.tag, &undoable), sudo).await {
                    after = capsule::parse_diff(&out).into_iter().collect();
                }
            }
        }
        let masker = self.masker().ok();
        let mut budget = capsule::MAX_DIFF;
        let mut files = Vec::new();
        for t in c.tracked.iter_mut() {
            let (now, diff) = match (t.before, after.get(&t.index)) {
                (b, _) if !b.undoable() => ("not followed".to_string(), String::new()),
                (_, None) => ("unknown".to_string(), String::new()),
                (b, Some(a)) => {
                    t.after = a.state.clone();
                    let before_meta = c.meta.get(&t.index).cloned().unwrap_or_default();
                    let now = match (b, a.state.as_str()) {
                        (capsule::Before::Absent, "absent") => "unchanged",
                        (capsule::Before::Absent, _) => "created",
                        (_, "absent") => "deleted",
                        (_, "link") => "link",
                        (_, "other") => "other",
                        _ if !a.diff.is_empty() => "modified",
                        _ if a.meta != before_meta => "permissions",
                        _ => "unchanged",
                    };
                    let mut diff = masker.as_ref().map(|m| m.mask(&a.diff).0).unwrap_or_default();
                    if now == "permissions" {
                        diff = format!("# mode, owner, group: {before_meta} -> {}\n", a.meta);
                    }
                    if diff.len() > budget {
                        diff = format!("{}\n# (diff cut)\n", diff.chars().take(budget).collect::<String>());
                    }
                    budget = budget.saturating_sub(diff.len());
                    (now.to_string(), diff)
                }
            };
            let (added, removed) = capsule::counts(&diff);
            files.push(ChangedFile { path: t.path.clone(), before: t.before, now, diff, added, removed });
        }
        // Paths that were not there and still aren't (the guess `b/a` for `cp a b`) say nothing.
        files.retain(|f| !(f.before == capsule::Before::Absent && f.now == "unchanged"));
        let changed = files.iter().any(|f| f.now != "unchanged");
        if !changed && c.untracked.is_empty() && state == ChangeState::Open {
            // Nothing to undo: the copies go now.
            if let Ok(conn) = self.connection(h).await {
                let _ = self.script(&conn, h, &format!("rm -rf {}", ssh::sh_quote(&capsule::dir(&c.tag))), sudo).await;
            }
            return notices;
        }
        let n = files.iter().filter(|f| f.before.undoable() && f.now != "unchanged").count();
        if n > 0 {
            entry.detail = join_detail(&entry.detail, &format!("undo kept for {n} file{}", if n == 1 { "" } else { "s" }));
        }
        let change = Change {
            id: self.next_id(),
            host: h.name.clone(),
            command: command.chars().take(2000).collect(),
            device: ctx.device_name.clone(),
            sudo,
            ts: now(),
            undo_until: (chrono::Utc::now() + chrono::Duration::from_std(capsule::UNDO_FOR).unwrap_or_default()).to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            files,
            untracked: c.untracked,
            lockout: c.guard.as_ref().map(|g| g.why.clone()).unwrap_or_default(),
            state,
            revert_at: c.revert_when.map(|w| {
                let left = w.saturating_duration_since(Instant::now());
                (chrono::Utc::now() + chrono::Duration::from_std(left).unwrap_or_default()).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            }),
            tag: c.tag,
            tracked: c.tracked,
            guard: c.guard,
            until: Instant::now() + capsule::UNDO_FOR,
            revert_when: c.revert_when,
        };
        {
            let mut g = self.changes.lock().unwrap();
            g.insert(0, change);
            g.truncate(MAX_CHANGES);
        }
        self.emit_changes();
        notices
    }

    /// Commit confirmed: logs in again over a new connection, as the next person would, and
    /// cancels the armed revert. False if it can't log in (or the revert already ran).
    async fn confirm_access(&self, h: &Host, tag: &str, sudo: bool) -> bool {
        let Ok(hops) = self.hops(h) else { return false };
        let log = self.conn_log(&h.name);
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let Ok(conn) = ssh::connect(&hops, &log).await else { continue };
            return self.script(&conn, h, &capsule::disarm_script(tag), sudo).await.is_ok_and(|o| o.contains("@@DISARMED"));
        }
        false
    }

    /// The changes, newest first (an open one past `capsule::UNDO_FOR` expires here).
    pub fn changes(&self) -> Vec<Change> {
        let mut g = self.changes.lock().unwrap();
        let now = Instant::now();
        for c in g.iter_mut().filter(|c| c.state == ChangeState::Open && now >= c.until) {
            c.state = ChangeState::Expired;
        }
        g.clone()
    }

    fn emit_changes(&self) {
        self.notifier.event("changes", serde_json::to_value(self.changes()).unwrap());
    }

    fn set_change_state(&self, id: u64, state: ChangeState) {
        if let Some(c) = self.changes.lock().unwrap().iter_mut().find(|c| c.id == id) {
            c.state = state;
            if state != ChangeState::Reverting {
                c.revert_at = None;
                c.revert_when = None;
            }
        }
        self.emit_changes();
    }

    /// The person's undo: puts the files back as they were (and, after a commit confirmed, the
    /// firewall rules and services too). Unless `force`, nothing is done if a file changed again
    /// since; the result says which. Only for the interface.
    pub async fn undo_change(&self, id: u64, force: bool) -> Result<UndoResult> {
        self.touch_ui();
        let c = self.changes().into_iter().find(|c| c.id == id).ok_or(Error::NotFound("that change is no longer listed".into()))?;
        if c.state != ChangeState::Open {
            return Err(Error::Invalid("this change can no longer be undone".into()));
        }
        let h = self.read(|d| d.hosts.iter().find(|x| x.name == c.host).cloned())?.ok_or(Error::NotFound(format!("host `{}`", c.host)))?;
        let files: Vec<capsule::Tracked> = c.tracked.iter().filter(|t| t.before.undoable()).cloned().collect();
        let conn = self.connection(&h).await?;
        let out = self.script(&conn, &h, &capsule::undo_script(&c.tag, &files, c.guard.as_ref(), force), c.sudo).await?;
        if out.contains("@@GONE") {
            self.set_change_state(id, ChangeState::Expired);
            return Err(Error::Invalid("the copies on the server are gone (cleaned up, or the server restarted)".into()));
        }
        let paths = |prefix: &str| -> Vec<String> {
            out.lines()
                .filter_map(|l| l.strip_prefix(prefix)?.trim().parse::<usize>().ok())
                .filter_map(|i| c.tracked.iter().find(|t| t.index == i).map(|t| t.path.clone()))
                .collect()
        };
        let res = UndoResult { done: out.contains("@@DONE"), changed_since: paths("@@CHANGED "), failed: paths("@@X ") };
        if res.done {
            self.set_change_state(id, ChangeState::Undone);
            let detail = if res.failed.is_empty() { String::new() } else { format!("could not put back: {}", res.failed.join(", ")) };
            self.log(Entry {
                device: "ui".into(),
                host: c.host.clone(),
                command: format!("undo: {}", c.command),
                sudo: c.sudo,
                reason: format!("undo the change made by {}", c.device),
                decision: "allowed".into(),
                approved_by: if force { "ui (forced)".into() } else { "ui".into() },
                detail,
                ..Default::default()
            });
        }
        Ok(res)
    }

    /// Commit confirmed that could not log in: once the server should have put it back, log
    /// in again and look. Until that works the change stays `Reverting`.
    async fn check_reverts(&self) {
        let now = Instant::now();
        let due: Vec<Change> = self
            .changes
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.state == ChangeState::Reverting && c.revert_when.is_some_and(|t| now >= t + Duration::from_secs(5)))
            .cloned()
            .collect();
        for c in due {
            let Ok(Some(h)) = self.read(|d| d.hosts.iter().find(|x| x.name == c.host).cloned()) else { continue };
            let Ok(hops) = self.hops(&h) else { continue };
            let Ok(conn) = ssh::connect(&hops, &self.conn_log(&h.name)).await else {
                if now >= c.until {
                    self.set_change_state(c.id, ChangeState::Expired);
                }
                continue;
            };
            let out = self.script(&conn, &h, &capsule::status_script(&c.tag), c.sudo).await.unwrap_or_default();
            if out.contains("@@ARMED") {
                continue;
            }
            let reverted = out.contains("@@REVERTED");
            self.set_change_state(c.id, if reverted { ChangeState::Reverted } else { ChangeState::Expired });
            if reverted {
                self.notifier.notify(&format!("Put back on {}", c.host), &format!("The server undid: {}", c.command.chars().take(150).collect::<String>()), "approvals");
                self.log(Entry {
                    device: "ui".into(),
                    host: c.host.clone(),
                    command: format!("revert: {}", c.command),
                    sudo: c.sudo,
                    reason: "commit confirmed: a new login failed after the command".into(),
                    decision: "allowed".into(),
                    approved_by: "commit confirmed".into(),
                    ..Default::default()
                });
            }
        }
    }

    // ------------------------------------------------------- archivos (SFTP)

    /// Baja un archivo de texto y lo devuelve enmascarado. Mismas reglas que `run`: modo del
    /// host, reglas `path:`, aprobacion, frecuencia y auditoria (con tamano y hash).
    pub async fn agent_download(&self, ctx: &AgentCtx, host: &str, path: &str, reason: &str) -> Result<DownloadResult> {
        self.running.fetch_add(1, Ordering::Relaxed);
        let _guard = RunGuard(&self.running);
        let mut entry = self.file_entry(ctx, host, format!("download {path}"), reason, "download");
        let res = self.agent_download_inner(ctx, host, path, reason, &mut entry).await;
        self.finish_file(entry, res)
    }

    /// Sube `content` (texto del pedido) o el archivo `local_path` de esta PC a `path`.
    #[allow(clippy::too_many_arguments)]
    pub async fn agent_upload(
        &self,
        ctx: &AgentCtx,
        host: &str,
        path: &str,
        content: Option<&str>,
        local_path: Option<&str>,
        overwrite: bool,
        reason: &str,
    ) -> Result<UploadResult> {
        self.running.fetch_add(1, Ordering::Relaxed);
        let _guard = RunGuard(&self.running);
        let mut entry = self.file_entry(ctx, host, format!("upload {path}"), reason, "upload");
        let res = self.agent_upload_inner(ctx, host, path, content, local_path, overwrite, reason, &mut entry).await;
        self.finish_file(entry, res)
    }

    fn file_entry(&self, ctx: &AgentCtx, host: &str, command: String, reason: &str, tool: &str) -> Entry {
        Entry {
            device: ctx.device_name.clone(),
            client: ctx.client.clone(),
            host: host.into(),
            command,
            reason: reason.into(),
            tool: tool.into(),
            ..Default::default()
        }
    }

    /// Anota el pedido (salio bien o no) y devuelve el resultado.
    fn finish_file<T>(&self, mut entry: Entry, res: Result<T>) -> Result<T> {
        if let Err(e) = &res {
            if entry.decision.is_empty() || entry.decision == "allowed" || entry.decision == "approved" {
                entry.decision = if matches!(e, Error::Locked) { "locked".into() } else { "error".into() };
            }
            entry.detail = [entry.detail.as_str(), &e.to_string()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("; ");
        }
        self.log(entry);
        res
    }

    /// Lo comun a bajar y subir: el host, sus reglas y si el agente puede pasar archivos ahi.
    fn file_prelude(&self, ctx: &AgentCtx, host: &str, dir: Direction, entry: &mut Entry) -> Result<(Host, Policy, Vec<String>, Settings)> {
        self.check_agent()?;
        if !self.device_allows(ctx, host) {
            return Err(denied(entry, format!("this device has no access to `{host}`")));
        }
        let (h, pol, deny, settings) = self.read(|d| {
            let h = d.hosts.iter().find(|x| x.name == host).cloned();
            let pol = h.as_ref().map(|h| Self::effective_policy(d, h));
            (h, pol, d.denylist.clone(), d.settings.clone())
        })?;
        let (Some(h), Some(pol)) = (h, pol) else {
            return Err(Error::NotFound(format!("host `{host}` (use list_hosts)")));
        };
        if h.is_serial() {
            return Err(denied(entry, format!("`{host}` is a serial console: file transfer needs an SSH host")));
        }
        if pol.mode == Mode::Off {
            return Err(denied(entry, "rejected: the agent has no access to this host".into()));
        }
        if !pol.files {
            return Err(denied(
                entry,
                format!("file transfer is not enabled for `{host}`; the user can turn it on in the host's agent rules in Ethereon"),
            ));
        }
        if dir == Direction::Upload && pol.mode == Mode::Inspect {
            return Err(denied(entry, format!("rejected: `{host}` is in inspect mode, so you can download but not upload")));
        }
        if !self.rate_ok(&format!("{}/{}", ctx.device_id, host), pol.max_per_minute) {
            return Err(denied(entry, format!("rate limit: more than {} requests per minute on `{host}`", pol.max_per_minute)));
        }
        Ok((h, pol, deny, settings))
    }

    /// Una sesion SFTP con el host para el agente. Si la conexion guardada se cayo, una vez
    /// mas con una nueva. Los errores no dicen la direccion ni el usuario: el detalle va al
    /// registro de conexion, que solo ve la persona.
    async fn agent_sftp(&self, h: &Host) -> Result<files::Sftp> {
        let mut attempt = 0;
        loop {
            let conn = self.connection(h).await.map_err(|e| self.agent_conn_err(h, e))?;
            match files::Sftp::open(conn).await {
                Ok(s) => return Ok(s),
                Err(_) if attempt == 0 => {
                    self.pool.lock().await.remove(&h.name);
                    attempt += 1;
                }
                Err(e) => {
                    self.conn_log(&h.name)(format!("SFTP failed: {e}"));
                    return Err(Error::Invalid(format!("could not open SFTP on `{}`: the server may not have the SFTP subsystem enabled", h.name)));
                }
            }
        }
    }

    /// Un error al conectar, dicho sin direcciones ni usuarios (los de `SshError` los traen).
    fn agent_conn_err(&self, h: &Host, e: Error) -> Error {
        let host = &h.name;
        let msg = match e {
            Error::Locked => return Error::Locked,
            Error::Ssh(SshError::HostKeyUnknown { .. }) => format!("the host key of `{host}` is not confirmed yet: ask the user to confirm it in Ethereon"),
            Error::Ssh(SshError::HostKeyChanged { .. }) => format!("the host key of `{host}` CHANGED and the connection was blocked: tell the user"),
            Error::Ssh(SshError::Auth { .. }) => format!("could not log in to `{host}` (details in the connection log in Ethereon)"),
            Error::Ssh(SshError::Connect { .. }) => format!("could not connect to `{host}` (details in the connection log in Ethereon)"),
            other => {
                self.conn_log(host)(other.to_string());
                format!("`{host}` is not set up correctly in Ethereon (details in the connection log)")
            }
        };
        Error::Invalid(msg)
    }

    /// Espera a la persona para un pedido de archivo.
    #[allow(clippy::too_many_arguments)]
    async fn approve_file(
        &self,
        ctx: &AgentCtx,
        h: &Host,
        req: FileRequest,
        reason: &str,
        warnings: Vec<String>,
        settings: &Settings,
        entry: &mut Entry,
        taint: Vec<TaintHit>,
        diff: Option<String>,
    ) -> Result<()> {
        let mut view = ApprovalView::new(self.next_id(), h, format!("{} {}", req.direction.as_str(), req.path), false, reason, &ctx.device_name, warnings);
        view.inspect = req.direction == Direction::Download;
        view.file = Some(req);
        view.taint = taint;
        view.diff = diff;
        let (decision, msg) = match self.wait_approval(view, settings).await {
            Some(Decision::Approve) => {
                entry.decision = "approved".into();
                entry.approved_by = "ui".into();
                return Ok(());
            }
            Some(Decision::ApproveInspect { minutes }) => {
                entry.decision = "approved".into();
                entry.approved_by = format!("ui ({minutes} min inspect window)");
                return Ok(());
            }
            Some(Decision::ApproveEdited { .. }) => ("rejected", "a file request cannot be edited, so it was not approved".to_string()),
            Some(Decision::Reject { note }) => {
                let note = note.filter(|n| !n.trim().is_empty()).map(|n| format!(": {n}")).unwrap_or_default();
                ("rejected", format!("a person rejected this transfer{note}"))
            }
            None => ("timeout", "nobody approved the transfer in time".to_string()),
        };
        entry.decision = decision.into();
        Err(Error::Invalid(msg))
    }

    async fn agent_download_inner(&self, ctx: &AgentCtx, host: &str, path: &str, reason: &str, entry: &mut Entry) -> Result<DownloadResult> {
        let (h, pol, deny, settings) = self.file_prelude(ctx, host, Direction::Download, entry)?;
        let max = pol.max_file_kb.max(1) * 1024;
        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(pol.timeout_secs.max(1));

        let sftp = self.agent_sftp(&h).await?;
        let s = sftp.session();
        let home = timed(deadline, transfer::home(s)).await?;
        let abs = transfer::remote_abs(path, &home).map_err(|e| denied(entry, e))?;
        if let Some(why) = transfer::remote_blocked(&transfer::rule_forms(&abs, &home), &pol, &deny) {
            return Err(denied(entry, format!("rejected: {why}")));
        }
        let plan = timed(deadline, transfer::plan_download(s, &abs)).await?;
        if plan.real != abs {
            if let Some(why) = transfer::remote_blocked(&transfer::rule_forms(&plan.real, &home), &pol, &deny) {
                return Err(denied(entry, format!("rejected: the path leads through a link to a forbidden place ({why})")));
            }
            entry.detail = "followed a link".into();
        }
        if plan.size > max as u64 {
            return Err(denied(entry, too_big(plan.size, &pol, host)));
        }
        // Se lee antes de pedir aprobacion: la persona aprueba estos bytes, y si cambian
        // mientras espera, no importa.
        let data = timed(deadline, transfer::read_capped(s, &plan.real, max)).await?;
        drop(sftp);
        if data.len() > max {
            return Err(denied(entry, too_big(data.len() as u64, &pol, host)));
        }
        entry.bytes = Some(data.len() as u64);
        entry.output_sha256 = audit::sha256_hex(&data);
        let Some(text) = transfer::as_text(&data) else {
            return Err(denied(
                entry,
                "rejected: binary file. Ethereon only passes text, because it cannot hide secrets inside a binary; ask the user to download it from the SFTP tab".into(),
            ));
        };
        let (content, masked) = self.masker()?.mask(text);

        if pol.mode == Mode::Approval && self.inspect_window_open(&h.name) {
            entry.decision = "allowed".into();
            entry.approved_by = "inspect window".into();
        } else if pol.mode == Mode::Approval {
            let req = FileRequest { direction: Direction::Download, path: path.into(), size: data.len() as u64, local: None, replaces: false };
            self.approve_file(ctx, &h, req, reason, vec![], &settings, entry, vec![], None).await?;
        } else {
            entry.decision = "allowed".into();
        }
        entry.masked = masked;
        entry.duration_ms = Some(started.elapsed().as_millis() as u64);
        if settings.audit_output {
            entry.output = Some(content.clone());
        }
        let mut notices = Vec::new();
        if settings.taint_guard {
            if let Some(phrase) = self.taint.observe(&ctx.device_id, &h.name, &format!("download {path}"), &content, &self.trusted()) {
                notices.push(taint::injection_notice(&phrase));
            }
        }
        Ok(DownloadResult { path: path.into(), content, masked, duration_ms: started.elapsed().as_millis() as u64, notices })
    }

    #[allow(clippy::too_many_arguments)]
    async fn agent_upload_inner(
        &self,
        ctx: &AgentCtx,
        host: &str,
        path: &str,
        content: Option<&str>,
        local_path: Option<&str>,
        overwrite: bool,
        reason: &str,
        entry: &mut Entry,
    ) -> Result<UploadResult> {
        let (h, pol, deny, settings) = self.file_prelude(ctx, host, Direction::Upload, entry)?;
        let max = pol.max_file_kb.max(1) * 1024;
        let started = Instant::now();

        // De donde sale: el texto del pedido o un archivo de esta PC que se puede mostrar.
        let (data, local) = match (content, local_path.map(str::trim).filter(|p| !p.is_empty())) {
            (Some(_), Some(_)) => return Err(Error::Invalid("give either `content` or `local_path`, not both".into())),
            (None, None) => return Err(Error::Invalid("give the file's text in `content`, or a file on this PC in `local_path`".into())),
            (Some(c), None) => (c.as_bytes().to_vec(), None),
            (None, Some(lp)) => {
                let guard = transfer::LocalGuard::new(&self.dir, &files::home_local(), &deny);
                let real = guard.check(lp).map_err(|e| denied(entry, format!("rejected: {e}")))?;
                let len = std::fs::metadata(&real).map(|m| m.len()).unwrap_or(0);
                if len > max as u64 {
                    return Err(denied(entry, too_big(len, &pol, host)));
                }
                let (_, data) = guard.read(lp, max).map_err(|e| denied(entry, format!("rejected: {e}")))?;
                (data, Some(lp.to_string()))
            }
        };
        if let Some(l) = &local {
            entry.detail = format!("from {l}");
        }
        entry.bytes = Some(data.len() as u64);
        entry.output_sha256 = audit::sha256_hex(&data);
        if data.len() > max {
            return Err(denied(entry, too_big(data.len() as u64, &pol, host)));
        }
        let scan = transfer::scan_upload(&data, &*self.masker()?);
        if let Some(why) = scan.hard {
            return Err(denied(entry, format!("rejected: {why}. It is not uploaded in any mode; the user can do it from the SFTP tab in Ethereon")));
        }
        // Taint guard: a script or an authorized_keys that carries an address or key from an
        // output waits for a person, in Guarded mode too.
        let text = transfer::as_text(&data);
        let hits = match text {
            Some(t) if settings.taint_guard => self.taint.check(&ctx.device_id, t, &self.trusted()),
            _ => vec![],
        };
        if let Some(t) = text {
            self.taint.remember_own(&ctx.device_id, t);
        }
        if !hits.is_empty() {
            entry.detail = join_detail(&entry.detail, &taint_note(&hits));
        }
        let escalate = !hits.is_empty() && pol.mode != Mode::Free;

        let timeout = Duration::from_secs(pol.timeout_secs.max(1));
        let sftp = self.agent_sftp(&h).await?;
        let (home, abs, plan) = timed(tokio::time::Instant::now() + timeout, transfer::locate_upload(sftp.session(), path)).await?;
        if let Some(why) = transfer::remote_blocked(&transfer::rule_forms(&abs, &home), &pol, &deny) {
            return Err(denied(entry, format!("rejected: {why}")));
        }
        let plan = plan?;
        if plan.real != abs {
            if let Some(why) = transfer::remote_blocked(&transfer::rule_forms(&plan.real, &home), &pol, &deny) {
                return Err(denied(entry, format!("rejected: the folder leads through a link to a forbidden place ({why})")));
            }
        }
        if plan.exists && !overwrite {
            return Err(denied(entry, format!("`{path}` already exists on `{host}`: pass overwrite: true to replace it")));
        }

        let sftp = match pol.mode {
            _ if pol.mode == Mode::Approval || escalate => {
                // What changes in a text file it replaces, for the card (masked).
                let mut diff = None;
                if let (true, Some(new)) = (plan.exists, text) {
                    let old = timed(tokio::time::Instant::now() + timeout, transfer::read_capped(sftp.session(), &plan.real, max)).await.ok();
                    if let Some(old) = old.as_deref().and_then(transfer::as_text) {
                        let d = self.masker()?.mask(&capsule::unified(old, new, path)).0;
                        diff = Some(d.chars().take(capsule::MAX_DIFF).collect());
                    }
                }
                drop(sftp); // no tener un canal abierto mientras la persona decide
                let req = FileRequest { direction: Direction::Upload, path: path.into(), size: data.len() as u64, local: local.clone(), replaces: plan.exists };
                self.approve_file(ctx, &h, req, reason, scan.warnings.clone(), &settings, entry, hits.clone(), diff).await?;
                self.taint.clear(&ctx.device_id, &hits);
                // Lo que se aprobo tiene que seguir siendo lo mismo en el servidor.
                let sftp = self.agent_sftp(&h).await?;
                let (_, _, again) = timed(tokio::time::Instant::now() + timeout, transfer::locate_upload(sftp.session(), path)).await?;
                if again.ok().is_none_or(|p| p != plan) {
                    return Err(Error::Invalid("the target changed on the host while waiting for approval; nothing was written".into()));
                }
                sftp
            }
            Mode::Guarded if scan.masked_marker && plan.exists => {
                return Err(denied(
                    entry,
                    "rejected: the text has ***, which is how Ethereon hides secrets in downloads. Replacing the existing file would put *** where its real secrets are; ask the user".into(),
                ));
            }
            _ => {
                entry.decision = "allowed".into();
                sftp
            }
        };
        // Change capsule: the file is copied on the server first (as the login user, like the
        // upload), so the person can undo it.
        let w = capsule::Writes { paths: vec![(plan.real.clone(), false)], unknown: vec![] };
        let cap = self.capsule_open(&h, w, None, false, &pol, &settings, entry).await;
        let written = timed(tokio::time::Instant::now() + timeout, transfer::write_replace(sftp.session(), &plan, &data)).await;
        drop(sftp);
        if let Some(c) = cap {
            self.capsule_close(&h, c, ctx, &format!("upload {path}"), false, entry).await;
        }
        written?;
        if plan.exists {
            entry.detail = [entry.detail.as_str(), "replaced the existing file"].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("; ");
        }
        if !scan.warnings.is_empty() {
            entry.detail = [entry.detail.clone(), scan.warnings.join("; ")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("; ");
        }
        entry.duration_ms = Some(started.elapsed().as_millis() as u64);
        Ok(UploadResult { path: path.into(), size: data.len() as u64, replaced: plan.exists, duration_ms: started.elapsed().as_millis() as u64 })
    }

    /// Que sistema corre el host, para su icono en la interfaz. Se pregunta una sola vez, con
    /// la conexion que ya abrio la terminal, y queda en el vault. El agente no lo ve.
    pub async fn detect_os(&self, name: &str, conn: &Conn) -> Result<()> {
        let rev = self.read(|d| d.hosts.iter().find(|h| h.name == name).map(|h| h.os_rev))?;
        if rev.is_none_or(|r| r >= ssh::OS_PROBE_REV) {
            return Ok(());
        }
        let r = ssh::exec(conn, ssh::OS_PROBE, None, Duration::from_secs(5), 16 * 1024)
            .await
            .map_err(|e| Error::Invalid(format!("ssh error: {e}")))?;
        self.log(Entry {
            device: "ui".into(),
            host: name.into(),
            command: ssh::OS_PROBE.into(),
            reason: "detect the OS for its icon".into(),
            decision: "allowed".into(),
            exit_code: r.exit_code,
            ..Default::default()
        });
        let os = ssh::parse_os(&String::from_utf8_lossy(&r.stdout));
        self.write(|d| {
            if let Some(h) = d.hosts.iter_mut().find(|h| h.name == name) {
                h.os = os.or(h.os.take());
                h.os_rev = ssh::OS_PROBE_REV;
            }
            Ok(())
        })
    }

    pub fn masker(&self) -> Result<Arc<Masker>> {
        self.open.lock().unwrap().as_ref().map(|o| o.masker.clone()).ok_or(Error::Locked)
    }

    // --------------------------------------------------------------- auditoria

    pub fn audit(&self) -> &Audit {
        &self.audit
    }

    pub fn audit_log(&self, e: Entry) {
        self.log(e)
    }

    pub fn audit_verify(&self) -> Result<std::result::Result<usize, String>> {
        let key = self.read(|d| hex::decode(&d.audit_key).unwrap_or_default())?;
        Ok(self.audit.verify(&key))
    }

    // ----------------------------------------------------------- learned rules

    /// The audit lines `learn.rs` may read: signed, with their chain intact.
    fn verified_audit(&self) -> Result<Vec<Entry>> {
        let key = self.read(|d| hex::decode(&d.audit_key).unwrap_or_default())?;
        Ok(if key.is_empty() { vec![] } else { self.audit.verified(&key) })
    }

    /// Rules proposed from what people approved and refused (see `learn.rs`). Only for the
    /// interface.
    pub fn learn_suggestions(&self) -> Result<Vec<learn::Suggestion>> {
        let entries = self.verified_audit()?;
        self.read(|d| learn::suggest(d, &entries))
    }

    /// What `policy` would have done to the agent's past requests on `target`.
    pub fn backtest(&self, target: &learn::Target, policy: &Policy) -> Result<learn::Backtest> {
        let entries = self.verified_audit()?;
        self.read(|d| learn::backtest(d, &entries, target, policy))
    }

    /// Adds rules to a host or group (a suggestion the person accepted).
    pub fn apply_rules(&self, target: &learn::Target, kind: learn::Kind, rules: &[String]) -> Result<()> {
        self.write(|d| learn::apply(d, target, kind, rules))
    }

    // ----------------------------------------------------------- mantenimiento

    /// Cada 15 s: autobloqueo y cierre de conexiones sin uso. Lo lanza quien aloja el broker.
    pub async fn maintenance_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        loop {
            tick.tick().await;
            let Ok(s) = self.settings() else { continue };
            if s.autolock_minutes > 0 && self.last_ui.lock().unwrap().elapsed() > Duration::from_secs(s.autolock_minutes * 60) {
                // Si hay algo esperando aprobacion, alguien esta por mirar: se espera.
                if self.approvals.lock().unwrap().is_empty() {
                    self.lock().await;
                    continue;
                }
            }
            self.check_reverts().await;
            let idle = Duration::from_secs(s.keep_alive_minutes.max(1) * 60);
            self.pool.lock().await.retain(|_, c| !c.is_closed() && c.last_used.lock().unwrap().elapsed() < idle);
            // Un puerto serie con una terminal abierta no esta sin uso.
            self.close_serial(|c| c.is_closed() || (!c.in_use() && c.last_used.lock().unwrap().elapsed() >= idle));
        }
    }
}

// ------------------------------------------------------------------ diagnostico de red
//
// Solo para la interfaz (test de conexion, traceroute y mapa de red). Devuelve IPs y nombres
// DNS: nada de esto llega al agente.

/// El resultado del test de conexion de un host, sin el login (eso lo prueba `test_host`).
#[derive(Clone, Debug, Serialize)]
pub struct Diagnosis {
    /// La direccion que se probo (la del primer salto si el host va por bastion).
    pub address: String,
    pub port: u16,
    /// La IPv4 a la que resolvio, si resolvio.
    pub ip: Option<String>,
    pub resolve_ms: Option<f64>,
    pub ping: diag::PingStats,
    pub tcp: diag::TcpProbe,
    /// Si el host va por bastiones, sus nombres: lo de arriba es el primero.
    pub via: Vec<String>,
}

/// El camino hasta un host.
#[derive(Clone, Debug, Serialize)]
pub struct Trace {
    pub host: String,
    pub address: String,
    pub ip: Option<String>,
    pub hops: Vec<diag::TraceHop>,
    /// Si el ultimo salto es el destino.
    pub reached: bool,
    /// Los bastiones que hay despues de lo que se ve con ICMP (SSH adentro de SSH).
    pub via: Vec<String>,
    pub error: Option<String>,
}

const TRACE_MAX_HOPS: u8 = 30;
const TRACE_PROBES: u8 = 3;
const TRACE_TIMEOUT: Duration = Duration::from_millis(1500);
/// Cuantos traceroutes corren a la vez en el mapa de red.
const TRACE_PARALLEL: usize = 6;

impl Broker {
    /// Abre el explorador de archivos de un host con su protocolo (SFTP, SCP o FTP/FTPS).
    /// Solo para la persona; el agente pasa archivos por `agent_download` / `agent_upload`.
    pub async fn open_remote(&self, name: &str) -> Result<remote::Remote> {
        self.touch_ui();
        let (h, user, pass) = self.read(|d| {
            let h = d.hosts.iter().find(|x| x.name == name).cloned().ok_or(Error::NotFound(name.into()))?;
            let pass = d.credentials.iter().find(|c| c.id == h.credential).map(|c| Zeroizing::new(c.secret.clone()));
            Ok::<_, Error>((h.clone(), d.user_of(&h), pass))
        })??;
        if h.is_serial() {
            return Err(Error::Invalid(format!("`{name}` is a serial console: it has no files to browse")));
        }
        match h.file_proto {
            FileProto::Sftp => Ok(remote::Remote::Sftp(files::Sftp::open(self.connection(&h).await?).await?)),
            FileProto::Scp => Ok(remote::Remote::Scp(remote::Scp::new(self.connection(&h).await?))),
            FileProto::Ftp | FileProto::Ftps => {
                if !h.jump.is_empty() {
                    return Err(Error::Invalid("FTP can't go through jump hosts: use SFTP or SCP for this host".into()));
                }
                let p = remote::FtpParams {
                    host: h.hostname.clone(),
                    port: h.file_port.unwrap_or(21),
                    user: if user.is_empty() { "anonymous".into() } else { user },
                    password: pass.unwrap_or_default(),
                    tls: h.file_proto == FileProto::Ftps,
                };
                Ok(remote::Remote::Ftp(remote::Ftp::open(p).await?))
            }
        }
    }

    /// A que direccion se llega primero desde esta PC: la del host, o la del primer bastion.
    fn first_hop(&self, name: &str) -> Result<(Host, String, u16, Vec<String>)> {
        self.read(|d| {
            let h = d.hosts.iter().find(|x| x.name == name).cloned().ok_or(Error::NotFound(name.into()))?;
            if h.is_serial() {
                return Err(Error::Invalid(format!("`{name}` is a serial console: there is no network to test")));
            }
            let first = match h.jump.first() {
                Some(j) => d.hosts.iter().find(|x| &x.name == j).cloned().ok_or(Error::NotFound(format!("jump host `{j}`")))?,
                None => h.clone(),
            };
            Ok((h.clone(), first.hostname.clone(), first.port, h.jump.clone()))
        })?
    }

    /// Ping, conexion TCP y banner del servidor. `count` pings.
    pub async fn diagnose(&self, name: &str, count: u32) -> Result<Diagnosis> {
        self.touch_ui();
        let (_, address, port, via) = self.first_hop(name)?;
        let started = Instant::now();
        let ip = diag::resolve_v4(&address, port).await;
        let resolve_ms = ip.is_ok().then(|| (started.elapsed().as_secs_f64() * 100_000.0).round() / 100.0);
        let tcp = diag::tcp_probe(&address, port, Duration::from_secs(5));
        let (ping, tcp) = match &ip {
            Ok(ip) => tokio::join!(diag::ping(*ip, count.clamp(1, 20), Duration::from_secs(2), Duration::from_millis(250)), tcp),
            Err(e) => (diag::PingStats { sent: 0, error: Some(e.to_string()), ..Default::default() }, tcp.await),
        };
        Ok(Diagnosis { address, port, ip: ip.ok().map(|i| i.to_string()), resolve_ms, ping, tcp, via })
    }

    /// Las IPv4 de los hosts del vault (por la direccion principal y las alternativas), para
    /// poner nombres en el traceroute.
    async fn known_ips(&self) -> Result<HashMap<String, String>> {
        let hosts = self.read(|d| d.hosts.iter().filter(|h| !h.is_serial()).map(|h| (h.name.clone(), h.addrs())).collect::<Vec<_>>())?;
        let mut out = HashMap::new();
        let lookups = hosts.into_iter().flat_map(|(name, addrs)| addrs.into_iter().map(move |(a, p)| (name.clone(), a, p)));
        let res = futures_util::future::join_all(lookups.map(|(name, a, p)| async move { (name, diag::resolve_v4(&a, p).await) })).await;
        for (name, ip) in res {
            if let Ok(ip) = ip {
                out.entry(ip.to_string()).or_insert(name);
            }
        }
        Ok(out)
    }

    /// Traceroute desde esta PC hasta un host (o su primer bastion), con los nombres del vault
    /// y los DNS inversos en cada salto.
    pub async fn trace(&self, name: &str) -> Result<Trace> {
        self.touch_ui();
        let names = self.known_ips().await?;
        self.trace_with(name, &names).await
    }

    async fn trace_with(&self, name: &str, names: &HashMap<String, String>) -> Result<Trace> {
        let (h, address, port, via) = self.first_hop(name)?;
        let mut t = Trace { host: h.name.clone(), address: address.clone(), ip: None, hops: vec![], reached: false, via, error: None };
        let ip = match diag::resolve_v4(&address, port).await {
            Ok(ip) => ip,
            Err(e) => {
                t.error = Some(e.to_string());
                return Ok(t);
            }
        };
        t.ip = Some(ip.to_string());
        match diag::traceroute(ip, TRACE_MAX_HOPS, TRACE_PROBES, TRACE_TIMEOUT).await {
            Ok(hops) => t.hops = hops,
            Err(e) => {
                t.error = Some(e.to_string());
                return Ok(t);
            }
        }
        let dns = futures_util::future::join_all(t.hops.iter().map(|hp| async move {
            match hp.ip.as_deref().and_then(|s| s.parse().ok()) {
                Some(ip) => diag::reverse_dns(ip).await,
                None => None,
            }
        }))
        .await;
        for (hp, dns) in t.hops.iter_mut().zip(dns) {
            hp.dns = dns;
            hp.host = hp.ip.as_ref().and_then(|ip| names.get(ip).cloned());
        }
        t.reached = t.hops.last().is_some_and(|h| h.last);
        Ok(t)
    }

    /// Traceroute a todos los hosts de red, de a `TRACE_PARALLEL`. Los que fallan vienen con
    /// `error`. Con un host por camino la interfaz arma el arbol (las ramas comunes se juntan).
    pub async fn trace_all(&self) -> Result<Vec<Trace>> {
        self.touch_ui();
        let names = self.known_ips().await?;
        let hosts: Vec<String> = self.read(|d| d.hosts.iter().filter(|h| !h.is_serial()).map(|h| h.name.clone()).collect())?;
        let sem = Arc::new(tokio::sync::Semaphore::new(TRACE_PARALLEL));
        let res = futures_util::future::join_all(hosts.iter().map(|n| {
            let sem = sem.clone();
            let names = &names;
            async move {
                let _p = sem.acquire().await;
                self.trace_with(n, names).await
            }
        }))
        .await;
        Ok(res.into_iter().filter_map(|r| r.ok()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::fake::FakeLink;

    struct Quiet;
    impl Notifier for Quiet {
        fn event(&self, _: &str, _: serde_json::Value) {}
        fn notify(&self, _: &str, _: &str, _: &str) {}
    }

    /// Un switch por consola serial, con login y `enable`: el agente corre un comando de solo
    /// lectura, recibe la salida con los secretos tapados y el prompt; lo que configura se
    /// rechaza; y ni el puerto ni las credenciales salen por `list_hosts` ni por los errores.
    #[tokio::test]
    async fn serial_host_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
        b.create("tester-pass-123").unwrap();
        b.write(|d| {
            let cred = |id: &str, secret: &str| Credential {
                id: id.into(),
                kind: CredentialKind::Password,
                username: String::new(),
                secret: secret.into(),
                passphrase: String::new(),
                certificate: String::new(),
                note: String::new(),
            };
            d.credentials.push(cred("sw-pw", "s3cret-pass"));
            d.credentials.push(cred("sw-en", "en4ble-pass"));
            d.hosts.push(Host {
                name: "sw1".into(),
                transport: Transport::Serial,
                serial: SerialConfig { port: "COM99".into(), enable_credential: Some("sw-en".into()), ..Default::default() },
                user: "admin".into(),
                credential: "sw-pw".into(),
                description: "access switch".into(),
                policy: Some(Policy { mode: Mode::Inspect, ..Default::default() }),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let link = FakeLink::new(&[
            ("\r", "\r\nUser Access Verification\r\n\r\nUsername: "),
            ("admin\r", "admin\r\nPassword: "),
            ("s3cret-pass\r", "\r\nsw1>"),
            ("enable\r", "enable\r\nPassword: "),
            ("en4ble-pass\r", "\r\nsw1#"),
            ("show run\r", "show run\r\nenable secret en4ble-pass\r\nsnmp-server community s3cret-pass RO\r\n --More-- "),
            (" ", "\r        \rend\r\nsw1#"),
        ]);
        b.add_serial_connection("sw1", serial::Conn::new(Box::new(link.clone())).unwrap());
        let (_, token) = b.create_device("pc", None, vec![]).unwrap();
        let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();

        let hosts = b.agent_list_hosts(&ctx).unwrap();
        let json = serde_json::to_string(&hosts).unwrap();
        assert!(json.contains("\"transport\":\"serial\""));
        assert!(!json.contains("COM99") && !json.contains("admin") && !json.contains("sw-pw"), "{json}");

        let r = b.agent_run(&ctx, "sw1", "show run", false, "check config").await.unwrap();
        assert_eq!(r.stdout, "enable secret ***\nsnmp-server community *** RO\nend");
        assert_eq!(r.prompt.as_deref(), Some("sw1#"));
        assert_eq!(r.exit_code, None);
        assert!(!r.timed_out);
        assert_eq!(r.masked, 2);
        assert!(!link.written().contains("configure"));

        // Inspect: lo que configura se rechaza antes de tocar el puerto.
        let e = b.agent_run(&ctx, "sw1", "configure terminal", false, "x").await.unwrap_err().to_string();
        assert!(e.contains("only looks"), "{e}");
        // Sudo no existe en una consola.
        let e = b.agent_run(&ctx, "sw1", "show version", true, "x").await.unwrap_err().to_string();
        assert!(e.contains("serial console"), "{e}");
        assert!(!link.written().contains("show version"));

        // La auditoria tiene el comando, el host y el hash de la salida sin enmascarar.
        let entries = b.audit().search("show run", 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].decision, "allowed");
        assert_eq!(entries[0].output_sha256, audit::sha256_hex(b"enable secret en4ble-pass\nsnmp-server community s3cret-pass RO\nend"));

        // Al bloquear, el puerto se cierra.
        b.lock().await;
        assert!(link.written().len() > 0);
        let e = b.agent_run(&ctx, "sw1", "show run", false, "x").await.unwrap_err();
        assert!(matches!(e, Error::Locked));
    }

    /// Ventana de inspeccion en un host con aprobacion: aprobar un pedido que solo mira con
    /// "Allow inspect for N min" deja pasar lo demas que solo mira sin preguntar (y aprueba lo
    /// que ya esperaba), mientras lo que cambia algo sigue esperando; no se puede abrir desde
    /// un pedido que cambia algo; recuerda los minutos; y se cierra a mano o al bloquear.
    #[tokio::test]
    async fn inspect_window() {
        let dir = tempfile::tempdir().unwrap();
        let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
        b.create("tester-pass-123").unwrap();
        b.write(|d| {
            d.hosts.push(Host {
                name: "sw1".into(),
                transport: Transport::Serial,
                serial: SerialConfig { port: "COM99".into(), ..Default::default() },
                policy: Some(Policy { mode: Mode::Approval, ..Default::default() }),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let link = FakeLink::new(&[
            // Cada linea contesta una vez y gana la primera que coincide: los comandos antes
            // que los Enter sueltos (que tambien terminan en \r).
            ("show version\r", "show version\r\nIOS 15.2\r\nsw1#"),
            ("show clock\r", "show clock\r\n12:00:00\r\nsw1#"),
            ("show vlan\r", "show vlan\r\n1 default\r\nsw1#"),
            ("show vlan\r", "show vlan\r\n1 default\r\nsw1#"),
            ("show vlan\r", "show vlan\r\n1 default\r\nsw1#"),
            ("reload\r", "reload\r\nsw1#"),
            ("\r", "\r\nsw1#"),
            ("\r", "\r\nsw1#"),
            ("\r", "\r\nsw1#"),
            ("\r", "\r\nsw1#"),
            ("\r", "\r\nsw1#"),
            ("\r", "\r\nsw1#"),
        ]);
        b.add_serial_connection("sw1", serial::Conn::new(Box::new(link.clone())).unwrap());
        let (_, token) = b.create_device("pc", None, vec![]).unwrap();
        let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();
        let wait_for = |n: usize| {
            let b = b.clone();
            async move {
                for _ in 0..200 {
                    if b.approvals().len() >= n {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                b.approvals()
            }
        };
        let run = |cmd: &'static str| {
            let (b, ctx) = (b.clone(), ctx.clone());
            tokio::spawn(async move { b.agent_run(&ctx, "sw1", cmd, false, "check").await })
        };

        // Uno que cambia algo no abre la ventana.
        let reload = run("reload");
        let a = wait_for(1).await;
        assert!(!a[0].inspect);
        let e = b.resolve(a[0].id, Decision::ApproveInspect { minutes: 5 }).unwrap_err().to_string();
        assert!(e.contains("changes something"), "{e}");
        b.resolve(a[0].id, Decision::Reject { note: None }).unwrap();
        assert!(reload.await.unwrap().is_err());

        // Dos que solo miran esperando: aprobar uno con la ventana aprueba los dos.
        let ver = run("show version");
        wait_for(1).await;
        let clock = run("show clock");
        let a = wait_for(2).await;
        assert!(a.iter().all(|x| x.inspect), "{a:?}");
        b.resolve(a[0].id, Decision::ApproveInspect { minutes: 7 }).unwrap();
        assert!(ver.await.unwrap().unwrap().stdout.contains("IOS"));
        assert!(clock.await.unwrap().unwrap().stdout.contains("12:00"));
        assert_eq!(b.settings().unwrap().inspect_window_minutes, 7);
        assert_eq!(b.inspect_windows().len(), 1);

        // Con la ventana abierta: lo que solo mira pasa solo; lo que cambia algo espera.
        let r = b.agent_run(&ctx, "sw1", "show vlan", false, "x").await.unwrap();
        assert!(r.stdout.contains("default"));
        let reload = run("reload");
        let a = wait_for(1).await;
        assert_eq!(a[0].command, "reload");
        b.resolve(a[0].id, Decision::Reject { note: None }).unwrap();
        assert!(reload.await.unwrap().is_err());
        assert!(!link.written().contains("reload"));
        let audit = b.audit().search("show vlan", 10);
        assert_eq!((audit[0].decision.as_str(), audit[0].approved_by.as_str()), ("allowed", "inspect window"));
        let first = b.audit().search("show version", 10);
        assert_eq!(first[0].approved_by, "ui (7 min inspect window)");

        // Cerrada a mano: vuelve a preguntar.
        b.close_inspect_window("sw1");
        assert!(b.inspect_windows().is_empty());
        let vlan = run("show vlan");
        let a = wait_for(1).await;
        assert!(a[0].inspect);
        b.resolve(a[0].id, Decision::ApproveInspect { minutes: 0 }).unwrap();
        assert!(vlan.await.unwrap().is_ok());
        // 0 minutos se lee como 1.
        assert_eq!(b.settings().unwrap().inspect_window_minutes, 1);

        // Abierta desde la cola sin pedido: vacia = todos los hosts en Approval (no el
        // Guarded); un host que no esta en Approval o que no existe no se acepta.
        b.close_inspect_window("sw1");
        b.write(|d| {
            d.hosts.push(Host { name: "g1".into(), policy: Some(Policy { mode: Mode::Guarded, ..Default::default() }), ..Default::default() });
            Ok(())
        })
        .unwrap();
        assert_eq!(b.open_inspect_windows(&[], 4).unwrap(), vec!["sw1".to_string()]);
        assert_eq!(b.settings().unwrap().inspect_window_minutes, 4);
        let r = b.agent_run(&ctx, "sw1", "show vlan", false, "x").await.unwrap();
        assert!(r.stdout.contains("default"));
        let e = b.open_inspect_windows(&["g1".into()], 4).unwrap_err().to_string();
        assert!(e.contains("not in Approval"), "{e}");
        assert!(b.open_inspect_windows(&["nope".into()], 4).is_err());

        // Al bloquear se borra.
        b.lock().await;
        assert!(b.inspect_windows.lock().unwrap().is_empty());
    }

    /// La consola en vivo: un switch que pide un login que el host no tiene (`run` no puede
    /// hacer nada ahi). El agente lee la pantalla, despierta la consola, manda Break, escribe
    /// en ROMMON y sigue leyendo con el cursor; los secretos salen tapados; cada modo frena lo
    /// que tiene que frenar; y el puerto no aparece en nada de lo que vuelve.
    #[tokio::test]
    async fn serial_live_console() {
        let dir = tempfile::tempdir().unwrap();
        let b = Broker::new(dir.path().to_path_buf(), Arc::new(Quiet));
        b.create("tester-pass-123").unwrap();
        let set_mode = |mode: Mode| {
            b.write(|d| {
                d.hosts.iter_mut().find(|h| h.name == "sw").unwrap().policy = Some(Policy { mode, ..Default::default() });
                Ok(())
            })
            .unwrap()
        };
        b.write(|d| {
            d.credentials.push(Credential {
                id: "old".into(),
                kind: CredentialKind::Password,
                username: String::new(),
                secret: "s3cret-pass".into(),
                passphrase: String::new(),
                certificate: String::new(),
                note: String::new(),
            });
            d.hosts.push(Host {
                name: "sw".into(),
                transport: Transport::Serial,
                serial: SerialConfig { port: "COM99".into(), ..Default::default() },
                ..Default::default()
            });
            d.hosts.push(Host { name: "web".into(), hostname: "127.0.0.1".into(), port: 1, ..Default::default() });
            Ok(())
        })
        .unwrap();
        set_mode(Mode::Guarded);
        let link = FakeLink::new(&[
            ("\r", "\r\nUser Access Verification\r\n\r\nUsername: "),
            ("<BRK>", "\r\nswitch: "),
            ("set\r", "set\r\nBOOT=flash:packages.conf\r\nENABLE_PASSWORD=s3cret-pass\r\nswitch: "),
            ("dir flash:\r", "dir flash:\r\npackages.conf\r\nswitch: "),
        ]);
        b.add_serial_connection("sw", serial::Conn::new(Box::new(link.clone())).unwrap());
        let (_, token) = b.create_device("pc", None, vec![]).unwrap();
        let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();
        let send = |text: &str, keys: &[&str]| Some(ConsoleInput::new(text, &keys.iter().map(|k| k.to_string()).collect::<Vec<_>>()));

        // Un Enter despierta la consola: se ve el login que el host no tiene.
        let r = b.agent_console(&ctx, "sw", send("", &["enter"]), None, Some(2000), "wake").await.unwrap();
        assert!(r.output.contains("Username:"), "{r:?}");
        // Break: entra a ROMMON.
        let r = b.agent_console(&ctx, "sw", send("", &["break"]), None, Some(2000), "rommon").await.unwrap();
        assert_eq!(r.output.trim(), "switch:");
        // Un comando de ROMMON: la salida con el secreto tapado.
        let r = b.agent_console(&ctx, "sw", send("set\n", &[]), None, Some(2000), "boot vars").await.unwrap();
        assert!(r.output.contains("BOOT=flash:packages.conf"), "{r:?}");
        assert!(r.output.contains("ENABLE_PASSWORD=***") && !r.output.contains("s3cret"), "{r:?}");
        // (el secreto del vault y el patron `PASSWORD=`)
        assert!(r.masked >= 1);
        // Leer sin cursor: lo ultimo de la pantalla. Con el cursor: nada nuevo.
        let screen = b.agent_console(&ctx, "sw", None, None, None, "").await.unwrap();
        assert!(screen.output.contains("Username:") && screen.output.contains("BOOT="), "{screen:?}");
        let none = b.agent_console(&ctx, "sw", None, Some(r.cursor), None, "").await.unwrap();
        assert_eq!(none.output, "");
        // Lo que escribe la persona en su terminal tambien lo ve el agente, con el cursor.
        link.push(b"\r\nswitch: boot\r\n");
        let seen = b.agent_console(&ctx, "sw", None, Some(r.cursor), Some(1500), "").await.unwrap();
        assert!(seen.output.contains("boot"), "{seen:?}");

        // Lo prohibido no pasa, ni escondido con un retroceso.
        let e = b.agent_console(&ctx, "sw", send("rm -rf /", &["enter"]), None, None, "x").await.unwrap_err().to_string();
        assert!(e.contains("rejected"), "{e}");
        let e = b.agent_console(&ctx, "sw", send("rm -rf /x", &["backspace", "enter"]), None, None, "x").await.unwrap_err().to_string();
        assert!(e.contains("rejected"), "{e}");
        assert!(!link.written().contains("rm -rf"));
        // Una tecla que no existe se rechaza antes de escribir nada.
        let e = b.agent_console(&ctx, "sw", send("", &["f13"]), None, None, "x").await.unwrap_err().to_string();
        assert!(e.contains("unknown key"), "{e}");

        // Inspect: leer si, escribir no.
        set_mode(Mode::Inspect);
        assert!(b.agent_console(&ctx, "sw", None, None, None, "").await.is_ok());
        let e = b.agent_console(&ctx, "sw", send("", &["enter"]), None, None, "x").await.unwrap_err().to_string();
        assert!(e.contains("inspect"), "{e}");

        // Con aprobacion: un Enter solo pasa; lo demas espera a la persona.
        set_mode(Mode::Approval);
        assert!(b.agent_console(&ctx, "sw", send("", &["enter"]), None, Some(300), "x").await.is_ok());
        let b2 = b.clone();
        let ctx2 = ctx.clone();
        let pending = tokio::spawn(async move { b2.agent_console(&ctx2, "sw", send_owned("reset", &["enter"]), None, Some(300), "reboot").await });
        let mut waited = 0;
        while b.approvals().is_empty() && waited < 100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            waited += 1;
        }
        let a = b.approvals();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].command, "reset<enter>");
        // La persona lo cambia: lo que se escribe es lo editado.
        b.resolve(a[0].id, Decision::ApproveEdited { command: "dir flash:<enter>".into() }).unwrap();
        let r = pending.await.unwrap().unwrap();
        assert_eq!(r.edited_text.as_deref(), Some("dir flash:<enter>"));
        assert!(r.output.contains("packages.conf"), "{r:?}");
        assert!(!link.written().contains("reset"));

        // Solo consolas serie; y el puerto no sale nunca.
        let e = b.agent_console(&ctx, "web", None, None, None, "").await.unwrap_err().to_string();
        assert!(e.contains("not a serial console"), "{e}");
        let audit = serde_json::to_string(&b.audit().search("", 100)).unwrap();
        assert!(audit.contains("<break>") && audit.contains("[console read]"), "{audit}");
        assert!(!audit.contains("COM99"));
    }

    fn send_owned(text: &str, keys: &[&str]) -> Option<ConsoleInput> {
        Some(ConsoleInput::new(text, &keys.iter().map(|k| k.to_string()).collect::<Vec<_>>()))
    }

    #[test]
    fn console_input_shows_and_reads_back() {
        let i = ConsoleInput::new("show ver\nshow clock", &["enter".into(), "Break".into()]);
        assert_eq!(i.display(), "show ver<enter>show clock<enter><break>");
        assert_eq!(ConsoleInput::parse(&i.display()).display(), i.display());
        assert_eq!(i.lines(), vec!["show ver", "show clock"]);
        assert!(i.has_break());
        // `<algo>` que no es una tecla queda como texto.
        let p = ConsoleInput::parse("echo <hola><enter>");
        assert_eq!(p.parts, vec![ConsolePart::Text("echo <hola>".into()), ConsolePart::Key("enter".into())]);
        // Retrocesos y espacios arman la linea como la veria el equipo.
        let k = ConsoleInput::new("reloadx", &["backspace".into(), "space".into(), "enter".into()]);
        assert_eq!(k.lines(), vec!["reload"]);
        assert!(ConsoleInput::new("", &["enter".into()]).only_enter());
        assert!(!ConsoleInput::new("", &["ctrl-c".into()]).only_enter());
    }

    /// Archivos del agente: lo que se decide antes de conectar (sin servidor SSH; lo que
    /// pasa por SFTP esta en tests/acceptance.rs). Apagado por defecto y heredado del grupo,
    /// solo SSH, Inspect solo baja, archivos locales y secretos del vault no salen, y
    /// cada rechazo queda en la auditoria.
    #[tokio::test]
    async fn file_transfer_rules_before_connecting() {
        let dir = tempfile::tempdir().unwrap();
        let b = Broker::new(dir.path().join("data"), Arc::new(Quiet));
        b.create("tester-pass-123").unwrap();
        let files_on = |mode| Some(Policy { mode, files: true, ..Default::default() });
        b.write(|d| {
            d.credentials.push(Credential {
                id: "pw".into(),
                kind: CredentialKind::Password,
                username: "deploy".into(),
                secret: "Sup3r-S3cret-Value".into(),
                passphrase: String::new(),
                certificate: String::new(),
                note: String::new(),
            });
            // Nada escucha en el puerto 1: si algo llegara a conectar, fallaria distinto.
            let host = |name: &str, policy, group: Option<&str>| Host {
                name: name.into(),
                hostname: "127.0.0.1".into(),
                port: 1,
                credential: "pw".into(),
                group: group.map(String::from),
                policy,
                ..Default::default()
            };
            d.groups.push(Group { name: "lab".into(), policy: Policy { mode: Mode::Guarded, files: true, ..Default::default() } });
            d.hosts.push(host("plain", Some(Policy { mode: Mode::Guarded, ..Default::default() }), None));
            d.hosts.push(host("ro", files_on(Mode::Inspect), None));
            d.hosts.push(host("guarded", files_on(Mode::Guarded), None));
            d.hosts.push(host("in-lab", None, Some("lab")));
            d.hosts.push(Host { transport: Transport::Serial, serial: SerialConfig { port: "COM99".into(), ..Default::default() }, ..host("sw", files_on(Mode::Guarded), None) });
            Ok(())
        })
        .unwrap();
        let (_, token) = b.create_device("pc", None, vec![]).unwrap();
        let ctx = b.authenticate(&token, "127.0.0.1", "s1").unwrap();

        // list_hosts dice cuales tienen archivos (heredado del grupo tambien) y nada mas.
        let hosts = serde_json::to_value(b.agent_list_hosts(&ctx).unwrap()).unwrap();
        let files = |n: &str| hosts.as_array().unwrap().iter().find(|h| h["name"] == n).unwrap().get("files").cloned();
        assert_eq!(files("plain"), None, "off by default, and the field is not even there");
        assert_eq!(files("guarded"), Some(serde_json::json!(true)));
        assert_eq!(files("in-lab"), Some(serde_json::json!(true)), "inherited from the group");
        assert_eq!(files("sw"), None, "serial hosts never have files");
        let json = hosts.to_string();
        assert!(!json.contains("127.0.0.1") && !json.contains("deploy") && !json.contains("COM99"));

        let err = |r: Result<DownloadResult>| r.unwrap_err().to_string();
        let up_err = |r: Result<UploadResult>| r.unwrap_err().to_string();
        assert!(err(b.agent_download(&ctx, "plain", "/etc/hosts", "x").await).contains("not enabled"));
        assert!(err(b.agent_download(&ctx, "sw", "/etc/hosts", "x").await).contains("serial console"));
        assert!(up_err(b.agent_upload(&ctx, "ro", "/tmp/x", Some("hi"), None, false, "x").await).contains("inspect mode"));
        assert!(err(b.agent_download(&ctx, "nope", "/etc/hosts", "x").await).contains("not found"));

        // Subir: un secreto del vault o una clave no salen en ningun modo, aunque el
        // texto venga en el pedido.
        let e = up_err(b.agent_upload(&ctx, "guarded", "/tmp/x", Some("pass=Sup3r-S3cret-Value"), None, false, "x").await);
        assert!(e.contains("secret stored in Ethereon"), "{e}");
        assert!(!e.contains("Sup3r"));
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Blbg==\n-----END OPENSSH PRIVATE KEY-----\n";
        assert!(up_err(b.agent_upload(&ctx, "guarded", "/tmp/k", Some(key), None, false, "x").await).contains("private key"));
        // Ni el vault ni la auditoria de Ethereon, ni rutas de red ni relativas.
        let vault = dir.path().join("data").join("vault.json");
        let e = up_err(b.agent_upload(&ctx, "guarded", "/tmp/v", None, Some(&vault.to_string_lossy()), false, "x").await);
        assert!(e.contains("Ethereon's own data"), "{e}");
        assert!(up_err(b.agent_upload(&ctx, "guarded", "/tmp/v", None, Some(r"\\evil\share\f"), false, "x").await).contains("network"));
        assert!(up_err(b.agent_upload(&ctx, "guarded", "/tmp/v", None, Some("notes.txt"), false, "x").await).contains("absolute"));
        assert!(up_err(b.agent_upload(&ctx, "guarded", "/tmp/v", Some("a"), Some("/x"), false, "x").await).contains("not both"));
        // Muy grande, antes de conectar.
        let big = "x".repeat(1024 * 1024 + 1);
        assert!(up_err(b.agent_upload(&ctx, "guarded", "/tmp/big", Some(&big), None, false, "x").await).contains("limit"));

        // La auditoria tiene cada intento, rechazado, con tamano y hash cuando hay contenido.
        let log = b.audit().search("upload /tmp/", 20);
        let secret = log.iter().find(|e| e.host == "guarded" && e.command == "upload /tmp/x").unwrap();
        assert_eq!(secret.decision, "denied");
        assert_eq!(secret.bytes, Some(23));
        assert_eq!(secret.output_sha256, audit::sha256_hex(b"pass=Sup3r-S3cret-Value"));
        let ro = log.iter().find(|e| e.host == "ro").unwrap();
        assert!(ro.decision == "denied" && ro.detail.contains("inspect mode"));
        let raw = std::fs::read_to_string(dir.path().join("data").join("audit.jsonl")).unwrap();
        assert!(!raw.contains("Sup3r-S3cret-Value"));
        assert!(b.audit_verify().unwrap().is_ok());

        // Frecuencia: comparte el limite de `run` del host.
        b.write(|d| {
            d.hosts.iter_mut().find(|h| h.name == "ro").unwrap().policy = Some(Policy { mode: Mode::Inspect, files: true, max_per_minute: 1, ..Default::default() });
            Ok(())
        })
        .unwrap();
        // El primero llega a conectar (y falla: no hay nada en el puerto 1) sin decir la direccion.
        let e = err(b.agent_download(&ctx, "ro", "/etc/hosts", "x").await);
        assert!(e.contains("could not connect to `ro`") && !e.contains("127.0.0.1"), "{e}");
        assert!(err(b.agent_download(&ctx, "ro", "/etc/hosts", "x").await).contains("rate limit"));

        // Un vault de antes (sin los campos) se lee con los archivos apagados.
        let old: Policy = serde_json::from_str(r#"{"mode":"guarded","allow":[],"deny":[]}"#).unwrap();
        assert!(!old.files);
        assert_eq!(old.max_file_kb, 1024);
    }
}
