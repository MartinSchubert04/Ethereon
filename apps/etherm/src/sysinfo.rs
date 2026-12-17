//! Los datos del equipo que muestra el splash de athanor (la ficha del personaje, las barras y la
//! sala), leidos con llamadas directas a Win32: registro, `GlobalMemoryStatusEx`,
//! `GetDiskFreeSpaceExW`, `GetTickCount64` y la version del ejecutable de la shell. Sin WMI ni
//! procesos, asi todo junto cuesta un par de milisegundos (ver el test `timing` de splash.rs).
//!
//! Cada valor sale igual que en `~/.config/athanor/splash.ps1`; donde el script usa algo de .NET, el
//! comentario dice que llamada de Windows le corresponde.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, VS_FIXEDFILEINFO,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Registry::{
    RegCloseKey, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD,
    RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

#[derive(Clone, Debug, Default)]
pub struct SysInfo {
    /// `%COMPUTERNAME%`, tal cual (el sigilo sale del SHA-256 de esto).
    pub computer: String,
    /// "Windows 11 Pro"
    pub os: String,
    /// "10.0.26300.10248"
    pub kernel: String,
    /// "pwsh 7.7.1"
    pub class: String,
    /// "13th Gen Intel Core i7-13700H"
    pub cpu: String,
    pub threads: usize,
    pub gpu: String,
    /// Programas instalados (subclaves de las tres claves Uninstall).
    pub pack: u32,
    /// Memoria fisica total y carga en porcentaje (0 si no se pudo leer).
    pub mem_total: u64,
    pub mem_load: u32,
    pub uptime_ms: u64,
    /// Fraccion usada del disco del sistema (None si no se pudo leer).
    pub disk_used: Option<f64>,
    /// Las primeras 4 subcarpetas visibles de la carpeta de la sala.
    pub exits: Vec<String>,
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Un valor de texto del registro (`[Microsoft.Win32.Registry]::GetValue`). ~10 us.
pub(crate) fn reg_str(root: HKEY, key: &str, value: &str) -> Option<String> {
    let (k, v) = (wide(key), wide(value));
    let mut buf = [0u16; 512];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe { RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
    (r == ERROR_SUCCESS).then(|| from_wide(&buf))
}

pub(crate) fn reg_dword(root: HKEY, key: &str, value: &str) -> Option<u32> {
    let (k, v) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut len = 4u32;
    let r = unsafe { RegGetValueW(root, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_DWORD, None, Some((&mut data as *mut u32).cast()), Some(&mut len)) };
    (r == ERROR_SUCCESS).then_some(data)
}

/// Cantidad de subclaves (`(Get-Item clave).SubKeyCount`), sin enumerarlas. ~20 us.
fn subkey_count(root: HKEY, key: &str) -> u32 {
    let k = wide(key);
    let mut h = HKEY::default();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(k.as_ptr()), None, KEY_READ, &mut h) != ERROR_SUCCESS {
            return 0;
        }
        let mut n = 0u32;
        let r = RegQueryInfoKeyW(h, None, None, None, Some(&mut n), None, None, None, None, None, None, None);
        let _ = RegCloseKey(h);
        if r == ERROR_SUCCESS {
            n
        } else {
            0
        }
    }
}

const NT_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// "Windows 11 Pro": ProductName sigue diciendo Windows 10 en Windows 11, se corrige por el build.
fn os_name(build: &str) -> String {
    let os = reg_str(HKEY_LOCAL_MACHINE, NT_KEY, "ProductName").unwrap_or_default();
    if build.parse::<i64>().unwrap_or(0) >= 22000 {
        os.replace("Windows 10", "Windows 11")
    } else {
        os
    }
}

/// Lo mismo que `-replace '\(R\)|\(TM\)|CPU |Processor|\s+@.*$', '' -replace '\s+', ' '` y Trim
/// (el -replace de PowerShell no distingue mayusculas).
pub fn clean_cpu(name: &str) -> String {
    use std::sync::OnceLock;
    static NOISE: OnceLock<regex::Regex> = OnceLock::new();
    static SPACES: OnceLock<regex::Regex> = OnceLock::new();
    let noise = NOISE.get_or_init(|| regex::Regex::new(r"(?i)\(R\)|\(TM\)|CPU |Processor|\s+@.*$").unwrap());
    let spaces = SPACES.get_or_init(|| regex::Regex::new(r"\s+").unwrap());
    spaces.replace_all(&noise.replace_all(name, ""), " ").trim().to_string()
}

/// El ejecutable real detras de un alias de aplicacion (`WindowsApps\pwsh.exe` de la Store es un
/// punto de reanalisis APPEXECLINK de 0 bytes, sin recurso de version). ~30 us.
fn resolve_app_alias(p: &Path) -> Option<PathBuf> {
    const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
    const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000_001B;
    let w = wide_path(p);
    unsafe {
        let h = CreateFileW(
            PCWSTR(w.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
        .ok()?;
        let mut buf = vec![0u8; 16 * 1024];
        let mut got = 0u32;
        let ok = DeviceIoControl(h, FSCTL_GET_REPARSE_POINT, None, 0, Some(buf.as_mut_ptr().cast()), buf.len() as u32, Some(&mut got), None).is_ok();
        let _ = CloseHandle(h);
        if !ok || got < 12 || u32::from_le_bytes(buf[0..4].try_into().ok()?) != IO_REPARSE_TAG_APPEXECLINK {
            return None;
        }
        // Cabecera de 8 bytes, la version (u32) y despues textos UTF-16 separados por NUL:
        // paquete, id de la aplicacion, ejecutable de destino, tipo.
        let units: Vec<u16> = buf[12..got as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let target = units.split(|&c| c == 0).nth(2)?;
        let target = PathBuf::from(String::from_utf16_lossy(target));
        target.is_file().then_some(target)
    }
}

/// ProductVersion del recurso de version ("7.7.1 SHA: ..." -> "7.7.1"); si no hay, la FileVersion
/// numerica de tres partes. ~0.5 ms (Windows abre el exe como datos).
fn file_version(p: &Path) -> Option<String> {
    let real = if std::fs::metadata(p).map(|m| m.len() == 0).unwrap_or(true) { resolve_app_alias(p)? } else { p.to_path_buf() };
    let w = wide_path(&real);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, size, data.as_mut_ptr().cast()).ok()?;
        let block = data.as_ptr().cast();
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        // Idioma y pagina de codigos del primer bloque de textos.
        let tr = wide(r"\VarFileInfo\Translation");
        if VerQueryValueW(block, PCWSTR(tr.as_ptr()), &mut ptr, &mut len).as_bool() && len >= 4 {
            let pair = std::slice::from_raw_parts(ptr as *const u16, 2);
            let q = wide(&format!(r"\StringFileInfo\{:04x}{:04x}\ProductVersion", pair[0], pair[1]));
            if VerQueryValueW(block, PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool() && len > 0 {
                let s = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize));
                if let Some(v) = s.split_whitespace().next() {
                    return Some(v.to_string());
                }
            }
        }
        let root = wide("\\");
        if VerQueryValueW(block, PCWSTR(root.as_ptr()), &mut ptr, &mut len).as_bool() && len as usize >= std::mem::size_of::<VS_FIXEDFILEINFO>() {
            let f = &*(ptr as *const VS_FIXEDFILEINFO);
            return Some(format!("{}.{}.{}", f.dwFileVersionMS >> 16, f.dwFileVersionMS & 0xFFFF, f.dwFileVersionLS >> 16));
        }
        None
    }
}

/// "Class" de la ficha: el script pone `pwsh $PSVersionTable.PSVersion`. Para pwsh, la version del
/// exe es la misma; Windows PowerShell la tiene en el registro; para otras shells, nombre y version
/// del exe.
pub fn shell_class(program: &Path, name: &str) -> String {
    match name {
        "powershell" => {
            let v = reg_str(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\PowerShell\3\PowerShellEngine", "PowerShellVersion");
            format!("pwsh {}", v.unwrap_or_else(|| "5.1".into()))
        }
        _ => match file_version(program) {
            Some(v) => format!("{name} {v}"),
            None => name.to_string(),
        },
    }
}

/// `Get-ChildItem carpeta -Directory -Name | Select-Object -First 4`: carpetas no ocultas, en el
/// orden en que las da el sistema de archivos (el mismo FindFirstFile que usa .NET).
pub fn exits(dir: &Path) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const DIRECTORY: u32 = 0x10;
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.filter_map(Result::ok)
        .filter(|e| e.metadata().map(|m| m.file_attributes() & (DIRECTORY | HIDDEN) == DIRECTORY).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .take(4)
        .collect()
}

/// Todos los datos. `room` es la carpeta de la sala (para las salidas).
pub fn read(shell_program: &Path, shell_name: &str, room: &Path) -> SysInfo {
    let build = reg_str(HKEY_LOCAL_MACHINE, NT_KEY, "CurrentBuild").unwrap_or_default();
    let ubr = reg_dword(HKEY_LOCAL_MACHINE, NT_KEY, "UBR").map(|v| v.to_string()).unwrap_or_default();
    let cpu = reg_str(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString").unwrap_or_default();
    let gpu = reg_str(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000", "DriverDesc")
        .unwrap_or_default();
    let pack = subkey_count(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall")
        + subkey_count(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall")
        + subkey_count(HKEY_CURRENT_USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall");
    // El script usa [GC]::GetGCMemoryInfo(): total = memoria fisica y carga = el dwMemoryLoad de
    // GlobalMemoryStatusEx en el ultimo GC. Aca se lee la carga de ahora.
    let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let (mem_total, mem_load) = if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() { (mem.ullTotalPhys, mem.dwMemoryLoad) } else { (0, 0) };
    // IO.DriveInfo del disco del sistema: libre para el usuario / total.
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let root = wide(&format!("{}\\", drive.trim_end_matches('\\')));
    let (mut free, mut total) = (0u64, 0u64);
    let disk_used = unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut free), Some(&mut total), None) }
        .ok()
        .filter(|_| total > 0)
        .map(|_| 1.0 - free as f64 / total as f64);
    SysInfo {
        computer: std::env::var("COMPUTERNAME").unwrap_or_else(|_| computer_name()),
        os: os_name(&build),
        kernel: format!("10.0.{build}.{ubr}"),
        class: shell_class(shell_program, shell_name),
        cpu: clean_cpu(&cpu),
        threads: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        gpu,
        pack,
        mem_total,
        mem_load,
        // Stopwatch.GetTimestamp del script es el contador de rendimiento desde el arranque: da lo mismo.
        uptime_ms: unsafe { GetTickCount64() },
        disk_used,
        exits: exits(room),
    }
}

fn computer_name() -> String {
    use windows::Win32::System::WindowsProgramming::GetComputerNameW;
    let mut buf = [0u16; 64];
    let mut n = buf.len() as u32;
    unsafe { GetComputerNameW(Some(PWSTR(buf.as_mut_ptr())), &mut n) }.map(|_| from_wide(&buf)).unwrap_or_default()
}

/// La hora de ahora: UTC en milisegundos desde 1970 y la diferencia con la hora local en minutos.
pub fn now() -> (i64, i32) {
    unsafe {
        let ft = GetSystemTimeAsFileTime();
        let ticks = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
        // FILETIME cuenta de a 100 ns desde 1601.
        let utc_ms = ticks / 10_000 - 11_644_473_600_000;
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        let offset = if FileTimeToSystemTime(&ft, &mut utc).is_ok() && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok() {
            let mins = |s: &SYSTEMTIME| crate::splash::days_from_civil(s.wYear as i64, s.wMonth as u32, s.wDay as u32) * 1440 + s.wHour as i64 * 60 + s.wMinute as i64;
            (mins(&local) - mins(&utc)) as i32
        } else {
            0
        };
        (utc_ms, offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_names_like_the_script() {
        // Valores de splash.ps1 corrido en pwsh.
        assert_eq!(clean_cpu("Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz"), "Intel Core i7-8700 @ 3.20GHz");
        assert_eq!(clean_cpu("13th Gen Intel(R) Core(TM) i7-13700H"), "13th Gen Intel Core i7-13700H");
        assert_eq!(clean_cpu("AMD Ryzen 9 5900X 12-Core Processor            "), "AMD Ryzen 9 5900X 12-Core");
        assert_eq!(clean_cpu("Intel(R) Xeon(R) cpu E5-2680 v4 @ 2.40GHz"), "Intel Xeon E5-2680 v4");
    }

    #[test]
    fn reads_this_machine() {
        let pwsh = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join(r"Microsoft\WindowsApps\pwsh.exe")).unwrap();
        let s = read(&pwsh, "pwsh", Path::new(r"C:\Windows"));
        assert!(s.os.starts_with("Windows"), "{s:?}");
        assert!(s.kernel.starts_with("10.0."), "{s:?}");
        assert!(s.mem_total > 0 && s.mem_load > 0, "{s:?}");
        assert!(s.disk_used.is_some(), "{s:?}");
        assert!(s.pack > 0, "{s:?}");
        if pwsh.exists() {
            assert!(s.class.starts_with("pwsh 7."), "{s:?}");
        }
    }
}
