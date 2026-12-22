//! Terminal interactiva para la persona (no para el agente: no pasa por las reglas).
//! Puede ser una shell en un host por SSH, una consola serial (los bytes del puerto tal
//! cual, sin login automatico) o una shell local de esta PC (ConPTY).
//! La salida va al WebView por un canal IPC en bytes crudos (juntada, ver `GAP`). Cada terminal es de
//! una ventana (owner.rs) y se cierra con ella. Se puede pasar a otra ventana sin cortarse: la vieja
//! suelta el canal (`term_detach`) y la nueva lo toma (`term_attach`).

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use russh::client::Msg;
use russh::{ChannelMsg, ChannelWriteHalf};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;
use ethereon_core::audit::Entry;
use ethereon_core::Error;

use crate::owner::{Owner, Windows};
use crate::AppState;

/// Una shell local: el lado "master" del PTY, por donde se escribe y se cambia el tamaño.
struct Local {
    /// Se suelta cuando la shell termina: cerrar la ConPTY es lo que le avisa al lector.
    master: Option<Box<dyn MasterPty + Send>>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
}

#[derive(Clone)]
enum Session {
    Ssh(Arc<ChannelWriteHalf<Msg>>),
    Local(Arc<Mutex<Local>>),
    /// El puerto compartido con el agente; `stop` corta el hilo que escucha sin cerrar el
    /// puerto (otra terminal o el agente pueden seguir usandolo).
    Serial(Arc<ethereon_core::serial::Conn>, Arc<std::sync::atomic::AtomicBool>),
}

/// Cuanto de la salida reciente se guarda para la ventana que toma la terminal.
const BACKLOG: usize = 512 * 1024;

/// Como mucho un mensaje de salida al WebView cada tanto. Cada mensaje es un `eval` en el
/// WebView, y la ConPTY entrega de a una linea: un `type` de 32 MB eran 440.000 mensajes y
/// tardaba minutos. Lo que llega despues de un rato sin salida (el eco de una tecla) sale
/// en el momento; durante una rafaga se junta y sale una vez por intervalo.
const GAP: Duration = Duration::from_millis(8);
/// Si se junta esto antes del intervalo, sale igual (para no armar mensajes enormes).
const MAX_BATCH: usize = 1024 * 1024;

/// A donde va la salida de una sesion. Entre que una ventana la suelta y otra la toma,
/// la salida se sigue guardando; la ventana nueva arranca con eso y la pantalla queda igual.
struct Sink {
    ch: Option<Events>,
    backlog: VecDeque<u8>,
    /// Soltada a proposito, esperando otra ventana.
    held: bool,
    /// Cuantas veces se solto: el plazo de una vez no vale para la siguiente.
    let_go: u32,
    /// Salida que todavia no se mando (tambien esta en `backlog`).
    pending: Vec<u8>,
    /// Hay un envio de `pending` programado.
    scheduled: bool,
    /// Cuando salio el ultimo mensaje.
    last: Instant,
}

impl Sink {
    fn new(ch: Events) -> Arc<Mutex<Sink>> {
        let last = Instant::now().checked_sub(GAP).unwrap_or_else(Instant::now);
        Arc::new(Mutex::new(Sink { ch: Some(ch), backlog: VecDeque::new(), held: false, let_go: 0, pending: Vec::new(), scheduled: false, last }))
    }

    /// Devuelve false si el canal fallo y nadie la esta esperando: hay que cortar. (Que la ventana se
    /// cierre no hace fallar el canal, ver owner.rs.)
    fn push(sink: &Arc<Mutex<Sink>>, data: &[u8]) -> bool {
        let mut k = sink.lock().unwrap();
        k.backlog.extend(data);
        let extra = k.backlog.len().saturating_sub(BACKLOG);
        k.backlog.drain(..extra);
        k.pending.extend_from_slice(data);
        let wait = GAP.saturating_sub(k.last.elapsed());
        if wait.is_zero() || k.pending.len() >= MAX_BATCH {
            k.flush();
        } else if !k.scheduled {
            k.scheduled = true;
            let sink = sink.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(wait).await;
                let mut k = sink.lock().unwrap();
                k.scheduled = false;
                k.flush();
            });
        }
        k.ch.is_some() || k.held
    }

    /// Manda lo pendiente. Sin ventana se descarta: ya esta en `backlog` para la proxima.
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.pending);
        self.last = Instant::now();
        if let Some(ch) = &self.ch {
            if ch.send(data(bytes)).is_err() {
                self.ch = None;
            }
        }
    }

    fn exit(&mut self, code: Option<u32>) {
        self.flush();
        if let Some(ch) = &self.ch {
            let _ = ch.send(event(TermEvent::Exit { code }));
        }
    }
}

struct Live {
    session: Session,
    sink: Arc<Mutex<Sink>>,
    owner: Owner,
}

#[derive(Default)]
pub struct Terms {
    map: Arc<Mutex<HashMap<u32, Live>>>,
    next: AtomicU32,
}

impl Terms {
    fn add(&self, session: Session, sink: Arc<Mutex<Sink>>, owner: Owner) -> u32 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.map.lock().unwrap().insert(id, Live { session, sink, owner });
        id
    }

    /// La ventana se cerro mientras se abria: la sesion no es de nadie.
    fn orphan(&self, id: u32, windows: &Windows) -> Result<u32, Error> {
        let gone = self.map.lock().unwrap().get(&id).is_some_and(|l| windows.gone(&l.owner));
        if gone {
            self.close(id);
            return Err(Error::Invalid("the window was closed".into()));
        }
        Ok(id)
    }

    fn close(&self, id: u32) {
        let live = self.map.lock().unwrap().remove(&id);
        if let Some(l) = live {
            close_session(l.session);
        }
    }

    /// La ventana `label` se cerro: sus terminales tambien, salvo las que solto para otra.
    pub fn window_gone(&self, label: &str) {
        let ids: Vec<u32> = self.map.lock().unwrap().iter().filter(|(_, l)| l.owner.is(label) && !l.sink.lock().unwrap().held).map(|(id, _)| *id).collect();
        for id in ids {
            self.close(id);
        }
    }

    /// La ventana que la tenia la suelta. Si en `max` nadie la toma, se cierra.
    fn detach(&self, id: u32, max: Duration) -> Result<(), Error> {
        let sink = self.map.lock().unwrap().get(&id).map(|e| e.sink.clone()).ok_or(Error::NotFound("terminal session".into()))?;
        let turn = {
            let mut k = sink.lock().unwrap();
            k.held = true;
            k.ch = None;
            k.let_go += 1;
            k.let_go
        };
        let map = self.map.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(max).await;
            let late = {
                let k = sink.lock().unwrap();
                k.held && k.let_go == turn
            };
            let live = if late { map.lock().unwrap().remove(&id) } else { None };
            if let Some(e) = live {
                close_session(e.session);
            }
        });
        Ok(())
    }

    fn attach(&self, id: u32, on_event: Events, owner: Owner) -> Result<(), Error> {
        let sink = {
            let mut map = self.map.lock().unwrap();
            let l = map.get_mut(&id).ok_or(Error::NotFound("terminal session".into()))?;
            l.owner = owner;
            l.sink.clone()
        };
        let mut k = sink.lock().unwrap();
        // Lo que faltaba mandar ya esta en el historial que se repite.
        k.pending.clear();
        let back: Vec<u8> = k.backlog.iter().copied().collect();
        for chunk in back.chunks(64 * 1024) {
            let _ = on_event.send(data(chunk.to_vec()));
        }
        let _ = on_event.send(event(TermEvent::Replayed));
        k.ch = Some(on_event);
        k.held = false;
        Ok(())
    }
}

/// El canal de una terminal. La salida va en bytes crudos (llega como `ArrayBuffer`, sin
/// pasar por base64 ni JSON); el resto de los avisos, como JSON (`TermEvent`).
type Events = Channel<InvokeResponseBody>;

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TermEvent {
    Exit { code: Option<u32> },
    /// Termino de llegar lo que ya se habia visto (term_attach). Hasta aca, lo que la
    /// terminal conteste a esas secuencias viejas no tiene que llegar a la shell.
    Replayed,
}

fn data(bytes: Vec<u8>) -> InvokeResponseBody {
    InvokeResponseBody::Raw(bytes)
}

fn event(e: TermEvent) -> InvokeResponseBody {
    InvokeResponseBody::Json(serde_json::to_string(&e).unwrap_or_default())
}

#[tauri::command]
pub async fn term_open(w: tauri::Webview, s: State<'_, AppState>, host: String, cols: u32, rows: u32, on_event: Events) -> Result<u32, Error> {
    let owner = s.windows.owner(w.label());
    let b = s.broker.clone();
    b.touch_ui();
    let h = b.read(|d| d.hosts.iter().find(|x| x.name == host).cloned())?.ok_or(Error::NotFound(host.clone()))?;
    if h.is_serial() {
        return open_serial(&s, &h, on_event, owner);
    }
    let conn = b.connection(&h).await?;
    let ch = ethereon_core::ssh::open_shell(&conn, cols, rows).await.map_err(|e| Error::Invalid(format!("ssh error: {e}")))?;
    let (mut read, write) = ch.split();
    let sink = Sink::new(on_event);
    let id = s.terms.add(Session::Ssh(Arc::new(write)), sink.clone(), owner);
    b.audit_log(Entry {
        device: "ui".into(),
        host: host.clone(),
        command: "[interactive terminal]".into(),
        decision: "allowed".into(),
        ..Default::default()
    });
    // La primera vez: que sistema es, para el icono. Aparte, sin demorar la terminal.
    {
        let (b, conn) = (b.clone(), conn.clone());
        tauri::async_runtime::spawn(async move {
            let _ = b.detect_os(&h.name, &conn).await;
        });
    }

    let map = s.terms.map.clone();
    tauri::async_runtime::spawn(async move {
        let mut code = None;
        while let Some(msg) = read.wait().await {
            conn.touch();
            let data = match msg {
                ChannelMsg::Data { data } => data,
                ChannelMsg::ExtendedData { data, .. } => data,
                ChannelMsg::ExitStatus { exit_status } => {
                    code = Some(exit_status);
                    continue;
                }
                ChannelMsg::Close | ChannelMsg::Eof => break,
                _ => continue,
            };
            if !Sink::push(&sink, &data[..]) {
                break; // la ventana ya no esta
            }
        }
        sink.lock().unwrap().exit(code);
        map.lock().unwrap().remove(&id);
    });
    s.terms.orphan(id, &s.windows)
}

// ---- consola serial

/// Cuanto de lo que ya paso por el puerto muestra una terminal serial al abrirse.
const SERIAL_REPLAY: usize = 64 * 1024;

/// Manda un Break por la consola serial de la terminal `id` (la tecla Break de PuTTY).
#[tauri::command]
pub async fn term_break(s: State<'_, AppState>, id: u32) -> Result<(), Error> {
    s.broker.touch_ui();
    let session = s.terms.map.lock().unwrap().get(&id).map(|l| l.session.clone()).ok_or(Error::NotFound("terminal".into()))?;
    let Session::Serial(conn, _) = session else {
        return Err(Error::Invalid("Break only exists on a serial console".into()));
    };
    tauri::async_runtime::spawn_blocking(move || conn.send_break(ethereon_core::serial::BREAK))
        .await
        .map_err(|e| Error::Invalid(e.to_string()))?
        .map_err(|e| Error::Invalid(format!("could not send the break: {e}")))
}

/// La consola en crudo: lo que llega del puerto va al xterm y lo que se teclea va al puerto.
/// Si el agente corre un comando mientras tanto, se ve pasar aca. Arranca mostrando lo que
/// ya habia pasado por el puerto (lo que el agente leyo o escribio antes de abrirla). Un
/// Enter despierta al equipo; el login lo hace la persona.
fn open_serial(s: &State<'_, AppState>, h: &ethereon_core::model::Host, on_event: Events, owner: Owner) -> Result<u32, Error> {
    use std::sync::atomic::AtomicBool;
    let b = s.broker.clone();
    let conn = b.serial_connection(h)?;
    let (past, tap) = conn.tap_with_history(SERIAL_REPLAY);
    let stop = Arc::new(AtomicBool::new(false));
    let sink = Sink::new(on_event);
    if !past.is_empty() {
        Sink::push(&sink, &past);
    }
    let id = s.terms.add(Session::Serial(conn.clone(), stop.clone()), sink.clone(), owner);
    b.audit_log(Entry {
        device: "ui".into(),
        host: h.name.clone(),
        command: "[interactive terminal]".into(),
        decision: "allowed".into(),
        ..Default::default()
    });
    // Un Enter despierta al equipo y muestra el prompt. Solo si no hay nada que mostrar: con
    // historia la consola ya esta en uso (el agente, otra pestaña) y un Enter de mas podria
    // contestar algo que espera (`[confirm]`).
    if past.is_empty() {
        let _ = conn.write(b"\r");
    }
    let map = s.terms.map.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match tap.recv(std::time::Duration::from_millis(500)) {
                Ok(Some(data)) => {
                    conn.touch();
                    if !Sink::push(&sink, &data) {
                        break; // la ventana ya no esta
                    }
                }
                Ok(None) => {}
                Err(_) => break, // el puerto se cerro (vault bloqueado, cable afuera)
            }
        }
        sink.lock().unwrap().exit(None);
        map.lock().unwrap().remove(&id);
    });
    s.terms.orphan(id, &s.windows)
}

// ---- shells locales

#[derive(Clone, Serialize)]
pub struct LocalShell {
    pub id: String,
    pub label: String,
}

/// Las shells que hay instaladas, en orden de preferencia.
fn shells() -> Vec<(LocalShell, PathBuf, Vec<String>)> {
    let mut out = Vec::new();
    let mut add = |id: &str, label: &str, path: Option<PathBuf>, args: &[&str]| {
        if let Some(p) = path.filter(|p| p.is_file()) {
            out.push((LocalShell { id: id.into(), label: label.into() }, p, args.iter().map(|s| s.to_string()).collect()));
        }
    };
    #[cfg(windows)]
    {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let sys = env("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32");
        add("pwsh", "PowerShell 7", which("pwsh.exe"), &["-NoLogo"]);
        add("powershell", "Windows PowerShell", Some(sys.join(r"WindowsPowerShell\v1.0\powershell.exe")), &["-NoLogo"]);
        add("cmd", "Command Prompt", Some(sys.join("cmd.exe")), &[]);
        add("wsl", "WSL", Some(sys.join("wsl.exe")), &["--cd", "~"]);
        let git = env("ProgramFiles").map(|p| p.join(r"Git\bin\bash.exe"));
        add("gitbash", "Git Bash", git, &["--login", "-i"]);
    }
    #[cfg(not(windows))]
    {
        let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        add("shell", "Shell", Some(PathBuf::from(sh)), &["-l"]);
    }
    out
}

#[cfg(windows)]
fn which(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
}

#[tauri::command(async)]
pub fn local_shells() -> Vec<LocalShell> {
    shells().into_iter().map(|(s, ..)| s).collect()
}

#[tauri::command(async)]
pub fn term_open_local(
    w: tauri::Webview,
    s: State<'_, AppState>,
    shell: String,
    cols: u32,
    rows: u32,
    cwd: Option<String>,
    on_event: Events,
) -> Result<u32, Error> {
    let owner = s.windows.owner(w.label());
    let id = open_local(&s.terms, shell, cols, rows, cwd, on_event, owner)?;
    s.terms.orphan(id, &s.windows)
}

fn open_local(terms: &Terms, shell: String, cols: u32, rows: u32, cwd: Option<String>, on_event: Events, owner: Owner) -> Result<u32, Error> {
    let shell_id = shell.clone();
    let (_, path, args) = shells().into_iter().find(|(x, ..)| x.id == shell).ok_or(Error::NotFound(shell))?;
    let pty = native_pty_system()
        .openpty(PtySize { rows: rows as u16, cols: cols as u16, pixel_width: 0, pixel_height: 0 })
        .map_err(pty_err)?;
    let mut cmd = CommandBuilder::new(&path);
    cmd.args(&args);
    // La carpeta pedida (por ejemplo la del Explorador) o la del usuario.
    let start = cwd.map(PathBuf::from).filter(|p| p.is_dir()).or_else(|| {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)
    });
    if let Some(dir) = start {
        cmd.cwd(dir);
    }
    // portable-pty arma el PATH leyendo el registro, pero no expande entradas como
    // %USERPROFILE%\AppData\Local\Microsoft\WindowsApps: sin esto no aparecen oh-my-posh,
    // winget y compania.
    if let Some(p) = cmd.get_env("PATH").and_then(|p| p.to_str()).map(expand_vars) {
        cmd.env("PATH", p);
    }
    scrub_env(&mut cmd);
    report_cwd(&shell_id, &mut cmd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let child = pty.slave.spawn_command(cmd).map_err(pty_err)?;
    drop(pty.slave); // si no, el lector nunca ve el fin cuando la shell sale
    let mut reader = pty.master.try_clone_reader().map_err(pty_err)?;
    let writer = pty.master.take_writer().map_err(pty_err)?;
    let local = Arc::new(Mutex::new(Local { master: Some(pty.master), writer, child }));
    let sink = Sink::new(on_event);
    let id = terms.add(Session::Local(local.clone()), sink.clone(), owner);

    // La ConPTY de Windows Terminal no cierra su salida cuando la shell termina (`exit`, o
    // matarla al cerrar la pestaña): el lector se quedaria esperando para siempre y la
    // terminal seguiria como conectada. Este hilo mira el proceso y, cuando termina, cierra
    // la ConPTY; ahi el lector ve el fin y avisa. Se suelta fuera del candado: cerrarla
    // espera a que el lector vacie lo que quedaba.
    let watch = local.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let done = {
            let mut l = watch.lock().unwrap();
            match l.child.try_wait() {
                Ok(None) => None,
                _ => Some(l.master.take()),
            }
        };
        if let Some(master) = done {
            drop(master);
            break;
        }
    });

    // Leer del PTY bloquea: va en un hilo propio.
    let map = terms.map.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if !Sink::push(&sink, &buf[..n]) {
                        let _ = local.lock().unwrap().child.kill();
                        break;
                    }
                }
            }
        }
        let code = local.lock().unwrap().child.try_wait().ok().flatten().map(|st| st.exit_code());
        sink.lock().unwrap().exit(code);
        map.lock().unwrap().remove(&id);
    });
    Ok(id)
}

/// Saca las variables que hablan de la terminal desde la que se lanzo Ethereon y no de
/// esta: si Ethereon arranco desde Windows Terminal o desde Claude Code, la shell heredaba
/// WT_SESSION (el perfil activa cosas de Windows Terminal, como imagenes Sixel), NO_COLOR
/// (PowerShell saca los colores) y las de Claude Code. NO_COLOR y FORCE_COLOR se respetan
/// si la persona las puso en las variables de Windows. La shell sabe que esta en Ethereon
/// por TERM_PROGRAM.
/// Que la shell diga en que carpeta esta cada vez que muestra el prompt, con la secuencia de
/// Windows Terminal (OSC 9;9). La interfaz la usa para el nombre de la pestaña. En PowerShell
/// se envuelve el prompt que haya (el del perfil, oh-my-posh...) despues de cargar el perfil;
/// va en base64 para no pelear con las comillas de la linea de comando.
fn report_cwd(shell: &str, cmd: &mut CommandBuilder) {
    const PS: &str = "$global:__ethereonPrompt = $function:prompt\n\
        function global:prompt {\n\
          $l = $executionContext.SessionState.Path.CurrentLocation\n\
          if ($l.Provider.Name -eq 'FileSystem') { [Console]::Write(('{0}]9;9;{1}{2}{1}{0}\\' -f [char]27, [char]34, $l.ProviderPath)) }\n\
          & $global:__ethereonPrompt\n\
        }";
    const BASH: &str = r#"printf '\033]9;9;"%s"\033\\' "$PWD""#;
    let joined = |key: &str, ours: &str, sep: &str| match std::env::var(key).ok().filter(|v| !v.trim().is_empty()) {
        Some(v) => format!("{ours}{sep}{v}"),
        None => ours.to_string(),
    };
    match shell {
        "pwsh" | "powershell" => {
            let utf16: Vec<u8> = PS.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            cmd.args(["-NoExit", "-EncodedCommand", &B64.encode(utf16)]);
        }
        "cmd" => cmd.env("PROMPT", format!("$e]9;9;\"$P\"$e\\{}", std::env::var("PROMPT").unwrap_or_else(|_| "$P$G".into()))),
        "gitbash" => cmd.env("PROMPT_COMMAND", joined("PROMPT_COMMAND", BASH, "; ")),
        "wsl" => {
            cmd.env("PROMPT_COMMAND", BASH);
            cmd.env("WSLENV", joined("WSLENV", "PROMPT_COMMAND", ":"));
        }
        _ => {}
    }
}

fn scrub_env(cmd: &mut CommandBuilder) {
    let keys: Vec<String> = cmd.iter_full_env_as_str().map(|(k, _)| k.to_string()).collect();
    for k in keys {
        let up = k.to_ascii_uppercase();
        let foreign = up.starts_with("WT_")
            || up.starts_with("CLAUDE")
            || up.starts_with("TERM_PROGRAM")
            || ((up == "NO_COLOR" || up == "FORCE_COLOR") && !set_in_windows(&k));
        if foreign {
            cmd.env_remove(&k);
        }
    }
    cmd.env("TERM_PROGRAM", "Ethereon");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
}

/// Si la variable esta puesta en las variables de entorno de Windows (usuario o sistema).
#[cfg(windows)]
fn set_in_windows(name: &str) -> bool {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    let user = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Environment");
    let system = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"System\CurrentControlSet\Control\Session Manager\Environment");
    [user, system].into_iter().flatten().any(|k| k.get_raw_value(name).is_ok())
}

#[cfg(not(windows))]
fn set_in_windows(_: &str) -> bool {
    false
}

/// Reemplaza %VAR% por su valor; las que no existen quedan como estaban.
fn expand_vars(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 && !after[..j].contains(';') => {
                match std::env::var(&after[..j]) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[test]
fn expands_path_vars() {
    std::env::set_var("ETH_T_HOME", r"C:\Users\x");
    assert_eq!(expand_vars(r"%ETH_T_HOME%\bin;C:\a;%NOPE_X%;50%"), r"C:\Users\x\bin;C:\a;%NOPE_X%;50%");
}

fn pty_err(e: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("local shell: {e}"))
}

// ---- comunes

fn get(s: &State<AppState>, id: u32) -> Result<Session, Error> {
    s.terms.map.lock().unwrap().get(&id).map(|e| e.session.clone()).ok_or(Error::NotFound("terminal session".into()))
}

fn close_session(session: Session) {
    match session {
        Session::Ssh(w) => {
            tauri::async_runtime::spawn(async move {
                let _ = w.close().await;
            });
        }
        Session::Local(l) => {
            let _ = l.lock().unwrap().child.kill();
        }
        Session::Serial(_, stop) => stop.store(true, Ordering::Relaxed),
    }
}

/// La ventana que la tenia la suelta para pasarla a otra. Si en 30 s nadie la toma, se
/// cierra (por ejemplo si la ventana nueva no llego a abrirse).
#[tauri::command]
pub fn term_detach(s: State<'_, AppState>, id: u32) -> Result<(), Error> {
    s.terms.detach(id, Duration::from_secs(30))
}

/// Otra ventana toma la terminal: primero recibe lo ultimo que paso y despues sigue en vivo.
#[tauri::command]
pub fn term_attach(w: tauri::Webview, s: State<'_, AppState>, id: u32, on_event: Events) -> Result<(), Error> {
    s.terms.attach(id, on_event, s.windows.owner(w.label()))
}

#[tauri::command]
pub async fn term_write(s: State<'_, AppState>, id: u32, data: String) -> Result<(), Error> {
    match get(&s, id)? {
        Session::Ssh(w) => w.data(data.as_bytes()).await.map_err(|e| Error::Invalid(e.to_string())),
        Session::Local(l) => {
            let mut l = l.lock().unwrap();
            l.writer.write_all(data.as_bytes()).and_then(|_| l.writer.flush()).map_err(|e| Error::Invalid(e.to_string()))
        }
        Session::Serial(c, _) => c.write(data.as_bytes()).map_err(|e| Error::Invalid(e.to_string())),
    }
}

#[tauri::command]
pub async fn term_resize(s: State<'_, AppState>, id: u32, cols: u32, rows: u32) -> Result<(), Error> {
    match get(&s, id)? {
        Session::Ssh(w) => w.window_change(cols, rows, 0, 0).await.map_err(|e| Error::Invalid(e.to_string())),
        Session::Local(l) => match l.lock().unwrap().master.as_ref() {
            Some(m) => m
                .resize(PtySize { rows: rows as u16, cols: cols as u16, pixel_width: 0, pixel_height: 0 })
                .map_err(|e| Error::Invalid(e.to_string())),
            None => Ok(()), // ya termino
        },
        // Un cable de consola no sabe de tamaños.
        Session::Serial(..) => Ok(()),
    }
}

#[tauri::command]
pub async fn term_close(s: State<'_, AppState>, id: u32) -> Result<(), Error> {
    s.terms.close(id);
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn channel() -> Events {
        Channel::new(|_| Ok(()))
    }

    fn child(t: &Terms, id: u32) -> Arc<Mutex<Local>> {
        match &t.map.lock().unwrap()[&id].session {
            Session::Local(l) => l.clone(),
            _ => panic!("no es local"),
        }
    }

    fn ends(l: &Arc<Mutex<Local>>) -> bool {
        for _ in 0..100 {
            if matches!(l.lock().unwrap().child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Cerrar la ventana termina sus shells; las de otra ventana y la que solto para otra siguen.
    #[test]
    fn closing_a_window_ends_its_shells() {
        let (t, w) = (Terms::default(), Windows::default());
        let open = |label: &str| open_local(&t, "cmd".into(), 80, 25, None, channel(), w.owner(label)).unwrap();
        let (mine, other, moved) = (open("main"), open("term-1"), open("main"));
        let (a, b, c) = (child(&t, mine), child(&t, other), child(&t, moved));
        t.detach(moved, Duration::from_secs(30)).unwrap();
        w.close("main");
        t.window_gone("main");
        assert!(ends(&a) && !t.map.lock().unwrap().contains_key(&mine));
        assert!(b.lock().unwrap().child.try_wait().unwrap().is_none() && c.lock().unwrap().child.try_wait().unwrap().is_none());
        // La toma la otra ventana: desde ahi es suya.
        t.attach(moved, channel(), w.owner("term-1")).unwrap();
        // La ventana se cerro mientras la shell arrancaba.
        let old = w.owner("term-1");
        w.close("term-1");
        t.window_gone("term-1");
        assert!(ends(&b) && ends(&c));
        let late = open_local(&t, "cmd".into(), 80, 25, None, channel(), old).unwrap();
        let d = child(&t, late);
        assert!(t.orphan(late, &w).is_err() && ends(&d) && t.map.lock().unwrap().is_empty());
    }

    /// Soltarla dos veces: el plazo de la primera no cierra la que ya se volvio a soltar.
    #[test]
    fn each_move_has_its_own_deadline() {
        let (t, w) = (Terms::default(), Windows::default());
        let id = open_local(&t, "cmd".into(), 80, 25, None, channel(), w.owner("main")).unwrap();
        let c = child(&t, id);
        t.detach(id, Duration::from_millis(400)).unwrap();
        t.attach(id, channel(), w.owner("term-1")).unwrap();
        t.detach(id, Duration::from_secs(30)).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert!(t.map.lock().unwrap().contains_key(&id) && c.lock().unwrap().child.try_wait().unwrap().is_none());
        t.detach(id, Duration::from_millis(50)).unwrap();
        assert!(ends(&c), "nadie la tomo");
    }
}

/// Pegar una imagen en una terminal SSH: el programa del servidor (Claude Code) no ve el
/// portapapeles de esta PC, asi que la imagen se sube por SFTP y se devuelve su ruta para
/// pegarla como texto. `None` si en el portapapeles no hay una imagen.
#[tauri::command]
pub async fn term_paste_image(app: tauri::AppHandle, s: State<'_, AppState>, host: String) -> Result<Option<String>, Error> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let Ok(img) = app.clipboard().read_image() else { return Ok(None) };
    let png = encode_png(img.width(), img.height(), img.rgba())?;
    let b = s.broker.clone();
    b.touch_ui();
    let h = b.read(|d| d.hosts.iter().find(|x| x.name == host).cloned())?.ok_or(Error::NotFound(host.clone()))?;
    if h.is_serial() {
        return Err(Error::Invalid("a serial console can't receive images".into()));
    }
    let sftp = ethereon_core::files::Sftp::open(b.connection(&h).await?).await?;
    let r = sftp.paste_image(&png).await;
    b.audit_log(Entry {
        device: "ui".into(),
        host,
        command: format!("[sftp] paste image ({} KB){}", png.len() / 1024, r.as_ref().map(|p| format!(": {p}")).unwrap_or_default()),
        decision: if r.is_ok() { "allowed" } else { "error" }.into(),
        detail: r.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
        ..Default::default()
    });
    r.map(Some)
}

/// Pegar una imagen en una terminal local: se guarda como PNG en la carpeta temporal y se
/// devuelve su ruta para pegarla como texto (Claude Code adjunta una imagen cuando le pegan su
/// ruta, igual que por SSH). `None` si en el portapapeles no hay una imagen. Las de mas de un
/// dia se borran.
#[tauri::command]
pub async fn term_paste_image_local(app: tauri::AppHandle) -> Result<Option<String>, Error> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let Ok(img) = app.clipboard().read_image() else { return Ok(None) };
    let png = encode_png(img.width(), img.height(), img.rgba())?;
    let dir = std::env::temp_dir().join("ethereon-paste");
    std::fs::create_dir_all(&dir)?;
    if let Ok(list) = std::fs::read_dir(&dir) {
        let day = Duration::from_secs(24 * 3600);
        for e in list.flatten() {
            if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() > day) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or_default();
    let name = format!("paste-{ms}.png");
    let path = dir.join(name);
    std::fs::write(&path, png)?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// Si hay una imagen en el portapapeles (para pasarle a Claude Code la tecla con la que la pega).
#[tauri::command(async)]
pub fn clipboard_has_image(app: tauri::AppHandle) -> bool {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().read_image().is_ok()
}

/// Los ultimos comandos que la persona escribio en una shell local, del historial de la propia
/// shell (PSReadLine en PowerShell, ~/.bash_history en Git Bash), mas nuevos al final. Para
/// las sugerencias en gris de la terminal (lib/suggest.ts). Vacio si la shell no guarda uno.
#[tauri::command(async)]
pub fn shell_history(shell: String) -> Vec<String> {
    let home = |rest: &str| std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join(rest));
    let file = match shell.as_str() {
        "pwsh" | "powershell" => std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt")),
        "gitbash" | "shell" => home(".bash_history"),
        _ => None,
    };
    let Some(text) = file.and_then(|f| std::fs::read(f).ok()) else { return Vec::new() };
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty() && l.len() < 400 && !l.ends_with('`')).collect();
    lines[lines.len().saturating_sub(2000)..].iter().map(|l| l.to_string()).collect()
}

/// Archivos de esta PC soltados sobre una terminal SSH: se suben por SFTP (como una imagen
/// pegada) y se devuelven sus rutas en el servidor, en el mismo orden.
#[tauri::command]
pub async fn term_paste_files(s: State<'_, AppState>, host: String, paths: Vec<String>) -> Result<Vec<String>, Error> {
    let b = s.broker.clone();
    b.touch_ui();
    let h = b.read(|d| d.hosts.iter().find(|x| x.name == host).cloned())?.ok_or(Error::NotFound(host.clone()))?;
    if h.is_serial() {
        return Err(Error::Invalid("a serial console can't receive files".into()));
    }
    let sftp = ethereon_core::files::Sftp::open(b.connection(&h).await?).await?;
    let mut out = Vec::new();
    for p in paths {
        let r = sftp.paste_file(std::path::Path::new(&p)).await;
        b.audit_log(Entry {
            device: "ui".into(),
            host: host.clone(),
            command: format!("[sftp] drop file {p}{}", r.as_ref().map(|r| format!(" → {r}")).unwrap_or_default()),
            decision: if r.is_ok() { "allowed" } else { "error" }.into(),
            detail: r.as_ref().err().map(|e| e.to_string()).unwrap_or_default(),
            ..Default::default()
        });
        out.push(r?);
    }
    Ok(out)
}

fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, Error> {
    let bad = |e: png::EncodingError| Error::Invalid(format!("couldn't encode the image: {e}"));
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(bad)?;
    w.write_image_data(rgba).map_err(bad)?;
    w.finish().map_err(bad)?;
    Ok(out)
}
