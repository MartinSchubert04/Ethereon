//! Actualizaciones automaticas, como en Haze:
//!
//! 1. Al minuto de arrancar y despues cada tanto (5 minutos por defecto, se cambia en Settings)
//!    mira `latest.json` del ultimo Release de GitHub.
//! 2. Si hay una version nueva, la baja de fondo y verifica la firma.
//! 3. Se instala sola solo si no se pierde nada: sin ventana abierta, con el vault
//!    bloqueado, sin comandos del agente en curso, sin archivos copiandose y con el servidor TFTP
//!    apagado (un switch puede estar bajando su firmware).
//! 4. Si no, la barra de arriba muestra "Update" y la persona decide cuando.
//! 5. Antes de instalar a pedido, cada ventana cuenta que tiene abierto (pestañas, mosaicos,
//!    lo que se veia en cada terminal, donde estaba la ventana) y eso se guarda en el vault.
//!    Con el vault abierto, la version nueva arranca abierta (la clave pasa de una a otra
//!    por `handoff.rs`, sin tocar el disco) y la interfaz lo vuelve a abrir igual.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::AppState;

const FIRST_CHECK: Duration = Duration::from_secs(60);
const IDLE_POLL: Duration = Duration::from_secs(60);
pub const DEFAULT_EVERY_MINS: u64 = 5;
/// Entre un minuto y una semana.
const EVERY_RANGE: std::ops::RangeInclusive<u64> = 1..=7 * 24 * 60;

/// Cada cuanto se busca. Cambiarlo despierta al chequeo periodico para que tome el nuevo
/// valor ya (bajar de 6 h a 5 min no espera las 6 h).
pub struct Every {
    mins: AtomicU64,
    changed: tokio::sync::Notify,
}

impl Every {
    pub fn new(mins: u64) -> Self {
        let mins = if EVERY_RANGE.contains(&mins) { mins } else { DEFAULT_EVERY_MINS };
        Every { mins: AtomicU64::new(mins), changed: tokio::sync::Notify::new() }
    }
    pub fn minutes(&self) -> u64 {
        self.mins.load(Ordering::SeqCst)
    }
}

#[tauri::command]
pub fn update_every_get(app: AppHandle) -> u64 {
    app.state::<AppState>().update_every.minutes()
}

#[tauri::command]
pub fn update_every_set(app: AppHandle, minutes: u64) -> Result<(), ethereon_core::Error> {
    if !EVERY_RANGE.contains(&minutes) {
        return Err(ethereon_core::Error::Invalid("between 1 minute and 7 days".into()));
    }
    let every = &app.state::<AppState>().update_every;
    every.mins.store(minutes, Ordering::SeqCst);
    every.changed.notify_one();
    crate::save_config(&app);
    Ok(())
}

#[derive(Clone, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    /// "downloading" o "ready".
    pub status: String,
}

#[derive(Default)]
pub struct Pending {
    pub info: Option<UpdateInfo>,
    ready: Option<(Update, Vec<u8>)>,
    /// Lo que va contando cada ventana mientras se guarda la sesion.
    parts: Vec<serde_json::Value>,
}

/// Como estaba la app antes de actualizarse, para dejarla igual al volver.
#[derive(Serialize, Deserialize, Default)]
pub struct Relaunch {
    pub show_main: bool,
    /// El tubo donde espera la clave del vault (ver handoff.rs), si estaba abierto.
    #[serde(default)]
    pub handoff: Option<String>,
    /// Los Etherm que siguen con sus shells (Claude Code, lo que este corriendo) y esperan a la
    /// version nueva (ver apps/etherm/src/detach.rs), y el ultimo panel que se abrio.
    #[serde(default)]
    pub etherm: Vec<crate::etherm::Waiting>,
    #[serde(default)]
    pub etherm_last: u64,
}

fn relaunch_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok().map(|d| d.join("relaunch.json"))
}

/// Lo que dejo la version anterior antes de actualizarse (se lee una sola vez).
pub fn take_relaunch(app: &AppHandle) -> Option<Relaunch> {
    let path = relaunch_path(app)?;
    let r = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let _ = std::fs::remove_file(&path);
    r
}

fn set_info(app: &AppHandle, info: Option<UpdateInfo>) {
    app.state::<AppState>().update.lock().unwrap().info = info.clone();
    let _ = app.emit("update", info);
}

pub fn status(app: &AppHandle) -> Option<UpdateInfo> {
    app.state::<AppState>().update.lock().unwrap().info.clone()
}

pub fn start(app: AppHandle) {
    // En desarrollo no: la version de `npm run dev` no esta publicada.
    if cfg!(debug_assertions) {
        return;
    }
    let a = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            if let Err(e) = check_and_download(&a).await {
                log::warn!("no se pudo buscar actualizaciones: {e}");
            }
            // Espera desde el ultimo chequeo; si cambian el intervalo, recalcula con el nuevo.
            let last = tokio::time::Instant::now();
            let every = &a.state::<AppState>().update_every;
            loop {
                let due = last + Duration::from_secs(every.minutes() * 60);
                tokio::select! {
                    _ = tokio::time::sleep_until(due) => break,
                    _ = every.changed.notified() => {}
                }
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(IDLE_POLL).await;
            let ready = app.state::<AppState>().update.lock().unwrap().ready.is_some();
            if ready && is_idle(&app) {
                apply(&app).await;
            }
        }
    });
}

/// "Check for updates" en Settings: lo mismo que el chequeo periodico, pero ya.
pub async fn check_now(app: &AppHandle) -> Result<Option<String>, String> {
    check_and_download(app).await?;
    Ok(status(app).map(|i| i.version))
}

/// Busca la ultima version publicada y la baja. Si ya habia una bajada y salio otra mas nueva,
/// baja la nueva y reemplaza a la anterior: "Update" instala siempre la ultima, no la primera
/// que se encontro (que obligaba a actualizar dos veces).
async fn check_and_download(app: &AppHandle) -> Result<(), String> {
    let had = status(app);
    if had.as_ref().is_some_and(|i| i.status == "downloading") {
        return Ok(());
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let version = update.version.clone();
    if had.as_ref().is_some_and(|i| !is_newer(&version, &i.version)) {
        return Ok(()); // la que ya esta bajada es la ultima
    }
    // Mientras baja la nueva, la anterior sigue lista (el boton no desaparece).
    if had.is_none() {
        set_info(app, Some(UpdateInfo { version: version.clone(), status: "downloading".into() }));
    }
    match update.download(|_, _| {}, || {}).await {
        Ok(bytes) => {
            app.state::<AppState>().update.lock().unwrap().ready = Some((update, bytes));
            set_info(app, Some(UpdateInfo { version, status: "ready".into() }));
            Ok(())
        }
        Err(e) => {
            // se reintenta en el proximo chequeo; si habia una lista, queda esa
            set_info(app, had);
            Err(e.to_string())
        }
    }
}

/// `a` es una version posterior a `b` ("3.1.10" > "3.1.9"; lo que no es numero cuenta 0).
fn is_newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|x| x.parse().unwrap_or(0)).collect()
    };
    parts(a) > parts(b)
}

/// "Update" de la barra o de Settings: antes de instalar mira si salio otra mas nueva desde que
/// se bajo esta, para no instalar una vieja y tener que actualizar de nuevo.
pub async fn update_now(app: &AppHandle) {
    if let Err(e) = check_and_download(app).await {
        log::warn!("no se pudo buscar una version mas nueva antes de actualizar: {e}");
    }
    apply(app).await;
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn newer_compares_numbers_not_text() {
        assert!(is_newer("3.1.10", "3.1.9"));
        assert!(is_newer("3.2.0", "3.1.11"));
        assert!(is_newer("v4.0.0", "3.9.9"));
        assert!(!is_newer("3.1.1", "3.1.1"));
        assert!(!is_newer("3.1.0", "3.1.1"));
    }
}

/// Ninguna ventana abierta: tampoco una de terminales, que se cortarian al reiniciar.
fn is_idle(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    // Si el TFTP esta tomado, se esta prendiendo o apagando ahora.
    let tftp = st.tftp.try_lock().map_or(true, |t| t.is_some());
    let b = &st.broker;
    app.webview_windows().is_empty() && !b.is_unlocked() && !b.busy() && !st.sftps.copying() && !tftp
}

/// Cuanto se espera a que las ventanas cuenten que tienen abierto.
const SESSION_WAIT: Duration = Duration::from_secs(2);

/// Le pide a cada ventana su parte de la sesion y la guarda en el vault. Con el vault
/// bloqueado no hay donde guardarla (ni terminales que valga la pena volver a abrir).
async fn save_session(app: &AppHandle) {
    let state = app.state::<AppState>();
    let windows = app.webview_windows().len();
    if windows == 0 || !state.broker.is_unlocked() {
        return;
    }
    state.update.lock().unwrap().parts.clear();
    let _ = app.emit("session-save", ());
    let start = std::time::Instant::now();
    while start.elapsed() < SESSION_WAIT && state.update.lock().unwrap().parts.len() < windows {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let parts = std::mem::take(&mut state.update.lock().unwrap().parts);
    if parts.is_empty() {
        return;
    }
    if let Err(e) = state.broker.set_ui_session(serde_json::Value::Array(parts)) {
        log::warn!("no se pudo guardar la sesion antes de actualizar: {e}");
    }
}

/// Una ventana cuenta que tiene abierto (respuesta al evento "session-save").
#[tauri::command]
pub fn session_part(state: tauri::State<'_, AppState>, part: serde_json::Value) {
    state.update.lock().unwrap().parts.push(part);
}

/// La sesion de antes de actualizar, una sola vez.
#[tauri::command]
pub fn session_take(state: tauri::State<'_, AppState>) -> Result<Option<serde_json::Value>, ethereon_core::Error> {
    state.broker.take_ui_session()
}

/// Instala lo que se bajo. No vuelve: el instalador cierra la app y la vuelve a abrir.
pub async fn apply(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Some((update, bytes)) = state.update.lock().unwrap().ready.take() else { return };
    let keeper = prepare(app).await;
    spawn_relaunch_watchdog();
    if let Err(e) = update.install(&bytes) {
        if let Some(path) = relaunch_path(app) {
            let _ = std::fs::remove_file(path);
        }
        if let Some((_, mut child)) = keeper {
            let _ = child.kill();
        }
        crate::etherm::reattach_all(app);
        set_info(app, None);
        log::error!("no se pudo actualizar: {e}");
        let _ = app.emit("update-error", format!("The update could not be installed: {e}"));
    }
}

/// Ensayo de una actualizacion, solo en desarrollo con ETHEREON_TEST=1: todo lo de `apply`
/// menos el instalador, y la app termina como si la cerrara el instalador. Al abrirla de nuevo
/// vuelve como despues de actualizar (sesion, vault, shells de Etherm).
#[tauri::command]
pub async fn update_rehearse(app: AppHandle) -> Result<(), String> {
    if !cfg!(debug_assertions) || std::env::var("ETHEREON_TEST").as_deref() != Ok("1") {
        return Err("only in a debug build with ETHEREON_TEST=1".into());
    }
    prepare(&app).await;
    log::info!("ensayo de actualizacion: la app termina");
    std::process::exit(0);
}

/// Lo de antes de instalar: guarda la sesion, deja la clave del vault esperando, pide a Etherm
/// que siga con sus shells, escribe relaunch.json y bloquea el vault. Devuelve la copia que
/// guarda la clave (para cerrarla si la instalacion falla).
async fn prepare(app: &AppHandle) -> Option<(String, std::process::Child)> {
    let state = app.state::<AppState>();
    // Lo que hay que guardar en el vault se guarda antes de pasar la clave.
    save_session(app).await;
    let keeper = state.broker.handoff_key().and_then(crate::handoff::spawn);
    // Las shells de las pestañas de Etherm no se cortan: esperan a la version nueva.
    let etherm = crate::etherm::detach_all(app).await;
    let relaunch = Relaunch {
        show_main: app.get_webview_window("main").is_some(),
        handoff: keeper.as_ref().map(|k| k.0.clone()),
        etherm,
        etherm_last: crate::etherm::last_pane(app),
    };
    if let (Some(path), Ok(json)) = (relaunch_path(app), serde_json::to_vec(&relaunch)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json);
    }
    crate::save_config(app);
    state.broker.lock().await;
    keeper
}

/// Respaldo por si el instalador no vuelve a abrir la app (lo hace "como el usuario del
/// escritorio" y eso puede fallar, por ejemplo en una sesion remota desconectada). Un
/// PowerShell oculto espera a que se reemplace el ejecutable y, si Ethereon no arranco
/// sola, la abre con los mismos argumentos.
fn spawn_relaunch_watchdog() {
    let Ok(exe) = std::env::current_exe() else { return };
    let args: Vec<String> = std::env::args().skip(1).map(|a| format!("'{}'", a.replace('\'', "''"))).collect();
    let exe_ps = exe.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$exe = '{exe_ps}'; $antes = (Get-Item $exe).LastWriteTime; \
         for ($i = 0; $i -lt 120; $i++) {{ \
           Start-Sleep 1; \
           if ((Get-Item $exe -ErrorAction SilentlyContinue).LastWriteTime -ne $antes) {{ break }} \
         }}; \
         Start-Sleep 6; \
         if (-not (Get-Process | Where-Object {{ $_.Path -eq $exe }})) {{ Start-Process $exe {} }}",
        if args.is_empty() { String::new() } else { format!("-ArgumentList {}", args.join(",")) }
    );
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Solo CREATE_NO_WINDOW: con DETACHED_PROCESS PowerShell se cierra sin hacer nada.
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd.spawn();
}
