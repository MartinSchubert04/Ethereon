//! App de escritorio: aloja el broker, el servidor MCP y la bandeja. La ventana es
//! descartable: al cerrarla se destruye el WebView entero y queda solo el proceso Rust.

mod commands;
mod etherm;
mod etherm_focus;
mod files;
pub mod handoff;
mod fonts;
mod hotkey;
mod logfile;
mod owner;
mod remember;
mod sound;
mod terminal;
mod updater;
mod window;
mod window_edge;

pub use window::show_main;

use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, Wry};
use tauri_plugin_notification::NotificationExt;
use ethereon_core::{Broker, Notifier};

pub const DEFAULT_PORT: u16 = 47321;

/// Lo que no va en el vault: hace falta antes de desbloquearlo, o no afecta la seguridad.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    pub port: u16,
    pub window: Option<window::WindowBox>,
    /// Atajo global para traer la ventana (None = apagado).
    pub hotkey: Option<String>,
    /// Donde abre la carpeta del Explorador el atajo: "wt" o "tab".
    pub open_in: String,
    /// Vidrio de Windows detras de las ventanas (la opacidad de los temas esta por debajo
    /// del 100 %). Hace falta al crearlas, antes de que cargue la interfaz.
    pub glass: bool,
    /// Cada cuantos minutos busca una version nueva (ver updater.rs). No afecta la seguridad:
    /// lo que se baja tiene que venir firmado igual.
    pub update_every_mins: u64,
}

impl Default for LocalConfig {
    fn default() -> Self {
        LocalConfig {
            port: DEFAULT_PORT,
            window: None,
            hotkey: Some(hotkey::DEFAULT.into()),
            open_in: "wt".into(),
            glass: false,
            update_every_mins: updater::DEFAULT_EVERY_MINS,
        }
    }
}

/// Guarda `config.json` con la ventana como quedo. El puerto se respeta tal como estaba
/// en el archivo (no el de `ETHEREON_PORT`).
pub fn save_config(app: &AppHandle) {
    // Dos ventanas pueden guardar a la vez (mover una mientras se cierra la otra).
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let st = app.state::<AppState>();
    let path = st.broker.dir().join("config.json");
    let Some(mut cfg) = config_to_update(&path) else { return };
    cfg.window = *st.window.lock().unwrap();
    cfg.hotkey = st.hotkey.combo.lock().unwrap().clone();
    cfg.open_in = st.hotkey.open_in.lock().unwrap().clone();
    cfg.glass = st.glass.load(std::sync::atomic::Ordering::SeqCst);
    cfg.update_every_mins = st.update_every.minutes();
    if let Err(e) = ethereon_core::disk::replace(&path, &serde_json::to_vec_pretty(&cfg).unwrap()) {
        log::warn!("no se pudo guardar config.json: {e}");
    }
}

/// Lo que dice `config.json` para cambiarle algo; sin archivo (o con uno que no se entiende), los
/// valores por defecto. `None` si esta pero no se pudo leer (otro programa lo tiene tomado): ahi
/// no se guarda, para no perder el puerto y lo demas.
fn config_to_update(path: &std::path::Path) -> Option<LocalConfig> {
    match std::fs::read(path) {
        Ok(b) => Some(serde_json::from_slice(&b).unwrap_or_default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(LocalConfig::default()),
        Err(e) => {
            log::warn!("config.json no se pudo leer, no se guarda: {e}");
            None
        }
    }
}

pub struct AppState {
    pub broker: Arc<Broker>,
    pub config: LocalConfig,
    pub mcp_error: Mutex<Option<String>>,
    pub terms: terminal::Terms,
    pub sftps: files::Sftps,
    pub windows: owner::Windows,
    /// El servidor TFTP, si esta prendido (ver `files::tftp_start`).
    pub tftp: tokio::sync::Mutex<Option<ethereon_core::tftp::TftpServer>>,
    pub hotkey: hotkey::HotkeyState,
    pub window: Mutex<Option<window::WindowBox>>,
    pub glass: std::sync::atomic::AtomicBool,
    pub update: Mutex<updater::Pending>,
    pub update_every: updater::Every,
    tray: Mutex<Option<TrayItems>>,
}

struct TrayItems {
    agent: CheckMenuItem<Wry>,
    lock: MenuItem<Wry>,
    tray: tauri::tray::TrayIcon,
}

struct UiNotifier(AppHandle);

impl Notifier for UiNotifier {
    fn event(&self, name: &str, payload: serde_json::Value) {
        let _ = self.0.emit(name, payload);
        if matches!(name, "vault" | "approvals" | "data") {
            let h = self.0.clone();
            // Fuera del lock del broker: la bandeja vuelve a preguntarle el estado.
            tauri::async_runtime::spawn(async move { refresh_tray(&h) });
        }
    }
    fn notify(&self, title: &str, body: &str, view: &str) {
        // La vista viaja con la notificacion: al tocarla, `on_notification_tap` la abre.
        let _ = self.0.notification().builder().title(title).body(body).extra("view", view).show();
    }
    fn sound(&self, name: &str, volume: u8) {
        sound::play(name, volume);
    }
}

/// Tocar una notificacion trae la principal adelante, en la vista que dice la notificacion.
/// Solo al tocarla: que llegue una aprobacion no le saca el foco a lo que se este usando.
/// En Windows el toque se recibe mientras el toast esta en pantalla, no desde el Centro de
/// actividades.
fn on_notification_tap(app: &AppHandle) {
    let h = app.clone();
    let _ = app.notification().on_action(move |p| {
        if p.action_id() != "tap" {
            return;
        }
        let view = p
            .notification()
            .and_then(|n| n.extra().get("view").and_then(|v| v.as_str()).map(str::to_string))
            .unwrap_or_default();
        let h2 = h.clone();
        let _ = h.run_on_main_thread(move || window::raise(&h2, &view));
    });
}

/// `ETHEREON_DATA_DIR` permite probar con otro vault sin tocar el de verdad.
fn data_dir(app: &AppHandle) -> PathBuf {
    match std::env::var_os("ETHEREON_DATA_DIR") {
        Some(d) => PathBuf::from(d),
        None => app.path().app_data_dir().expect("sin carpeta de datos"),
    }
}

/// Crear ventanas desde el hilo del menu de la bandeja traba Windows: se difiere.
fn defer(app: &AppHandle, f: fn(&AppHandle)) {
    let h = app.clone();
    tauri::async_runtime::spawn(async move {
        let h2 = h.clone();
        let _ = h.run_on_main_thread(move || f(&h2));
    });
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Ethereon", true, None::<&str>)?;
    let agent = CheckMenuItem::with_id(app, "agent", "Agent access", true, false, None::<&str>)?;
    let lock = MenuItem::with_id(app, "lock", "Lock vault", false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &sep1, &agent, &lock, &sep2, &quit])?;
    let tray = TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().cloned().unwrap())
        .tooltip("Ethereon")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => defer(app, show_main),
            "agent" => {
                let b = app.state::<AppState>().broker.clone();
                let on = !b.agent_enabled();
                let _ = b.set_agent_enabled(on);
                refresh_tray(app);
            }
            "lock" => {
                let b = app.state::<AppState>().broker.clone();
                tauri::async_runtime::spawn(async move { b.lock().await });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                defer(tray.app_handle(), show_main);
            }
        })
        .build(app)?;
    *app.state::<AppState>().tray.lock().unwrap() = Some(TrayItems { agent, lock, tray });
    refresh_tray(app);
    Ok(())
}

fn refresh_tray(app: &AppHandle) {
    let st = app.state::<AppState>();
    let unlocked = st.broker.is_unlocked();
    let agent = unlocked && st.broker.agent_enabled();
    let waiting = st.broker.approvals().len();
    let guard = st.tray.lock().unwrap();
    if let Some(t) = guard.as_ref() {
        let _ = t.agent.set_enabled(unlocked);
        let _ = t.agent.set_checked(agent);
        let _ = t.lock.set_enabled(unlocked);
        let tip = match (unlocked, agent, waiting) {
            (false, _, _) => "Ethereon: locked".to_string(),
            (true, false, _) => "Ethereon: agent access off".to_string(),
            (true, true, 0) => "Ethereon: ready".to_string(),
            (true, true, n) => format!("Ethereon: {n} waiting for approval"),
        };
        let _ = t.tray.set_tooltip(Some(&tip));
    }
}

/// Las variables `WEBVIEW2_*` abren el navegador de la interfaz a otros programas (el puerto de
/// depuracion, por ejemplo): en la app instalada y con el vault de verdad no se aceptan. `data` es
/// `ETHEREON_DATA_DIR`: una copia de prueba, con otro vault, las sigue usando.
fn webview_vars_allowed(debug: bool, data: Option<&std::path::Path>, real: Option<&std::path::Path>) -> bool {
    let full = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    debug || data.is_some_and(|d| real.map_or(true, |r| full(d) != full(r)))
}

fn drop_webview_vars() {
    let data = std::env::var_os("ETHEREON_DATA_DIR").map(PathBuf::from);
    let real = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("app.ethereon.ssh"));
    if webview_vars_allowed(cfg!(debug_assertions), data.as_deref(), real.as_deref()) {
        return;
    }
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("WEBVIEW2_") {
            std::env::remove_var(k);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    drop_webview_vars();
    let mut builder = tauri::Builder::default();
    // Una copia de prueba (con su propio vault, ver data_dir) corre al lado de la de verdad:
    // si no, se la pasa a la que ya esta abierta y se cierra.
    if std::env::var_os("ETHEREON_DATA_DIR").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .manage(window::PendingTabs::default())
        .manage(etherm::Embeds::default())
        // Los paneles de Etherm, las terminales y los archivos de una ventana se van con ella (ver
        // etherm.rs y owner.rs).
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::Destroyed = e {
                etherm::window_gone(w.app_handle(), w.label());
                if let Some(st) = w.app_handle().try_state::<AppState>() {
                    st.windows.close(w.label());
                    st.terms.window_gone(w.label());
                    st.sftps.window_gone(w.label());
                }
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();
            let dir = data_dir(&handle);
            let _ = std::fs::create_dir_all(&dir);
            logfile::start(&dir);
            let cfg_path = dir.join("config.json");
            let mut config: LocalConfig =
                std::fs::read(&cfg_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            if let Some(p) = std::env::var("ETHEREON_PORT").ok().and_then(|p| p.parse().ok()) {
                config.port = p;
            }
            if !cfg_path.exists() {
                let _ = std::fs::write(&cfg_path, serde_json::to_vec_pretty(&config).unwrap());
            }
            // Antes que el broker: las notificaciones mostradas sin nadie escuchando no avisan
            // si se las toca.
            on_notification_tap(&handle);
            let broker = Broker::new(dir, Arc::new(UiNotifier(handle.clone())));
            app.manage(AppState {
                broker: broker.clone(),
                config: config.clone(),
                mcp_error: Mutex::new(None),
                terms: Default::default(),
                sftps: Default::default(),
                windows: Default::default(),
                tftp: Default::default(),
                hotkey: hotkey::HotkeyState {
                    combo: Mutex::new(config.hotkey.clone()),
                    pending: Default::default(),
                    open_in: Mutex::new(config.open_in.clone()),
                },
                window: Mutex::new(config.window),
                glass: std::sync::atomic::AtomicBool::new(config.glass),
                update: Mutex::new(Default::default()),
                update_every: updater::Every::new(config.update_every_mins),
                tray: Mutex::new(None),
            });

            tauri::async_runtime::spawn(broker.clone().maintenance_loop());
            // MCP solo en 127.0.0.1: nada de afuera de la PC llega (el modo servidor es otra etapa).
            let h = handle.clone();
            tauri::async_runtime::spawn(async move {
                let addr = SocketAddr::from(([127, 0, 0, 1], config.port));
                ethereon_core::mcp::keep_serving(broker, addr, std::time::Duration::from_secs(2), |state| {
                    let was = std::mem::replace(&mut *h.state::<AppState>().mcp_error.lock().unwrap(), state.clone());
                    if was == state {
                        return; // sigue igual que en el intento anterior
                    }
                    match state {
                        Some(msg) => log::error!("{msg}"),
                        None => log::info!("MCP escuchando otra vez en {addr}"),
                    }
                    let _ = h.emit("data", ());
                })
                .await;
            });

            build_tray(&handle)?;
            // Si otra app ya usa el atajo, Ethereon arranca igual y lo avisa en Settings.
            if let Err(e) = hotkey::register(&handle, config.hotkey.as_deref()) {
                log::warn!("{e}");
            }
            updater::start(handle.clone());
            // Despues de una actualizacion vuelve como estaba; si no, respeta --hidden
            // (el arranque con Windows).
            let relaunch = updater::take_relaunch(&handle);
            // Las shells de Etherm que siguieron andando durante la actualizacion.
            if let Some(r) = relaunch.as_ref() {
                etherm::adopt(&handle, r.etherm.clone(), r.etherm_last);
            }
            // Se actualizo con el vault abierto: vuelve abierto (ver handoff.rs).
            if let Some(pipe) = relaunch.as_ref().and_then(|r| r.handoff.as_deref()) {
                match handoff::take(pipe).map(|k| handle.state::<AppState>().broker.unlock_with_key(k)) {
                    Some(Ok(())) => log::info!("vault abierto despues de actualizar"),
                    Some(Err(e)) => log::warn!("no se pudo abrir el vault con la clave de la version anterior: {e}"),
                    None => log::warn!("la version anterior no paso la clave del vault"),
                }
            }
            // Sin pedir la contrasena al arrancar (ver remember.rs).
            let st = handle.state::<AppState>();
            if !st.broker.is_unlocked() && remember::is_on(st.broker.dir()) {
                remember::open_at_start(st.broker.dir(), |k| st.broker.unlock_with_key(k));
            }
            // Las copias que guardaron la clave ya terminaron (o terminan enseguida).
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(5));
                handoff::clean_copies();
            });
            let show = match relaunch {
                Some(r) => r.show_main,
                None => !std::env::args().any(|a| a == "--hidden"),
            };
            if show {
                show_main(&handle);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::status,
            commands::vault_create,
            commands::vault_unlock,
            commands::vault_copies,
            commands::vault_restore_copy,
            commands::vault_lock,
            commands::vault_change_password,
            commands::start_password_get,
            commands::start_password_set,
            commands::touch,
            commands::snapshot,
            commands::host_save,
            commands::host_move,
            commands::host_delete,
            commands::host_test,
            commands::host_diagnose,
            files::tftp_start,
            files::tftp_stop,
            files::tftp_status,
            commands::host_trace,
            commands::trace_all,
            commands::serial_ports,
            commands::open_link,
            updater::session_part,
            updater::session_take,
            commands::host_trust,
            commands::cred_save,
            commands::cred_delete,
            commands::group_save,
            commands::group_delete,
            commands::denylist_save,
            commands::settings_save,
            commands::sound_play,
            commands::agent_set,
            commands::device_create,
            commands::device_revoke,
            commands::device_delete,
            commands::approvals_list,
            commands::approval_resolve,
            commands::inspect_windows_list,
            commands::inspect_window_close,
            commands::inspect_windows_open,
            commands::alerts_list,
            commands::alert_dismiss,
            commands::policy_test,
            commands::audit_search,
            commands::audit_verify,
            commands::audit_export,
            commands::import_ssh_config,
            commands::import_key_file,
            commands::import_bitwarden,
            commands::import_detect,
            commands::import_auto,
            commands::export_data,
            commands::settings_export,
            commands::settings_import,
            commands::reveal_secret,
            commands::reveal_unlocked,
            commands::backup_vault,
            commands::app_version,
            commands::update_status,
            commands::update_check,
            commands::update_now,
            updater::update_every_get,
            updater::update_every_set,
            terminal::term_open,
            terminal::term_write,
            terminal::term_break,
            terminal::term_resize,
            terminal::term_close,
            terminal::term_detach,
            terminal::term_attach,
            terminal::term_paste_image,
            terminal::term_paste_image_local,
            terminal::shell_history,
            terminal::clipboard_has_image,
            terminal::term_paste_files,
            window::term_window_open,
            window::term_window_take,
            window::term_windows,
            window::term_window_give,
            window::main_window_show,
            window::raise_take,
            window::window_at,
            window::drag_hover,
            window::window_glass,
            window_edge::window_edge,
            window::window_test_mode,
            terminal::term_open_local,
            terminal::local_shells,
            etherm::etherm_info,
            etherm::etherm_host_start,
            etherm::etherm_window_reset,
            etherm::etherm_pane_open,
            etherm::etherm_pane_attach,
            etherm::etherm_pane_handoff,
            etherm::etherm_pane_bounds,
            etherm::etherm_pane_visible,
            etherm::etherm_pane_holes,
            etherm::etherm_pane_focus,
            etherm::etherm_pane_blur,
            etherm::etherm_webview_focus,
            etherm::etherm_pane_input,
            etherm::etherm_pane_close,
            etherm::etherm_keys,
            etherm::etherm_adopted,
            updater::update_rehearse,
            fonts::system_fonts,
            fonts::wt_font,
            hotkey::take_open_here,
            hotkey::hotkey_get,
            hotkey::hotkey_set,
            hotkey::open_in_get,
            hotkey::open_in_set,
            files::sftp_open,
            files::sftp_close,
            files::sftp_list,
            files::sftp_realpath,
            files::sftp_mkdir,
            files::sftp_rename,
            files::sftp_remove,
            files::files_transfer,
            files::sftp_cancel,
            files::local_home,
            files::local_list,
            files::local_mkdir,
            files::local_rename,
            files::local_remove,
        ])
        .build(tauri::generate_context!())
        .expect("no se pudo iniciar Ethereon")
        .run(|app, e| {
            // Cerrar la ventana no cierra la app: el broker sigue en la bandeja.
            match e {
                RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
                RunEvent::Exit => {
                    save_config(app);
                    etherm::quit_all(app);
                    let b = app.state::<AppState>().broker.clone();
                    tauri::async_runtime::block_on(b.lock());
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_vars_only_in_a_test_copy() {
        let (tmp, home) = (std::env::temp_dir(), PathBuf::from("C:/no/existe"));
        assert!(!webview_vars_allowed(false, None, Some(&home)));
        assert!(webview_vars_allowed(false, Some(&tmp), Some(&home)));
        // La carpeta de verdad, escrita de otra forma.
        assert!(!webview_vars_allowed(false, Some(&tmp.join(".")), Some(&tmp)));
        assert!(webview_vars_allowed(true, None, Some(&home)));
    }

    /// Guardar la ventana no pierde el puerto; y si el archivo esta pero no se puede leer, no se
    /// guarda encima.
    #[test]
    fn an_unreadable_config_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("ethereon-config-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder.json")).unwrap();
        assert_eq!(config_to_update(&dir.join("none.json")).unwrap().port, DEFAULT_PORT);
        std::fs::write(dir.join("config.json"), br#"{"port": 9123}"#).unwrap();
        assert_eq!(config_to_update(&dir.join("config.json")).unwrap().port, 9123);
        // Una carpeta con ese nombre: esta, pero leerla falla.
        assert!(config_to_update(&dir.join("folder.json")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
