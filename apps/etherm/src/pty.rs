//! La shell en una ConPTY. Usa el `conpty.dll` + `OpenConsole.exe` de Windows Terminal que van
//! al lado de `etherm.exe` (los copia build.rs): el ConPTY de Windows descarta Sixel.
//!
//! Tres hilos: el lector (bytes de la shell -> emulacion, y avisa a la ventana), el escritor
//! (teclas y respuestas -> shell, asi la ventana nunca se traba si la shell no lee) y el que espera
//! que la shell termine.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::emu::Emu;

#[derive(Clone)]
pub struct Shell {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Nombre corto para el titulo (pwsh, bash, wsl, cmd).
    pub name: String,
}

fn which(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_str()?.split(';').map(|d| Path::new(d).join(exe)).find(|p| p.is_file())
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// `etherm` abre PowerShell 7 (o Windows PowerShell si no esta); `etherm bash`, `wsl`, `cmd`,
/// `powershell`; `etherm -- programa args` corre cualquier otra cosa.
pub fn resolve(args: &[String]) -> Result<Shell, String> {
    let sys = env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32");
    let winps = sys.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let first = args.first().map(|s| s.to_ascii_lowercase());
    let shell = |p: PathBuf, a: &[&str], n: &str| Shell { program: p, args: a.iter().map(|s| s.to_string()).collect(), name: n.into() };
    Ok(match first.as_deref() {
        None | Some("pwsh") => match which("pwsh.exe") {
            Some(p) => shell(p, &["-NoLogo"], "pwsh"),
            None => shell(winps, &["-NoLogo"], "powershell"),
        },
        Some("powershell") => shell(winps, &["-NoLogo"], "powershell"),
        Some("cmd") => shell(env_path("ComSpec").unwrap_or_else(|| sys.join("cmd.exe")), &[], "cmd"),
        Some("wsl") => shell(sys.join("wsl.exe"), &["--cd", "~"], "wsl"),
        Some("bash") | Some("gitbash") => {
            let git = env_path("ProgramFiles").map(|p| p.join(r"Git\bin\bash.exe")).filter(|p| p.is_file());
            match git.or_else(|| which("bash.exe")) {
                Some(p) => shell(p, &["--login", "-i"], "bash"),
                None => return Err("Git Bash was not found (expected in Program Files\\Git).".into()),
            }
        }
        Some("--") => {
            let prog = args.get(1).ok_or("Nothing to run after --.")?;
            let p = PathBuf::from(prog);
            let p = if p.is_file() { p } else { which(prog).or_else(|| which(&format!("{prog}.exe"))).unwrap_or(p) };
            Shell { name: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), program: p, args: args[2..].to_vec() }
        }
        Some(other) => return Err(format!("Unknown shell: {other}. Use pwsh, powershell, bash, wsl, cmd or -- <program>.")),
    })
}

pub struct Pty {
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    pub tx: Sender<Vec<u8>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    /// Bytes que llegaron de la shell (para el panel de rendimiento).
    pub received: Arc<AtomicU64>,
}

pub struct Wake {
    /// Lo llama el lector despues de cada lectura y el que espera, con el codigo de salida.
    pub output: Box<dyn Fn() + Send>,
    pub exit: Box<dyn Fn(u32) + Send>,
}

pub fn spawn(
    shell: &Shell,
    cwd: Option<&Path>,
    cols: u16,
    rows: u16,
    emu: Arc<Mutex<Emu>>,
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    wake: Wake,
) -> Result<Pty, String> {
    let pair = native_pty_system()
        .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| format!("Could not create the console: {e}"))?;
    let mut cmd = CommandBuilder::new(&shell.program);
    cmd.args(&shell.args);
    let home = env_path("USERPROFILE");
    if let Some(dir) = cwd.map(Path::to_path_buf).filter(|d| d.is_dir()).or(home) {
        cmd.cwd(dir);
    }
    // El perfil de PowerShell y el splash de athanor eligen tema e imagen con esto.
    cmd.env("TERM_PROGRAM", "Etherm");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    cmd.env("COLORTERM", "truecolor");
    // Si Etherm se abrio desde Windows Terminal, la shell no tiene que creer que corre ahi.
    cmd.env_remove("WT_SESSION");
    cmd.env_remove("WT_PROFILE_ID");
    if shell.name == "bash" {
        cmd.env("TERM", "xterm-256color");
    }
    crate::trace::mark("conpty-created");
    let child = pair.slave.spawn_command(cmd).map_err(|e| format!("Could not start {}: {e}", shell.program.display()))?;
    crate::trace::mark("shell-process");
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;

    let received = Arc::new(AtomicU64::new(0));
    let got = received.clone();
    let output = wake.output;
    // ETHERM_TRACE=archivo guarda todo lo que manda la shell, tal cual (para depurar la emulacion).
    let mut trace = std::env::var_os("ETHERM_TRACE").and_then(|p| std::fs::File::create(p).ok());
    std::thread::Builder::new()
        .name("pty-read".into())
        .spawn(move || {
            let mut buf = vec![0u8; 1 << 16];
            let mut first = true;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        got.fetch_add(n as u64, Ordering::Relaxed);
                        if let Some(t) = trace.as_mut() {
                            let _ = t.write_all(&buf[..n]);
                        }
                        if first {
                            first = false;
                            crate::trace::mark("first-byte");
                        }
                        let mut e = emu.lock().unwrap();
                        e.feed(&buf[..n]);
                        crate::trace::fed(&e.term);
                        drop(e);
                        output();
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;

    std::thread::Builder::new()
        .name("pty-write".into())
        .spawn(move || {
            while let Ok(mut bytes) = rx.recv() {
                // Junta lo que ya este en cola (un pegado grande llega en pedazos).
                while let Ok(more) = rx.try_recv() {
                    bytes.extend_from_slice(&more);
                }
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;

    let pty = Pty { master: Mutex::new(Some(pair.master)), tx, child: Mutex::new(child), received };
    pty.watch(wake.exit);
    Ok(pty)
}

impl Pty {
    fn watch(&self, exit: Box<dyn Fn(u32) + Send>) {
        // Se espera el proceso por su id: `Child::wait` tomaria el Mutex hasta que la shell termine.
        let pid = self.child.lock().unwrap().process_id();
        std::thread::Builder::new()
            .name("pty-wait".into())
            .spawn(move || {
                let code = pid.and_then(wait_pid).unwrap_or(0);
                exit(code);
            })
            .ok();
    }

    pub fn write(&self, bytes: &[u8]) {
        let _ = self.tx.send(bytes.to_vec());
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(m) = self.master.lock().unwrap().as_ref() {
            let _ = m.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        }
    }

    /// Cierra la consola: el lector recibe fin de archivo y termina.
    pub fn close(&self) {
        let _ = self.child.lock().unwrap().kill();
        self.master.lock().unwrap().take();
    }
}

/// Espera a que termine el proceso y devuelve su codigo de salida.
fn wait_pid(pid: u32) -> Option<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        WaitForSingleObject(h, INFINITE);
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok();
        let _ = CloseHandle(h);
        ok.then_some(code)
    }
}
