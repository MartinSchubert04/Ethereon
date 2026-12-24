//! El pipe local entre las ventanas y `etherm --online`: lineas cortas de texto, sin bloquear.
//!
//! Es de esta sesion de Windows y de este usuario, y no acepta otras maquinas. El que lo crea exige ser
//! el primero (`FILE_FLAG_FIRST_PIPE_INSTANCE`): por eso hay un solo proceso de la red. Con
//! ETHERM_CONFIG_DIR (las pruebas) es otro pipe: nunca se cruza con el de verdad.

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;

/// Lo mas largo de una linea: la lista llena entra de sobra.
pub const LINE: usize = etherm_online::MAX_DOWN + 64;

pub struct Pipe {
    h: HANDLE,
    buf: Vec<u8>,
}

// Un handle: lo usa un hilo por vez.
unsafe impl Send for Pipe {}

impl Drop for Pipe {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

pub fn name() -> String {
    use std::hash::{Hash, Hasher};
    let mut session = 0u32;
    unsafe {
        let _ = windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut session);
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    let dir = std::env::var_os("ETHERM_CONFIG_DIR").filter(|d| !d.is_empty()).map(|d| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        d.hash(&mut h);
        format!("-{:x}", h.finish())
    });
    format!(r"\\.\pipe\etherm-online-{session}-{user}{}", dir.unwrap_or_default())
}

impl Pipe {
    /// Una punta que espera a una ventana. `first`: falla si ya hay otro proceso con este pipe.
    pub fn listen(name: &str, first: bool) -> Option<Pipe> {
        let open = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
        let h = unsafe { CreateNamedPipeW(&HSTRING::from(name), open, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 64, LINE as u32 * 2, 1024, 0, None) };
        (!h.is_invalid()).then(|| Pipe { h, buf: Vec::new() })
    }

    /// Espera a que llegue alguien.
    pub fn accept(&self) -> bool {
        match unsafe { ConnectNamedPipe(self.h, None) } {
            Ok(()) => true,
            Err(e) => e.code() == windows::Win32::Foundation::ERROR_PIPE_CONNECTED.to_hresult(),
        }
    }

    pub fn dial(name: &str) -> Option<Pipe> {
        // Que el del otro lado no pueda actuar como uno.
        let flags = SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        let h = unsafe { CreateFileW(&HSTRING::from(name), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, flags, None) }.ok()?;
        Some(Pipe { h, buf: Vec::new() })
    }

    /// Una linea, o `false` si no hay nadie del otro lado. Lo que se escribe entra en el buffer del
    /// pipe: no espera a que lo lean.
    pub fn send(&self, line: &str) -> bool {
        let text = format!("{line}\n");
        let mut n = 0;
        unsafe { WriteFile(self.h, Some(text.as_bytes()), Some(&mut n), None) }.is_ok() && n as usize == text.len()
    }

    /// Las lineas que hayan llegado, sin esperar. `None`: el otro lado se fue (o manda cualquier cosa).
    pub fn lines(&mut self) -> Option<Vec<String>> {
        loop {
            let mut ready = 0;
            unsafe { PeekNamedPipe(self.h, None, 0, None, Some(&mut ready), None) }.ok()?;
            if ready == 0 {
                break;
            }
            let mut part = vec![0u8; (ready as usize).min(LINE)];
            let mut n = 0;
            unsafe { ReadFile(self.h, Some(&mut part), Some(&mut n), None) }.ok()?;
            self.buf.extend_from_slice(&part[..n as usize]);
            if self.buf.len() > LINE * 4 {
                return None;
            }
        }
        let Some(end) = self.buf.iter().rposition(|b| *b == b'\n') else { return (self.buf.len() <= LINE).then(Vec::new) };
        let whole: Vec<u8> = self.buf.drain(..=end).collect();
        Some(String::from_utf8_lossy(&whole).lines().map(str::to_string).collect())
    }
}
