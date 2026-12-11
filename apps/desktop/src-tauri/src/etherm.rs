//! Etherm, la terminal nativa (apps/etherm), desde Ethereon: abrir una ventana con una shell de
//! esta PC y dejarla lista para el atajo global (el repuesto, `etherm --resident`, tambien al
//! iniciar sesion). Etherm no recibe nada del vault: solo una shell local y una carpeta.
//!
//! Donde esta: al lado de ethereon.exe (el instalador de Ethereon la trae; en desarrollo,
//! `cargo build -p etherm` la deja en el mismo target/) o la que se instala sola, en
//! %LOCALAPPDATA%\Programs\Etherm.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// El valor que escribe `etherm --autostart=on` (apps/etherm/src/hotkey.rs).
#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "Etherm";

/// etherm.exe, si hay alguno.
pub fn path() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("etherm.exe")));
    let installed = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Programs\Etherm\etherm.exe"));
    [beside, installed].into_iter().flatten().find(|p| p.is_file())
}

/// Los argumentos de Etherm para una shell de `terminal::shells` (sin shell o con PowerShell 7:
/// ninguno, que es lo unico que puede atender el repuesto ya abierto).
fn shell_args(shell: Option<&str>) -> Vec<&'static str> {
    match shell {
        Some("powershell") => vec!["powershell"],
        Some("cmd") => vec!["cmd"],
        Some("wsl") => vec!["wsl"],
        Some("gitbash") => vec!["bash"],
        _ => vec![],
    }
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

/// Una ventana de Etherm con `shell` en `cwd`.
pub fn open(shell: Option<&str>, cwd: Option<&Path>) -> Result<(), String> {
    let exe = path().ok_or("Etherm is not installed")?;
    let mut c = command(&exe);
    c.args(shell_args(shell));
    if let Some(d) = cwd {
        c.arg("--cwd").arg(d);
    }
    c.spawn().map(|_| ()).map_err(|e| format!("could not open Etherm: {e}"))
}

#[derive(Serialize)]
pub struct EthermInfo {
    path: String,
    /// El repuesto arranca al iniciar sesion (Ctrl Alt T abre Etherm al instante).
    ready: bool,
}

#[cfg(windows)]
fn ready() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    winreg::RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

#[cfg(not(windows))]
fn ready() -> bool {
    false
}

/// `None` si no hay Etherm: la interfaz no ofrece abrirla.
#[tauri::command]
pub fn etherm_info() -> Option<EthermInfo> {
    path().map(|p| EthermInfo { path: p.to_string_lossy().to_string(), ready: ready() })
}

#[tauri::command]
pub fn etherm_open(shell: Option<String>, cwd: Option<String>) -> Result<(), ethereon_core::Error> {
    open(shell.as_deref(), cwd.as_deref().map(Path::new)).map_err(ethereon_core::Error::Invalid)
}

/// Prende o apaga el repuesto: al iniciar sesion (Run) y ahora mismo.
#[tauri::command]
pub fn etherm_set_ready(on: bool) -> Result<(), ethereon_core::Error> {
    let exe = path().ok_or_else(|| ethereon_core::Error::Invalid("Etherm is not installed".into()))?;
    let run = |args: &[&str]| -> Result<(), ethereon_core::Error> {
        let st = command(&exe).args(args).status().map_err(|e| ethereon_core::Error::Invalid(format!("could not run Etherm: {e}")))?;
        if st.success() {
            Ok(())
        } else {
            Err(ethereon_core::Error::Invalid(format!("Etherm {} failed ({st})", args.join(" "))))
        }
    };
    if on {
        run(&["--autostart=on"])?;
        // El repuesto queda corriendo de fondo: no se espera.
        command(&exe).arg("--resident").spawn().map_err(|e| ethereon_core::Error::Invalid(format!("could not start Etherm: {e}")))?;
    } else {
        run(&["--autostart=off"])?;
        run(&["--resident=off"])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_map_to_etherm_args() {
        assert!(shell_args(None).is_empty());
        assert!(shell_args(Some("pwsh")).is_empty());
        assert_eq!(shell_args(Some("powershell")), ["powershell"]);
        assert_eq!(shell_args(Some("gitbash")), ["bash"]);
        assert_eq!(shell_args(Some("wsl")), ["wsl"]);
        assert_eq!(shell_args(Some("cmd")), ["cmd"]);
    }
}
