//! Archivos para la persona: SFTP sobre una conexion del pool y el disco de esta PC.
//! Nada de aca pasa por las reglas; la interfaz deja cada accion en la auditoria. El
//! agente solo usa `Sftp::open` y `Sftp::session`, desde `transfer.rs`, que pone sus
//! propias reglas encima.
//!
//! Las transferencias recorren carpetas con una pila (sin recursion async), avisan el
//! progreso por un callback y se pueden cancelar con un flag. Van en las cuatro
//! direcciones: subir, bajar, de un servidor a otro y dentro de esta PC.
//!
//! Reemplazar un archivo que ya esta: uno de mas de `CHUNK` se escribe en un temporal al lado y
//! recien entero toma su lugar, asi cancelar o un corte dejan el de antes. Uno mas chico se
//! escribe encima (sale entero de una vez, y conserva el mismo archivo: enlaces duros, permisos,
//! lo que un contenedor tenga montado), como hace WinSCP con los de menos de 100 KB.

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags, Packet, StatusCode};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::links::{Left, Trail};
use crate::ssh::Conn;
use crate::{Error, Result};

#[derive(Clone, Debug, Serialize)]
pub struct FileEntry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    /// Segundos desde 1970.
    pub mtime: Option<u64>,
    /// Permisos Unix (solo remotos).
    pub mode: Option<u32>,
}

const CHUNK: usize = 128 * 1024;

/// Donde quedan las imagenes pegadas en la terminal, relativo al home (ver `paste_image`).
const PASTE_DIR: &str = ".cache/ethereon/paste";
/// Segundos que vive una imagen pegada.
const PASTE_TTL: u64 = 24 * 3600;
/// Tope de un archivo soltado sobre una terminal SSH (ver `paste_file`).
const PASTE_MAX: u64 = 100 << 20;

fn millis() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn sftp_err(e: impl std::fmt::Display) -> Error {
    let s = e.to_string();
    // El protocolo devuelve un "Failure" generico para casi todo lo que el servidor niega.
    if s.contains("Failure: Failure") || s.ends_with(": Failure") {
        return Error::Invalid("the server refused it: the name may already exist, or you may not have permission".into());
    }
    // "No such file: No such file" -> "No such file"
    let s = match s.split_once(": ") {
        Some((a, b)) if a == b => a.to_string(),
        _ => s,
    };
    Error::Invalid(format!("sftp: {}", s.to_lowercase()))
}

fn io_err(e: std::io::Error) -> Error {
    Error::Invalid(e.to_string())
}

/// Lo que se avisa y se mira mientras se copia un archivo.
pub(crate) struct Feed<'a> {
    pub name: &'a str,
    pub progress: &'a (dyn Fn(u64, &str) + Sync),
    pub cancel: &'a AtomicBool,
}

impl Feed<'_> {
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Error::Invalid("cancelled".into()));
        }
        Ok(())
    }

    pub fn add(&self, n: usize) {
        (self.progress)(n as u64, self.name);
    }
}

/// El primer pedazo entero (menos de `CHUNK`: es todo el archivo). Se lee antes de tocar el
/// destino: si la fuente falla de entrada, no se perdio nada.
pub(crate) async fn first_chunk<R: AsyncRead + Unpin>(src: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = src.read(&mut buf[n..]).await?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

/// El nombre del temporal de `name`, en la misma carpeta.
pub(crate) fn temp_name(name: &str) -> String {
    format!(".{name}.ethereon-{}", hex::encode(crate::vault::random::<4>()))
}

/// Pasa lo que da `src` al archivo `to` de esta PC, reemplazandolo si esta. `expect`: cuanto tiene
/// que medir, si se sabe (puede llegar mas: un log que crece mientras se baja).
pub(crate) async fn save_local<R: AsyncRead + Unpin>(src: &mut R, read_err: fn(std::io::Error) -> Error, expect: Option<u64>, to: &Path, feed: &Feed<'_>) -> Result<()> {
    let cut = || Error::Invalid("the connection closed in the middle of a file".into());
    feed.check()?;
    let mut buf = vec![0u8; CHUNK];
    let mut n = first_chunk(src, &mut buf).await.map_err(read_err)?;
    if n < CHUNK && expect.is_some_and(|e| e > n as u64) {
        return Err(cut());
    }
    // El de verdad, si `to` es un enlace: se reemplaza lo que hay del otro lado, no el enlace.
    let real = if n < CHUNK { None } else { to.canonicalize().ok().filter(|p| p.is_file()) };
    let beside = real.and_then(|real| {
        let tmp = real.with_file_name(temp_name(&real.file_name()?.to_string_lossy()));
        let f = std::fs::File::options().write(true).create_new(true).open(&tmp).ok()?;
        Some((tokio::fs::File::from_std(f), tmp, real))
    });
    let (mut f, writing, real) = match beside {
        Some((f, tmp, real)) => (f, tmp, Some(real)),
        None => (tokio::fs::File::create(to).await.map_err(io_err)?, to.to_path_buf(), None),
    };
    let written: Result<()> = async {
        let mut total = 0;
        while n > 0 {
            f.write_all(&buf[..n]).await.map_err(io_err)?;
            total += n as u64;
            feed.add(n);
            feed.check()?;
            n = src.read(&mut buf).await.map_err(read_err)?;
        }
        f.flush().await.map_err(io_err)?;
        if expect.is_some_and(|e| e > total) {
            return Err(cut());
        }
        Ok(())
    }
    .await;
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&writing); // no dejar un archivo a medias
        return Err(e);
    }
    match real {
        Some(real) => put_in_place(&writing, &real),
        None => Ok(()),
    }
}

/// El temporal `tmp`, ya entero, en el lugar de `real`.
fn put_in_place(tmp: &Path, real: &Path) -> Result<()> {
    if std::fs::rename(tmp, real).is_ok() {
        return Ok(());
    }
    // Windows no renombra encima de un archivo que otro programa tiene abierto, pero a veces si
    // deja escribirlo.
    match std::fs::copy(tmp, real) {
        Ok(_) => {
            let _ = std::fs::remove_file(tmp);
            Ok(())
        }
        // Si el de antes sigue, el nuevo sobra; si la copia lo rompio, es lo unico entero que hay.
        Err(e) if real.metadata().is_ok_and(|m| m.len() > 0) => {
            let _ = std::fs::remove_file(tmp);
            Err(Error::Invalid(format!("could not replace {}: {e}", real.display())))
        }
        Err(e) => Err(Error::Invalid(format!("could not replace {}: {e}. The new file is next to it: {}", real.display(), tmp.display()))),
    }
}

/// Une rutas remotas (siempre con `/`).
pub fn rjoin(base: &str, name: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// El ultimo tramo de una ruta remota.
pub fn rname(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// Un nombre que mando el servidor, listo para usar en esta PC como un solo nombre (nunca
/// una ruta). En Linux `..\..\Startup\x.bat` o `C:\x` son nombres validos, y pegados a la
/// carpeta de destino en Windows escribirian afuera de ella. Los caracteres que Windows no
/// acepta pasan a `_` (como WinSCP); `.`, `..` y lo que Windows convierte en eso (`.. `,
/// `...`) es un error. Los nombres de dispositivo (`COM1`, `NUL.txt`) llevan un `_` adelante.
pub fn local_name(name: &str) -> Result<String> {
    let bad = |c: char| c == '/' || c == '\\' || c.is_control() || (cfg!(windows) && ":*?\"<>|".contains(c));
    let out: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    // Windows saca los puntos y espacios del final: ".. " termina siendo "..".
    let core = if cfg!(windows) { out.trim_end_matches(['.', ' ']) } else { out.as_str() };
    if core.is_empty() || core == "." || core == ".." {
        return Err(Error::Invalid(format!("the server sent a file name that is not valid here: {name:?}")));
    }
    if cfg!(windows) {
        let stem = core.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
        if device {
            return Ok(format!("_{out}"));
        }
    }
    Ok(out)
}

pub struct Sftp {
    conn: Arc<Conn>,
    s: SftpSession,
    /// Para reemplazar de una vez (ver `posix`): se abre la primera vez que hace falta.
    posix: tokio::sync::OnceCell<Option<RawSftpSession>>,
}

/// Renombrar pisando el destino en un solo paso, como `rename(2)`: el `rename` comun de SFTP
/// falla si el destino existe.
const POSIX_RENAME: &str = "posix-rename@openssh.com";

/// Los datos del pedido `posix-rename`: las dos rutas, cada una con su largo adelante.
fn rename_request(from: &str, to: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + from.len() + to.len());
    for p in [from, to] {
        out.extend_from_slice(&(p.len() as u32).to_be_bytes());
        out.extend_from_slice(p.as_bytes());
    }
    out
}

impl Sftp {
    pub async fn open(conn: Arc<Conn>) -> Result<Self> {
        conn.touch();
        let ch = conn.target().channel_open_session().await.map_err(sftp_err)?;
        ch.request_subsystem(true, "sftp").await.map_err(sftp_err)?;
        let s = SftpSession::new(ch.into_stream()).await.map_err(|e| {
            sftp_err(format!("{e}. Is the SFTP subsystem enabled on the server?"))
        })?;
        Ok(Self { conn, s, posix: Default::default() })
    }

    pub fn is_closed(&self) -> bool {
        self.conn.is_closed()
    }

    /// La sesion SFTP, para las transferencias del agente (`transfer.rs`).
    pub fn session(&self) -> &SftpSession {
        self.conn.touch();
        &self.s
    }

    /// Un canal aparte para `posix-rename`, si el servidor lo ofrece (OpenSSH si): `SftpSession`
    /// no deja mandar extensiones. Sin canal o sin la extension, `None`.
    async fn posix(&self) -> Option<&RawSftpSession> {
        let open = async {
            let ch = self.conn.target().channel_open_session().await.ok()?;
            ch.request_subsystem(true, "sftp").await.ok()?;
            let raw = RawSftpSession::new(ch.into_stream());
            let v = raw.init().await.ok()?;
            (v.extensions.get(POSIX_RENAME).map(String::as_str) == Some("1")).then_some(raw)
        };
        self.posix.get_or_init(|| open).await.as_ref()
    }

    /// Pone `tmp` en el lugar de `real`, que ya existe. En ningun momento se pierde el de antes:
    /// de una vez si el servidor puede; si no, el de antes se corre a un lado, y vuelve si el
    /// nuevo no se pudo poner. Con un corte justo en el medio queda como `<tmp>.old`.
    pub async fn replace(&self, tmp: &str, real: &str) -> std::result::Result<(), SftpError> {
        if let Some(raw) = self.posix().await {
            match raw.extended(POSIX_RENAME, rename_request(tmp, real)).await? {
                Packet::Status(st) if st.status_code == StatusCode::Ok => return Ok(()),
                Packet::Status(st) if st.status_code != StatusCode::OpUnsupported => return Err(SftpError::Status(st)),
                _ => {}
            }
        }
        let old = format!("{tmp}.old");
        self.s.rename(real, &old).await?;
        if let Err(e) = self.s.rename(tmp, real).await {
            let _ = self.s.rename(&old, real).await;
            return Err(e);
        }
        let _ = self.s.remove_file(&old).await;
        Ok(())
    }

    /// Un temporal al lado de `to` para reemplazarlo cuando este entero: (temporal abierto, su
    /// ruta, la del archivo que reemplaza). `None`: `to` no existe, no es un archivo, o el nuevo no
    /// podria quedar con el mismo dueño y los mismos permisos; ahi se escribe directo, que los deja.
    async fn stand_in(&self, to: &str) -> Option<(russh_sftp::client::fs::File, String, String)> {
        let link = self.s.symlink_metadata(to).await.ok()?.file_type().is_symlink();
        let real = if link { self.s.canonicalize(to).await.ok()? } else { to.to_string() };
        let was = self.s.metadata(&real).await.ok()?;
        if !was.file_type().is_file() {
            return None;
        }
        let dir = real.rfind('/').map_or("", |i| &real[..=i]);
        let tmp = format!("{dir}{}", temp_name(rname(&real)));
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let attrs = FileAttributes { permissions: was.permissions.map(|_| 0o600), ..FileAttributes::empty() };
        let f = self.s.open_with_flags_and_attributes(&tmp, flags, attrs).await.ok()?;
        let same = async {
            let now = self.s.metadata(&tmp).await.ok()?;
            if (was.uid, was.gid) != (now.uid, now.gid) {
                self.s.set_metadata(&tmp, FileAttributes { uid: was.uid, gid: was.gid, ..FileAttributes::empty() }).await.ok()?;
            }
            if let Some(p) = was.permissions {
                self.s.set_metadata(&tmp, FileAttributes { permissions: Some(p & 0o7777), ..FileAttributes::empty() }).await.ok()?;
            }
            Some(())
        };
        if same.await.is_none() {
            drop(f);
            let _ = self.s.remove_file(&tmp).await;
            return None;
        }
        Some((f, tmp, real))
    }

    /// Pasa lo que da `src` al archivo remoto `to`, reemplazandolo si esta. `fresh`: la carpeta se
    /// acaba de crear, asi que no hay nada que reemplazar (ni que preguntar).
    async fn save<R: AsyncRead + Unpin>(&self, src: &mut R, read_err: fn(std::io::Error) -> Error, to: &str, fresh: bool, feed: &Feed<'_>) -> Result<()> {
        feed.check()?;
        let mut buf = vec![0u8; CHUNK];
        let mut n = first_chunk(src, &mut buf).await.map_err(read_err)?;
        let beside = if n < CHUNK || fresh { None } else { self.stand_in(to).await };
        let (mut f, writing, real) = match beside {
            Some((f, tmp, real)) => (f, tmp, Some(real)),
            None => (self.s.create(to).await.map_err(sftp_err)?, to.to_string(), None),
        };
        let written: Result<()> = async {
            while n > 0 {
                f.write_all(&buf[..n]).await.map_err(sftp_err)?;
                feed.add(n);
                feed.check()?;
                n = src.read(&mut buf).await.map_err(read_err)?;
            }
            f.shutdown().await.map_err(sftp_err)
        }
        .await;
        drop(f);
        let done = match (written, &real) {
            (Ok(()), Some(real)) => self.replace(&writing, real).await.map_err(sftp_err),
            (r, _) => r,
        };
        if done.is_err() {
            let _ = self.s.remove_file(&writing).await; // no dejar un archivo a medias
        }
        done
    }

    pub async fn home(&self) -> Result<String> {
        self.conn.touch();
        self.s.canonicalize(".").await.map_err(sftp_err)
    }

    pub async fn canonical(&self, path: &str) -> Result<String> {
        self.conn.touch();
        self.s.canonicalize(path).await.map_err(sftp_err)
    }

    pub async fn list(&self, path: &str) -> Result<Vec<FileEntry>> {
        self.conn.touch();
        let mut out = Vec::new();
        for e in self.s.read_dir(path).await.map_err(sftp_err)? {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let ft = e.file_type();
            let m = e.metadata();
            let link = ft.is_symlink();
            // Un enlace a una carpeta se abre como carpeta.
            let dir = ft.is_dir() || (link && self.s.metadata(rjoin(path, &name)).await.map(|m| m.is_dir()).unwrap_or(false));
            out.push(FileEntry { name, dir, link, size: m.size.unwrap_or(0), mtime: m.mtime.map(u64::from), mode: m.permissions });
        }
        Ok(out)
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.conn.touch();
        self.s.create_dir(path).await.map_err(sftp_err)
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.conn.touch();
        self.s.rename(from, to).await.map_err(sftp_err)
    }

    /// Borra un archivo o una carpeta con todo lo que tiene.
    pub async fn remove(&self, path: &str) -> Result<()> {
        self.conn.touch();
        let meta = self.s.symlink_metadata(path).await.map_err(sftp_err)?;
        if !meta.is_dir() {
            return self.s.remove_file(path).await.map_err(sftp_err);
        }
        // Primero todo el arbol, despues las carpetas de la mas honda a la mas alta.
        let mut dirs = vec![path.to_string()];
        let mut stack = vec![path.to_string()];
        while let Some(d) = stack.pop() {
            for e in self.s.read_dir(&d).await.map_err(sftp_err)? {
                let name = e.file_name();
                if name == "." || name == ".." {
                    continue;
                }
                let p = rjoin(&d, &name);
                if e.file_type().is_dir() {
                    dirs.push(p.clone());
                    stack.push(p);
                } else {
                    self.s.remove_file(&p).await.map_err(sftp_err)?;
                }
            }
            self.conn.touch();
        }
        for d in dirs.iter().rev() {
            self.s.remove_dir(d).await.map_err(sftp_err)?;
        }
        Ok(())
    }

    /// Cuantos bytes hay en una ruta remota (para la barra de progreso).
    pub async fn size_of(&self, path: &str) -> Result<u64> {
        let meta = self.s.metadata(path).await.map_err(sftp_err)?;
        if !meta.is_dir() {
            return Ok(meta.size.unwrap_or(0));
        }
        let mut total = 0;
        let mut stack = vec![path.to_string()];
        while let Some(d) = stack.pop() {
            for e in self.s.read_dir(&d).await.map_err(sftp_err)? {
                let name = e.file_name();
                if name == "." || name == ".." {
                    continue;
                }
                if e.file_type().is_dir() {
                    stack.push(rjoin(&d, &name));
                } else {
                    total += e.metadata().size.unwrap_or(0);
                }
            }
        }
        Ok(total)
    }

    /// Deja en el servidor una imagen pegada en la terminal (PNG) y devuelve su ruta, para
    /// escribirla en la shell: Claude Code (y otros) adjuntan la imagen de una ruta pegada,
    /// porque por SSH no ven el portapapeles de esta PC. Va en `~/.cache/ethereon/paste`,
    /// solo para el dueño (carpeta 0700, archivo 0600); las de mas de un dia se borran aca.
    pub async fn paste_image(&self, png: &[u8]) -> Result<String> {
        let path = rjoin(&self.paste_dir().await?, &format!("paste-{}.png", millis()));
        self.paste_write(&path, png).await?;
        Ok(path)
    }

    /// Lo mismo para un archivo de esta PC soltado sobre la terminal: se sube a la misma
    /// carpeta y se devuelve su ruta remota. El nombre conserva el original (Claude Code mira
    /// la extension) pero solo con letras, numeros y `._-`, para pegarlo sin comillas.
    /// Solo archivos, hasta `PASTE_MAX`: una carpeta o algo grande va por el panel de archivos.
    pub async fn paste_file(&self, local: &Path) -> Result<String> {
        let meta = std::fs::metadata(local).map_err(io_err)?;
        if !meta.is_file() {
            return Err(Error::Invalid("only files can be dropped on an SSH terminal; use Files for folders".into()));
        }
        if meta.len() > PASTE_MAX {
            return Err(Error::Invalid(format!("it's over {} MB; use Files for big files", PASTE_MAX >> 20)));
        }
        let name: String = local
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' })
            .collect();
        let data = std::fs::read(local).map_err(io_err)?;
        let path = rjoin(&self.paste_dir().await?, &format!("paste-{}-{name}", millis()));
        self.paste_write(&path, &data).await?;
        Ok(path)
    }

    /// Crea (0700) la carpeta de lo pegado y borra lo de mas de un dia.
    async fn paste_dir(&self) -> Result<String> {
        self.conn.touch();
        let mut dir = self.home().await?;
        for part in PASTE_DIR.split('/') {
            dir = rjoin(&dir, part);
            if !self.s.try_exists(&dir).await.unwrap_or(false) {
                // Si falla, lo dice la escritura (`paste_write`).
                let _ = self.s.create_dir(&dir).await;
            }
        }
        let _ = self.s.set_metadata(&dir, FileAttributes { permissions: Some(0o700), ..Default::default() }).await;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        for e in self.list(&dir).await.unwrap_or_default() {
            let old = e.mtime.is_some_and(|m| now.as_secs().saturating_sub(m) > PASTE_TTL);
            if !e.dir && e.name.starts_with("paste-") && old {
                let _ = self.s.remove_file(rjoin(&dir, &e.name)).await;
            }
        }
        Ok(dir)
    }

    /// Escribe un archivo nuevo solo para el dueño (0600); si ya existe, falla.
    async fn paste_write(&self, path: &str, data: &[u8]) -> Result<()> {
        let attrs = FileAttributes { permissions: Some(0o600), ..Default::default() };
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let mut f = self.s.open_with_flags_and_attributes(path, flags, attrs).await.map_err(sftp_err)?;
        f.write_all(data).await.map_err(sftp_err)?;
        f.shutdown().await.map_err(sftp_err)
    }

    /// Sube un archivo o carpeta local adentro de la carpeta remota `into`.
    pub async fn upload(&self, local: &Path, into: &str, progress: &(dyn Fn(u64, &str) + Sync), cancel: &AtomicBool) -> Result<Left> {
        let name = local.file_name().and_then(|n| n.to_str()).ok_or_else(|| Error::Invalid("bad file name".into()))?;
        let mut left = Left::default();
        let mut stack = vec![(Item::first(local), rjoin(into, name), false)];
        while let Some((item, r, fresh)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Invalid("cancelled".into()));
            }
            self.conn.touch();
            let l = item.path.clone();
            if l.is_dir() {
                let Some(trail) = item.enter() else {
                    left.add(l.to_string_lossy());
                    continue;
                };
                let fresh = !self.s.try_exists(&r).await.unwrap_or(false);
                if fresh {
                    self.s.create_dir(&r).await.map_err(sftp_err)?;
                }
                for e in std::fs::read_dir(&l).map_err(io_err)? {
                    let e = e.map_err(io_err)?;
                    let n = e.file_name().to_string_lossy().to_string();
                    stack.push((Item::inside(&e, &trail), rjoin(&r, &n), fresh));
                }
            } else if item.broken() {
                left.add(l.to_string_lossy());
            } else {
                let mut src = tokio::fs::File::open(&l).await.map_err(io_err)?;
                self.save(&mut src, io_err, &r, fresh, &Feed { name: rname(&r), progress, cancel }).await?;
            }
        }
        Ok(left)
    }

    /// Baja un archivo o carpeta remota adentro de la carpeta local `into`.
    pub async fn download(&self, remote: &str, into: &Path, progress: &(dyn Fn(u64, &str) + Sync), cancel: &AtomicBool) -> Result<Left> {
        let mut left = Left::default();
        let mut stack = vec![(remote.to_string(), into.join(local_name(rname(remote))?), true, Trail::default())];
        while let Some((r, l, link, trail)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Invalid("cancelled".into()));
            }
            self.conn.touch();
            let Some((dir, trail)) = self.step(&r, link, &trail).await? else {
                left.add(r);
                continue;
            };
            if dir {
                std::fs::create_dir_all(&l).map_err(io_err)?;
                for e in self.s.read_dir(&r).await.map_err(sftp_err)? {
                    let n = e.file_name();
                    if n == "." || n == ".." {
                        continue;
                    }
                    stack.push((rjoin(&r, &n), l.join(local_name(&n)?), e.file_type().is_symlink(), trail.clone()));
                }
            } else {
                let mut src = self.s.open(&r).await.map_err(sftp_err)?;
                save_local(&mut src, |e| sftp_err(e), None, &l, &Feed { name: rname(&r), progress, cancel }).await?;
            }
        }
        Ok(left)
    }

    /// Copia un archivo o carpeta de este servidor a la carpeta `into` de otro, sin pasar
    /// por el disco de esta PC (lee de uno y escribe en el otro de a pedazos).
    pub async fn copy_to(&self, other: &Sftp, remote: &str, into: &str, progress: &(dyn Fn(u64, &str) + Sync), cancel: &AtomicBool) -> Result<Left> {
        let mut left = Left::default();
        let mut stack = vec![(remote.to_string(), rjoin(into, rname(remote)), false, true, Trail::default())];
        while let Some((src, dst, fresh, link, trail)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Invalid("cancelled".into()));
            }
            self.conn.touch();
            other.conn.touch();
            let Some((dir, trail)) = self.step(&src, link, &trail).await? else {
                left.add(src);
                continue;
            };
            if dir {
                let fresh = !other.s.try_exists(&dst).await.unwrap_or(false);
                if fresh {
                    other.s.create_dir(&dst).await.map_err(sftp_err)?;
                }
                for e in self.s.read_dir(&src).await.map_err(sftp_err)? {
                    let n = e.file_name();
                    if n == "." || n == ".." {
                        continue;
                    }
                    stack.push((rjoin(&src, &n), rjoin(&dst, &n), fresh, e.file_type().is_symlink(), trail.clone()));
                }
            } else {
                let mut from = self.s.open(&src).await.map_err(sftp_err)?;
                other.save(&mut from, |e| sftp_err(e), &dst, fresh, &Feed { name: rname(&src), progress, cancel }).await?;
            }
        }
        Ok(left)
    }

    /// Lo que hay en `path` al recorrer una carpeta: si es una carpeta y el camino hasta ahi. `link`:
    /// hay que preguntar a donde lleva (un enlace, o lo primero que se copia). `None`: un enlace que
    /// no se puede seguir (ver links.rs).
    async fn step(&self, path: &str, link: bool, trail: &Trail) -> Result<Option<(bool, Trail)>> {
        let first = trail.here().is_empty();
        let dir = match self.s.metadata(path).await {
            Ok(m) => m.is_dir(),
            Err(_) if link && !first => return Ok(None),
            Err(e) => return Err(sftp_err(e)),
        };
        if !dir {
            return Ok(Some((false, trail.clone())));
        }
        let real = if link { self.s.canonicalize(path).await.map_err(sftp_err)? } else { rjoin(trail.here(), rname(path)) };
        Ok(trail.enter(real).map(|t| (true, t)))
    }
}

/// Algo de esta PC que hay que copiar, y el camino hasta ahi (ver links.rs).
pub(crate) struct Item {
    pub path: PathBuf,
    link: bool,
    trail: Trail,
}

impl Item {
    pub fn first(path: &Path) -> Item {
        Item { path: path.to_path_buf(), link: true, trail: Trail::default() }
    }

    pub fn inside(e: &std::fs::DirEntry, trail: &Trail) -> Item {
        Item { path: e.path(), link: e.file_type().is_ok_and(|t| t.is_symlink()), trail: trail.clone() }
    }

    /// Entra a la carpeta; `None` si es un enlace que vuelve a una que ya lo contiene.
    pub fn enter(&self) -> Option<Trail> {
        let real = if self.link {
            self.path.canonicalize().unwrap_or_else(|_| self.path.clone())
        } else {
            Path::new(self.trail.here()).join(self.path.file_name().unwrap_or_default())
        };
        self.trail.enter(real.to_string_lossy().into_owned())
    }

    /// Un enlace que no lleva a nada.
    pub fn broken(&self) -> bool {
        self.link && !self.trail.here().is_empty() && std::fs::metadata(&self.path).is_err()
    }
}

/// Copia un archivo o carpeta de esta PC a otra carpeta de esta PC.
pub async fn copy_local(src: &Path, into: &Path, progress: &(dyn Fn(u64, &str) + Sync), cancel: &AtomicBool) -> Result<()> {
    let name = src.file_name().ok_or_else(|| Error::Invalid("bad file name".into()))?;
    let target = into.join(name);
    // Una carpeta adentro de si misma no termina nunca.
    if let (Ok(a), Ok(b)) = (src.canonicalize(), into.canonicalize()) {
        if b.starts_with(&a) {
            return Err(Error::Invalid("cannot copy a folder into itself".into()));
        }
        if a == b.join(name) {
            return Err(Error::Invalid("it is already in that folder".into()));
        }
    }
    let mut left = Left::default();
    let mut stack = vec![(Item::first(src), target)];
    while let Some((item, to)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Invalid("cancelled".into()));
        }
        let from = item.path.clone();
        if from.is_dir() {
            let Some(trail) = item.enter() else {
                left.add(from.to_string_lossy());
                continue;
            };
            std::fs::create_dir_all(&to).map_err(io_err)?;
            for e in std::fs::read_dir(&from).map_err(io_err)? {
                let e = e.map_err(io_err)?;
                stack.push((Item::inside(&e, &trail), to.join(e.file_name())));
            }
        } else if item.broken() {
            left.add(from.to_string_lossy());
        } else {
            let mut a = tokio::fs::File::open(&from).await.map_err(io_err)?;
            let label = from.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            save_local(&mut a, io_err, None, &to, &Feed { name: &label, progress, cancel }).await?;
        }
    }
    left.report()
}

// ---- disco local

fn mtime_of(m: &std::fs::Metadata) -> Option<u64> {
    m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Lista una carpeta local. Con la ruta vacia, en Windows lista las unidades.
pub fn list_local(path: &str) -> Result<Vec<FileEntry>> {
    if path.is_empty() {
        return Ok(drives());
    }
    let mut out = Vec::new();
    for e in std::fs::read_dir(path).map_err(io_err)? {
        let Ok(e) = e else { continue };
        let Ok(mut m) = e.metadata() else { continue };
        let link = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        if link {
            // Un enlace a una carpeta se abre como carpeta.
            m = std::fs::metadata(e.path()).unwrap_or(m);
        }
        out.push(FileEntry {
            name: e.file_name().to_string_lossy().to_string(),
            dir: m.is_dir(),
            link,
            size: if m.is_dir() { 0 } else { m.len() },
            mtime: mtime_of(&m),
            mode: None,
        });
    }
    Ok(out)
}

fn drives() -> Vec<FileEntry> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .map(|c| format!("{}:\\", c as char))
            .filter(|d| Path::new(d).exists())
            .map(|name| FileEntry { name, dir: true, link: false, size: 0, mtime: None, mode: None })
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![FileEntry { name: "/".into(), dir: true, link: false, size: 0, mtime: None, mode: None }]
    }
}

pub fn size_local(path: &Path) -> u64 {
    let Ok(m) = std::fs::metadata(path) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => stack.push(e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

pub fn remove_local(path: &Path) -> Result<()> {
    let m = std::fs::symlink_metadata(path).map_err(io_err)?;
    if m.is_dir() {
        std::fs::remove_dir_all(path).map_err(io_err)
    } else if m.is_symlink() {
        // Solo el enlace. En Windows uno a una carpeta se saca como carpeta.
        std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path)).map_err(io_err)
    } else {
        std::fs::remove_file(path).map_err(io_err)
    }
}

pub fn home_local() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths() {
        assert_eq!(rjoin("/home/a", "b"), "/home/a/b");
        assert_eq!(rjoin("/", "etc"), "/etc");
        assert_eq!(rname("/var/log/"), "log");
        assert_eq!(rname("file.txt"), "file.txt");
    }

    #[test]
    fn rename_request_has_both_paths() {
        assert_eq!(rename_request("/a", "/ñ"), b"\0\0\0\x02/a\0\0\0\x03/\xc3\xb1");
    }

    #[test]
    fn server_names_stay_inside_the_folder() {
        let into = std::env::temp_dir().join("eth-dest");
        let evil = [
            r"..\..\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\x.bat",
            r"C:\Windows\x.dll",
            r"\\server\share\x",
            "C:x",
            "a/../../x",
            "file.txt:hidden",
            "x\0y",
        ];
        for name in evil {
            let n = local_name(name).unwrap();
            let p = into.join(&n);
            assert_eq!(p.parent(), Some(into.as_path()), "{name:?} -> {n:?}");
            assert_eq!(p.components().count(), into.components().count() + 1, "{name:?} -> {n:?}");
        }
        assert_eq!(local_name("app.log").unwrap(), "app.log");
        assert_eq!(local_name("con espacios y ñ.txt").unwrap(), "con espacios y ñ.txt");
        for bad in ["", ".", ".."] {
            assert!(local_name(bad).is_err(), "{bad:?}");
        }
        if cfg!(windows) {
            assert_eq!(local_name(r"..\x").unwrap(), ".._x");
            assert_eq!(local_name("a:b").unwrap(), "a_b");
            // Windows saca puntos y espacios del final: estos terminarian siendo "..".
            for bad in [".. ", "...", ". ."] {
                assert!(local_name(bad).is_err(), "{bad:?}");
            }
            assert_eq!(local_name("COM1").unwrap(), "_COM1");
            assert_eq!(local_name("nul.txt").unwrap(), "_nul.txt");
            assert_eq!(local_name("console.txt").unwrap(), "console.txt");
        }
    }

    #[test]
    fn local_listing_and_size() {
        let dir = std::env::temp_dir().join(format!("eth-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("sub/b.bin"), [0u8; 10]).unwrap();
        let l = list_local(dir.to_str().unwrap()).unwrap();
        assert!(l.iter().any(|e| e.name == "sub" && e.dir));
        assert!(l.iter().any(|e| e.name == "a.txt" && e.size == 5));
        assert_eq!(size_local(&dir), 15);
        remove_local(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn local_copy_and_guards() {
        let base = std::env::temp_dir().join(format!("eth-copy-{}", std::process::id()));
        let src = base.join("src");
        std::fs::create_dir_all(src.join("in")).unwrap();
        std::fs::write(src.join("in/a.txt"), b"abc").unwrap();
        let dst = base.join("dst");
        std::fs::create_dir_all(&dst).unwrap();
        let no = AtomicBool::new(false);
        let done = std::sync::atomic::AtomicU64::new(0);
        let prog = |n: u64, _: &str| {
            done.fetch_add(n, Ordering::Relaxed);
        };
        copy_local(&src, &dst, &prog, &no).await.unwrap();
        assert_eq!(std::fs::read(dst.join("src/in/a.txt")).unwrap(), b"abc");
        assert_eq!(done.load(Ordering::Relaxed), 3);
        assert!(copy_local(&src, &src.join("in"), &prog, &no).await.is_err(), "into itself");
        remove_local(&base).unwrap();
    }

    /// Un enlace que vuelve a su propia carpeta no hace copiar sin fin; se copia lo demas y se dice
    /// cual falto. Borrar un enlace no toca lo que hay del otro lado.
    #[tokio::test]
    async fn a_link_back_to_its_folder_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let (src, other, dst) = (dir.path().join("src"), dir.path().join("other"), dir.path().join("dst"));
        for d in [&src, &other, &dst] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::write(src.join("a.txt"), b"a").unwrap();
        std::fs::write(other.join("b.txt"), b"b").unwrap();
        // Enlaces de carpeta de Windows (junctions): no piden permisos especiales.
        #[cfg(windows)]
        let link = |at: &Path, to: &Path| {
            assert!(std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(at).arg(to).output().unwrap().status.success());
        };
        #[cfg(not(windows))]
        let link = |at: &Path, to: &Path| std::os::unix::fs::symlink(to, at).unwrap();
        link(&src.join("back"), &src);
        link(&src.join("out"), &other);
        assert!(list_local(&src.to_string_lossy()).unwrap().iter().filter(|e| e.link && e.dir).count() == 2);
        let no = AtomicBool::new(false);
        let e = copy_local(&src, &dst, &|_, _| {}, &no).await.unwrap_err().to_string();
        assert!(e.contains("back") && !e.contains("out,"), "{e}");
        let got = dst.join("src");
        assert_eq!(std::fs::read(got.join("a.txt")).unwrap(), b"a");
        assert_eq!(std::fs::read(got.join("out/b.txt")).unwrap(), b"b");
        assert!(!got.join("back").exists());
        remove_local(&src.join("out")).unwrap();
        assert!(!src.join("out").exists() && other.join("b.txt").exists());
    }

    /// Reemplazar uno grande: cancelar o que la fuente se corte deja el de antes, entero, y nada
    /// mas en la carpeta; si termina, queda el nuevo.
    #[tokio::test]
    async fn a_failed_replace_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        let list = || std::fs::read_dir(dir.path()).unwrap().count();
        let new = vec![7u8; CHUNK * 3];
        for old in [Some(b"viejo".to_vec()), None] {
            if let Some(o) = &old {
                std::fs::write(&to, o).unwrap();
            } else {
                std::fs::remove_file(&to).unwrap();
            }
            let now = || std::fs::read(&to).ok();
            // Se cancela despues del primer pedazo.
            let cancel = AtomicBool::new(false);
            let stop = |_: u64, _: &str| cancel.store(true, Ordering::Relaxed);
            let e = save_local(&mut &new[..], io_err, None, &to, &Feed { name: "a", progress: &stop, cancel: &cancel }).await.unwrap_err();
            assert!(e.to_string().contains("cancelled"));
            assert_eq!((now(), list()), (old.clone(), old.is_some() as usize));
            // La conexion se corta: llega menos de lo que tenia que llegar (mucho, poco o nada).
            let no = AtomicBool::new(false);
            let feed = Feed { name: "a", progress: &|_, _| {}, cancel: &no };
            for got in [CHUNK * 2, 10, 0] {
                assert!(save_local(&mut &new[..got], io_err, Some(new.len() as u64), &to, &feed).await.is_err());
                assert_eq!((now(), list()), (old.clone(), old.is_some() as usize), "{got}");
            }
            save_local(&mut &new[..], io_err, Some(new.len() as u64), &to, &feed).await.unwrap();
            assert_eq!((now().as_deref(), list()), (Some(&new[..]), 1));
            // Uno chico (y uno vacio) tambien reemplaza.
            for small in [&b"chico"[..], b""] {
                save_local(&mut &small[..], io_err, None, &to, &feed).await.unwrap();
                assert_eq!((now().as_deref(), list()), (Some(small), 1));
            }
        }
    }
}
