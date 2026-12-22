//! "Connect to my profile": el bloque del perfil de PowerShell que carga `etherm.ps1` (plan §5.3 y
//! la decision 1 del usuario). Etherm nunca toca el perfil por su cuenta: solo cuando el usuario lo
//! pide, despues de mostrarle el cambio, con un respaldo con fecha al lado
//! (`Microsoft.PowerShell_profile.ps1.bak-etherm-20261211-153000`) y entre marcas
//! (`# >>> etherm >>>` / `# <<< etherm <<<`), asi conectar dos veces no lo repite y "Disconnect" lo
//! saca entero. El bloque esta en `apps/etherm/shell/hook.ps1`.
//!
//! El perfil es `Documents\PowerShell\Microsoft.PowerShell_profile.ps1` (la carpeta Documentos real,
//! aunque este en OneDrive). Para las pruebas, `ETHERM_PROFILE` lo cambia, solo con `ETHERM_TEST=1`.

use std::path::{Path, PathBuf};

pub const BLOCK: &str = include_str!("../../shell/hook.ps1");
const BEGIN: &str = "# >>> etherm >>>";
const END: &str = "# <<< etherm <<<";

/// El perfil de PowerShell 7 del usuario (exista o no).
pub fn profile_path() -> Option<PathBuf> {
    if std::env::var_os("ETHERM_TEST").is_some_and(|v| v == "1") {
        if let Some(p) = std::env::var_os("ETHERM_PROFILE").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
    }
    documents().map(|d| d.join("PowerShell").join("Microsoft.PowerShell_profile.ps1"))
}

fn documents() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// En que estado esta el perfil (para la pagina de settings: "Connected" / "Connect to my profile").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// No hay bloque (o no hay perfil).
    Disconnected,
    /// Esta el bloque de esta version.
    Connected,
    /// Esta el bloque, pero de otra version: conectar lo actualiza.
    Outdated,
}

/// El texto del perfil, con sus fines de linea y si empezaba con BOM.
pub struct Profile {
    pub path: PathBuf,
    pub text: String,
    bom: bool,
    crlf: bool,
}

impl Profile {
    /// Lee el perfil (uno que no existe es un perfil vacio). Un perfil que no es UTF-8 no se toca.
    pub fn read(path: &Path) -> Result<Profile, String> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
        let body = if bom { &bytes[3..] } else { &bytes[..] };
        if body.starts_with(&[0xFF, 0xFE]) || body.starts_with(&[0xFE, 0xFF]) {
            return Err(format!("{} is saved as UTF-16; Etherm only edits UTF-8 profiles.", path.display()));
        }
        let text = String::from_utf8(body.to_vec()).map_err(|_| format!("{} is not UTF-8; Etherm did not change it.", path.display()))?;
        let crlf = text.contains("\r\n") || text.is_empty();
        Ok(Profile { path: path.to_path_buf(), text, bom, crlf })
    }

    fn block(&self) -> String {
        if self.crlf {
            BLOCK.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            BLOCK.replace("\r\n", "\n")
        }
    }

    /// Donde esta el bloque: (inicio, fin) en bytes, el fin incluye el salto de linea de la marca.
    fn find(&self) -> Option<(usize, usize)> {
        // El principio que va con el primer final: si a otro bloque le borraron el suyo, lo que hay en
        // el medio es del usuario.
        let first = self.text.find(BEGIN)?;
        let end_mark = first + self.text[first..].find(END)?;
        let start = self.text[..end_mark].rfind(BEGIN)?;
        let mut end = end_mark + END.len();
        if self.text[end..].starts_with("\r\n") {
            end += 2;
        } else if self.text[end..].starts_with('\n') {
            end += 1;
        }
        // Desde el principio de la linea de la marca.
        let start = self.text[..start].rfind('\n').map_or(0, |i| i + 1);
        Some((start, end))
    }

    pub fn status(&self) -> Status {
        match self.find() {
            None => Status::Disconnected,
            Some((a, b)) if self.text[a..b] == self.block() => Status::Connected,
            Some(_) => Status::Outdated,
        }
    }

    /// El perfil con el bloque (al final, o en lugar del que habia).
    pub fn connected(&self) -> String {
        let block = self.block();
        match self.find() {
            Some((a, b)) => format!("{}{}{}", &self.text[..a], block, &self.text[b..]),
            None => {
                let nl = if self.crlf { "\r\n" } else { "\n" };
                let mut t = self.text.clone();
                if !t.is_empty() {
                    if !t.ends_with('\n') {
                        t.push_str(nl);
                    }
                    t.push_str(nl);
                }
                t.push_str(&block);
                t
            }
        }
    }

    /// El perfil sin el bloque (y sin la linea en blanco que dejo `connected` antes de el).
    pub fn disconnected(&self) -> String {
        match self.find() {
            None => self.text.clone(),
            Some((a, b)) => {
                let mut before = &self.text[..a];
                if b == self.text.len() {
                    // Era lo ultimo: se va tambien la linea en blanco de antes.
                    for blank in ["\r\n\r\n", "\n\n"] {
                        if before.ends_with(blank) {
                            before = &before[..before.len() - blank.len() / 2];
                            break;
                        }
                    }
                }
                format!("{before}{}", &self.text[b..])
            }
        }
    }

    /// Guarda `new` despues de dejar el respaldo con fecha del perfil de ahora (si existia). Devuelve
    /// la ruta del respaldo.
    pub fn save(&self, new: &str) -> Result<Option<PathBuf>, String> {
        let err = |e: std::io::Error| format!("{}: {e}", self.path.display());
        let backup = if self.path.exists() {
            let b = backup_path(&self.path);
            std::fs::copy(&self.path, &b).map_err(err)?;
            Some(b)
        } else {
            None
        };
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        let mut bytes = Vec::with_capacity(new.len() + 3);
        if self.bom {
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        bytes.extend_from_slice(new.as_bytes());
        let tmp = self.path.with_extension("ps1.etherm-tmp");
        std::fs::write(&tmp, &bytes).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)?;
        Ok(backup)
    }
}

/// `<perfil>.bak-etherm-AAAAMMDD-HHMMSS` (hora local), sin pisar uno que ya este.
fn backup_path(p: &Path) -> PathBuf {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let stamp = format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut b = p.with_file_name(format!("{name}.bak-etherm-{stamp}"));
    let mut n = 2;
    while b.exists() {
        b = p.with_file_name(format!("{name}.bak-etherm-{stamp}-{n}"));
        n += 1;
    }
    b
}

/// Lo que cambia, para mostrarlo antes: las lineas que se agregan con `+`, las que se van con `-`,
/// y dos de contexto alrededor.
pub fn diff(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let max_suf = a.len().min(b.len()) - pre;
    let suf = a.iter().rev().zip(b.iter().rev()).take(max_suf).take_while(|(x, y)| x == y).count();
    let mut out = String::new();
    let from = pre.saturating_sub(2);
    if from > 0 {
        out.push_str(&format!("@@ line {} @@\n", from + 1));
    }
    for l in &a[from..pre] {
        out.push_str(&format!("  {l}\n"));
    }
    for l in &a[pre..a.len() - suf] {
        out.push_str(&format!("- {l}\n"));
    }
    for l in &b[pre..b.len() - suf] {
        out.push_str(&format!("+ {l}\n"));
    }
    for l in b[b.len() - suf..].iter().take(2) {
        out.push_str(&format!("  {l}\n"));
    }
    out
}

/// Lo que haria conectar o desconectar: el perfil, el texto nuevo y el diff. `None` si no hay nada
/// que cambiar.
pub fn plan(connect: bool) -> Result<Option<(Profile, String, String)>, String> {
    let path = profile_path().ok_or("Could not find the Documents folder.")?;
    let p = Profile::read(&path)?;
    let new = if connect { p.connected() } else { p.disconnected() };
    if new == p.text {
        return Ok(None);
    }
    let d = diff(&p.text, &new);
    Ok(Some((p, new, d)))
}

/// Conecta o desconecta preguntando antes (con el cambio a la vista) salvo `yes`. Devuelve el
/// mensaje para el usuario.
pub fn run(connect: bool, yes: bool, owner: Option<windows::Win32::Foundation::HWND>) -> Result<String, String> {
    let Some((p, new, d)) = plan(connect)? else {
        return Ok(if connect { "Your PowerShell profile is already connected to Etherm." } else { "Your PowerShell profile has no Etherm block." }.into());
    };
    if !yes {
        let what = if connect {
            "Etherm will add this block at the end of your PowerShell profile. It only does something inside Etherm: it loads the PSReadLine and prompt settings you make in Etherm."
        } else {
            "Etherm will remove its block from your PowerShell profile."
        };
        let text = format!("{what}\n\n{}\n\nA copy of the profile as it is now is saved next to it (.bak-etherm-<date>).\n\n{d}", p.path.display());
        if !confirm(owner, if connect { "Connect Etherm to your profile" } else { "Disconnect Etherm from your profile" }, &text) {
            return Err("Cancelled.".into());
        }
    }
    let backup = p.save(&new)?;
    let b = backup.map(|b| format!(" Backup: {}.", b.display())).unwrap_or_default();
    Ok(if connect { format!("Connected: new PowerShell tabs load Etherm's settings.{b}") } else { format!("Disconnected.{b}") })
}

fn confirm(owner: Option<windows::Win32::Foundation::HWND>, title: &str, text: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDOK, MB_ICONQUESTION, MB_OKCANCEL};
    unsafe { MessageBoxW(owner, &HSTRING::from(text), &HSTRING::from(title), MB_OKCANCEL | MB_ICONQUESTION) == IDOK }
}

/// El resultado, en un cuadro (cuando lo pidio el usuario, nunca en modo prueba).
pub fn inform(owner: Option<windows::Win32::Foundation::HWND>, text: &str) {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    unsafe {
        MessageBoxW(owner, &HSTRING::from(text), &HSTRING::from("Etherm"), MB_OK | MB_ICONINFORMATION);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("etherm-test-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("Microsoft.PowerShell_profile.ps1")
    }

    #[test]
    fn connect_and_disconnect_roundtrip() {
        for (name, text) in [("crlf", "# perfil\r\nSet-Alias ll ls\r\n"), ("lf", "# perfil\nSet-Alias ll ls"), ("empty", "")] {
            let path = tmp(name);
            std::fs::write(&path, text).unwrap();
            let p = Profile::read(&path).unwrap();
            assert_eq!(p.status(), Status::Disconnected);
            let c = p.connected();
            assert!(c.starts_with(text.trim_end()) && c.contains(BEGIN) && c.contains(END), "{c}");
            if text.contains("\r\n") {
                assert!(!c.replace("\r\n", "").contains('\n'), "fines de linea mezclados");
            }
            let backup = p.save(&c).unwrap();
            assert_eq!(std::fs::read(backup.unwrap()).unwrap(), text.as_bytes());
            let p2 = Profile::read(&path).unwrap();
            assert_eq!(p2.status(), Status::Connected);
            // Conectar otra vez no cambia nada.
            assert_eq!(p2.connected(), c);
            // Desconectar deja el perfil como estaba (salvo el salto de linea final que se agrego).
            let back = p2.disconnected();
            assert_eq!(back.trim_end(), text.trim_end(), "{name}");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    /// Un bloque al que le borraron la marca del final: conectar y desconectar no se llevan lo que el
    /// usuario tiene despues.
    #[test]
    fn a_block_without_its_end_keeps_the_rest() {
        let path = tmp("no-end");
        let mine = format!("{BEGIN}\nold line\nSet-Alias g git\n");
        std::fs::write(&path, &mine).unwrap();
        let p = Profile::read(&path).unwrap();
        assert_eq!(p.status(), Status::Disconnected);
        std::fs::write(&path, p.connected()).unwrap();
        let p = Profile::read(&path).unwrap();
        assert_eq!(p.status(), Status::Connected);
        assert!(p.connected().contains("Set-Alias g git"));
        assert_eq!(p.disconnected().trim_end(), mine.trim_end());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn outdated_block_is_replaced_in_place() {
        let path = tmp("old");
        let text = "a\r\n# >>> etherm >>>\r\nviejo\r\n# <<< etherm <<<\r\nb\r\n";
        std::fs::write(&path, text).unwrap();
        let p = Profile::read(&path).unwrap();
        assert_eq!(p.status(), Status::Outdated);
        let c = p.connected();
        assert!(c.starts_with("a\r\n# >>> etherm >>>\r\n") && c.ends_with("# <<< etherm <<<\r\nb\r\n") && !c.contains("viejo"), "{c}");
        assert_eq!(p.disconnected(), "a\r\nb\r\n");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn bom_is_kept_and_utf16_is_refused() {
        let path = tmp("bom");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("# ñandú\r\n".as_bytes());
        std::fs::write(&path, &bytes).unwrap();
        let p = Profile::read(&path).unwrap();
        p.save(&p.connected()).unwrap();
        let after = std::fs::read(&path).unwrap();
        assert!(after.starts_with(&bytes));
        std::fs::write(&path, [0xFF, 0xFE, b'a', 0]).unwrap();
        assert!(Profile::read(&path).is_err());
        std::fs::write(&path, [b'a', 0xE9, b'b']).unwrap();
        assert!(Profile::read(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn diff_shows_the_block() {
        let d = diff("a\nb\nc\n", "a\nb\nc\n\nX\nY\n");
        assert_eq!(d, "@@ line 2 @@\n  b\n  c\n+ \n+ X\n+ Y\n");
        let d = diff("1\n2\n3\n4\nX\n5\n", "1\n2\n3\n4\n5\n");
        assert_eq!(d, "@@ line 3 @@\n  3\n  4\n- X\n  5\n");
    }

    /// El bloque: solo dentro de Etherm, sin cmdlets en el camino salvo el atajo, y la tecla que
    /// manda `reapply`.
    #[test]
    fn block_shape() {
        assert!(BLOCK.starts_with(BEGIN) && BLOCK.trim_end().ends_with(END));
        assert!(BLOCK.contains("if ($env:TERM_PROGRAM -eq 'Etherm')"));
        assert!(BLOCK.contains("'Ctrl+Alt+Shift+F11'"));
        assert!(BLOCK.contains("[IO.File]::Exists"));
    }
}
