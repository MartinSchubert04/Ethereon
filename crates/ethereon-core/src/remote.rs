//! El explorador de archivos de la persona por el protocolo que tenga el host: SFTP (el de
//! siempre, `files.rs`), SCP o FTP / FTPS. Las tres tienen las mismas operaciones, asi la
//! interfaz no sabe por donde va cada archivo. Nada de aca pasa por las reglas ni lo usa el
//! agente (que solo tiene SFTP, en `transfer.rs`).
//!
//! - **SCP** va por la misma conexion SSH (con sus bastiones). Para listar, crear, renombrar
//!   y borrar corre `ls`, `mkdir`, `mv` y `rm` (un servidor Unix); las transferencias usan
//!   el protocolo de `scp -t` / `scp -f`, que tambien entienden equipos de red sin SFTP.
//! - **FTP / FTPS** (explicito, `AUTH TLS`) con `suppaftp`. El certificado de FTPS se
//!   verifica contra los de Windows. Cada transferencia abre su propia conexion: FTP no deja
//!   listar mientras otra transferencia usa la sesion.
//!
//! Reemplazar un archivo grande no pierde el de antes (como en `files.rs`): por SCP se guarda una
//! copia al lado, que vuelve si algo falla; por FTP se sube con otro nombre y se renombra.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use zeroize::Zeroizing;

use crate::files::{first_chunk, local_name, rjoin, rname, save_local, temp_name, Feed, FileEntry, Item, Sftp};
use crate::links::{Left, Trail};
use crate::ssh::{self, Conn};
use crate::{Error, Result};

const CHUNK: usize = 128 * 1024;

type Progress<'a> = &'a (dyn Fn(u64, &str) + Sync);

fn io_err(e: std::io::Error) -> Error {
    Error::Invalid(e.to_string())
}

fn cancelled() -> Error {
    Error::Invalid("cancelled".into())
}

pub enum Remote {
    Sftp(Sftp),
    Scp(Scp),
    Ftp(Ftp),
}

impl Remote {
    /// "SFTP", "SCP", "FTP" o "FTPS", para la interfaz y la auditoria.
    pub fn proto(&self) -> &'static str {
        match self {
            Remote::Sftp(_) => "SFTP",
            Remote::Scp(_) => "SCP",
            Remote::Ftp(f) if f.p.tls => "FTPS",
            Remote::Ftp(_) => "FTP",
        }
    }

    pub fn is_closed(&self) -> bool {
        match self {
            Remote::Sftp(s) => s.is_closed(),
            Remote::Scp(s) => s.conn.is_closed(),
            // FTP se reconecta solo.
            Remote::Ftp(_) => false,
        }
    }

    pub async fn home(&self) -> Result<String> {
        match self {
            Remote::Sftp(s) => s.home().await,
            Remote::Scp(s) => s.home().await,
            Remote::Ftp(f) => f.home().await,
        }
    }

    pub async fn canonical(&self, path: &str) -> Result<String> {
        match self {
            Remote::Sftp(s) => s.canonical(path).await,
            Remote::Scp(s) => s.canonical(path).await,
            Remote::Ftp(f) => f.canonical(path).await,
        }
    }

    pub async fn list(&self, path: &str) -> Result<Vec<FileEntry>> {
        match self {
            Remote::Sftp(s) => s.list(path).await,
            Remote::Scp(s) => s.list(path).await,
            Remote::Ftp(f) => f.list(path).await,
        }
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        match self {
            Remote::Sftp(s) => s.mkdir(path).await,
            Remote::Scp(s) => s.sh(&format!("mkdir -- {}", q(path))).await.map(drop),
            Remote::Ftp(f) => f.mkdir(path).await,
        }
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        match self {
            Remote::Sftp(s) => s.rename(from, to).await,
            Remote::Scp(s) => s.sh(&format!("mv -- {} {}", q(from), q(to))).await.map(drop),
            Remote::Ftp(f) => f.rename(from, to).await,
        }
    }

    pub async fn remove(&self, path: &str) -> Result<()> {
        match self {
            Remote::Sftp(s) => s.remove(path).await,
            Remote::Scp(s) => s.sh(&format!("rm -rf -- {}", q(path))).await.map(drop),
            Remote::Ftp(f) => f.remove(path).await,
        }
    }

    pub async fn size_of(&self, path: &str) -> Result<u64> {
        match self {
            Remote::Sftp(s) => s.size_of(path).await,
            Remote::Scp(s) => s.size_of(path).await,
            Remote::Ftp(f) => f.size_of(path).await,
        }
    }

    /// Sube un archivo o carpeta local adentro de la carpeta remota `into`.
    pub async fn upload(&self, local: &Path, into: &str, progress: Progress<'_>, cancel: &AtomicBool) -> Result<()> {
        self.send(local, into, progress, cancel).await?.report()
    }

    async fn send(&self, local: &Path, into: &str, progress: Progress<'_>, cancel: &AtomicBool) -> Result<Left> {
        match self {
            Remote::Sftp(s) => s.upload(local, into, progress, cancel).await,
            Remote::Scp(s) => s.upload(local, into, progress, cancel).await,
            Remote::Ftp(f) => f.upload(local, into, progress, cancel).await,
        }
    }

    /// Baja un archivo o carpeta remota adentro de la carpeta local `into`.
    pub async fn download(&self, remote: &str, into: &Path, progress: Progress<'_>, cancel: &AtomicBool) -> Result<()> {
        self.fetch(remote, into, progress, cancel).await?.report()
    }

    async fn fetch(&self, remote: &str, into: &Path, progress: Progress<'_>, cancel: &AtomicBool) -> Result<Left> {
        match self {
            Remote::Sftp(s) => s.download(remote, into, progress, cancel).await,
            Remote::Scp(s) => s.download(remote, into, progress, cancel).await.map(|()| Left::default()),
            Remote::Ftp(f) => f.download(remote, into, progress, cancel).await,
        }
    }

    /// De un servidor a otro. Entre dos SFTP va directo; si no, pasa por una carpeta
    /// temporal de esta PC (el progreso cuenta la bajada y la subida a la mitad cada una).
    pub async fn copy_to(&self, other: &Remote, remote: &str, into: &str, progress: Progress<'_>, cancel: &AtomicBool) -> Result<()> {
        if let (Remote::Sftp(a), Remote::Sftp(b)) = (self, other) {
            return a.copy_to(b, remote, into, progress, cancel).await?.report();
        }
        let tmp = std::env::temp_dir().join(format!("ethereon-copy-{}-{}", std::process::id(), millis()));
        std::fs::create_dir_all(&tmp).map_err(io_err)?;
        let half = |n: u64, f: &str| progress(n / 2, f);
        let r = async {
            // Lo que ya quedo afuera al bajar no esta para subir: alcanza con contar eso.
            let left = self.fetch(remote, &tmp, &half, cancel).await?;
            other.upload(&tmp.join(local_name(rname(remote))?), into, &half, cancel).await?;
            left.report()
        }
        .await;
        let _ = std::fs::remove_dir_all(&tmp);
        r
    }
}

fn millis() -> u128 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

/// Una ruta entre comillas simples para `sh`.
fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

// ---------------------------------------------------------------------------------- SCP

pub struct Scp {
    conn: Arc<Conn>,
}

/// Los pasos de una subida por SCP, en orden (el protocolo entra y sale de carpetas).
enum Step {
    Enter(String),
    File(PathBuf, String, u64),
    Leave,
}

impl Scp {
    pub fn new(conn: Arc<Conn>) -> Self {
        Scp { conn }
    }

    /// Corre un comando y devuelve la salida; un codigo distinto de 0 es un error con lo
    /// que dijo por stderr.
    async fn sh(&self, cmd: &str) -> Result<String> {
        self.conn.touch();
        let r = ssh::exec(&self.conn, cmd, None, Duration::from_secs(60), 8 << 20).await.map_err(|e| Error::Invalid(format!("ssh: {e}")))?;
        if r.exit_code.unwrap_or(1) != 0 {
            let err = String::from_utf8_lossy(&r.stderr).trim().to_string();
            let first = cmd.split_whitespace().next().unwrap_or("");
            return Err(Error::Invalid(if err.is_empty() { format!("`{first}` failed on the server") } else { err }));
        }
        Ok(String::from_utf8_lossy(&r.stdout).to_string())
    }

    async fn home(&self) -> Result<String> {
        Ok(self.sh("pwd").await?.trim().to_string())
    }

    async fn canonical(&self, path: &str) -> Result<String> {
        let p = q(path);
        Ok(self.sh(&format!("cd -- {p} 2>/dev/null && pwd || readlink -f -- {p}")).await?.trim().to_string())
    }

    async fn list(&self, path: &str) -> Result<Vec<FileEntry>> {
        // -L sigue los enlaces (un enlace a carpeta se abre como carpeta); -n sin nombres de
        // usuario (no hacen falta y no tienen espacios).
        let out = self.sh(&format!("LC_ALL=C ls -lanL -- {}", q(path))).await?;
        Ok(out.lines().filter_map(parse_ls).filter(|e| e.name != "." && e.name != "..").collect())
    }

    async fn size_of(&self, path: &str) -> Result<u64> {
        let out = self.sh(&format!("du -sk -- {}", q(path))).await?;
        Ok(out.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 1024)
    }

    /// Un canal con `scp` corriendo del otro lado.
    async fn channel(&self, cmd: &str) -> Result<russh::ChannelStream<russh::client::Msg>> {
        self.conn.touch();
        let ch = self.conn.target().channel_open_session().await.map_err(|e| Error::Invalid(format!("ssh: {e}")))?;
        ch.exec(true, cmd).await.map_err(|e| Error::Invalid(format!("ssh: {e}")))?;
        Ok(ch.into_stream())
    }

    async fn upload(&self, local: &Path, into: &str, progress: Progress<'_>, cancel: &AtomicBool) -> Result<Left> {
        let (steps, left) = plan(local)?;
        let stream = self.channel(&format!("scp -r -t -- {}", q(into))).await?;
        let (r, mut w) = tokio::io::split(stream);
        let mut r = BufReader::new(r);
        // El archivo que se esta mandando y, si reemplaza a otro, donde quedo la copia de ese.
        let mut at: Option<(String, Option<String>)> = None;
        let sent = self.send(steps, into, &mut r, &mut w, &mut at, progress, cancel).await;
        if sent.is_ok() {
            return w.shutdown().await.map(|()| left).map_err(io_err);
        }
        drop((r, w));
        if let Some((path, old)) = at {
            // Un segundo: el `scp` del otro lado tiene que soltar el archivo primero.
            let undo = match &old {
                Some(old) => format!("sleep 1; cat {0} > {1} && rm -f {0}", q(old), q(&path)),
                None => format!("sleep 1; rm -f -- {}", q(&path)), // no dejar un archivo a medias
            };
            let undone = self.sh(&undo).await;
            if let (Some(old), Err(_), Err(e)) = (old, undone, &sent) {
                return Err(Error::Invalid(format!("{e}. The file that was there is next to it: {}", rname(&old))));
            }
        }
        sent.map(|()| left)
    }

    #[allow(clippy::too_many_arguments)]
    async fn send<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
        &self,
        steps: Vec<Step>,
        into: &str,
        mut r: &mut BufReader<R>,
        w: &mut W,
        at: &mut Option<(String, Option<String>)>,
        progress: Progress<'_>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        ack(&mut r).await?;
        let mut dir = vec![into.to_string()];
        for step in steps {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            self.conn.touch();
            match step {
                Step::Enter(name) => {
                    w.write_all(format!("D0755 0 {name}\n").as_bytes()).await.map_err(io_err)?;
                    ack(&mut r).await?;
                    dir.push(rjoin(dir.last().unwrap(), &name));
                }
                Step::Leave => {
                    w.write_all(b"E\n").await.map_err(io_err)?;
                    ack(&mut r).await?;
                    dir.pop();
                }
                Step::File(path, name, size) => {
                    let to = rjoin(dir.last().unwrap(), &name);
                    let big = size >= CHUNK as u64;
                    let old = if big { self.keep_old(&to).await } else { None };
                    w.write_all(format!("C0644 {size} {name}\n").as_bytes()).await.map_err(io_err)?;
                    if let Err(e) = ack(&mut r).await {
                        // No lo quiso abrir: el de antes esta como estaba y la copia sobra.
                        if let Some(old) = old {
                            let _ = self.sh(&format!("rm -f -- {}", q(&old))).await;
                        }
                        return Err(e);
                    }
                    if big {
                        *at = Some((to, old.clone()));
                    }
                    let mut f = tokio::fs::File::open(&path).await.map_err(io_err)?;
                    let mut buf = vec![0u8; CHUNK];
                    let mut left = size;
                    while left > 0 {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(cancelled());
                        }
                        let n = f.read(&mut buf[..CHUNK.min(left as usize)]).await.map_err(io_err)?;
                        if n == 0 {
                            return Err(Error::Invalid(format!("{name} changed while it was being sent")));
                        }
                        w.write_all(&buf[..n]).await.map_err(io_err)?;
                        left -= n as u64;
                        progress(n as u64, &name);
                    }
                    w.write_all(&[0]).await.map_err(io_err)?;
                    ack(&mut r).await?;
                    *at = None;
                    if let Some(old) = old {
                        let _ = self.sh(&format!("rm -f -- {}", q(&old))).await;
                    }
                }
            }
        }
        Ok(())
    }

    /// Una copia al lado del archivo que se va a reemplazar, si hay uno y el servidor puede: donde
    /// esta. Sin copia (sin lugar, o un equipo sin `cp`) se reemplaza igual, como hace `scp`.
    async fn keep_old(&self, path: &str) -> Option<String> {
        let dir = path.rfind('/').map_or("", |i| &path[..=i]);
        let old = format!("{dir}{}.old", temp_name(rname(path)));
        let (p, o) = (q(path), q(&old));
        // Un `cp` a medias (sin lugar) no se deja.
        self.sh(&format!("[ -f {p} ] && {{ cp -p -- {p} {o} || {{ rm -f -- {o}; false; }}; }}")).await.ok().map(|_| old)
    }

    async fn download(&self, remote: &str, into: &Path, progress: Progress<'_>, cancel: &AtomicBool) -> Result<()> {
        let stream = self.channel(&format!("scp -r -f -- {}", q(remote))).await?;
        let (r, mut w) = tokio::io::split(stream);
        let mut r = BufReader::new(r);
        let mut dirs = vec![into.to_path_buf()];
        w.write_all(&[0]).await.map_err(io_err)?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            self.conn.touch();
            let mut line = Vec::new();
            let n = r.read_until(b'\n', &mut line).await.map_err(io_err)?;
            if n == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&line[1..]).trim_end().to_string();
            let here = dirs.last().unwrap().clone();
            match line[0] {
                b'C' => {
                    let (size, name) = header(&text)?;
                    let path = here.join(local_name(&name)?);
                    w.write_all(&[0]).await.map_err(io_err)?;
                    save_local(&mut (&mut r).take(size), io_err, Some(size), &path, &Feed { name: &name, progress, cancel }).await?;
                    ack(&mut r).await?;
                    w.write_all(&[0]).await.map_err(io_err)?;
                }
                b'D' => {
                    let (_, name) = header(&text)?;
                    let path = here.join(local_name(&name)?);
                    std::fs::create_dir_all(&path).map_err(io_err)?;
                    dirs.push(path);
                    w.write_all(&[0]).await.map_err(io_err)?;
                }
                b'E' => {
                    if dirs.len() > 1 {
                        dirs.pop();
                    }
                    w.write_all(&[0]).await.map_err(io_err)?;
                }
                b'T' => w.write_all(&[0]).await.map_err(io_err)?,
                1 | 2 => return Err(Error::Invalid(format!("scp: {text}"))),
                _ => return Err(Error::Invalid(format!("scp: unexpected answer `{}`", String::from_utf8_lossy(&line).trim()))),
            }
        }
        Ok(())
    }
}

/// Lo que hay que mandar para subir `local` (archivo o carpeta), en orden.
fn plan(local: &Path) -> Result<(Vec<Step>, Left)> {
    fn walk(item: &Item, out: &mut Vec<Step>, left: &mut Left) -> Result<()> {
        let p = item.path.as_path();
        let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| Error::Invalid("bad file name".into()))?.to_string();
        if name.contains('\n') {
            return Err(Error::Invalid(format!("SCP can't send a name with a line break: {name:?}")));
        }
        if p.is_dir() {
            let Some(trail) = item.enter() else {
                left.add(p.to_string_lossy());
                return Ok(());
            };
            out.push(Step::Enter(name));
            for e in std::fs::read_dir(p).map_err(io_err)? {
                walk(&Item::inside(&e.map_err(io_err)?, &trail), out, left)?;
            }
            out.push(Step::Leave);
        } else if item.broken() {
            left.add(p.to_string_lossy());
        } else {
            let size = std::fs::metadata(p).map_err(io_err)?.len();
            out.push(Step::File(p.to_path_buf(), name, size));
        }
        Ok(())
    }
    let (mut out, mut left) = (Vec::new(), Left::default());
    walk(&Item::first(local), &mut out, &mut left)?;
    Ok((out, left))
}

/// La respuesta de `scp` a cada paso: 0 = bien, 1 o 2 = error con un mensaje.
async fn ack<R: AsyncRead + Unpin>(r: &mut BufReader<R>) -> Result<()> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b).await.map_err(|e| Error::Invalid(format!("scp: {e}. Is scp installed on the server?")))?;
    if b[0] == 0 {
        return Ok(());
    }
    let mut msg = String::new();
    let _ = r.read_line(&mut msg).await;
    Err(Error::Invalid(format!("scp: {}", msg.trim())))
}

/// `C0644 1234 nombre` (sin la letra) -> (1234, "nombre").
fn header(text: &str) -> Result<(u64, String)> {
    let mut it = text.splitn(3, ' ');
    let _mode = it.next();
    let size = it.next().and_then(|s| s.parse().ok());
    let name = it.next();
    match (size, name) {
        (Some(s), Some(n)) if !n.is_empty() && !n.contains('/') && n != ".." => Ok((s, n.to_string())),
        _ => Err(Error::Invalid(format!("scp: bad header `{text}`"))),
    }
}

/// Una linea de `ls -lanL`: `drwxr-xr-x  2 1000 1000  4096 Nov 19 10:30 nombre con espacios`.
fn parse_ls(line: &str) -> Option<FileEntry> {
    let mut rest = line;
    let mut fields = Vec::new();
    for _ in 0..8 {
        let t = rest.trim_start();
        let end = t.find(char::is_whitespace)?;
        fields.push(&t[..end]);
        rest = &t[end..];
    }
    let perms = fields[0];
    if perms.len() < 10 || !"-dlcbps".contains(&perms[..1]) {
        return None;
    }
    // El nombre es lo que queda despues de un solo espacio (puede empezar con espacios).
    let name = rest.strip_prefix(' ').unwrap_or(rest).to_string();
    if name.is_empty() {
        return None;
    }
    Some(FileEntry {
        name,
        dir: perms.starts_with('d'),
        link: false,
        size: fields[4].parse().unwrap_or(0),
        mtime: None,
        mode: Some(mode_of(perms)),
    })
}

/// `rwxr-xr-x` -> 0o755.
fn mode_of(perms: &str) -> u32 {
    perms.chars().skip(1).take(9).enumerate().fold(0, |m, (i, c)| if c == '-' { m } else { m | 1 << (8 - i) })
}

// ---------------------------------------------------------------------------------- FTP

type FtpStream = suppaftp::tokio::AsyncRustlsFtpStream;

/// Como llegar a un servidor FTP. Se guarda para reconectar.
#[derive(Clone)]
pub struct FtpParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Zeroizing<String>,
    pub tls: bool,
}

pub struct Ftp {
    p: FtpParams,
    s: tokio::sync::Mutex<(FtpStream, Instant)>,
}

fn ftp_err(e: suppaftp::FtpError) -> Error {
    let s = e.to_string();
    if s.contains("invalid peer certificate") || s.contains("UnknownIssuer") {
        return Error::Invalid(format!("ftps: the server's certificate is not trusted by Windows ({s})"));
    }
    Error::Invalid(format!("ftp: {s}"))
}

/// TLS con los certificados de Windows (como el navegador), con ring como en todo Ethereon.
fn tls_connector() -> Result<suppaftp::tokio::AsyncRustlsConnector> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone()).map_err(|e| Error::Invalid(format!("tls: {e}")))?;
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Invalid(format!("tls: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(cfg)).into())
}

/// Despues de cuanto sin uso se prueba la conexion antes de usarla.
const FTP_IDLE: Duration = Duration::from_secs(45);

impl Ftp {
    pub async fn open(p: FtpParams) -> Result<Self> {
        let s = Self::connect(&p).await?;
        Ok(Ftp { p, s: tokio::sync::Mutex::new((s, Instant::now())) })
    }

    async fn connect(p: &FtpParams) -> Result<FtpStream> {
        let addr = (p.host.as_str(), p.port);
        let mut s = tokio::time::timeout(Duration::from_secs(15), FtpStream::connect(addr))
            .await
            .map_err(|_| Error::Invalid(format!("ftp: no answer from {}:{} after 15 s", p.host, p.port)))?
            .map_err(ftp_err)?;
        if p.tls {
            s = s.into_secure(tls_connector()?, &p.host).await.map_err(ftp_err)?;
        }
        // Detras de NAT el servidor anuncia su IP privada para el modo pasivo: se usa la del
        // control.
        s.set_passive_nat_workaround(true);
        s.login(p.user.as_str(), p.password.as_str()).await.map_err(ftp_err)?;
        s.transfer_type(suppaftp::types::FileType::Binary).await.map_err(ftp_err)?;
        Ok(s)
    }

    /// La sesion de control, reconectando si el servidor la corto por inactividad.
    async fn ctl(&self) -> Result<tokio::sync::MutexGuard<'_, (FtpStream, Instant)>> {
        let mut g = self.s.lock().await;
        if g.1.elapsed() > FTP_IDLE && g.0.noop().await.is_err() {
            g.0 = Self::connect(&self.p).await?;
        }
        g.1 = Instant::now();
        Ok(g)
    }

    async fn home(&self) -> Result<String> {
        self.ctl().await?.0.pwd().await.map_err(ftp_err)
    }

    async fn canonical(&self, path: &str) -> Result<String> {
        let mut g = self.ctl().await?;
        g.0.cwd(path).await.map_err(ftp_err)?;
        g.0.pwd().await.map_err(ftp_err)
    }

    async fn list(&self, path: &str) -> Result<Vec<FileEntry>> {
        let mut g = self.ctl().await?;
        // MLSD es el listado con formato fijo; los servidores viejos solo tienen LIST.
        let lines = match g.0.mlsd(Some(path)).await {
            Ok(l) => l,
            Err(_) => g.0.list(Some(path)).await.map_err(ftp_err)?,
        };
        Ok(lines
            .iter()
            .filter_map(|l| l.parse::<suppaftp::list::File>().ok())
            .filter(|f| f.name() != "." && f.name() != "..")
            .map(|f| FileEntry {
                name: f.name().to_string(),
                dir: f.is_directory(),
                link: f.is_symlink(),
                size: f.size() as u64,
                mtime: f.modified().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()).filter(|s| *s > 0),
                mode: None,
            })
            .collect())
    }

    async fn mkdir(&self, path: &str) -> Result<()> {
        self.ctl().await?.0.mkdir(path).await.map_err(ftp_err)
    }

    async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.ctl().await?.0.rename(from, to).await.map_err(ftp_err)
    }

    /// Si una ruta es una carpeta (si se puede entrar).
    async fn is_dir(&self, path: &str) -> Result<bool> {
        Ok(self.ctl().await?.0.cwd(path).await.is_ok())
    }

    /// Los nombres de una carpeta que son enlaces. Con `LIST`: en `MLSD` varios servidores
    /// (ProFTPD, Pure-FTPd) muestran un enlace a una carpeta como si fuera la carpeta.
    async fn links(&self, dir: &str) -> Result<HashSet<String>> {
        let lines = self.ctl().await?.0.list(Some(dir)).await.map_err(ftp_err)?;
        Ok(lines
            .iter()
            .filter(|l| l.starts_with('l'))
            .filter_map(|l| l.parse::<suppaftp::list::File>().ok())
            .filter(|f| f.is_symlink())
            .map(|f| f.name().to_string())
            .collect())
    }

    /// Borra un archivo o una carpeta con todo lo que tiene. De un enlace, solo el enlace: entrar
    /// borraria lo que hay del otro lado.
    async fn remove(&self, path: &str) -> Result<()> {
        let path = path.trim_end_matches('/');
        let parent = match path.rfind('/') {
            Some(0) => "/",
            Some(i) => &path[..i],
            None => ".",
        };
        if !self.is_dir(path).await? || self.links(parent).await?.contains(rname(path)) {
            return self.ctl().await?.0.rm(path).await.map_err(ftp_err);
        }
        let mut dirs = vec![path.to_string()];
        let mut stack = vec![path.to_string()];
        while let Some(d) = stack.pop() {
            let links = self.links(&d).await?;
            for e in self.list(&d).await? {
                let p = rjoin(&d, &e.name);
                if e.dir && !links.contains(&e.name) {
                    dirs.push(p.clone());
                    stack.push(p);
                } else {
                    self.ctl().await?.0.rm(&p).await.map_err(ftp_err)?;
                }
            }
        }
        for d in dirs.iter().rev() {
            self.ctl().await?.0.rmdir(d).await.map_err(ftp_err)?;
        }
        Ok(())
    }

    async fn size_of(&self, path: &str) -> Result<u64> {
        if !self.is_dir(path).await? {
            return Ok(self.ctl().await?.0.size(path).await.map(|n| n as u64).unwrap_or(0));
        }
        let mut total = 0;
        let mut stack = vec![path.to_string()];
        while let Some(d) = stack.pop() {
            let links = self.links(&d).await.unwrap_or_default();
            for e in self.list(&d).await? {
                if links.contains(&e.name) {
                    continue; // puede volver a una carpeta de arriba
                }
                if e.dir {
                    stack.push(rjoin(&d, &e.name));
                } else {
                    total += e.size;
                }
            }
        }
        Ok(total)
    }

    async fn upload(&self, local: &Path, into: &str, progress: Progress<'_>, cancel: &AtomicBool) -> Result<Left> {
        // Una conexion propia: la de control queda libre para listar.
        let mut s = Self::connect(&self.p).await?;
        let name = local.file_name().and_then(|n| n.to_str()).ok_or_else(|| Error::Invalid("bad file name".into()))?;
        let mut left = Left::default();
        let mut stack = vec![(Item::first(local), rjoin(into, name))];
        while let Some((item, r)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let l = item.path.clone();
            if l.is_dir() {
                let Some(trail) = item.enter() else {
                    left.add(l.to_string_lossy());
                    continue;
                };
                if s.cwd(&r).await.is_err() {
                    s.mkdir(&r).await.map_err(ftp_err)?;
                }
                for e in std::fs::read_dir(&l).map_err(io_err)? {
                    let e = e.map_err(io_err)?;
                    stack.push((Item::inside(&e, &trail), rjoin(&r, &e.file_name().to_string_lossy())));
                }
            } else if item.broken() {
                left.add(l.to_string_lossy());
            } else {
                let mut src = tokio::fs::File::open(&l).await.map_err(io_err)?;
                Self::save(&mut s, &mut src, &r, &Feed { name: rname(&r), progress, cancel }).await?;
            }
        }
        let _ = s.quit().await;
        Ok(left)
    }

    /// Pasa `src` al archivo `to`. Si reemplaza a uno y es grande, sube con otro nombre y lo
    /// renombra encima; un servidor que no acepta ese nombre lo recibe directo.
    async fn save(s: &mut FtpStream, src: &mut tokio::fs::File, to: &str, feed: &Feed<'_>) -> Result<()> {
        feed.check()?;
        let mut buf = vec![0u8; CHUNK];
        let mut n = first_chunk(src, &mut buf).await.map_err(io_err)?;
        let dir = to.rfind('/').map_or("", |i| &to[..=i]);
        let tmp = format!("{dir}{}", temp_name(rname(to)));
        // El modo del que habia, para el nuevo (`SITE CHMOD`, si el servidor lo tiene).
        let mut mode = None;
        let mut open = None;
        if n == CHUNK && s.size(to).await.is_ok() {
            mode = s.list(Some(to)).await.ok().and_then(|l| l.iter().find_map(|x| ls_mode(x)));
            open = s.put_with_stream(&tmp).await.ok();
        }
        let beside = open.is_some();
        let writing = if beside { tmp.as_str() } else { to };
        let mut dst = match open {
            Some(d) => d,
            None => s.put_with_stream(to).await.map_err(ftp_err)?,
        };
        let written: Result<()> = async {
            while n > 0 {
                dst.write_all(&buf[..n]).await.map_err(io_err)?;
                feed.add(n);
                feed.check()?;
                n = src.read(&mut buf).await.map_err(io_err)?;
            }
            Ok(())
        }
        .await;
        let end = dst.finish().await.map(drop).map_err(ftp_err);
        let done = match written.and(end) {
            Ok(()) if beside => {
                if let Some(m) = mode {
                    let _ = s.site(format!("CHMOD {m:o} {writing}")).await;
                }
                Self::replace(s, &tmp, to).await
            }
            r => r,
        };
        if done.is_err() {
            let _ = s.rm(writing).await; // no dejar un archivo a medias
        }
        done
    }

    /// `tmp` en el lugar de `to`. Hay servidores que no renombran encima de otro archivo: ahi el
    /// de antes se corre a un lado, y vuelve si no se pudo.
    async fn replace(s: &mut FtpStream, tmp: &str, to: &str) -> Result<()> {
        if s.rename(tmp, to).await.is_ok() {
            return Ok(());
        }
        let old = format!("{tmp}.old");
        s.rename(to, old.as_str()).await.map_err(ftp_err)?;
        if let Err(e) = s.rename(tmp, to).await {
            let _ = s.rename(old.as_str(), to).await;
            return Err(ftp_err(e));
        }
        let _ = s.rm(&old).await;
        Ok(())
    }

    async fn download(&self, remote: &str, into: &Path, progress: Progress<'_>, cancel: &AtomicBool) -> Result<Left> {
        let mut s = Self::connect(&self.p).await?;
        let mut left = Left::default();
        // Por FTP no se puede preguntar a donde lleva un enlace: es una vuelta si se pasa dos veces
        // por uno del mismo nombre. `trail` son los nombres de los enlaces del camino.
        let mut stack = vec![(remote.to_string(), into.join(local_name(rname(remote))?), None, Trail::default())];
        while let Some((r, l, link, trail)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            if s.cwd(&r).await.is_ok() {
                let Some(trail) = link.map_or(Some(trail.clone()), |n| trail.enter(n)) else {
                    left.add(r);
                    continue;
                };
                let links = self.links(&r).await.unwrap_or_default();
                std::fs::create_dir_all(&l).map_err(io_err)?;
                for e in self.list(&r).await? {
                    let link = links.contains(&e.name).then(|| e.name.clone());
                    stack.push((rjoin(&r, &e.name), l.join(local_name(&e.name)?), link, trail.clone()));
                }
            } else {
                // Si se corta la conexion de datos parece el final del archivo: el tamaño lo dice.
                let size = s.size(&r).await.ok().map(|n| n as u64);
                let mut src = match s.retr_as_stream(&r).await {
                    Ok(x) => x,
                    Err(_) if link.is_some() => {
                        left.add(r); // un enlace a algo que no esta
                        continue;
                    }
                    Err(e) => return Err(ftp_err(e)),
                };
                let res = save_local(&mut src, io_err, size, &l, &Feed { name: rname(&r), progress, cancel }).await;
                let _ = src.finish().await;
                res?;
            }
        }
        let _ = s.quit().await;
        Ok(left)
    }
}

/// El modo de una linea de `ls -l` (`-rwxr-x---` -> 0750).
fn ls_mode(line: &str) -> Option<u32> {
    let p = line.split_whitespace().next()?;
    (p.len() >= 10 && p[..10].chars().all(|c| "rwx-".contains(c))).then(|| mode_of(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// Un servidor FTP en memoria, con lo justo para las transferencias: rutas planas (`/a/b`),
    /// enlaces, y las mañas de los servidores de verdad.
    #[derive(Default)]
    struct FakeFtp {
        files: Mutex<BTreeMap<String, Node>>,
        /// Los pedidos que recibio.
        log: Mutex<Vec<String>>,
        /// `RNTO` encima de un archivo falla.
        no_overwrite: bool,
        /// No acepta nombres que empiecen con punto.
        no_dots: bool,
        /// Corta la bajada a la mitad.
        cut: bool,
        /// `MLSD` que muestra los enlaces como carpetas (ProFTPD); si no, no hay `MLSD`.
        mlsd: bool,
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Node {
        Dir,
        File(Vec<u8>, u32),
        /// A una carpeta.
        Link(&'static str),
    }

    impl FakeFtp {
        fn with(files: &[(&str, Node)]) -> FakeFtp {
            FakeFtp { files: Mutex::new(files.iter().map(|(p, n)| (p.to_string(), n.clone())).collect()), ..Default::default() }
        }

        fn paths(&self) -> Vec<String> {
            self.files.lock().unwrap().keys().cloned().collect()
        }

        /// La ruta con el primer tramo resuelto si es un enlace.
        fn real(&self, p: &str) -> String {
            let f = self.files.lock().unwrap();
            for (k, n) in f.iter() {
                if let Node::Link(to) = n {
                    if let Some(rest) = p.strip_prefix(k.as_str()).filter(|r| r.is_empty() || r.starts_with('/')) {
                        return format!("{to}{rest}");
                    }
                }
            }
            p.to_string()
        }

        async fn start(self) -> (Arc<FakeFtp>, Remote) {
            let me = Arc::new(self);
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let s = me.clone();
            tokio::spawn(async move {
                while let Ok((c, _)) = l.accept().await {
                    let s = s.clone();
                    tokio::spawn(async move { s.serve(c).await });
                }
            });
            let p = FtpParams { host: "127.0.0.1".into(), port, user: "u".into(), password: Zeroizing::new("p".into()), tls: false };
            (me, Remote::Ftp(Ftp::open(p).await.unwrap()))
        }

        async fn serve(&self, c: tokio::net::TcpStream) -> Option<()> {
            let (r, mut w) = tokio::io::split(c);
            let mut lines = BufReader::new(r).lines();
            let mut data: Option<tokio::net::TcpListener> = None;
            let mut from = String::new();
            w.write_all(b"220 hi\r\n").await.ok()?;
            while let Some(line) = lines.next_line().await.ok()? {
                self.log.lock().unwrap().push(line.clone());
                let (cmd, arg) = line.split_once(' ').unwrap_or((&line, ""));
                let arg = arg.trim();
                let node = |p: &str| self.files.lock().unwrap().get(p).cloned();
                let dotted = self.no_dots && rname(arg).starts_with('.');
                let answer: String = match cmd {
                    "USER" => "331 pass".into(),
                    "PASS" => "230 in".into(),
                    "TYPE" | "NOOP" => "200 ok".into(),
                    "QUIT" => "221 bye".into(),
                    "PWD" => "257 \"/\"".into(),
                    "CWD" => if matches!(node(&self.real(arg)), Some(Node::Dir)) { "250 ok" } else { "550 no" }.into(),
                    "SIZE" => match node(&self.real(arg)) {
                        Some(Node::File(d, _)) => format!("213 {}", d.len()),
                        _ => "550 no".into(),
                    },
                    "PASV" => {
                        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.ok()?;
                        let p = l.local_addr().ok()?.port();
                        data = Some(l);
                        format!("227 ok (127,0,0,1,{},{})", p >> 8, p & 255)
                    }
                    "RETR" if !matches!(node(&self.real(arg)), Some(Node::File(..))) => "550 no".into(),
                    "STOR" if dotted => "553 name not allowed".into(),
                    "MLSD" if !self.mlsd => "502 not here".into(),
                    "STOR" | "RETR" | "LIST" | "MLSD" => {
                        w.write_all(b"150 go\r\n").await.ok()?;
                        let (mut d, _) = data.take()?.accept().await.ok()?;
                        let real = self.real(arg);
                        match cmd {
                            "STOR" => {
                                // Como los de verdad: el archivo se vacia apenas empieza.
                                let mode = |s: &FakeFtp| match s.files.lock().unwrap().get(&real) {
                                    Some(Node::File(_, m)) => *m,
                                    _ => 0o644,
                                };
                                let m = mode(self);
                                self.files.lock().unwrap().insert(real.clone(), Node::File(Vec::new(), m));
                                let mut buf = Vec::new();
                                let _ = d.read_to_end(&mut buf).await;
                                self.files.lock().unwrap().insert(real.clone(), Node::File(buf, m));
                            }
                            "RETR" => {
                                if let Some(Node::File(b, _)) = node(&real) {
                                    d.write_all(&b[..if self.cut { b.len() / 2 } else { b.len() }]).await.ok()?;
                                }
                            }
                            _ => {
                                let mut out = String::new();
                                for (k, n) in self.files.lock().unwrap().iter() {
                                    let (dir, name) = k.rsplit_once('/').unwrap();
                                    if *k != real && dir != real.trim_end_matches('/') {
                                        continue;
                                    }
                                    let (perms, size, name) = match n {
                                        Node::Dir if *k == real => continue,
                                        Node::Dir => ("drwxr-xr-x", 0, name.to_string()),
                                        Node::File(b, m) => (if *m == 0o750 { "-rwxr-x---" } else { "-rw-r--r--" }, b.len(), name.to_string()),
                                        Node::Link(to) => ("lrwxrwxrwx", 4, format!("{name} -> {to}")),
                                    };
                                    if cmd == "MLSD" {
                                        let kind = if perms.starts_with('-') { "file" } else { "dir" };
                                        let name = name.split(" -> ").next().unwrap();
                                        out.push_str(&format!("type={kind};size={size};modify=20200101000000; {name}\r\n"));
                                        continue;
                                    }
                                    out.push_str(&format!("{perms} 1 u g {size} Jan 01 2020 {name}\r\n"));
                                }
                                d.write_all(out.as_bytes()).await.ok()?;
                            }
                        }
                        let _ = d.shutdown().await;
                        "226 done".into()
                    }
                    "RNFR" => {
                        from = arg.to_string();
                        if node(arg).is_some() { "350 to?" } else { "550 no" }.into()
                    }
                    "RNTO" if dotted => "553 name not allowed".into(),
                    "RNTO" if self.no_overwrite && node(arg).is_some() => "550 exists".into(),
                    "RNTO" => {
                        let mut f = self.files.lock().unwrap();
                        let n = f.remove(&from)?;
                        f.insert(arg.into(), n);
                        "250 ok".into()
                    }
                    "DELE" if !matches!(node(arg), Some(Node::File(..) | Node::Link(_))) && node(&self.real(arg)).is_none() => "550 no".into(),
                    "DELE" => {
                        let p = if node(arg).is_some() { arg.to_string() } else { self.real(arg) };
                        self.files.lock().unwrap().remove(&p);
                        "250 ok".into()
                    }
                    "RMD" => {
                        self.files.lock().unwrap().remove(arg);
                        "250 ok".into()
                    }
                    "SITE" => {
                        let mut it = arg.splitn(3, ' ').skip(1);
                        let m = u32::from_str_radix(it.next()?, 8).ok()?;
                        if let Some(Node::File(_, old)) = self.files.lock().unwrap().get_mut(it.next()?) {
                            *old = m;
                        }
                        "200 ok".into()
                    }
                    _ => "502 not here".into(),
                };
                w.write_all(format!("{answer}\r\n").as_bytes()).await.ok()?;
            }
            Some(())
        }
    }

    /// Reemplazar por FTP un archivo grande: cancelar deja el de antes, y al terminar queda el
    /// nuevo con su modo y nada mas, tambien con servidores que no renombran encima o no aceptan el
    /// nombre del temporal.
    #[tokio::test]
    async fn ftp_replace_keeps_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("run.sh");
        let new = vec![b'n'; CHUNK * 3];
        std::fs::write(&local, &new).unwrap();
        let old = Node::File(b"old".to_vec(), 0o750);
        let no = AtomicBool::new(false);
        for (no_overwrite, no_dots) in [(false, false), (true, false), (false, true)] {
            let s = FakeFtp { no_overwrite, no_dots, ..FakeFtp::with(&[("/w", Node::Dir), ("/w/run.sh", old.clone())]) };
            let (s, r) = s.start().await;
            if !no_dots {
                let cancel = AtomicBool::new(false);
                let stop = |_: u64, _: &str| cancel.store(true, Ordering::Relaxed);
                assert!(r.upload(&local, "/w", &stop, &cancel).await.unwrap_err().to_string().contains("cancelled"));
                assert_eq!(s.paths(), ["/w", "/w/run.sh"]);
                assert_eq!(s.files.lock().unwrap()["/w/run.sh"], old);
            }
            r.upload(&local, "/w", &|_, _| {}, &no).await.unwrap();
            assert_eq!(s.paths(), ["/w", "/w/run.sh"], "{:?}", s.log.lock().unwrap());
            assert!(s.files.lock().unwrap()["/w/run.sh"] == Node::File(new.clone(), 0o750), "{no_overwrite} {no_dots}");
        }
    }

    /// Borrar un enlace a una carpeta borra el enlace, no lo que hay adentro de la carpeta; tampoco
    /// cuando el enlace esta adentro de lo que se borra.
    #[tokio::test]
    async fn ftp_removing_a_link_leaves_its_folder() {
        for mlsd in [true, false] {
            let file = || Node::File(b"x".to_vec(), 0o644);
            let s = FakeFtp {
                mlsd,
                ..FakeFtp::with(&[
                    ("/", Node::Dir),
                    ("/data", Node::Dir),
                    ("/data/photo.jpg", file()),
                    ("/link", Node::Link("/data")),
                    ("/old", Node::Dir),
                    ("/old/a.txt", file()),
                    ("/old/inner", Node::Link("/data")),
                    ("/old/sub", Node::Dir),
                    ("/old/sub/b.txt", file()),
                ])
            };
            let (s, r) = s.start().await;
            r.remove("/link").await.unwrap();
            assert!(s.paths().contains(&"/data/photo.jpg".to_string()), "{:?}", s.log.lock().unwrap());
            assert!(!s.paths().contains(&"/link".to_string()));
            r.remove("/old").await.unwrap();
            assert_eq!(s.paths(), ["/", "/data", "/data/photo.jpg"], "mlsd: {mlsd}");
            r.remove("/data/photo.jpg").await.unwrap();
            assert_eq!(s.paths(), ["/", "/data"]);
        }
    }

    /// Bajar una carpeta con un enlace que vuelve a ella termina, trae lo demas y lo dice.
    #[tokio::test]
    async fn ftp_links_do_not_loop() {
        let file = || Node::File(b"x".to_vec(), 0o644);
        for mlsd in [true, false] {
            let s = FakeFtp {
                mlsd,
                ..FakeFtp::with(&[
                    ("/", Node::Dir),
                    ("/data", Node::Dir),
                    ("/data/photo.jpg", file()),
                    ("/data/again", Node::Link("/data")),
                    ("/data/lost", Node::Link("/gone")),
                ])
            };
            let (_s, r) = s.start().await;
            let dir = tempfile::tempdir().unwrap();
            let no = AtomicBool::new(false);
            let e = r.download("/data", dir.path(), &|_, _| {}, &no).await.unwrap_err().to_string();
            assert!(e.contains("everything was copied except") && e.contains("/data/lost"), "{mlsd}: {e}");
            assert_eq!(std::fs::read(dir.path().join("data/photo.jpg")).unwrap(), b"x");
            assert_eq!(r.size_of("/data").await.unwrap(), 1, "{mlsd}");
        }
    }

    /// Una bajada que se corta no pasa por completa ni pisa lo que habia.
    #[tokio::test]
    async fn ftp_download_cut_short_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let no = AtomicBool::new(false);
        for (size, cut) in [(CHUNK * 3, true), (100, true), (CHUNK * 3, false)] {
            let s = FakeFtp { cut, ..FakeFtp::with(&[("/a.bin", Node::File(vec![b'n'; size], 0o644))]) };
            let (_s, r) = s.start().await;
            std::fs::write(dir.path().join("a.bin"), b"mine").unwrap();
            let got = r.download("/a.bin", dir.path(), &|_, _| {}, &no).await;
            assert_eq!(got.is_err(), cut);
            let now = std::fs::read(dir.path().join("a.bin")).unwrap();
            assert_eq!(now.len(), if cut { 4 } else { size });
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn ls_lines() {
        let e = parse_ls("drwxr-xr-x  2 1000 1000  4096 Nov 19 10:30 my dir").unwrap();
        assert!(e.dir);
        assert_eq!(e.name, "my dir");
        assert_eq!(e.mode, Some(0o755));
        let f = parse_ls("-rw-r--r-- 1 0 0 1234 Jan  2  2025 notes.txt").unwrap();
        assert!(!f.dir);
        assert_eq!(f.size, 1234);
        assert_eq!(f.name, "notes.txt");
        assert!(parse_ls("total 12").is_none());
    }

    #[test]
    fn scp_header() {
        assert_eq!(header("0644 1234 file name.bin").unwrap(), (1234, "file name.bin".into()));
        assert!(header("0644 12 ../evil").is_err());
        assert!(header("0644 12 a/b").is_err());
    }

    #[test]
    fn quoting() {
        assert_eq!(q("it's"), r"'it'\''s'");
    }
}
