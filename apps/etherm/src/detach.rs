//! Que las shells de los paneles sigan andando mientras Ethereon se actualiza (modo embed).
//!
//! Al actualizar, el instalador cierra Ethereon; sin esto el host perdia stdin, se cerraba y con el
//! las shells (y lo que corria adentro, como Claude Code). Ahora:
//!
//! 1. Antes de instalar, Ethereon manda `detach {pipe, owner}`. El host crea dos named pipes,
//!    `\\.\pipe\<pipe>.ops` (le llegan ordenes) y `\\.\pipe\<pipe>.ev` (salen eventos), contesta
//!    `detached {pipe, pid}` y desde ahi el fin de stdin no lo cierra. Las ventanas de los paneles se
//!    van con las de Ethereon; las shells siguen (los paneles quedan huerfanos, como al cerrar una
//!    ventana con paneles adentro).
//! 2. La Ethereon nueva (sabe el tubo y el pid por relaunch.json) se conecta a los dos, el host le
//!    manda `hello` y `panes` (los que siguen, con su carpeta y titulo) y ella los vuelve a poner en
//!    sus pestañas con `reparent`. Desde ahi es un host comun que habla por los tubos.
//! 3. Si la instalacion falla, Ethereon sigue viva y manda `attach`: todo vuelve a ser por stdin.
//!
//! Solo se acepta un cliente cuyo ejecutable es `owner` (el ethereon.exe instalado, que la version
//! nueva reemplaza en el mismo lugar): por los tubos se escribe en las shells. Si en `WAIT` nadie
//! se conecta, el host se cierra como antes. Dos tubos y no uno de ida y vuelta: con E/S sincronica
//! una lectura que espera traba la escritura del otro hilo en el mismo tubo.

use std::fs::File;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

/// Cuanto espera el host a la Ethereon nueva antes de cerrarse con sus shells. Instalar tarda
/// segundos; esto es para cuando no vuelve sola y hay que abrirla a mano.
pub const WAIT: Duration = Duration::from_secs(30 * 60);

pub fn ops_path(pipe: &str) -> String {
    format!(r"\\.\pipe\{pipe}.ops")
}

pub fn ev_path(pipe: &str) -> String {
    format!(r"\\.\pipe\{pipe}.ev")
}

/// Un nombre que se pueda poner en un tubo: letras, numeros, `-`, `_` y `.`, sin barras.
pub fn valid_name(pipe: &str) -> bool {
    !pipe.is_empty() && pipe.len() <= 200 && pipe.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

struct Pipe(HANDLE);

// Un HANDLE de tubo se puede usar desde cualquier hilo.
unsafe impl Send for Pipe {}

impl Drop for Pipe {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

impl Pipe {
    fn create(path: &str, access: FILE_FLAGS_AND_ATTRIBUTES) -> Result<Pipe, String> {
        // FIRST_PIPE_INSTANCE: si otro ya creo un tubo con ese nombre, falla en vez de compartirlo.
        let h = unsafe { CreateNamedPipeW(&HSTRING::from(path), access | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 64 * 1024, 64 * 1024, 0, None) };
        if h == INVALID_HANDLE_VALUE {
            return Err(format!("could not create {path}: {}", std::io::Error::last_os_error()));
        }
        Ok(Pipe(h))
    }

    /// Espera un cliente y devuelve su pid.
    fn accept(&self) -> Result<u32, String> {
        if let Err(e) = unsafe { ConnectNamedPipe(self.0, None) } {
            if e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                return Err(e.to_string());
            }
        }
        let mut pid = 0u32;
        unsafe { GetNamedPipeClientProcessId(self.0, &mut pid) }.map_err(|e| e.to_string())?;
        Ok(pid)
    }

    fn drop_client(&self) {
        let _ = unsafe { DisconnectNamedPipe(self.0) };
    }

    fn into_file(mut self) -> File {
        let h = std::mem::replace(&mut self.0, INVALID_HANDLE_VALUE);
        unsafe { File::from_raw_handle(h.0) }
    }
}

/// Los dos tubos, ya creados (el nombre existe cuando se contesta `detached`).
pub struct Listener {
    ops: Pipe,
    ev: Pipe,
    owner: PathBuf,
}

pub fn create(pipe: &str, owner: &Path) -> Result<Listener, String> {
    if !valid_name(pipe) {
        return Err(format!("bad pipe name \"{pipe}\""));
    }
    if !owner.is_absolute() {
        return Err("owner must be an absolute path".into());
    }
    let ops = Pipe::create(&ops_path(pipe), PIPE_ACCESS_INBOUND)?;
    let ev = Pipe::create(&ev_path(pipe), PIPE_ACCESS_OUTBOUND)?;
    Ok(Listener { ops, ev, owner: owner.to_path_buf() })
}

impl Listener {
    /// Espera (bloquea) al dueño: el primer tubo de un proceso que no es `owner` se corta y se sigue
    /// esperando. Devuelve (ordenes, eventos).
    pub fn wait(self) -> Result<(File, File), String> {
        let pid = loop {
            let pid = self.ops.accept()?;
            if image_of(pid).is_some_and(|p| same_file(&p, &self.owner)) {
                break pid;
            }
            self.ops.drop_client();
        };
        // El de eventos, del mismo proceso.
        loop {
            if self.ev.accept()? == pid {
                break;
            }
            self.ev.drop_client();
        }
        Ok((self.ops.into_file(), self.ev.into_file()))
    }
}

/// La ruta del ejecutable de un proceso.
fn image_of(pid: u32) -> Option<PathBuf> {
    let p = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let r = unsafe { QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) };
    let _ = unsafe { CloseHandle(p) };
    r.ok()?;
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    fn name() -> String {
        format!("etherm-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())
    }

    #[test]
    fn names_are_checked() {
        assert!(valid_name("etherm-adopt-0a1b"));
        assert!(!valid_name(""));
        assert!(!valid_name(r"..\x"));
        assert!(!valid_name("a/b"));
        assert!(create("a b", &std::env::current_exe().unwrap()).is_err());
        assert!(create("x", Path::new("relative.exe")).is_err());
    }

    /// El dueño (aca, el exe de la prueba) se conecta y hablan en los dos sentidos.
    #[test]
    fn the_owner_connects_both_ways() {
        let pipe = name();
        let l = create(&pipe, &std::env::current_exe().unwrap()).unwrap();
        // El mismo nombre no se puede tomar dos veces.
        assert!(create(&pipe, &std::env::current_exe().unwrap()).is_err());
        let server = std::thread::spawn(move || {
            let (ops, mut ev) = l.wait().unwrap();
            let mut line = String::new();
            BufReader::new(ops).read_line(&mut line).unwrap();
            ev.write_all(format!("got {line}").as_bytes()).unwrap();
        });
        let mut ops = std::fs::OpenOptions::new().write(true).open(ops_path(&pipe)).unwrap();
        let ev = std::fs::OpenOptions::new().read(true).open(ev_path(&pipe)).unwrap();
        ops.write_all(b"hola\n").unwrap();
        let mut back = String::new();
        BufReader::new(ev).read_line(&mut back).unwrap();
        assert_eq!(back, "got hola\n");
        server.join().unwrap();
    }

    /// Otro programa se conecta pero lo cortan sin pasarle nada.
    #[test]
    fn others_are_dropped() {
        let pipe = name();
        let l = create(&pipe, Path::new(r"C:\Program Files\Nope\ethereon.exe")).unwrap();
        std::thread::spawn(move || {
            let _ = l.wait();
        });
        let ops = std::fs::OpenOptions::new().write(true).open(ops_path(&pipe));
        // Conecta, pero el host lo desconecta: escribir falla enseguida.
        if let Ok(mut f) = ops {
            std::thread::sleep(Duration::from_millis(200));
            assert!(f.write_all(b"{\"op\":\"quit\"}\n").and_then(|_| f.flush()).is_err());
        }
    }
}
