//! Lo que Etherm le deja a PowerShell: las opciones de PSReadLine y el prompt (`[psreadline]`,
//! `[prompt]` y sus subtablas, plan §5), en `<config>/shell/`:
//!
//! - `etherm.ps1`: lo genera `psreadline::script`; lo carga el bloque del perfil (`hook.rs`, que el
//!   usuario agrega con "Connect to my profile") solo dentro de Etherm. Sin opciones de shell no
//!   existe y el bloque solo mira si esta.
//! - `etherm.omp.json`: el prompt de oh-my-posh, solo si se cambio algo del prompt (`prompt.rs`).
//!   El tema del usuario no se toca.
//!
//! Cuando cambian, `App::apply` llama a `write` y a `reapply` por pestaña: a las de PowerShell que
//! estan esperando un comando (OSC 133;B sin Enter despues, `Emu::at_prompt`) se les manda
//! Ctrl+Alt+Shift+F11, que vuelve a cargar `etherm.ps1` y redibuja el prompt; a las ocupadas, cuando
//! vuelven al prompt (`poll`). La muestra de settings sale de `sample`.

pub mod hook;
pub mod prompt;
pub mod psreadline;
pub mod recipes;
pub mod sample;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use alacritty_terminal::term::TermMode;

use crate::config::{Config, Palette};
use crate::session::Session;

pub const SCRIPT: &str = "etherm.ps1";

/// Ctrl+Alt+Shift+F11 como lo manda el teclado (F11 = `CSI 23 ~`, modificadores 1 + 1 + 2 + 4).
pub const CHORD: &[u8] = b"\x1b[23;8~";

/// La carpeta `shell/` de la config.
pub fn dir() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("shell"))
}

/// Hay alguna opcion de shell puesta.
pub fn any(cfg: &Config) -> bool {
    psreadline::any(cfg) || prompt::needed(cfg)
}

/// Lo que se escribe depende del esquema o del tema de athanor (colores por referencia, el prompt
/// generado del tema): si cambia el estilo hay que regenerar.
pub fn depends_on_style(cfg: &Config) -> bool {
    psreadline::uses_palette(cfg) || prompt::needed(cfg)
}

/// Los textos de `etherm.ps1` y `etherm.omp.json` para la config (`None`: el archivo no va).
pub fn generate(cfg: &Config, pal: &Palette, paths: &prompt::Paths) -> Result<(Option<String>, Option<String>), String> {
    let omp = if prompt::needed(cfg) && prompt::uses_omp(cfg) {
        let j = prompt::generate(cfg, pal, prompt::base(cfg, paths)?);
        let mut t = serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?;
        t.push('\n');
        Some(t)
    } else {
        None
    };
    let id = omp.as_ref().map(|t| {
        use sha2::Digest;
        sha2::Sha256::digest(t.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect::<String>()
    });
    let out = paths.out();
    let out = out.to_string_lossy();
    let script = any(cfg).then(|| psreadline::script(cfg, pal, id.as_deref().map(|id| psreadline::Omp { path: &out, id })));
    Ok((script, omp))
}

/// Escribe los archivos de `cfg` en `paths.shell`. `live`: lo pide un cambio con Etherm abierto;
/// sin opciones queda un `etherm.ps1` que solo deshace (las sesiones abiertas pueden tener algo
/// puesto). Al arrancar (`live = false`) sin opciones se borran: ninguna sesion nueva hace nada.
fn write_to(cfg: &Config, pal: &Palette, paths: &prompt::Paths, live: bool) -> Result<bool, String> {
    let script_path = paths.shell.join(SCRIPT);
    let (script, omp) = generate(cfg, pal, paths)?;
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let mut changed = false;
    match &omp {
        Some(t) => {
            changed |= prompt::write_if_changed(&paths.out(), t).map_err(|e| io(&paths.out(), e))?;
        }
        None if !live => {
            let _ = std::fs::remove_file(paths.out());
        }
        None => {}
    }
    match script {
        Some(s) => {
            changed |= prompt::write_if_changed(&script_path, &s).map_err(|e| io(&script_path, e))?;
        }
        None if live && script_path.exists() => {
            let s = psreadline::script(cfg, pal, None);
            changed |= prompt::write_if_changed(&script_path, &s).map_err(|e| io(&script_path, e))?;
        }
        None => {
            if script_path.exists() {
                let _ = std::fs::remove_file(&script_path);
            }
        }
    }
    Ok(changed)
}

/// Al arrancar (en el hilo que lee la config, antes de abrir la shell): deja los archivos al dia
/// por si `etherm.toml` o el tema cambiaron con Etherm cerrado. Sin opciones de shell cuesta un
/// `metadata` (que el archivo no este).
pub fn sync(cfg: &Config, pal: &Palette) {
    let Some(d) = dir() else { return };
    if !any(cfg) {
        let s = d.join(SCRIPT);
        if s.exists() {
            let _ = std::fs::remove_file(s);
            let _ = std::fs::remove_file(d.join(prompt::OUT));
        }
        return;
    }
    let _ = write_to(cfg, pal, &prompt::Paths::from_env(d), false);
}

/// Escribe `shell/etherm.ps1` (y `etherm.omp.json`) para `cfg`. La llama `App::apply` cuando cambia
/// una opcion con `apply SHELL` (o el estilo, ver `depends_on_style`), y la recarga cuando cambia el
/// archivo de oh-my-posh de `engine = "file"`. Devuelve si cambio alguno.
pub fn write(cfg: &Config) -> std::io::Result<bool> {
    let Some(d) = dir() else { return Ok(false) };
    let script = d.join(SCRIPT);
    if !any(cfg) && !script.exists() {
        return Ok(false);
    }
    let pal = crate::config::presets::resolve(cfg, &crate::config::presets::Env::from_env()).style.palette;
    write_to(cfg, &pal, &prompt::Paths::from_env(d), true).map_err(std::io::Error::other)
}

/// Pestañas que esperan la tecla de recarga hasta volver al prompt.
static PENDING: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
static ANY_PENDING: AtomicBool = AtomicBool::new(false);

/// PowerShell esta esperando un comando: llego el fin del prompt (OSC 133;B) y despues no se mando
/// Enter, y no hay un programa de pantalla completa.
fn idle(t: &Session) -> bool {
    let emu = t.emu.lock().unwrap();
    emu.at_prompt && !emu.term.mode().contains(TermMode::ALT_SCREEN)
}

/// Le pide a la pestaña que vuelva a leer lo que escribio `write`: la tecla de recarga si esta en
/// un prompt ocioso; si no, cuando vuelva a uno (`poll`). Solo PowerShell; sin el bloque en el
/// perfil la tecla no hace nada.
pub fn reapply(tab: &Session) {
    if !crate::splash::is_powershell(&tab.shell.name) || tab.exited.is_some() {
        return;
    }
    if idle(tab) {
        tab.pty.write(CHORD);
        return;
    }
    PENDING.lock().unwrap().get_or_insert_with(HashSet::new).insert(tab.id);
    ANY_PENDING.store(true, Ordering::Release);
}

/// Con salida nueva de una pestaña: si tenia la recarga pendiente y ya esta en el prompt, se la
/// manda. Sin pendientes es una lectura atomica.
pub fn poll(tab: &Session) {
    if !ANY_PENDING.load(Ordering::Acquire) {
        return;
    }
    let mut p = PENDING.lock().unwrap();
    let Some(set) = p.as_mut() else { return };
    if !set.contains(&tab.id) {
        return;
    }
    if tab.exited.is_some() {
        set.remove(&tab.id);
    } else if idle(tab) {
        set.remove(&tab.id);
        tab.pty.write(CHORD);
    }
    ANY_PENDING.store(!set.is_empty(), Ordering::Release);
}

/// La muestra de la shell (prompt dibujado por oh-my-posh en `cwd`, si se puede, y las lineas de
/// PSReadLine) para `cols` columnas. Tarda lo que oh-my-posh (~0,1 s): en otro hilo.
pub fn sample(cfg: &Config, pal: &Palette, cwd: &Path, cols: usize) -> Vec<u8> {
    let Some(d) = dir() else { return sample::lines(cfg, pal, None, None, cols) };
    let paths = prompt::Paths::from_env(d);
    let prof = paths.athanor.as_deref().and_then(sample::ProfileColors::read);
    let base = prompt::base(cfg, &paths).ok();
    let rendered = base.and_then(|b| prompt::render(&prompt::generate(cfg, pal, b), &paths, cwd, cols as u16, std::time::Duration::from_secs(2)).ok());
    sample::lines(cfg, pal, prof.as_ref(), rendered.as_ref(), cols)
}

/// Lo que se hace desde la linea de comandos, sin ventana: `--connect-profile`,
/// `--disconnect-profile` (con `--yes`, sin preguntar; en modo prueba solo asi) y
/// `--shell-sample <archivo>` (la muestra como bytes VT). `None`: no era nada de esto.
pub fn cli(args: &[String]) -> Option<Result<(), String>> {
    let yes = args.iter().any(|a| a == "--yes");
    let test = std::env::var_os("ETHERM_TEST").is_some_and(|v| v == "1");
    for (flag, connect) in [("--connect-profile", true), ("--disconnect-profile", false)] {
        if args.iter().any(|a| a == flag) {
            if test && !yes {
                return Some(Err("In test mode pass --yes (no dialogs).".into()));
            }
            return Some(hook::run(connect, yes, None).map(|msg| {
                if !yes {
                    hook::inform(None, &msg);
                }
            }));
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--shell-sample") {
        let Some(path) = args.get(i + 1) else { return Some(Err("--shell-sample needs a file.".into())) };
        let l = crate::config::load_all(None);
        let cwd = std::env::current_dir().unwrap_or_default();
        let cols = args.iter().find_map(|a| a.strip_prefix("--cols=")).and_then(|c| c.parse().ok()).unwrap_or(l.style.cols as usize);
        let bytes = sample(&l.cfg, &l.style.palette, &cwd, cols);
        return Some(std::fs::write(path, bytes).map_err(|e| format!("{path}: {e}")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Auto;
    use crate::config::schemes::ETHEREON_NEOVIM;
    use crate::config::sections::shell::{EditMode, PredictionView};
    use crate::config::ColorRef;

    fn paths(name: &str) -> prompt::Paths {
        let d = std::env::temp_dir().join(format!("etherm-test-shell-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("themes")).unwrap();
        std::fs::write(d.join("themes").join("athanor.omp.json"), include_str!("../../shell/golden/athanor.omp.json")).unwrap();
        prompt::Paths { themes: d.join("themes"), athanor: None, shell: d.join("shell") }
    }

    /// Sin opciones: ningun archivo, ningun `Set-PSReadLine*`.
    #[test]
    fn defaults_write_nothing() {
        let p = paths("defaults");
        let cfg = Config::default();
        assert!(!any(&cfg));
        let (script, omp) = generate(&cfg, &ETHEREON_NEOVIM.palette(), &p).unwrap();
        assert!(script.is_none() && omp.is_none());
        write_to(&cfg, &ETHEREON_NEOVIM.palette(), &p, false).unwrap();
        assert!(!p.shell.exists() || std::fs::read_dir(&p.shell).unwrap().next().is_none());
        // Si habia, al arrancar se borra; con Etherm abierto queda uno que solo deshace.
        std::fs::create_dir_all(&p.shell).unwrap();
        std::fs::write(p.shell.join(SCRIPT), "viejo").unwrap();
        write_to(&cfg, &ETHEREON_NEOVIM.palette(), &p, true).unwrap();
        let undo = std::fs::read_to_string(p.shell.join(SCRIPT)).unwrap();
        assert!(undo.contains("if (-not $global:__etherm) { return }"));
        assert!(undo.contains("$options = [ordered]@{}") && undo.contains("$omp = $null"));
        write_to(&cfg, &ETHEREON_NEOVIM.palette(), &p, false).unwrap();
        assert!(!p.shell.join(SCRIPT).exists());
        let _ = std::fs::remove_dir_all(p.themes.parent().unwrap());
    }

    /// Configs de ejemplo: los colores, opciones con texto que hay que escapar, el prompt, y todo
    /// prendido a la vez.
    fn cases() -> Vec<(&'static str, Config)> {
        let mut all = Config::default();
        for s in crate::config::sections::shell::SETTINGS.iter().flat_map(|t| t.iter()) {
            if s.key.starts_with("psreadline.recipes.") {
                (s.set)(&mut all, &crate::config::Value::Bool(true)).unwrap();
            }
        }
        for t in psreadline::TOKENS {
            let key = format!("psreadline.colors.{}", t.name.chars().enumerate().fold(String::new(), |mut k, (i, c)| {
                if c.is_uppercase() && i > 0 {
                    k.push('_');
                }
                k.push(c.to_ascii_lowercase());
                k
            }));
            let key = if key == "psreadline.colors.type" { "psreadline.colors.type_name".to_string() } else { key };
            let s = crate::config::file::lookup(&key).unwrap_or_else(|| panic!("{key}"));
            (s.set)(&mut all, &crate::config::Value::Str("ansi:5".into())).unwrap();
        }
        all.psreadline.prediction_source = Auto::Set(crate::config::sections::shell::PredictionSource::HistoryAndPlugin);
        all.psreadline.bell = Auto::Set(crate::config::sections::shell::BellStyle::Visual);
        all.psreadline.show_tooltips = Auto::Set(false);
        all.psreadline.completion_query_items = Auto::Set(50);
        all.psreadline.history_cursor_to_end = Auto::Set(true);
        all.psreadline.history_case_sensitive = Auto::Set(false);
        all.psreadline.history_save = Auto::Set(crate::config::sections::shell::HistorySave::AtExit);
        vec![
            ("colors", {
                let mut c = Config::default();
                c.psreadline_colors.command = Auto::Set(ColorRef::Rgb(0xFFAA00));
                c.psreadline_colors.parameter = Auto::Set(ColorRef::Ansi(8));
                c.psreadline_colors.selection = Auto::Set(ColorRef::Accent);
                c.psreadline_colors.inline_prediction = Auto::Set(ColorRef::Dim);
                c
            }),
            ("options", {
                let mut c = Config::default();
                c.psreadline.prediction_view = Auto::Set(PredictionView::List);
                c.psreadline.prediction_key = Auto::Set("Alt+V".into());
                c.psreadline.edit_mode = Auto::Set(EditMode::Vi);
                c.psreadline.vi_indicator = Auto::Set(crate::config::sections::shell::ViIndicator::Etherm);
                c.psreadline.history_no_duplicates = Auto::Set(true);
                c.psreadline.history_max = Auto::Set(20000);
                c.psreadline.word_delimiters = Auto::Set(";:,.[]{}()/\\|^&*-=+'\"\u{2018}\u{2019}\u{2013}".into());
                c.psreadline.history_ignore = "password|secret|it's|$env:TOKEN|`n|\u{2019}x".into();
                c.psreadline_recipes.history_prefix_search = true;
                c.psreadline_recipes.save_in_history = true;
                c
            }),
            ("prompt", {
                let mut c = Config::default();
                c.prompt.transient = Auto::Set("❯ ".into());
                c.prompt_show.time = false;
                c.prompt_colors.accent = Auto::Set(ColorRef::Rgb(0x7AA2F7));
                c
            }),
            ("all", all),
            ("off", {
                let mut c = Config::default();
                c.prompt.engine = crate::config::sections::shell::Engine::Off;
                c
            }),
        ]
    }

    /// Los archivos de las configs de ejemplo contra los guardados en `shell/golden/` (con
    /// `ETHERM_BLESS=1` se reescriben).
    #[test]
    fn golden_files() {
        let p = paths("golden");
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("shell").join("golden");
        let bless = std::env::var_os("ETHERM_BLESS").is_some();
        for (name, cfg) in cases() {
            let (script, omp) = generate(&cfg, &ETHEREON_NEOVIM.palette(), &p).unwrap();
            // La ruta del prompt cambia con la carpeta temporal: en el archivo guardado, fija.
            let out = p.out().to_string_lossy().into_owned();
            let script = script.unwrap().replace(&psreadline::quote(&out), "'<shell>\\etherm.omp.json'");
            assert!(!script.contains("if (-not $global:__etherm) { return }"));
            // Sin oh-my-posh no hay archivo de prompt, y el script corre antes del primer prompt.
            if name == "off" {
                assert!(omp.is_none() && script.contains("$plain = $true") && !script.contains("Etherm.Apply"), "{script}");
            }
            let mut files = vec![(format!("{name}.ps1"), script)];
            if let Some(o) = omp {
                files.push((format!("{name}.omp.json"), o));
            }
            for (f, text) in files {
                let path = golden.join(&f);
                if bless {
                    std::fs::write(&path, &text).unwrap();
                } else {
                    let want = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
                    assert!(want == text, "{f} cambio (ETHERM_BLESS=1 para aceptarlo)");
                }
            }
        }
        let _ = std::fs::remove_dir_all(p.themes.parent().unwrap());
    }

    /// `engine = "file"`: el prompt sale del archivo del usuario (que no se toca), con las opciones
    /// encima; los segmentos que Etherm solo agrega (os, root) no se le sacan. Sin archivo, el error
    /// lo dice.
    #[test]
    fn prompt_from_a_file() {
        use crate::config::sections::shell::Engine;
        let p = paths("file");
        let mine = p.themes.join("mine.omp.json");
        let text = r#"{"blocks":[{"type":"prompt","alignment":"left","segments":[{"type":"os","style":"plain","template":"{{ .Icon }} "},{"type":"path","style":"plain","template":"{{ .Path }} "},{"type":"git","style":"plain","template":"{{ .HEAD }}"}]}],"version":3}"#;
        std::fs::write(&mine, text).unwrap();
        let mut cfg = Config::default();
        cfg.prompt.engine = Engine::File;
        assert!(generate(&cfg, &ETHEREON_NEOVIM.palette(), &p).unwrap_err().contains("Prompt file"));
        cfg.prompt.config = mine.to_string_lossy().into_owned();
        cfg.prompt_show.git = false;
        let (script, omp) = generate(&cfg, &ETHEREON_NEOVIM.palette(), &p).unwrap();
        let j: serde_json::Value = serde_json::from_str(&omp.unwrap()).unwrap();
        let kinds: Vec<&str> = j["blocks"][0]["segments"].as_array().unwrap().iter().map(|s| s["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["os", "path"]);
        assert!(script.unwrap().contains("$plain = $false"));
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), text);
        // El archivo se vigila con etherm.toml.
        let l = crate::config::resolve_with(&crate::config::presets::Env::default(), cfg);
        assert!(l.watch.stamp().len() == 1 && l.watch.stamp()[0].is_some());
        let _ = std::fs::remove_dir_all(p.themes.parent().unwrap());
    }

    /// Lo generado (y el bloque del perfil) es PowerShell valido, si hay pwsh en la maquina: el
    /// parser no da errores.
    #[test]
    fn scripts_parse() {
        let p = paths("parse");
        std::fs::create_dir_all(&p.shell).unwrap();
        let mut files = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("shell").join("hook.ps1")];
        let mut all = cases();
        all.push(("undo", Config::default()));
        for (name, cfg) in all {
            let s = generate(&cfg, &ETHEREON_NEOVIM.palette(), &p).unwrap().0.unwrap_or_else(|| psreadline::script(&cfg, &ETHEREON_NEOVIM.palette(), None));
            let f = p.shell.join(format!("{name}.ps1"));
            std::fs::write(&f, s).unwrap();
            files.push(f);
        }
        let load = p.shell.join("load-time.ps1");
        std::fs::write(&load, crate::pty::LOAD_TIME).unwrap();
        files.push(load);
        let check = "$bad = 0; foreach ($f in $args) { $e = $null; [void][System.Management.Automation.Language.Parser]::ParseFile($f, [ref]$null, [ref]$e); foreach ($x in $e) { $bad++; Write-Output \"$f $($x.Extent.StartLineNumber): $($x.Message)\" } }; exit $bad";
        let script = p.shell.join("check.ps1");
        std::fs::write(&script, check).unwrap();
        let out = std::process::Command::new("pwsh.exe").args(["-NoProfile", "-NonInteractive", "-File"]).arg(&script).args(&files).output();
        let _ = std::fs::remove_dir_all(p.themes.parent().unwrap());
        let Ok(out) = out else { return };
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    }
}