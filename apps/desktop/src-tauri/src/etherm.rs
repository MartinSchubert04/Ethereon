//! Etherm, la terminal nativa (apps/etherm), adentro de Ethereon: una pestaña como las de
//! PowerShell o Git Bash, pero dibujada por Etherm. Etherm no recibe nada del vault: solo una
//! shell local y una carpeta. Desde Ethereon no se abre como ventana aparte (esa se abre desde
//! su propio exe), salvo la de configurarla (`etherm --settings`, Settings → Etherm).
//!
//! Donde esta: al lado de ethereon.exe (el instalador de Ethereon la trae; en desarrollo,
//! `cargo build -p etherm` la deja en el mismo target/) o la que se instala sola, en
//! %LOCALAPPDATA%\Programs\Etherm. En desarrollo, `ETHEREON_ETHERM` apunta a otra (por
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
    let installed = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Programs\Etherm\etherm.exe"));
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

/// Abre la ventana de settings de Etherm (`etherm --settings`): lo que se cambia ahi va a
/// etherm.toml y lo toman tambien los paneles abiertos. Cerrar settings cierra la ventana.
#[tauri::command]
pub fn etherm_settings() -> Result<(), String> {
    let exe = path().ok_or("Etherm is not installed")?;
    command(&exe).arg("--settings").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("Could not open Etherm: {e}"))?;
    Ok(())
}

// ---- protocolo

/// x, y, ancho, alto.
pub type Rect = [i32; 4];

/// Lo que Ethereon le pide a Etherm. `parent` es el HWND de la ventana de Ethereon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    Open { id: u64, parent: u64, shell: Option<String>, cwd: Option<String>, rect: Rect, visible: bool, focus: bool },
    Reparent { id: u64, parent: u64, rect: Rect, visible: bool },
    Bounds { id: u64, rect: Rect },
    Visible { id: u64, visible: bool },
    Holes { id: u64, rects: Vec<Rect> },
    Focus { id: u64 },
    Blur,
    Input { id: u64, text: String },
    Keys { chords: Vec<String> },
    Close { id: u64 },
    Quit,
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
    /// last: el ultimo panel que se abrio en ese proceso (los que vengan despues son del
    /// proceso nuevo y siguen vivos).
    Gone {
        #[serde(default)]
        last: u64,
    },
}

impl Ev {
    /// El panel del aviso (los de todo el proceso no tienen).
    pub fn pane(&self) -> Option<u64> {
        match self {
            Ev::Ready { id, .. } | Ev::Title { id, .. } | Ev::Cwd { id, .. } | Ev::Focus { id } | Ev::Key { id, .. } | Ev::Bell { id } | Ev::Exit { id, .. } => Some(*id),
            Ev::Error { id, .. } => *id,
            Ev::Hello { .. } | Ev::Gone { .. } => None,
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
    child: Arc<Mutex<Child>>,
    gen: u64,
}

impl Host {
    fn send(&self, op: &Op) -> bool {
        self.tx.send(op.line()).is_ok()
    }

    /// Le pide que se cierre; si en unos segundos sigue, se lo termina.
    fn quit(self) {
        let _ = self.send(&Op::Quit);
        drop(self.tx); // sin escritor: stdin se cierra, que tambien es "quit"
        let child = self.child;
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

/// El Etherm de este proceso, de que ventana es cada panel (por etiqueta) y las teclas que
/// devuelve. Orden de los locks: `host` antes que `panes`.
#[derive(Default)]
pub struct Embeds {
    host: Mutex<Option<Host>>,
    panes: Mutex<HashMap<u64, String>>,
    /// Los que se mudaron a otra ventana (`etherm_pane_handoff`) y esa todavia no tomo.
    pending: Mutex<HashSet<u64>>,
    keys: Mutex<Vec<String>>,
    gen: AtomicU64,
    next: AtomicU64,
}

impl Embeds {
    /// El proceso termino (se leyo hasta el final de su stdout): se olvida, si es el mismo, y
    /// sus paneles con el.
    fn forget(&self, gen: u64) -> bool {
        let gone = {
            let mut host = self.host.lock().unwrap();
            if host.as_ref().is_some_and(|h| h.gen == gen) {
                self.panes.lock().unwrap().clear();
                host.take()
            } else {
                None
            }
        };
        let was = gone.is_some();
        if let Some(h) = gone {
            h.quit(); // ya termino: solo lo espera
        }
        was
    }

    fn owner(&self, id: u64) -> Option<String> {
        self.panes.lock().unwrap().get(&id).cloned()
    }

    /// Los paneles de la ventana `label` que no se le estan mudando, que deja de tener: su
    /// pagina volvio a empezar (se recargo) y ya no sabe de ellos.
    fn orphans_of(&self, label: &str) -> Vec<u64> {
        let pending = self.pending.lock().unwrap();
        let mut panes = self.panes.lock().unwrap();
        let ids: Vec<u64> = panes.iter().filter(|(id, l)| *l == label && !pending.contains(id)).map(|(id, _)| *id).collect();
        for id in &ids {
            panes.remove(id);
        }
        ids
    }

    /// Manda `op` si hay proceso. Sin proceso no hay paneles: no hay nada que hacer.
    fn send(&self, op: &Op) {
        if let Some(h) = self.host.lock().unwrap().as_ref() {
            h.send(op);
        }
    }

    /// Manda `op` sobre el panel `id` si es de la ventana `label`: una ventana a la que ya se
    /// le fue el panel (o que lo solto y lo da por cerrado) no lo toca.
    fn send_owned(&self, label: &str, id: u64, op: &Op) {
        if self.owner(id).as_deref() == Some(label) {
            self.send(op);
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
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err("could not talk to Etherm".into());
    };
    log::info!("etherm --embed {hwnd} (pid {})", child.id());

    // Escribe en su hilo: un Etherm trabado no traba los comandos de la interfaz.
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in rx {
            if stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).is_err() {
                break;
            }
        }
    });
    let h = app.clone();
    std::thread::spawn(move || {
        let st = h.state::<Embeds>();
        pump(std::io::BufReader::new(stdout), |ev| {
            // A la ventana de su panel; lo que no es de un panel, a todas.
            match ev.pane() {
                // Con "exit" el panel sigue anotado: la interfaz lo cierra (`close`) al cerrar
                // la pestaña.
                Some(id) => {
                    if let Some(label) = st.owner(id) {
                        let _ = h.emit_to(label.as_str(), "etherm-embed", &ev);
                    }
                }
                None => {
                    let _ = h.emit("etherm-embed", &ev);
                }
            }
        });
        log::info!("etherm --embed termino");
        let last = st.next.load(Ordering::SeqCst);
        if st.forget(gen) {
            let _ = h.emit("etherm-embed", &Ev::Gone { last });
        }
    });
    let host = Host { tx, child: Arc::new(Mutex::new(child)), gen };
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
            st.panes.lock().unwrap().clear();
            old.quit();
            let _ = app.emit("etherm-embed", &Ev::Gone { last: st.next.load(Ordering::SeqCst) });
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
    let ids: Vec<u64> = {
        let mut panes = st.panes.lock().unwrap();
        let ids: Vec<u64> = panes.iter().filter(|(_, l)| *l == label).map(|(id, _)| *id).collect();
        for id in &ids {
            panes.remove(id);
        }
        ids
    };
    let mut pending = st.pending.lock().unwrap();
    for id in ids {
        pending.remove(&id);
        st.send(&Op::Close { id });
    }
}

/// Ethereon se cierra: Etherm tambien (igual se cierra solo al perder stdin).
pub fn quit_all(app: &AppHandle) {
    let Some(st) = app.try_state::<Embeds>() else { return };
    let h = st.host.lock().unwrap().take();
    if let Some(h) = h {
        h.quit();
    }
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
) -> Result<u64, ethereon_core::Error> {
    let st = app.state::<Embeds>();
    let parent = hwnd_of(&window).map_err(err)?;
    let host = ensure(&app, &st, parent).map_err(err)?;
    let id = st.next.fetch_add(1, Ordering::SeqCst) + 1;
    st.panes.lock().unwrap().insert(id, window.label().to_string());
    let op = Op::Open { id, parent, shell: embed_shell(shell.as_deref()), cwd: cwd.filter(|c| !c.is_empty()), rect, visible, focus };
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
    let host = st.host.lock().unwrap();
    let Some(h) = host.as_ref() else { return Err(err("Etherm stopped".into())) };
    {
        let mut panes = st.panes.lock().unwrap();
        let Some(owner) = panes.get_mut(&id) else { return Err(err("that Etherm pane is gone".into())) };
        *owner = window.label().to_string();
    }
    st.pending.lock().unwrap().remove(&id);
    h.send(&Op::Reparent { id, parent, rect, visible });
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
        let moved = st.panes.lock().unwrap().get_mut(&id).filter(|o| **o != label).map(|o| *o = label.clone()).is_some();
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
    for id in st.orphans_of(window.label()) {
        st.send(&Op::Close { id });
    }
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

#[tauri::command]
pub fn etherm_pane_focus(app: AppHandle, window: tauri::WebviewWindow, id: u64) {
    app.state::<Embeds>().send_owned(window.label(), id, &Op::Focus { id });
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
    let mine = {
        let mut panes = st.panes.lock().unwrap();
        let mine = panes.get(&id).is_some_and(|l| l == label);
        if mine {
            panes.remove(&id);
        }
        mine
    };
    if mine {
        st.send(&Op::Close { id });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_are_json_lines() {
        let open = Op::Open { id: 7, parent: 0x1234, shell: None, cwd: Some(r"C:\Users\x".into()), rect: [1, 2, 300, 200], visible: true, focus: false };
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
        assert_eq!(serde_json::to_value(Ev::Gone { last: 3 }).unwrap(), serde_json::json!({ "ev": "gone", "last": 3 }));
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
        st.panes.lock().unwrap().extend([(1, "main".to_string()), (2, "main".to_string()), (3, "term-1".to_string())]);
        st.pending.lock().unwrap().insert(2); // se le esta mudando a "main"
        assert_eq!(st.orphans_of("main"), [1]);
        assert_eq!(st.owner(2).as_deref(), Some("main"));
        assert_eq!(st.owner(3).as_deref(), Some("term-1"));
        assert!(st.orphans_of("main").is_empty());
    }

    #[test]
    fn panes_belong_to_their_window() {
        let st = Embeds::default();
        st.panes.lock().unwrap().insert(1, "main".into());
        assert_eq!(st.owner(1).as_deref(), Some("main"));
        assert_eq!(st.owner(2), None);
        // Sin proceso, mandar no hace nada (ni traba).
        st.send_owned("main", 1, &Op::Focus { id: 1 });
        st.send_owned("term-1", 1, &Op::Focus { id: 1 });
        assert!(!st.forget(1));
    }
}
