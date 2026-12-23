//! Etherm, la terminal nativa (apps/etherm), adentro de Ethereon: una pestaña como las de
//! PowerShell o Git Bash, pero dibujada por Etherm. Etherm no recibe nada del vault: solo una
//! shell local y una carpeta. Desde Ethereon no se abre como ventana aparte (esa se abre desde
//! su propio exe): sus settings (Settings → Etherm) tambien van en una pestaña, un panel abierto
//! con `settings`.
//!
//! Donde esta: al lado de ethereon.exe (el instalador de Ethereon la trae; en desarrollo,
//! `cargo build -p etherm` la deja en el mismo target/) o la que se instala sola, en
//! %LOCALAPPDATA%\Programs\Etherm (en desarrollo esa no se usa: puede ser una version vieja
//! que no conoce `--embed` y abre un cartel de error). En desarrollo, `ETHEREON_ETHERM` apunta a otra (por
//! ejemplo el host falso, `cargo build --example fake_etherm`).
//!
//! Un solo proceso `etherm --embed <hwnd>` por proceso de Ethereon dibuja todos los paneles:
//! cada uno es una ventana hija (WS_CHILD) de la ventana de Ethereon donde esta su pestaña,
//! encima del WebView, en el lugar que le dice la interfaz. Si la pestaña se pasa a otra
//! ventana, el panel se muda con ella (`reparent`) sin cortar la shell.
//!
//! Se habla por stdin/stdout con una linea JSON por mensaje (el protocolo esta en
//! docs/etherm-embed.md): aca se arma lo que va (`Op`), se lee lo que vuelve (`Ev`) y se
//! le pasa a la ventana de ese panel con el evento "etherm-embed". Arranca con el primer panel
//! (o antes: `etherm_host_start`) y vuelve a arrancar en el proximo si se cayo. Los
//! rectangulos van en pixeles fisicos, relativos al area de la ventana: la interfaz ya los
//! manda asi.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

/// etherm.exe, si hay alguno.
pub fn path() -> Option<PathBuf> {
    // Solo en desarrollo: otra Etherm (o el host falso) para probar sin instalar nada.
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("ETHEREON_ETHERM").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("etherm.exe")));
    let installed = std::env::var_os("LOCALAPPDATA").filter(|_| !cfg!(debug_assertions)).map(|d| PathBuf::from(d).join(r"Programs\Etherm\etherm.exe"));
    [beside, installed].into_iter().flatten().find(|p| p.is_file())
}

fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    // Etherm le pone a su shell las suyas; estas, si Ethereon las heredo (arrancada desde una
    // terminal), harian que el perfil crea que esta en otra.
    for k in ["TERM_PROGRAM", "WT_SESSION", "WT_PROFILE_ID", "NO_COLOR"] {
        c.env_remove(k);
    }
    c
}

#[derive(Serialize)]
pub struct EthermInfo {
    path: String,
}

/// `None` si no hay Etherm: la interfaz no ofrece sus pestañas.
#[tauri::command]
pub fn etherm_info() -> Option<EthermInfo> {
    path().map(|p| EthermInfo { path: p.to_string_lossy().to_string() })
}

// ---- protocolo

/// x, y, ancho, alto.
pub type Rect = [i32; 4];

/// Lo que Ethereon le pide a Etherm. `parent` es el HWND de la ventana de Ethereon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    /// `settings`: el panel muestra los settings de Etherm (Settings → Etherm); cerrarlos avisa
    /// `exit` y la pestaña se cierra. Solo va si es `true`.
    Open {
        id: u64,
        parent: u64,
        shell: Option<String>,
        cwd: Option<String>,
        rect: Rect,
        visible: bool,
        focus: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        settings: bool,
    },
    Reparent { id: u64, parent: u64, rect: Rect, visible: bool },
    Bounds { id: u64, rect: Rect },
    Visible { id: u64, visible: bool },
    Holes { id: u64, rects: Vec<Rect> },
    Focus { id: u64 },
    Blur,
    Input { id: u64, text: String },
    Keys { chords: Vec<String> },
    Close { id: u64 },
    /// Antes de instalar una actualizacion: las shells siguen y la version nueva se conecta a
    /// los tubos `<pipe>.ops` / `<pipe>.ev` (solo si su exe es `owner`).
    Detach { pipe: String, owner: String },
    /// La actualizacion no se hizo: todo sigue por stdin.
    Attach,
    Quit,
}

impl Op {
    /// El panel de la orden (las de todo el proceso no tienen).
    fn pane(&self) -> Option<u64> {
        match self {
            Op::Open { id, .. } | Op::Reparent { id, .. } | Op::Bounds { id, .. } | Op::Visible { id, .. } | Op::Holes { id, .. } | Op::Focus { id } | Op::Input { id, .. } | Op::Close { id } => Some(*id),
            Op::Blur | Op::Keys { .. } | Op::Detach { .. } | Op::Attach | Op::Quit => None,
        }
    }
}

impl Op {
    /// La linea que se escribe en stdin, con su salto.
    pub fn line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("Op siempre se serializa");
        s.push('\n');
        s
    }
}

/// Lo que Etherm avisa. `Gone` no lo manda Etherm: lo agrega Ethereon cuando el proceso termina.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "lowercase")]
pub enum Ev {
    Hello {
        #[serde(default)]
        version: String,
    },
    Ready {
        id: u64,
        #[serde(default)]
        hwnd: serde_json::Value,
    },
    Title { id: u64, title: String },
    Cwd { id: u64, path: String },
    Focus { id: u64 },
    Key { id: u64, chord: String },
    Bell { id: u64 },
    Exit {
        id: u64,
        #[serde(default)]
        code: Option<i64>,
    },
    Error {
        #[serde(default)]
        id: Option<u64>,
        message: String,
    },
    /// Contesta `detach`: los tubos existen. `pid`: el del host, para que la version nueva
    /// sepa que se conecta a el.
    Detached { pipe: String, pid: u32 },
    /// Al conectarse a un host que siguio durante la actualizacion: sus paneles.
    Panes {
        #[serde(default)]
        panes: Vec<Alive>,
    },
    /// last: el ultimo panel que se abrio en ese proceso (los que vengan despues son del
    /// proceso nuevo y siguen vivos). ids: los paneles que tenia (si hay, valen esos).
    Gone {
        #[serde(default)]
        last: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ids: Vec<u64>,
    },
}

/// Un panel que siguio andando mientras Ethereon se actualizaba.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alive {
    pub id: u64,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// La shell termino (con este codigo) mientras no habia Ethereon.
    #[serde(default)]
    pub exited: Option<i64>,
}

/// Un host esperando a la version nueva (va en relaunch.json).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    pub pipe: String,
    pub pid: u32,
}

impl Ev {
    /// El panel del aviso (los de todo el proceso no tienen).
    pub fn pane(&self) -> Option<u64> {
        match self {
            Ev::Ready { id, .. } | Ev::Title { id, .. } | Ev::Cwd { id, .. } | Ev::Focus { id } | Ev::Key { id, .. } | Ev::Bell { id } | Ev::Exit { id, .. } => Some(*id),
            Ev::Error { id, .. } => *id,
            Ev::Hello { .. } | Ev::Gone { .. } | Ev::Detached { .. } | Ev::Panes { .. } => None,
        }
    }
}

/// Una linea de stdout de Etherm. Lo que no se entiende (una version mas nueva con otros
/// avisos, o algo que no es del protocolo) se descarta.
pub fn parse(line: &str) -> Option<Ev> {
    let l = line.trim();
    if l.is_empty() {
        return None;
    }
    match serde_json::from_str::<Ev>(l) {
        Ok(Ev::Gone { .. }) => None,
        Ok(ev) => Some(ev),
        Err(e) => {
            log::debug!("etherm --embed: linea que no se entiende ({e}): {l}");
            None
        }
    }
}

/// Lee los avisos hasta que se cierra stdout (el proceso termino).
pub fn pump(r: impl BufRead, mut emit: impl FnMut(Ev)) {
    for line in r.lines() {
        let Ok(line) = line else { break };
        if let Some(ev) = parse(&line) {
            emit(ev);
        }
    }
}

/// La shell para Etherm: la misma id que las shells locales de Ethereon (ver
/// `terminal::shells`); cualquier otra (o "default") es la de Etherm.
pub fn embed_shell(shell: Option<&str>) -> Option<String> {
    shell.filter(|s| matches!(*s, "pwsh" | "powershell" | "cmd" | "wsl" | "gitbash")).map(str::to_string)
}

/// Las de Etherm: sus settings, copiar, pegar, buscar y su paleta. Aunque Ethereon tenga un
/// atajo igual, adentro de un panel de Etherm las usa Etherm.
const ETHERM_OWN: [&str; 5] = ["Ctrl+,", "Ctrl+C", "Ctrl+V", "Ctrl+F", "Ctrl+Shift+P"];

/// Combinaciones de teclas que Etherm le devuelve a Ethereon, en su formato ("Ctrl+Shift+T",
/// "Ctrl+Tab", "Ctrl+Shift+Arrows"): Etherm las devuelve tal cual (las flechas, con la que se
/// apreto). Sin repetir, sin vacias y sin las de Etherm.
pub fn clean_chords(chords: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in chords {
        let c = c.trim().to_string();
        if !c.is_empty() && !out.contains(&c) && !ETHERM_OWN.iter().any(|o| o.eq_ignore_ascii_case(&c)) {
            out.push(c);
        }
    }
    out
}

/// Donde se escribe un panel recien mudado, hasta que su ventana le diga el lugar.
const PARKED: Rect = [0, 0, 1, 1];

// ---- el proceso

struct Host {
    tx: mpsc::Sender<String>,
    /// El proceso, si lo arranco esta Ethereon (uno adoptado se habla solo por sus tubos).
    child: Option<Arc<Mutex<Child>>>,
    gen: u64,
    /// Ya le dijo `detach`: espera a la version nueva y no se le manda `quit`.
    detached: bool,
}

impl Host {
    fn send(&self, op: &Op) -> bool {
        self.tx.send(op.line()).is_ok()
    }

    /// Le pide que se cierre; si en unos segundos sigue, se lo termina.
    fn quit(self) {
        let _ = self.send(&Op::Quit);
        drop(self.tx); // sin escritor: stdin (o su tubo) se cierra, que tambien es "quit"
        let Some(child) = self.child else { return };
        std::thread::spawn(move || {
            for _ in 0..30 {
                if child.lock().unwrap().try_wait().map(|s| s.is_some()).unwrap_or(true) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let _ = child.lock().unwrap().kill();
        });
    }
}

/// De que ventana es un panel (etiqueta; vacia: uno adoptado que ninguna tomo todavia) y en que
/// proceso de Etherm esta.
#[derive(Debug, Clone, PartialEq)]
struct Pane {
    label: String,
    gen: u64,
}

/// El Etherm de este proceso, los de la version anterior que siguieron durante la
/// actualizacion, de que ventana es cada panel y las teclas que devuelven. Orden de los locks:
/// `host`, `adopted`, `panes`.
#[derive(Default)]
pub struct Embeds {
    /// Donde se abren los paneles nuevos.
    host: Mutex<Option<Host>>,
    /// Los que vienen de antes de actualizar: siguen con sus paneles hasta que se cierra el
    /// ultimo (los nuevos van al de arriba, que es la version instalada).
    adopted: Mutex<Vec<Host>>,
    panes: Mutex<HashMap<u64, Pane>>,
    /// Los que se mudaron a otra ventana (`etherm_pane_handoff`) y esa todavia no tomo.
    pending: Mutex<HashSet<u64>>,
    keys: Mutex<Vec<String>>,
    gen: AtomicU64,
    next: AtomicU64,
    /// Lo que conto cada host adoptado de sus paneles (para `etherm_adopted`).
    alive: Mutex<Vec<Alive>>,
    /// Todavia se esta conectando a los de antes de actualizar.
    adopting: std::sync::atomic::AtomicBool,
    /// Las respuestas a `detach` (tubo -> pid).
    acks: Mutex<HashMap<String, u32>>,
    /// Paneles adoptados cuya shell termino sin Ethereon: al volver a dibujarse (`ready`) se le
    /// avisa a su ventana, que cierra la pestaña como con cualquier shell que termina.
    late_exit: Mutex<HashMap<u64, i64>>,
}

impl Embeds {
    /// El proceso `gen` termino (se leyo hasta el final de lo que escribe): se olvida, con sus
    /// paneles. Devuelve los paneles que tenia, si era uno de estos.
    fn forget(&self, gen: u64) -> Option<Vec<u64>> {
        let gone = {
            let mut host = self.host.lock().unwrap();
            if host.as_ref().is_some_and(|h| h.gen == gen) {
                host.take()
            } else {
                let mut adopted = self.adopted.lock().unwrap();
                adopted.iter().position(|h| h.gen == gen).map(|i| adopted.remove(i))
            }
        };
        let h = gone?;
        let ids = self.drop_panes_of(gen);
        h.quit(); // ya termino: solo lo espera
        Some(ids)
    }

    fn drop_panes_of(&self, gen: u64) -> Vec<u64> {
        let mut panes = self.panes.lock().unwrap();
        let ids: Vec<u64> = panes.iter().filter(|(_, p)| p.gen == gen).map(|(id, _)| *id).collect();
        for id in &ids {
            panes.remove(id);
        }
        self.alive.lock().unwrap().retain(|a| !ids.contains(&a.id));
        ids
    }

    fn owner(&self, id: u64) -> Option<String> {
        self.panes.lock().unwrap().get(&id).map(|p| p.label.clone())
    }

    /// Los paneles de la ventana `label` que no se le estan mudando, que deja de tener: su
    /// pagina volvio a empezar (se recargo) y ya no sabe de ellos.
    fn orphans_of(&self, label: &str) -> Vec<(u64, u64)> {
        let pending = self.pending.lock().unwrap();
        let mut panes = self.panes.lock().unwrap();
        let ids: Vec<(u64, u64)> = panes.iter().filter(|(id, p)| p.label == label && !pending.contains(id)).map(|(id, p)| (*id, p.gen)).collect();
        for (id, _) in &ids {
            panes.remove(id);
        }
        ids
    }

    /// Manda `op` al proceso `gen`.
    fn send_to(&self, gen: u64, op: &Op) {
        let host = self.host.lock().unwrap();
        if let Some(h) = host.as_ref().filter(|h| h.gen == gen) {
            h.send(op);
            return;
        }
        if let Some(h) = self.adopted.lock().unwrap().iter().find(|h| h.gen == gen) {
            h.send(op);
        }
    }

    /// Manda `op`: si es de un panel, al proceso de ese panel; si no, a todos.
    fn send(&self, op: &Op) {
        match op.pane() {
            Some(id) => {
                let gen = self.panes.lock().unwrap().get(&id).map(|p| p.gen);
                if let Some(gen) = gen {
                    self.send_to(gen, op);
                }
            }
            None => {
                let host = self.host.lock().unwrap();
                if let Some(h) = host.as_ref() {
                    h.send(op);
                }
                for h in self.adopted.lock().unwrap().iter() {
                    h.send(op);
                }
            }
        }
    }

    /// Manda `op` sobre el panel `id` si es de la ventana `label`: una ventana a la que ya se
    /// le fue el panel (o que lo solto y lo da por cerrado) no lo toca.
    fn send_owned(&self, label: &str, id: u64, op: &Op) {
        if self.owner(id).as_deref() == Some(label) {
            self.send(op);
        }
    }

    /// Cierra los paneles (ya sacados de `panes`) y los Etherm de antes que se quedaron sin
    /// ninguno.
    fn close_all(&self, ids: &[(u64, u64)]) {
        for (id, gen) in ids {
            self.send_to(*gen, &Op::Close { id: *id });
        }
        self.retire_empty();
    }

    /// Un Etherm de antes de actualizar sin paneles ya no hace falta.
    fn retire_empty(&self) {
        let empty: Vec<Host> = {
            let mut adopted = self.adopted.lock().unwrap();
            let panes = self.panes.lock().unwrap();
            let (empty, keep): (Vec<Host>, Vec<Host>) = std::mem::take(&mut *adopted).into_iter().partition(|h| !h.detached && !panes.values().any(|p| p.gen == h.gen));
            *adopted = keep;
            empty
        };
        for h in empty {
            log::info!("etherm de antes de actualizar sin paneles: se cierra");
            h.quit();
        }
    }
}

#[cfg(windows)]
fn hwnd_of(w: &tauri::WebviewWindow) -> Result<u64, String> {
    w.hwnd().map(|h| h.0 as isize as u64).map_err(|e| format!("no window handle: {e}"))
}

#[cfg(not(windows))]
fn hwnd_of(_: &tauri::WebviewWindow) -> Result<u64, String> {
    Err("Etherm only runs on Windows".into())
}

/// Escribe las ordenes en su hilo: un Etherm trabado no traba los comandos de la interfaz.
fn writer(mut out: impl Write + Send + 'static) -> mpsc::Sender<String> {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in rx {
            if out.write_all(line.as_bytes()).and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    });
    tx
}

/// Lee los avisos del proceso `gen` hasta que termina y se los pasa a la ventana de cada panel.
fn reader(app: &AppHandle, gen: u64, input: impl std::io::Read + Send + 'static) {
    let h = app.clone();
    std::thread::spawn(move || {
        let st = h.state::<Embeds>();
        pump(std::io::BufReader::new(input), |ev| match ev {
            Ev::Detached { pipe, pid } => {
                st.acks.lock().unwrap().insert(pipe, pid);
            }
            Ev::Panes { panes } => {
                {
                    let mut map = st.panes.lock().unwrap();
                    for p in &panes {
                        map.entry(p.id).or_insert(Pane { label: String::new(), gen });
                    }
                }
                st.alive.lock().unwrap().extend(panes);
            }
            // Uno adoptado que todavia ninguna ventana tomo: se anota para cuando la tome.
            Ev::Exit { id, code } if st.owner(id).is_some_and(|l| l.is_empty()) => {
                if let Some(a) = st.alive.lock().unwrap().iter_mut().find(|a| a.id == id) {
                    a.exited = Some(code.unwrap_or(-1));
                }
            }
            ev => match ev.pane() {
                // Con "exit" el panel sigue anotado: la interfaz lo cierra (`close`) al cerrar
                // la pestaña.
                Some(id) => {
                    if let Some(label) = st.owner(id).filter(|l| !l.is_empty()) {
                        let ready = matches!(ev, Ev::Ready { .. });
                        let _ = h.emit_to(label.as_str(), "etherm-embed", &ev);
                        if let Some(code) = ready.then(|| st.late_exit.lock().unwrap().remove(&id)).flatten() {
                            let _ = h.emit_to(label.as_str(), "etherm-embed", &Ev::Exit { id, code: Some(code) });
                        }
                    }
                }
                None => {
                    let _ = h.emit("etherm-embed", &ev);
                }
            },
        });
        log::info!("etherm (proceso {gen}) termino");
        let last = st.next.load(Ordering::SeqCst);
        if let Some(ids) = st.forget(gen) {
            let _ = h.emit("etherm-embed", &Ev::Gone { last, ids });
        }
    });
}

fn spawn(app: &AppHandle, hwnd: u64, gen: u64, keys: Vec<String>) -> Result<Host, String> {
    let exe = path().ok_or("Etherm is not installed")?;
    let mut c = command(&exe);
    c.arg("--embed").arg(hwnd.to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = c.spawn().map_err(|e| format!("could not start Etherm: {e}"))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err("could not talk to Etherm".into());
    };
    log::info!("etherm --embed {hwnd} (pid {})", child.id());
    let tx = writer(stdin);
    reader(app, gen, stdout);
    let host = Host { tx, child: Some(Arc::new(Mutex::new(child))), gen, detached: false };
    host.send(&Op::Keys { chords: keys });
    Ok(host)
}

/// El Etherm de este proceso, arrancandolo si no esta (o si se cayo). `hwnd` es para el
/// argumento de `--embed`: la ventana que lo pidio.
fn ensure<'a>(app: &AppHandle, st: &'a Embeds, hwnd: u64) -> Result<std::sync::MutexGuard<'a, Option<Host>>, String> {
    let mut host = st.host.lock().unwrap();
    // El escritor ya no esta: el proceso murio aunque todavia no se haya leido el final.
    if host.as_ref().is_some_and(|h| !h.send(&Op::Keys { chords: st.keys.lock().unwrap().clone() })) {
        if let Some(old) = host.take() {
            let ids = st.drop_panes_of(old.gen);
            old.quit();
            let _ = app.emit("etherm-embed", &Ev::Gone { last: st.next.load(Ordering::SeqCst), ids });
        }
    }
    if host.is_none() {
        let gen = st.gen.fetch_add(1, Ordering::SeqCst) + 1;
        *host = Some(spawn(app, hwnd, gen, st.keys.lock().unwrap().clone())?);
    }
    Ok(host)
}

/// Se cerro una ventana: sus paneles se fueron con ella (Windows destruye las hijas). Los que
/// se estaban mudando ya cambiaron de ventana antes (`etherm_pane_handoff`).
pub fn window_gone(app: &AppHandle, label: &str) {
    let Some(st) = app.try_state::<Embeds>() else { return };
    let ids: Vec<(u64, u64)> = {
        let mut panes = st.panes.lock().unwrap();
        let ids: Vec<(u64, u64)> = panes.iter().filter(|(_, p)| p.label == label).map(|(id, p)| (*id, p.gen)).collect();
        for (id, _) in &ids {
            panes.remove(id);
        }
        ids
    };
    {
        let mut pending = st.pending.lock().unwrap();
        for (id, _) in &ids {
            pending.remove(id);
        }
    }
    st.close_all(&ids);
}

/// Ethereon se cierra: Etherm tambien (igual se cierra solo al perder stdin). Los que esperan a
/// la version nueva (`detach_all`) siguen.
pub fn quit_all(app: &AppHandle) {
    let Some(st) = app.try_state::<Embeds>() else { return };
    let mut all: Vec<Host> = st.host.lock().unwrap().take().into_iter().collect();
    all.append(&mut st.adopted.lock().unwrap());
    for h in all {
        if !h.detached {
            h.quit();
        }
    }
}

// ---- actualizar sin cortar las shells (ver apps/etherm/src/detach.rs)

/// Cuanto se espera a que cada Etherm conteste `detach`.
const DETACH_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Antes de instalar una actualizacion: cada Etherm con paneles sigue andando con sus shells y
/// espera a la version nueva en sus tubos. Devuelve lo que va en relaunch.json. Uno que no
/// contesta (una version vieja, sin `detach`) se cierra con Ethereon como antes.
pub async fn detach_all(app: &AppHandle) -> Vec<Waiting> {
    let Some(st) = app.try_state::<Embeds>() else { return Vec::new() };
    let Some(owner) = std::env::current_exe().ok().map(|p| p.to_string_lossy().to_string()) else { return Vec::new() };
    let mut asked: Vec<(u64, String)> = Vec::new();
    {
        let host = st.host.lock().unwrap();
        let adopted = st.adopted.lock().unwrap();
        let panes = st.panes.lock().unwrap();
        for h in host.iter().chain(adopted.iter()) {
            if !panes.values().any(|p| p.gen == h.gen) {
                continue;
            }
            let pipe = format!("etherm-adopt-{}", hex(&ethereon_core::vault::random::<8>()));
            if h.send(&Op::Detach { pipe: pipe.clone(), owner: owner.clone() }) {
                asked.push((h.gen, pipe));
            }
        }
    }
    let start = std::time::Instant::now();
    while start.elapsed() < DETACH_WAIT && !asked.iter().all(|(_, p)| st.acks.lock().unwrap().contains_key(p)) {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let acks = std::mem::take(&mut *st.acks.lock().unwrap());
    let mut out = Vec::new();
    let mut host = st.host.lock().unwrap();
    let mut adopted = st.adopted.lock().unwrap();
    for (gen, pipe) in asked {
        let Some(pid) = acks.get(&pipe).copied() else {
            log::warn!("etherm (proceso {gen}) no contesto detach: sus shells se cortan al actualizar");
            continue;
        };
        for h in host.iter_mut().chain(adopted.iter_mut()) {
            if h.gen == gen {
                h.detached = true;
            }
        }
        log::info!("etherm (pid {pid}) sigue durante la actualizacion en {pipe}");
        out.push(Waiting { pipe, pid });
    }
    out
}

/// La instalacion fallo y esta Ethereon sigue: todo vuelve a ser por stdin.
pub fn reattach_all(app: &AppHandle) {
    let Some(st) = app.try_state::<Embeds>() else { return };
    let mut host = st.host.lock().unwrap();
    let mut adopted = st.adopted.lock().unwrap();
    for h in host.iter_mut().chain(adopted.iter_mut()) {
        if h.detached {
            h.detached = false;
            h.send(&Op::Attach);
        }
    }
}

/// En la version nueva, al arrancar: se conecta a los Etherm que siguieron con sus shells.
/// `next`: el ultimo panel de la version anterior (los nuevos van despues, asi un panel viejo
/// nunca se confunde con uno nuevo).
pub fn adopt(app: &AppHandle, waiting: Vec<Waiting>, next: u64) {
    let st = app.state::<Embeds>();
    st.next.fetch_max(next, Ordering::SeqCst);
    if waiting.is_empty() {
        return;
    }
    st.adopting.store(true, Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<Embeds>();
        for w in waiting {
            match connect(&w) {
                Ok((ops, ev)) => {
                    let gen = st.gen.fetch_add(1, Ordering::SeqCst) + 1;
                    let tx = writer(ops);
                    let host = Host { tx, child: None, gen, detached: false };
                    host.send(&Op::Keys { chords: st.keys.lock().unwrap().clone() });
                    st.adopted.lock().unwrap().push(host);
                    reader(&app, gen, ev);
                    log::info!("etherm (pid {}) adoptado con sus paneles", w.pid);
                    // Hasta que cuente sus paneles (lo primero que manda).
                    let start = std::time::Instant::now();
                    while start.elapsed() < std::time::Duration::from_secs(3) && !st.panes.lock().unwrap().values().any(|p| p.gen == gen) {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
                Err(e) => log::warn!("no se pudo volver a conectar con etherm (pid {}): {e}", w.pid),
            }
        }
        st.adopting.store(false, Ordering::SeqCst);
        // Sin ninguno vivo (todas las shells terminaron), no hace falta.
        st.retire_empty();
    });
}

/// Los dos tubos de un host que espera, si es el que dice ser (su pid).
#[cfg(windows)]
fn connect(w: &Waiting) -> Result<(std::fs::File, std::fs::File), String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    if !w.pipe.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err("bad pipe name".into());
    }
    let open = |path: String, write: bool| -> Result<std::fs::File, String> {
        let mut last = String::new();
        for _ in 0..50 {
            match std::fs::OpenOptions::new().write(write).read(!write).open(&path) {
                Ok(f) => {
                    let mut pid = 0u32;
                    let ok = unsafe { GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle()), &mut pid) }.is_ok() && pid == w.pid;
                    return if ok { Ok(f) } else { Err(format!("{path} is not served by pid {}", w.pid)) };
                }
                Err(e) => last = e.to_string(),
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err(format!("{path}: {last}"))
    };
    let ops = open(format!(r"\\.\pipe\{}.ops", w.pipe), true)?;
    let ev = open(format!(r"\\.\pipe\{}.ev", w.pipe), false)?;
    Ok((ops, ev))
}

#[cfg(not(windows))]
fn connect(_: &Waiting) -> Result<(std::fs::File, std::fs::File), String> {
    Err("Etherm only runs on Windows".into())
}

/// El ultimo panel abierto (va en relaunch.json).
pub fn last_pane(app: &AppHandle) -> u64 {
    app.try_state::<Embeds>().map(|st| st.next.load(Ordering::SeqCst)).unwrap_or(0)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn err(e: String) -> ethereon_core::Error {
    ethereon_core::Error::Invalid(e)
}

// ---- comandos (finos: la logica esta arriba)

/// Arranca Etherm antes del primer panel, asi ese tambien abre rapido.
#[tauri::command]
pub fn etherm_host_start(app: AppHandle, window: tauri::WebviewWindow) -> Result<(), ethereon_core::Error> {
    let st = app.state::<Embeds>();
    let hwnd = hwnd_of(&window).map_err(err)?;
    ensure(&app, &st, hwnd).map(|_| ()).map_err(err)
}

/// Un panel nuevo en esta ventana. Devuelve su id (unico en todo el proceso).
#[tauri::command]
pub fn etherm_pane_open(
    app: AppHandle,
    window: tauri::WebviewWindow,
    shell: Option<String>,
    cwd: Option<String>,
    rect: Rect,
    visible: bool,
    focus: bool,
    settings: Option<bool>,
) -> Result<u64, ethereon_core::Error> {
    let st = app.state::<Embeds>();
    let parent = hwnd_of(&window).map_err(err)?;
    let host = ensure(&app, &st, parent).map_err(err)?;
    crate::etherm_focus::track(&window);
    // El foco solo con la ventana adelante: nunca se le saca el teclado a otra app.
    let focus = focus && crate::etherm_focus::window_active(parent);
    let id = st.next.fetch_add(1, Ordering::SeqCst) + 1;
    let gen = host.as_ref().map(|h| h.gen).unwrap_or_default();
    st.panes.lock().unwrap().insert(id, Pane { label: window.label().to_string(), gen });
    let op = Op::Open { id, parent, shell: embed_shell(shell.as_deref()), cwd: cwd.filter(|c| !c.is_empty()), rect, visible, focus, settings: settings.unwrap_or(false) };
    if !host.as_ref().is_some_and(|h| h.send(&op)) {
        st.panes.lock().unwrap().remove(&id);
        return Err(err("Etherm stopped".into()));
    }
    Ok(id)
}

/// Un panel que llego a esta ventana (con su pestaña): pasa a ser hijo de esta y toma su
/// lugar. Error si ya no existe (Etherm se reinicio): la interfaz abre uno nuevo.
#[tauri::command]
pub fn etherm_pane_attach(app: AppHandle, window: tauri::WebviewWindow, id: u64, rect: Rect, visible: bool) -> Result<(), ethereon_core::Error> {
    let st = app.state::<Embeds>();
    let parent = hwnd_of(&window).map_err(err)?;
    crate::etherm_focus::track(&window);
    let gen = {
        let mut panes = st.panes.lock().unwrap();
        let Some(p) = panes.get_mut(&id) else { return Err(err("that Etherm pane is gone".into())) };
        p.label = window.label().to_string();
        p.gen
    };
    st.pending.lock().unwrap().remove(&id);
    {
        let mut alive = st.alive.lock().unwrap();
        if let Some(code) = alive.iter().find(|a| a.id == id).and_then(|a| a.exited) {
            st.late_exit.lock().unwrap().insert(id, code);
        }
        alive.retain(|a| a.id != id);
    }
    st.send_to(gen, &Op::Reparent { id, parent, rect, visible });
    Ok(())
}

/// La pestaña de estos paneles se esta pasando a la ventana `label`: se mudan ya, ocultos,
/// antes de que la ventana de donde salen se pueda cerrar (si era su ultima pestaña) y se los
/// lleve. Si la ventana todavia esta naciendo (la principal, abierta desde la bandeja), la espera.
#[tauri::command]
pub async fn etherm_pane_handoff(app: AppHandle, ids: Vec<u64>, label: String) -> Result<(), ethereon_core::Error> {
    let mut target = app.get_webview_window(&label);
    for _ in 0..50 {
        if target.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        target = app.get_webview_window(&label);
    }
    let target = target.ok_or_else(|| err(format!("no window {label}")))?;
    let parent = hwnd_of(&target).map_err(err)?;
    let st = app.state::<Embeds>();
    for id in ids {
        // Si la otra ventana ya lo tomo (`etherm_pane_attach` llego antes), queda como esta.
        let moved = st.panes.lock().unwrap().get_mut(&id).filter(|p| p.label != label).map(|p| p.label = label.clone()).is_some();
        if moved {
            st.pending.lock().unwrap().insert(id);
            st.send(&Op::Reparent { id, parent, rect: PARKED, visible: false });
        }
    }
    Ok(())
}

/// La pagina de esta ventana empieza (o se recargo): los paneles que tenia ya no los dibuja
/// nadie y se cierran. Los que se le estan mudando quedan: los toma enseguida.
#[tauri::command]
pub fn etherm_window_reset(app: AppHandle, window: tauri::WebviewWindow) {
    let st = app.state::<Embeds>();
    let ids = st.orphans_of(window.label());
    st.close_all(&ids);
}

#[tauri::command]
pub fn etherm_pane_bounds(app: AppHandle, window: tauri::WebviewWindow, id: u64, rect: Rect) {
    app.state::<Embeds>().send_owned(window.label(), id, &Op::Bounds { id, rect });
}

#[tauri::command]
pub fn etherm_pane_visible(app: AppHandle, window: tauri::WebviewWindow, id: u64, visible: bool) {
    app.state::<Embeds>().send_owned(window.label(), id, &Op::Visible { id, visible });
}

#[tauri::command]
pub fn etherm_pane_holes(app: AppHandle, window: tauri::WebviewWindow, id: u64, rects: Vec<Rect>) {
    app.state::<Embeds>().send_owned(window.label(), id, &Op::Holes { id, rects });
}

/// El teclado al panel, solo si esta ventana es la activa (nunca se lo saca a otra app). Se
/// pregunta a Windows y no a `isFocused` de Tauri, que da `false` apenas el WebView o un panel
/// tienen el foco (ver etherm_focus.rs). Etherm lo vuelve a mirar al recibirlo y, si el panel
/// todavia esta oculto, espera a mostrarlo.
#[tauri::command]
pub fn etherm_pane_focus(app: AppHandle, window: tauri::WebviewWindow, id: u64) {
    if hwnd_of(&window).is_ok_and(crate::etherm_focus::window_active) {
        app.state::<Embeds>().send_owned(window.label(), id, &Op::Focus { id });
    }
}

#[tauri::command]
pub fn etherm_pane_blur(app: AppHandle) {
    app.state::<Embeds>().send(&Op::Blur);
}

/// El teclado vuelve al WebView (New tab, un menu o un campo se abrieron con el foco en un panel
/// de Etherm). Desde Rust y no con `setFocus` de JS: ese pide un permiso que la app no tiene y
/// fallaba callado, asi que Enter y las flechas seguian yendo a la terminal.
#[tauri::command]
pub fn etherm_webview_focus(app: AppHandle, window: tauri::WebviewWindow) {
    app.state::<Embeds>().send(&Op::Blur);
    let webview: &tauri::Webview = window.as_ref();
    if let Err(e) = webview.set_focus() {
        log::warn!("no se pudo devolver el foco al WebView: {e}");
    }
}

#[tauri::command]
pub fn etherm_pane_input(app: AppHandle, window: tauri::WebviewWindow, id: u64, text: String) {
    app.state::<Embeds>().send_owned(window.label(), id, &Op::Input { id, text });
}

#[tauri::command]
pub fn etherm_pane_close(app: AppHandle, window: tauri::WebviewWindow, id: u64) {
    let st = app.state::<Embeds>();
    let label = window.label();
    let gen = {
        let mut panes = st.panes.lock().unwrap();
        match panes.get(&id) {
            Some(p) if p.label == label => panes.remove(&id).map(|p| p.gen),
            _ => None,
        }
    };
    if let Some(gen) = gen {
        st.close_all(&[(id, gen)]);
    }
}

/// Las teclas de Ethereon que Etherm le devuelve (de los atajos de Settings). Van al Etherm
/// abierto y al que arranque despues.
#[tauri::command]
pub fn etherm_keys(app: AppHandle, chords: Vec<String>) {
    let st = app.state::<Embeds>();
    let chords = clean_chords(chords);
    {
        let mut keys = st.keys.lock().unwrap();
        if *keys == chords {
            return;
        }
        *keys = chords.clone();
    }
    st.send(&Op::Keys { chords });
}

/// Los paneles que siguieron andando durante la actualizacion y que ninguna ventana tomo
/// todavia (la sesion guardada los vuelve a poner en sus pestañas; los demas van a pestañas
/// nuevas). Espera a que termine de conectarse a ellos.
#[tauri::command]
pub async fn etherm_adopted(app: AppHandle) -> Vec<Alive> {
    let st = app.state::<Embeds>();
    let start = std::time::Instant::now();
    while st.adopting.load(Ordering::SeqCst) && start.elapsed() < std::time::Duration::from_secs(8) {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    let panes = st.panes.lock().unwrap();
    let out: Vec<Alive> = st.alive.lock().unwrap().iter().filter(|a| panes.get(&a.id).is_some_and(|p| p.label.is_empty())).cloned().collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_are_json_lines() {
        let open = Op::Open { id: 7, parent: 0x1234, shell: None, cwd: Some(r"C:\Users\x".into()), rect: [1, 2, 300, 200], visible: true, focus: false, settings: false };
        let l = open.line();
        assert!(l.ends_with('\n') && !l[..l.len() - 1].contains('\n'));
        let v: serde_json::Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["op"], "open");
        assert_eq!(v["id"], 7);
        assert_eq!(v["parent"], 0x1234);
        assert_eq!(v["shell"], serde_json::Value::Null);
        assert_eq!(v["cwd"], r"C:\Users\x");
        assert_eq!(v["rect"], serde_json::json!([1, 2, 300, 200]));
        assert_eq!(v["visible"], true);
        assert_eq!(v["focus"], false);
        assert_eq!(
            Op::Reparent { id: 7, parent: 99, rect: PARKED, visible: false }.line(),
            "{\"op\":\"reparent\",\"id\":7,\"parent\":99,\"rect\":[0,0,1,1],\"visible\":false}\n"
        );
        assert_eq!(Op::Blur.line(), "{\"op\":\"blur\"}\n");
        assert_eq!(Op::Quit.line(), "{\"op\":\"quit\"}\n");
        assert_eq!(Op::Holes { id: 1, rects: vec![] }.line(), "{\"op\":\"holes\",\"id\":1,\"rects\":[]}\n");
        assert_eq!(Op::Keys { chords: vec!["Ctrl+T".into()] }.line(), "{\"op\":\"keys\",\"chords\":[\"Ctrl+T\"]}\n");
        assert_eq!(Op::Input { id: 3, text: "a\"b\n".into() }.line(), "{\"op\":\"input\",\"id\":3,\"text\":\"a\\\"b\\n\"}\n");
        // Ida y vuelta: lo que se manda se vuelve a leer igual (el host falso lo usa).
        assert_eq!(serde_json::from_str::<Op>(&l).unwrap(), open);
        // `settings` solo va cuando es el panel de settings.
        assert!(v.get("settings").is_none());
        let settings = Op::Open { id: 8, parent: 1, shell: None, cwd: None, rect: [0, 0, 10, 10], visible: false, focus: false, settings: true };
        let v: serde_json::Value = serde_json::from_str(&settings.line()).unwrap();
        assert_eq!(v["settings"], true);
    }

    #[test]
    fn events_parse() {
        assert_eq!(parse(r#"{"ev":"hello","version":"0.5.0"}"#), Some(Ev::Hello { version: "0.5.0".into() }));
        assert_eq!(parse(r#"{"ev":"ready","id":3,"hwnd":1234}"#), Some(Ev::Ready { id: 3, hwnd: serde_json::json!(1234) }));
        assert_eq!(parse(r#"  {"ev":"cwd","id":3,"path":"C:\\x"}  "#), Some(Ev::Cwd { id: 3, path: r"C:\x".into() }));
        assert_eq!(parse(r#"{"ev":"key","id":3,"chord":"ctrl+t"}"#), Some(Ev::Key { id: 3, chord: "ctrl+t".into() }));
        assert_eq!(parse(r#"{"ev":"exit","id":3,"code":0}"#), Some(Ev::Exit { id: 3, code: Some(0) }));
        assert_eq!(parse(r#"{"ev":"exit","id":3}"#), Some(Ev::Exit { id: 3, code: None }));
        assert_eq!(parse(r#"{"ev":"error","message":"no d3d"}"#), Some(Ev::Error { id: None, message: "no d3d".into() }));
        assert_eq!(parse(r#"{"ev":"focus","id":9,"extra":true}"#), Some(Ev::Focus { id: 9 }));
        // Lo que no es del protocolo no pasa, y "gone" solo lo dice Ethereon.
        assert_eq!(parse(""), None);
        assert_eq!(parse("hola"), None);
        assert_eq!(parse(r#"{"ev":"nuevo","id":1}"#), None);
        assert_eq!(parse(r#"{"ev":"gone"}"#), None);
        // A la interfaz le llega con "ev".
        assert_eq!(serde_json::to_value(Ev::Gone { last: 3, ids: vec![] }).unwrap(), serde_json::json!({ "ev": "gone", "last": 3 }));
    }

    #[test]
    fn events_know_their_pane() {
        assert_eq!(Ev::Cwd { id: 4, path: "x".into() }.pane(), Some(4));
        assert_eq!(Ev::Exit { id: 5, code: None }.pane(), Some(5));
        assert_eq!(Ev::Error { id: Some(6), message: "m".into() }.pane(), Some(6));
        assert_eq!(Ev::Error { id: None, message: "m".into() }.pane(), None);
        assert_eq!(Ev::Hello { version: "1".into() }.pane(), None);
    }

    #[test]
    fn pump_reads_until_eof() {
        let out = "{\"ev\":\"hello\",\"version\":\"1\"}\nbasura\n{\"ev\":\"bell\",\"id\":2}\n{\"ev\":\"title\",\"id\":2,\"title\":\"pwsh\"}";
        let mut got = vec![];
        pump(std::io::Cursor::new(out), |e| got.push(e));
        assert_eq!(got, vec![Ev::Hello { version: "1".into() }, Ev::Bell { id: 2 }, Ev::Title { id: 2, title: "pwsh".into() }]);
    }

    #[test]
    fn shells_and_chords() {
        assert_eq!(embed_shell(Some("gitbash")).as_deref(), Some("gitbash"));
        assert_eq!(embed_shell(Some("pwsh")).as_deref(), Some("pwsh"));
        assert_eq!(embed_shell(Some("default")), None);
        assert_eq!(embed_shell(Some("rm -rf")), None);
        assert_eq!(embed_shell(None), None);
        assert_eq!(
            clean_chords(vec!["Ctrl+T".into(), " Ctrl+T".into(), "".into(), "Ctrl+Tab".into(), "Ctrl+,".into(), "ctrl+c".into(), "Ctrl+Shift+Arrows".into()]),
            ["Ctrl+T", "Ctrl+Tab", "Ctrl+Shift+Arrows"]
        );
    }

    #[test]
    fn reloaded_windows_lose_their_panes() {
        let st = Embeds::default();
        let p = |l: &str| Pane { label: l.into(), gen: 1 };
        st.panes.lock().unwrap().extend([(1, p("main")), (2, p("main")), (3, p("term-1"))]);
        st.pending.lock().unwrap().insert(2); // se le esta mudando a "main"
        assert_eq!(st.orphans_of("main"), [(1, 1)]);
        assert_eq!(st.owner(2).as_deref(), Some("main"));
        assert_eq!(st.owner(3).as_deref(), Some("term-1"));
        assert!(st.orphans_of("main").is_empty());
    }

    #[test]
    fn panes_belong_to_their_window() {
        let st = Embeds::default();
        st.panes.lock().unwrap().insert(1, Pane { label: "main".into(), gen: 1 });
        assert_eq!(st.owner(1).as_deref(), Some("main"));
        assert_eq!(st.owner(2), None);
        // Sin proceso, mandar no hace nada (ni traba).
        st.send_owned("main", 1, &Op::Focus { id: 1 });
        st.send_owned("term-1", 1, &Op::Focus { id: 1 });
        assert!(st.forget(1).is_none());
    }

    fn host(gen: u64) -> (Host, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel();
        (Host { tx, child: None, gen, detached: false }, rx)
    }

    /// Cada orden de un panel va al Etherm de ese panel; las de todos, a todos. Un Etherm de
    /// antes de actualizar se cierra cuando se cierra su ultimo panel.
    #[test]
    fn ops_go_to_the_pane_s_own_etherm() {
        let st = Embeds::default();
        let (new, new_rx) = host(2);
        let (old, old_rx) = host(1);
        *st.host.lock().unwrap() = Some(new);
        st.adopted.lock().unwrap().push(old);
        st.panes.lock().unwrap().extend([(3, Pane { label: "main".into(), gen: 1 }), (9, Pane { label: "main".into(), gen: 2 })]);
        st.send_owned("main", 3, &Op::Focus { id: 3 });
        st.send_owned("main", 9, &Op::Focus { id: 9 });
        assert_eq!(old_rx.try_recv().unwrap(), Op::Focus { id: 3 }.line());
        assert_eq!(new_rx.try_recv().unwrap(), Op::Focus { id: 9 }.line());
        st.send(&Op::Blur);
        assert_eq!(old_rx.try_recv().unwrap(), Op::Blur.line());
        assert_eq!(new_rx.try_recv().unwrap(), Op::Blur.line());

        // Se cierra el panel viejo: le llega close y despues quit (ya no tiene paneles).
        st.panes.lock().unwrap().remove(&3);
        st.close_all(&[(3, 1)]);
        assert_eq!(old_rx.try_recv().unwrap(), Op::Close { id: 3 }.line());
        assert_eq!(old_rx.try_recv().unwrap(), Op::Quit.line());
        assert!(st.adopted.lock().unwrap().is_empty());
        // El nuevo sigue.
        assert!(st.host.lock().unwrap().is_some());
        assert!(new_rx.try_recv().is_err());
    }

    /// Cuando termina un Etherm se avisa con sus paneles, no con los del otro.
    #[test]
    fn a_dead_etherm_takes_only_its_panes() {
        let st = Embeds::default();
        let (new, _a) = host(2);
        let (old, _b) = host(1);
        *st.host.lock().unwrap() = Some(new);
        st.adopted.lock().unwrap().push(old);
        st.panes.lock().unwrap().extend([(3, Pane { label: "main".into(), gen: 1 }), (4, Pane { label: String::new(), gen: 1 }), (9, Pane { label: "main".into(), gen: 2 })]);
        let mut ids = st.forget(1).unwrap();
        ids.sort();
        assert_eq!(ids, [3, 4]);
        assert_eq!(st.owner(9).as_deref(), Some("main"));
        assert!(st.host.lock().unwrap().is_some());
    }

    #[test]
    fn new_messages_parse() {
        assert_eq!(parse(r#"{"ev":"detached","pipe":"etherm-adopt-1","pid":42}"#), Some(Ev::Detached { pipe: "etherm-adopt-1".into(), pid: 42 }));
        assert_eq!(
            parse(r#"{"ev":"panes","panes":[{"id":3,"cwd":"C:\\x","title":"claude"},{"id":4,"exited":0}]}"#),
            Some(Ev::Panes { panes: vec![Alive { id: 3, cwd: Some(r"C:\x".into()), title: Some("claude".into()), exited: None }, Alive { id: 4, cwd: None, title: None, exited: Some(0) }] })
        );
        assert_eq!(serde_json::from_str::<serde_json::Value>(&Op::Detach { pipe: "p".into(), owner: "C:/e.exe".into() }.line()).unwrap(), serde_json::json!({ "op": "detach", "pipe": "p", "owner": "C:/e.exe" }));
        assert_eq!(Op::Attach.line(), "{\"op\":\"attach\"}\n");
        // "gone" lleva los paneles de ese proceso.
        assert_eq!(serde_json::to_string(&Ev::Gone { last: 9, ids: vec![3] }).unwrap(), r#"{"ev":"gone","last":9,"ids":[3]}"#);
    }
}
