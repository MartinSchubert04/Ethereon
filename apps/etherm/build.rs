// Icono y manifiesto (escala por monitor, UTF-8) dentro del exe, y la ConPTY de Windows Terminal
// al lado del exe: el ConPTY de Windows descarta Sixel (ver apps/desktop/src-tauri/conpty).
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=etherm.rc");
    println!("cargo:rerun-if-changed=etherm.ico");
    println!("cargo:rerun-if-changed=etherm.manifest");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    embed_resource::compile("etherm.rc", embed_resource::NONE).manifest_optional().unwrap();

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // OUT_DIR = target/<perfil>/build/etherm-<hash>/out
    let Some(dir) = out.ancestors().nth(3) else { return };
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../desktop/src-tauri/conpty");
    for f in ["conpty.dll", "OpenConsole.exe"] {
        let (from, to) = (src.join(f), dir.join(f));
        println!("cargo:rerun-if-changed={}", from.display());
        let stale = match (std::fs::metadata(&from), std::fs::metadata(&to)) {
            (Ok(a), Ok(b)) => a.len() != b.len(),
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if stale {
            let _ = std::fs::copy(&from, &to);
        }
    }
}
