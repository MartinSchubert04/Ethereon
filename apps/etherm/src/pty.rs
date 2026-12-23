//! La shell en una ConPTY. Usa el `conpty.dll` + `OpenConsole.exe` de Windows Terminal que van
//! al lado de `etherm.exe` (los copia build.rs): el ConPTY de Windows descarta Sixel.
//!
//! Perfiles (`[profile.<id>]` en etherm.toml, plan M10): los de siempre (pwsh, powershell, bash, wsl,
//! cmd) y los del usuario, cada uno con su linea de comandos (`ssh lab`, `wsl -d Ubuntu --cd ~`),
//! carpeta y variables. Las opciones que pisa un perfil (su esquema, su fuente) las aplica
//! `config::effective`.
//!
//! La consola se abre en otro hilo (`spawn` vuelve enseguida). Despues, tres hilos: el lector (bytes de la shell -> emulacion, y avisa a la ventana), el escritor
//! (teclas y respuestas -> shell, asi la ventana nunca se traba si la shell no lee) y el que espera
//! que la shell termine.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use crate::emu::Emu;

#[derive(Clone, Debug, Default)]
pub struct Shell {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Nombre corto para el titulo (pwsh, bash, wsl, cmd).
    pub name: String,
    /// El perfil de donde salio (`pwsh`, `lab`...): sus opciones pisan la config en sus pestañas.
    pub profile: String,
    /// Variables de entorno del perfil.
    pub env: Vec<(String, String)>,
    /// La carpeta del perfil, si tiene (la de la pestaña de al lado gana).
    pub cwd: Option<PathBuf>,
    /// `[startup] load_time`: desde cuando se cuenta (ms desde 1970), ver `timed`.
    pub load_from: Option<u64>,
}

/// Lo que corre PowerShell despues del perfil, antes del primer prompt, con `[startup] load_time`:
/// cuanto tardaron PowerShell y el perfil (desde que arranco el proceso) y el total (desde
/// `ETHERM_T0`: cuando arranco Etherm o se pidio la pestaña). Sin comillas dobles (va en la linea
/// de comandos) y en un bloque propio (sus variables no quedan en la sesion).
pub const LOAD_TIME: &str = "& { $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds(); \
$took = [long]([DateTime]::Now - [Diagnostics.Process]::GetCurrentProcess().StartTime).TotalMilliseconds; \
$m = 'Loading PowerShell and profiles took ' + $took + 'ms'; \
if ($env:ETHERM_T0) { $m += ' (' + ($now - [long]$env:ETHERM_T0) + 'ms in total)' }; \
Remove-Item Env:ETHERM_T0 -ErrorAction Ignore; \
Write-Host ($m + '.') -ForegroundColor DarkGray }";

/// Con `[startup] load_time`: la pestaña de PowerShell escribe cuanto tardo en arrancar, contando
/// desde `since` (`LOAD_TIME`). Una linea de comandos propia que ya corre algo (`-Command`, `-File`)
/// no se toca.
pub fn timed(shell: &mut Shell, since: std::time::SystemTime) {
    let runs = shell.args.iter().any(|a| {
        let a = a.to_ascii_lowercase();
        let a = a.trim_start_matches(['-', '/']);
        ["c", "command", "f", "file", "e", "ec", "encodedcommand", "noexit"].contains(&a)
    });
    if crate::cover::is_powershell(&shell.name) && !runs {
        shell.load_from = since.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64);
    }
}

/// Cuando arranco este proceso (para contar desde ahi en la primera pestaña).
pub fn process_start() -> std::time::SystemTime {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut x, &mut k, &mut u) }.is_err() {
        return std::time::SystemTime::now();
    }
    // 100 ns desde 1601.
    let t = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
    let unix_100ns = t.saturating_sub(116_444_736_000_000_000);
    std::time::UNIX_EPOCH + std::time::Duration::from_nanos(unix_100ns * 100)
}

/// Los perfiles que estan siempre: id y nombre en el menu.
pub const BUILTIN: [(&str, &str); 5] = [("pwsh", "PowerShell"), ("powershell", "Windows PowerShell"), ("bash", "Git Bash"), ("wsl", "WSL"), ("cmd", "Command Prompt")];

/// Un perfil, ya leido de la config.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Linea de comandos; vacia en los de siempre sin cambiar.
    pub command: String,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub builtin: bool,
}

/// Los perfiles: los de siempre (con lo que el usuario les cambio) y los suyos, en el orden del
/// archivo. `hidden = true` saca uno del menu.
pub fn profiles(cfg: &crate::config::Config) -> Vec<Profile> {
    use crate::config::Value;
    let defs = &cfg.profile_defs.profile;
    let read = |id: &str, name: &str, builtin: bool| -> Option<Profile> {
        let t = defs.get(id);
        let s = |k: &str| t.and_then(|t| t.get(k)).and_then(|v| v.as_str()).map(str::to_string);
        if t.and_then(|t| t.get("hidden")) == Some(&Value::Bool(true)) {
            return None;
        }
        let env = t.and_then(|t| t.get("env")).map(|e| e.entries().iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
        Some(Profile { id: id.to_string(), name: s("name").unwrap_or_else(|| name.to_string()), command: s("command").unwrap_or_default(), cwd: s("cwd").unwrap_or_default(), env, builtin })
    };
    let mut out: Vec<Profile> = BUILTIN.iter().filter_map(|(id, name)| read(id, name, true)).collect();
    for (id, _) in defs.entries() {
        if BUILTIN.iter().all(|(b, _)| b != id) {
            out.extend(read(id, id, false));
        }
    }
    out
}

/// Parte una linea de comandos como Windows (`CommandLineToArgvW`): comillas y barras antes de
/// comillas.
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let mut n = 0;
            while i < chars.len() && chars[i] == '\\' {
                n += 1;
                i += 1;
            }
            if i < chars.len() && chars[i] == '"' {
                cur.extend(std::iter::repeat_n('\\', n / 2));
                if n % 2 == 1 {
                    cur.push('"');
                    i += 1;
                }
            } else {
                cur.extend(std::iter::repeat_n('\\', n));
            }
            any = true;
            continue;
        }
        if c == '"' {
            quoted = !quoted;
            any = true;
        } else if c.is_whitespace() && !quoted {
            if any {
                out.push(std::mem::take(&mut cur));
                any = false;
            }
        } else {
            cur.push(c);
            any = true;
        }
        i += 1;
    }
    if any {
        out.push(cur);
    }
    out
}

/// `~` y `%VARIABLE%` en una ruta de la config.
pub fn expand(path: &str) -> PathBuf {
    let mut s = path.trim().to_string();
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        if let Some(h) = env_path("USERPROFILE") {
            s = format!("{}{}", h.display(), &s[1..]);
        }
    }
    while let Some(a) = s.find('%') {
        let Some(b) = s[a + 1..].find('%').map(|b| b + a + 1) else { break };
        let val = std::env::var(&s[a + 1..b]).unwrap_or_default();
        s.replace_range(a..=b, &val);
    }
    PathBuf::from(s)
}

/// La shell de un perfil. Uno de los de siempre sin linea de comandos propia es lo mismo que
/// `etherm <id>`.
pub fn for_profile(cfg: &crate::config::Config, id: &str) -> Result<Shell, String> {
    let all = profiles(cfg);
    let p = all.iter().find(|p| p.id == id).ok_or_else(|| format!("Unknown profile: {id}."))?;
    let mut shell = if p.command.trim().is_empty() {
        resolve(&[p.id.clone()])?
    } else {
        let mut parts = split_command(&p.command);
        parts.insert(0, "--".into());
        resolve(&parts)?
    };
    shell.profile = p.id.clone();
    shell.env = p.env.clone();
    shell.cwd = (!p.cwd.trim().is_empty()).then(|| expand(&p.cwd));
    Ok(shell)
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
    let id = first.clone().filter(|f| f != "--").unwrap_or_else(|| "pwsh".into());
    let shell = |p: PathBuf, a: &[&str], n: &str| Shell { program: p, args: a.iter().map(|s| s.to_string()).collect(), name: n.into(), profile: id.clone(), ..Default::default() };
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
            Shell { name: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), program: p, args: args[2..].to_vec(), ..Default::default() }
        }
        Some(other) => return Err(format!("Unknown shell: {other}. Use pwsh, powershell, bash, wsl, cmd or -- <program>.")),
    })
}

pub struct Pty {
    inner: Arc<Inner>,
    pub tx: Sender<Vec<u8>>,
    /// Bytes que llegaron de la shell (para el panel de rendimiento).
    pub received: Arc<AtomicU64>,
    /// ConPTY esta a mitad de uno de sus cuadros desde este momento (`now_us`; 0 = no): ver
    /// `paint_edge`.
    pub painting: Arc<AtomicI64>,
}

/// Microsegundos desde que arranco el proceso (nunca 0).
pub fn now_us() -> i64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as i64 + 1
}

/// ConPTY manda cada cuadro suyo entre `ESC[?25l` (esconde el cursor al empezar a pintar) y
/// `ESC[?25h` (lo muestra al terminar), muchas veces en varias escrituras: el eco de una tecla
/// llega en tres pedazos en ~3 ms. Dibujar con el primero gasta el cuadro en un cursor escondido y
/// el texto espera el refresco siguiente (docs/etherm-perf.md). Devuelve el ultimo borde que hay
/// en el pedazo: `Some(true)` empezo a pintar, `Some(false)` termino, `None` ninguno.
pub fn paint_edge(chunk: &[u8]) -> Option<bool> {
    let last = |pat: &[u8]| chunk.windows(pat.len()).rposition(|w| w == pat);
    match (last(b"\x1b[?25l"), last(b"\x1b[?25h")) {
        (Some(l), Some(h)) => Some(l > h),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
    }
}

/// Lo que llena el hilo que abre la consola cuando termina (la ventana ya puede estar usando el
/// `Pty`: lo que escribe espera en el canal y el tamaño se aplica al abrir).
struct Inner {
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    child: Mutex<Option<Box<dyn Child + Send + Sync>>>,
    size: Mutex<PtySize>,
    closed: AtomicBool,
    /// Los bytes previos (el cover) ya estan en la grilla.
    pre_done: (Mutex<bool>, Condvar),
}

pub struct Wake {
    /// Lo llama el lector despues de cada lectura y el que espera, con el codigo de salida.
    pub output: Box<dyn Fn() + Send>,
    pub exit: Box<dyn Fn(u32) + Send>,
}

/// Bytes que entran en la grilla antes que la shell (el cover): `first` los trae cuando esten
/// listos, armados para el tamaño con que se abrio la pestaña; `again` los arma para otro (la
/// grilla cambio mientras tanto).
pub struct Pre {
    pub first: Box<dyn FnOnce() -> Option<Vec<u8>> + Send>,
    pub again: Box<dyn Fn(u16, u16) -> Option<Vec<u8>> + Send>,
}

/// Cuanto espera la shell por el cover. Uno normal tarda milisegundos; uno que se quedo esperando algo
/// (un disco de red que no contesta, un dato del sistema que no llega) no puede dejar la pestaña sin shell.
const COVER_MAX: std::time::Duration = std::time::Duration::from_secs(5);

impl Pre {
    /// El cover de `recipe`, que ya se empezo a armar (`pending`) para el tamaño de la pestaña.
    pub fn new(recipe: &Arc<crate::cover::fetch::Recipe>, pending: crate::cover::Pending) -> Pre {
        let r = recipe.clone();
        Pre::within(pending, COVER_MAX, move |c, w| r.build(c, w))
    }

    /// Si `pending` no esta en `max`, la pestaña arranca sin cover (y no se arma otra vez: se
    /// quedaria esperando lo mismo).
    fn within(pending: crate::cover::Pending, max: std::time::Duration, build: impl Fn(u16, u16) -> Option<Vec<u8>> + Send + 'static) -> Pre {
        let late = Arc::new(AtomicBool::new(false));
        let gave_up = late.clone();
        let first = move || {
            pending.wait_for(max).unwrap_or_else(|_| {
                late.store(true, Ordering::Release);
                crate::events::note(&format!("cover: not ready after {} s, the shell started without it", max.as_secs()));
                None
            })
        };
        Pre { first: Box::new(first), again: Box::new(move |c, r| if gave_up.load(Ordering::Acquire) { None } else { build(c, r) }) }
    }
}

/// Codigo de salida con el que avisa `exit` si la shell no pudo arrancar.
pub const SPAWN_FAILED: u32 = u32::MAX;

/// Abre la shell en otro hilo y vuelve enseguida: crear la ConPTY y el proceso tarda decenas de
/// milisegundos (mas si un antivirus mira cada proceso nuevo) y la ventana no tiene por que
/// esperarlo. Antes de abrir la consola mete `pre` en la grilla: ConPTY hereda el cursor.
#[allow(clippy::too_many_arguments)]
pub fn spawn(shell: &Shell, cwd: Option<&Path>, cols: u16, rows: u16, emu: Arc<Mutex<Emu>>, tx: Sender<Vec<u8>>, rx: Receiver<Vec<u8>>, wake: Wake, pre: Option<Pre>) -> Pty {
    let inner = Arc::new(Inner {
        master: Mutex::new(None),
        child: Mutex::new(None),
        size: Mutex::new(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }),
        closed: AtomicBool::new(false),
        pre_done: (Mutex::new(false), Condvar::new()),
    });
    let received = Arc::new(AtomicU64::new(0));
    let painting = Arc::new(AtomicI64::new(0));
    let (inner2, got, paint, shell, cwd) = (inner.clone(), received.clone(), painting.clone(), shell.clone(), cwd.map(Path::to_path_buf));
    let started = std::thread::Builder::new().name("pty-spawn".into()).spawn(move || {
        let mut covered = false;
        if let Some(pre) = pre {
            use alacritty_terminal::grid::Dimensions;
            let (mut e, bytes, size) = fit_pre(&emu, pre, (cols as usize, rows as usize));
            if let Some(bytes) = bytes {
                covered = true;
                crate::trace::mark("cover-ready");
                put_pre(&mut e, &bytes, size);
                crate::trace::fed(&e.term);
                // Para volver a dibujarlo despues de un clear (`[cover] keep_on_clear`).
                e.keep_cover(bytes, size.0, size.1);
                // Cambio otra vez (mas de tres seguidas): el guardado se rehace para el de ahora.
                let now = (e.term.columns(), e.term.screen_lines());
                drop(e);
                if now != size {
                    if let Some(r) = crate::emu::refit_cover(&emu, now.0, now.1) {
                        r.run();
                    }
                }
            }
        }
        {
            let (m, cv) = &inner2.pre_done;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }
        // Que la ventana lo dibuje ya, sin esperar el primer byte de la shell (ConPTY y el proceso
        // tardan decenas de milisegundos mas).
        if covered {
            (wake.output)();
        }
        let exit = wake.exit;
        if let Err(e) = open(&shell, cwd.as_deref(), &inner2, emu, got, paint, rx, wake.output) {
            *ERROR.lock().unwrap() = Some(e);
            exit(SPAWN_FAILED);
            return;
        }
        let pid = inner2.child.lock().unwrap().as_ref().and_then(|c| c.process_id());
        std::thread::Builder::new()
            .name("pty-wait".into())
            .spawn(move || {
                let code = pid.and_then(wait_pid).unwrap_or(0);
                exit(code);
            })
            .ok();
    });
    if started.is_err() {
        let (m, cv) = &inner.pre_done;
        *m.lock().unwrap() = true;
        cv.notify_all();
    }
    Pty { inner, tx, received, painting }
}

/// El cover de `pre` para la grilla de `emu` como esta ahora, con `emu` bloqueado para meterlo sin
/// que cambie en el medio, y el tamaño para el que se armo. `size`: para el que se empezo a armar.
///
/// La grilla pudo cambiar de tamaño mientras se armaba (un panel de Ethereon que se acomoda, una
/// ventana que abrio maximizada): se arma otra vez para el de ahora (hasta tres veces). Si no, las
/// filas de un cover mas ancho que la grilla se parten al entrar (el panel cae sobre el dibujo y las
/// celdas marca del overlay quedan corridas), y uno que no entraba en el tamaño de antes no sale nunca.
fn fit_pre(emu: &Mutex<Emu>, pre: Pre, mut size: (usize, usize)) -> (std::sync::MutexGuard<'_, Emu>, Option<Vec<u8>>, (usize, usize)) {
    use alacritty_terminal::grid::Dimensions;
    let mut bytes = (pre.first)();
    let mut e = emu.lock().unwrap();
    for _ in 0..3 {
        let now = (e.term.columns(), e.term.screen_lines());
        if now == size {
            break;
        }
        drop(e);
        size = now;
        bytes = (pre.again)(now.0.min(u16::MAX as usize) as u16, now.1.min(u16::MAX as usize) as u16);
        e = emu.lock().unwrap();
    }
    (e, bytes, size)
}

/// Mete el cover (armado para `size`) en la grilla todavia vacia de `e`. Si la grilla ya es de otro
/// tamaño (cambio mas de tres veces mientras se armaba, ver `fit_pre`), entra en una de `size` y
/// despues pasa al de ahora como cualquier cambio de tamaño, sin partir sus filas (`Emu::resize`).
fn put_pre(e: &mut Emu, bytes: &[u8], size: (usize, usize)) {
    use alacritty_terminal::grid::Dimensions;
    let now = (e.term.columns(), e.term.screen_lines());
    if now != size {
        e.resize(size.0, size.1);
    }
    e.feed(bytes);
    e.mark_cover();
    if now != size {
        e.resize(now.0, now.1);
    }
}

/// Por que no arranco la ultima shell que fallo (para el mensaje de la pestaña).
pub static ERROR: Mutex<Option<String>> = Mutex::new(None);

#[allow(clippy::too_many_arguments)]
fn open(shell: &Shell, cwd: Option<&Path>, inner: &Inner, emu: Arc<Mutex<Emu>>, got: Arc<AtomicU64>, paint: Arc<AtomicI64>, rx: Receiver<Vec<u8>>, output: Box<dyn Fn() + Send>) -> Result<(), String> {
    let size = *inner.size.lock().unwrap();
    let pair = native_pty_system().openpty(size).map_err(|e| format!("Could not create the console: {e}"))?;
    let mut cmd = CommandBuilder::new(&shell.program);
    cmd.args(&shell.args);
    if let Some(t0) = shell.load_from {
        cmd.args(["-NoExit", "-Command", LOAD_TIME]);
        cmd.env("ETHERM_T0", t0.to_string());
    }
    let home = env_path("USERPROFILE");
    if let Some(dir) = cwd.map(Path::to_path_buf).filter(|d| d.is_dir()).or(home) {
        cmd.cwd(dir);
    }
    // El perfil de PowerShell y el cover de athanor eligen tema e imagen con esto.
    cmd.env("TERM_PROGRAM", "Etherm");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    cmd.env("COLORTERM", "truecolor");
    // Si Etherm se abrio desde Windows Terminal, la shell no tiene que creer que corre ahi.
    cmd.env_remove("WT_SESSION");
    cmd.env_remove("WT_PROFILE_ID");
    if shell.name == "bash" {
        cmd.env("TERM", "xterm-256color");
    }
    for (k, v) in &shell.env {
        cmd.env(k, v);
    }
    crate::trace::mark("conpty-created");
    let child = pair.slave.spawn_command(cmd).map_err(|e| format!("Could not start {}: {e}", shell.program.display()))?;
    if let Some(pid) = child.process_id() {
        full_speed(pid);
    }
    crate::trace::mark("shell-process");
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;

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
                        match paint_edge(&buf[..n]) {
                            Some(true) => {
                                let _ = paint.compare_exchange(0, now_us(), Ordering::AcqRel, Ordering::Acquire);
                            }
                            Some(false) => paint.store(0, Ordering::Release),
                            None => {}
                        }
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

    *inner.child.lock().unwrap() = Some(child);
    // Si mientras se abria la ventana cambio de tamaño o se cerro, se aplica ahora.
    let now = *inner.size.lock().unwrap();
    if now != size {
        let _ = pair.master.resize(now);
    }
    *inner.master.lock().unwrap() = Some(pair.master);
    if inner.closed.load(Ordering::Acquire) {
        if let Some(c) = inner.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
        inner.master.lock().unwrap().take();
    }
    Ok(())
}

/// Que Windows no le baje la velocidad a la shell (EcoQoS): no tiene ventana propia y, sin esto, en
/// bateria la trata como trabajo de fondo y arranca hasta 3 veces mas lento (docs/etherm-perf.md).
pub fn full_speed(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, PROCESS_SET_INFORMATION};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SET_INFORMATION, false, pid) {
            let st = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
            let _ = SetProcessInformation(h, ProcessPowerThrottling, &st as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
            let _ = CloseHandle(h);
        }
    }
}

impl Pty {
    /// Espera (hasta `ms`) a que los bytes previos esten en la grilla.
    /// El cover ya entro en la grilla (o no habia).
    pub fn pre_ready(&self) -> bool {
        *self.inner.pre_done.0.lock().unwrap()
    }

    pub fn wait_pre(&self, ms: u64) {
        let (m, cv) = &self.inner.pre_done;
        let g = m.lock().unwrap();
        let _ = cv.wait_timeout_while(g, std::time::Duration::from_millis(ms), |done| !*done);
    }

    pub fn write(&self, bytes: &[u8]) {
        let _ = self.tx.send(bytes.to_vec());
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let size = PtySize { rows, cols, pixel_width: 0, pixel_height: 0 };
        *self.inner.size.lock().unwrap() = size;
        if let Some(m) = self.inner.master.lock().unwrap().as_ref() {
            let _ = m.resize(size);
        }
    }

    /// El proceso de la shell, si ya arranco (soltar archivos mira que corre adentro, dragdrop.rs).
    pub fn pid(&self) -> Option<u32> {
        self.inner.child.lock().unwrap().as_ref().and_then(|c| c.process_id())
    }

    /// Cierra la consola: el lector recibe fin de archivo y termina.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        if let Some(c) = self.inner.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
        self.inner.master.lock().unwrap().take();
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

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn splits_like_windows() {
        assert_eq!(split_command(r#"wsl -d Ubuntu-24.04 --cd ~"#), ["wsl", "-d", "Ubuntu-24.04", "--cd", "~"]);
        assert_eq!(split_command(r#""C:\Program Files\Git\bin\bash.exe" --login  -i"#), [r"C:\Program Files\Git\bin\bash.exe", "--login", "-i"]);
        assert_eq!(split_command(r#"a "b c" "" d\"e"#), ["a", "b c", "", "d\"e"]);
        assert_eq!(split_command(r#"x "C:\dir\\" y"#), ["x", r"C:\dir\", "y"]);
        assert!(split_command("   ").is_empty());
    }

    #[test]
    fn profiles_from_config() {
        let (cfg, issues) = crate::config::file::parse("[profile.lab]\nname = \"Lab\"\ncommand = \"cmd /k echo lab\"\ncwd = \"~\"\nenv = { FOO = \"1\" }\n[profile.wsl]\nhidden = true\n[profile.cmd]\nname = \"Simbolo\"\n");
        assert!(issues.is_empty(), "{issues:?}");
        let p = profiles(&cfg);
        let ids: Vec<&str> = p.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["pwsh", "powershell", "bash", "cmd", "lab"]);
        assert_eq!(p[3].name, "Simbolo");
        let s = for_profile(&cfg, "lab").unwrap();
        assert_eq!((s.name.as_str(), s.profile.as_str(), s.args.clone()), ("cmd", "lab", vec!["/k".to_string(), "echo".into(), "lab".into()]));
        assert_eq!(s.env, [("FOO".to_string(), "1".to_string())]);
        assert_eq!(s.cwd, env_path("USERPROFILE"));
        let c = for_profile(&cfg, "cmd").unwrap();
        assert_eq!((c.name.as_str(), c.profile.as_str()), ("cmd", "cmd"));
        assert!(for_profile(&cfg, "nope").is_err());
    }

    /// `[startup] load_time`: solo PowerShell, y nunca una linea de comandos que ya corre algo.
    #[test]
    fn load_time_only_for_plain_powershell() {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_234_567);
        let mut pw = resolve(&["powershell".to_string()]).unwrap();
        timed(&mut pw, at);
        assert_eq!(pw.load_from, Some(1_234_567));
        let mut cmd = resolve(&["cmd".to_string()]).unwrap();
        timed(&mut cmd, at);
        assert_eq!(cmd.load_from, None);
        for args in [&["-NoLogo", "-Command", "x"][..], &["-c", "x"], &["/File", "a.ps1"], &["-NoExit"]] {
            let mut s = Shell { name: "pwsh".into(), args: args.iter().map(|a| a.to_string()).collect(), ..Default::default() };
            timed(&mut s, at);
            assert_eq!(s.load_from, None, "{args:?}");
        }
        let start = process_start();
        assert!(start <= std::time::SystemTime::now() && start > std::time::SystemTime::now() - std::time::Duration::from_secs(3600));
    }
}

#[cfg(test)]
mod paint_tests {
    use super::paint_edge;

    #[test]
    fn finds_the_last_edge() {
        assert_eq!(paint_edge(b"\x1b[?25l"), Some(true));
        assert_eq!(paint_edge(b"\x1b[?25lx\x1b[?25h"), Some(false));
        assert_eq!(paint_edge(b"\x1b[?25h\x1b[?25l\x1b[42;3H"), Some(true));
        assert_eq!(paint_edge(b"hello"), None);
    }
}

#[cfg(test)]
mod pre_tests {
    use super::*;
    use crate::emu::{Listener, Shared};
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line};

    fn emu(cols: usize, rows: usize) -> Mutex<Emu> {
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::new(crate::config::load().1.palette));
        Mutex::new(Emu::new(cols, rows, Listener { tx, shared }))
    }

    fn pre(first: &str) -> Pre {
        let first = first.as_bytes().to_vec();
        Pre { first: Box::new(move || Some(first)), again: Box::new(|c, r| Some(format!("{c}x{r}").into_bytes())) }
    }

    /// El cover se empezo a armar para 120x40 y la grilla ya es otra (Ethereon acomodo el panel,
    /// o lo abrio oculto en 0x0): se arma para la de ahora, tambien si el primero no entraba.
    #[test]
    fn a_cover_is_built_for_the_grid_it_goes_into() {
        let e = emu(60, 40);
        let (_g, bytes, size) = fit_pre(&e, pre("120x40"), (120, 40));
        assert_eq!((bytes.unwrap(), size), (b"60x40".to_vec(), (60, 40)));
        let e = emu(120, 40);
        let none = Pre { first: Box::new(|| None), again: Box::new(|c, r| Some(format!("{c}x{r}").into_bytes())) };
        let (_g, bytes, size) = fit_pre(&e, none, (2, 1));
        assert_eq!((bytes.unwrap(), size), (b"120x40".to_vec(), (120, 40)));
        // Mismo tamaño: el que ya estaba.
        let e = emu(120, 40);
        let (_g, bytes, _) = fit_pre(&e, pre("first"), (120, 40));
        assert_eq!(bytes.unwrap(), b"first");
    }

    /// Un cover que no termina de armarse no deja a la pestaña sin shell, y no se vuelve a pedir aunque
    /// la grilla haya cambiado. Uno que se cae armandose no hace esperar.
    #[test]
    fn a_cover_that_never_ends_is_left_out() {
        use crate::cover::Pending;
        use std::time::{Duration, Instant};
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let stuck = Pending::build(move || {
            let _ = held.recv();
            None
        });
        let e = emu(60, 40);
        let (_g, bytes, _) = fit_pre(&e, Pre::within(stuck, Duration::from_millis(50), |_, _| panic!("asked again")), (120, 40));
        assert_eq!(bytes, None);
        drop(hold);
        let began = Instant::now();
        let dead = Pending::build(|| panic!("test: the cover thread dies"));
        assert_eq!(dead.wait_for(Duration::from_secs(20)), Ok(None));
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_eq!(Pending::build(|| Some(b"x".to_vec())).wait_for(Duration::from_secs(20)), Ok(Some(b"x".to_vec())));
    }

    /// Armado para otro tamaño igual (la grilla cambio muchas veces): entra entero y se corta en el
    /// borde, sin partir sus filas; ensanchando vuelve.
    #[test]
    fn a_cover_for_another_size_goes_in_whole() {
        let e = emu(30, 10);
        let mut g = e.lock().unwrap();
        put_pre(&mut g, b"\x1b[1;1HART\x1b[1;28Hpanel\x1b[4;1H", (40, 10));
        let row = |g: &Emu, l: i32| (0..g.term.columns()).map(|c| g.term.grid()[Line(l)][Column(c)].c).collect::<String>().trim_end().to_string();
        assert_eq!((row(&g, 0), row(&g, 1)), (format!("ART{}pan", " ".repeat(24)), String::new()));
        assert_eq!(g.term.grid().cursor.point.line.0, 3);
        g.resize(40, 10);
        assert_eq!(row(&g, 0), format!("ART{}panel", " ".repeat(24)));
    }
}
