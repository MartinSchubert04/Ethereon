//! Etherm de repuesto (opcional): `etherm --resident` arranca una ventana entera, oculta, con la
//! shell ya en el prompt, y espera en un pipe con nombre. Un `etherm` sin argumentos primero
//! pregunta ahi: si hay repuesto, ese se muestra (unos milisegundos) y el que pregunto sale; el
//! que se mostro lanza el repuesto siguiente. Sin repuesto, arranca normal.
//!
//! Lo que cuesta: un proceso oculto con su PowerShell abierta todo el tiempo (memoria, ~150 MB), y
//! la shell nueva arranca con el entorno de cuando se creo el repuesto. `etherm --resident=off`
//! cierra el que haya. Ver docs/etherm-perf.md.
//!
//! El pipe es de esta sesion de Windows y de este usuario (los de otras maquinas se rechazan), y lo
//! unico que se manda es si mostrarse en modo prueba y donde anotar la traza.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, PostMessageW};

/// Lo que pide el que quiere una ventana.
#[derive(Default)]
pub struct Request {
    /// ETHERM_TEST=1 del que pidio: mostrarse sin activarse y al fondo.
    pub test: bool,
    /// ETHERM_STARTUP_TRACE del que pidio.
    pub trace: Option<OsString>,
    /// `--resident=off`: cerrarse sin mostrarse.
    pub quit: bool,
}

impl Request {
    fn encode(&self) -> Vec<u16> {
        let mut v: Vec<u16> = Vec::new();
        v.push(self.test as u16);
        v.push(self.quit as u16);
        if let Some(t) = &self.trace {
            v.extend(t.encode_wide());
        }
        v
    }

    fn decode(v: &[u16]) -> Option<Self> {
        let (&test, rest) = v.split_first()?;
        let (&quit, trace) = rest.split_first()?;
        Some(Request { test: test == 1, quit: quit == 1, trace: (!trace.is_empty()).then(|| OsString::from_wide(trace)) })
    }
}

/// Por sesion de Windows y usuario. El de prueba (ETHERM_TEST=1) es otro: un `etherm` de verdad
/// nunca muestra un repuesto de prueba ni al reves.
fn pipe_name(test: bool) -> Vec<u16> {
    let mut session = 0u32;
    unsafe {
        let _ = windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut session);
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    let kind = if test { "-test" } else { "" };
    format!(r"\\.\pipe\etherm-spare{kind}-{session}-{user}").encode_utf16().chain(std::iter::once(0)).collect()
}

fn write_all(h: HANDLE, bytes: &[u8]) -> bool {
    let mut n = 0;
    unsafe { WriteFile(h, Some(bytes), Some(&mut n), None) }.is_ok() && n as usize == bytes.len()
}

fn read_exact(h: HANDLE, buf: &mut [u8]) -> bool {
    let mut got = 0;
    while got < buf.len() {
        let mut n = 0;
        if unsafe { ReadFile(h, Some(&mut buf[got..]), Some(&mut n), None) }.is_err() || n == 0 {
            return false;
        }
        got += n as usize;
    }
    true
}

/// Del lado del que arranca: si hay un repuesto, se lo pide. `true` = ya se mostro una ventana.
pub fn hand_off(req: &Request) -> bool {
    let name = pipe_name(req.test);
    unsafe {
        let Ok(h) = CreateFileW(PCWSTR(name.as_ptr()), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else {
            return false;
        };
        // El repuesto no tiene permiso para pasar al frente: se lo da este, que lo abrio el usuario.
        // En modo prueba no: nada de la prueba pasa al frente.
        let mut pid = 0;
        if !req.test && GetNamedPipeServerProcessId(h, &mut pid).is_ok() {
            let _ = AllowSetForegroundWindow(pid);
        }
        let body: Vec<u8> = req.encode().iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut ok = write_all(h, &(body.len() as u32).to_le_bytes()) && write_all(h, &body);
        let mut answer = [0u8];
        ok = ok && read_exact(h, &mut answer) && answer[0] == b'y';
        let _ = CloseHandle(h);
        ok
    }
}

static HWND_: AtomicIsize = AtomicIsize::new(0);
static PENDING: Mutex<Option<Request>> = Mutex::new(None);
/// El repuesto se mostro por el atajo: el hilo del pipe tiene que soltarlo (ver `retire`).
static GONE: AtomicBool = AtomicBool::new(false);
static SERVER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static TEST_PIPE: AtomicBool = AtomicBool::new(false);

/// Del lado del repuesto: abre el pipe (si ya hay otro repuesto, `false`) y espera en otro hilo.
/// Cuando llega un pedido le avisa a la ventana con `msg` (ver `set_window`).
pub fn serve(msg: u32, test: bool) -> bool {
    let name = pipe_name(test);
    TEST_PIPE.store(test, Ordering::Release);
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64,
            4096,
            0,
            None,
        )
    };
    if h.is_invalid() {
        return false;
    }
    let h = h.0 as isize;
    let t = std::thread::Builder::new()
        .name("spare".into())
        .spawn(move || {
            let h = HANDLE(h as *mut _);
            loop {
                let connected = unsafe { ConnectNamedPipe(h, None) }.is_ok() || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                if GONE.load(Ordering::Acquire) {
                    unsafe {
                        let _ = DisconnectNamedPipe(h);
                        let _ = CloseHandle(h);
                    }
                    return;
                }
                let mut len = [0u8; 4];
                let req = if connected && read_exact(h, &mut len) && u32::from_le_bytes(len) <= 8192 {
                    let mut body = vec![0u8; u32::from_le_bytes(len) as usize];
                    read_exact(h, &mut body).then(|| body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>()).and_then(|w| Request::decode(&w))
                } else {
                    None
                };
                let Some(req) = req else {
                    unsafe {
                        let _ = DisconnectNamedPipe(h);
                    }
                    continue;
                };
                // Hasta que la ventana exista (un pedido que llega mientras arranca el repuesto).
                while HWND_.load(Ordering::Acquire) == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                *PENDING.lock().unwrap() = Some(req);
                unsafe {
                    let _ = PostMessageW(Some(HWND(HWND_.load(Ordering::Acquire) as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
                let _ = write_all(h, b"y");
                unsafe {
                    let _ = FlushFileBuffers(h);
                    let _ = DisconnectNamedPipe(h);
                    let _ = CloseHandle(h);
                }
                return;
            }
        });
    match t {
        Ok(t) => {
            *SERVER.lock().unwrap() = Some(t);
            true
        }
        Err(_) => false,
    }
}

/// El repuesto se mostro sin pedido por el pipe (el atajo global): suelta el pipe, asi el repuesto
/// siguiente lo puede abrir. Despierta al hilo conectandose y espera a que lo cierre.
pub fn retire() {
    let Some(t) = SERVER.lock().unwrap().take() else { return };
    if t.is_finished() {
        return;
    }
    GONE.store(true, Ordering::Release);
    let name = pipe_name(TEST_PIPE.load(Ordering::Acquire));
    unsafe {
        if let Ok(h) = CreateFileW(PCWSTR(name.as_ptr()), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) {
            let _ = CloseHandle(h);
        }
    }
    let _ = t.join();
}

/// La ventana del repuesto ya existe y puede recibir el aviso.
pub fn set_window(hwnd: HWND) {
    HWND_.store(hwnd.0 as isize, Ordering::Release);
}

pub fn take() -> Option<Request> {
    PENDING.lock().unwrap().take()
}

/// Lanza el repuesto siguiente (sin la traza de este). Hereda el entorno, ETHERM_TEST incluido.
pub fn spawn_next() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--resident=next").env_remove("ETHERM_STARTUP_TRACE");
    let _ = cmd.spawn();
}
