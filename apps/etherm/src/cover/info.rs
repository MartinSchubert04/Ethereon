//! Los datos de las lineas del cover (`[[cover.module]]`), como fastfetch: cada modulo tiene una
//! clave y un formato por defecto y unos `{campos}` que el formato puede usar.
//!
//! Todo sale de llamadas directas (registro, `GlobalMemoryStatusEx`, `EnumDisplaySettingsW`...),
//! nada de WMI ni procesos: juntar todo cuesta un par de milisegundos y pasa en el hilo del cover,
//! mientras se crea la ventana. Cada dato se lee solo si algun modulo lo pide.

use std::path::{Path, PathBuf};

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use super::athanor::{self, Now};
use crate::sysinfo::{self, reg_dword, reg_str, SysInfo};

const NT_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
const GPU_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000";

/// Lo que se sabe del lugar donde corre el cover.
pub struct Ctx {
    pub sys: SysInfo,
    pub cwd: PathBuf,
    pub font: String,
    pub font_pt: f32,
    pub now: Now,
    /// Usado / verde hasta / amarillo hasta (porcentajes).
    pub green: u32,
    pub yellow: u32,
    pub bar_width: usize,
    pub bar_chars: (char, char),
    /// Los modulos que ya se leyeron para un diseño (design.rs, `Data`).
    pub seen: std::sync::Mutex<std::collections::HashMap<String, Option<Out>>>,
}

impl Ctx {
    pub fn read(program: &Path, shell: &str, cwd: &Path) -> Self {
        Self {
            sys: sysinfo::read(program, shell, cwd),
            cwd: cwd.to_path_buf(),
            font: String::new(),
            font_pt: 0.0,
            now: Now::current(),
            green: 50,
            yellow: 80,
            bar_width: 12,
            bar_chars: ('█', '░'),
            seen: Default::default(),
        }
    }
}

/// Lo que da un modulo: clave y formato por defecto, y sus campos. None: no hay dato (la linea no
/// se muestra, como en fastfetch).
pub struct Out {
    pub key: &'static str,
    pub format: &'static str,
    pub fields: Vec<(&'static str, String)>,
}

/// Marca en un valor: "vuelve al color del valor" (despues de un porcentaje coloreado).
pub const VALUE: char = '\u{1}';

fn size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.2} {}", U[i])
    }
}

impl Ctx {
    /// El porcentaje con el color de fastfetch (verde, amarillo, rojo).
    fn pct(&self, p: f64) -> String {
        let n = (p * 100.0).round().clamp(0.0, 100.0) as u32;
        let c = if n < self.green { 32 } else if n < self.yellow { 33 } else { 31 };
        format!("\x1b[{c}m{n}%{VALUE}")
    }

    fn bar(&self, p: f64) -> String {
        let n = (p.clamp(0.0, 1.0) * self.bar_width as f64).round() as usize;
        let c = if p * 100.0 < self.green as f64 { 32 } else if p * 100.0 < self.yellow as f64 { 33 } else { 31 };
        let mut s = format!("\x1b[{c}m");
        s.extend(std::iter::repeat_n(self.bar_chars.0, n));
        s.push_str("\x1b[90m");
        s.extend(std::iter::repeat_n(self.bar_chars.1, self.bar_width - n));
        s.push(VALUE);
        s
    }

    fn usage(&self, used: u64, total: u64) -> Vec<(&'static str, String)> {
        let p = if total > 0 { used as f64 / total as f64 } else { 0.0 };
        vec![("used", size(used)), ("total", size(total)), ("free", size(total.saturating_sub(used))), ("percent", self.pct(p)), ("bar", self.bar(p))]
    }

    /// Un dato como fraccion (0..1), para las barras de un diseño.
    pub fn fraction(&self, kind: &str) -> Option<f64> {
        let of = |used: u64, total: u64| (total > 0).then(|| used as f64 / total as f64);
        match kind {
            "memory" => mem().and_then(|m| of(m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys)),
            "disk" => self.sys.disk_used,
            "battery" => battery().map(|(p, _)| p as f64 / 100.0),
            "sun" => Some(athanor::sky(self.now).course),
            "moon" => Some(athanor::sky(self.now).lit),
            "day" => {
                let (.., h, m, _, _) = self.local();
                Some((h * 60 + m) as f64 / 1440.0)
            }
            _ => None,
        }
    }

    pub fn module(&self, kind: &str) -> Option<Out> {
        let s = &self.sys;
        let o = |key, format, fields: Vec<(&'static str, String)>| Some(Out { key, format, fields });
        match kind {
            "title" => {
                let user = std::env::var("USERNAME").unwrap_or_default();
                o("", "{user}@{host}", vec![("user", user), ("host", s.computer.to_lowercase())])
            }
            "user" => o("User", "{name}", vec![("name", std::env::var("USERNAME").ok()?)]),
            "os" => {
                let arch = match std::env::var("PROCESSOR_ARCHITECTURE").unwrap_or_default().as_str() {
                    "AMD64" => "x86_64",
                    "ARM64" => "aarch64",
                    "x86" => "i686",
                    a => return o("OS", "{name} {arch}", vec![("name", s.os.clone()), ("arch", a.to_lowercase())]),
                };
                let version = reg_str(HKEY_LOCAL_MACHINE, NT_KEY, "DisplayVersion").unwrap_or_default();
                o("OS", "{name} {arch}", vec![("name", s.os.clone()), ("arch", arch.into()), ("version", version), ("build", s.kernel.clone())])
            }
            "host" => {
                // Las placas sin datos dicen "System Product Name" o "To be filled by O.E.M.": la placa.
                let real = |v: &str| reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, v).filter(|n| !junk(n));
                let name = real("SystemProductName").or_else(|| real("BaseBoardProduct"))?;
                let vendor = reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "SystemManufacturer").unwrap_or_default();
                let family = reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "SystemFamily").unwrap_or_default();
                o("Host", "{name}", vec![("name", name), ("vendor", vendor), ("family", family), ("computer", s.computer.clone())])
            }
            "kernel" => o("Kernel", "WIN32_NT {version}", vec![("version", s.kernel.clone())]),
            "bios" => {
                let version = reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "BIOSVersion")?;
                let uefi = reg_dword(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\SecureBoot\State", "UEFISecureBootEnabled").is_some();
                o(
                    "BIOS",
                    "{version} ({type})",
                    vec![
                        ("version", version),
                        ("vendor", reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "BIOSVendor").unwrap_or_default()),
                        ("date", reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "BIOSReleaseDate").unwrap_or_default()),
                        ("type", if uefi { "UEFI" } else { "Legacy" }.into()),
                    ],
                )
            }
            "board" => {
                let name = reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "BaseBoardProduct")?;
                o("Board", "{name} ({vendor})", vec![("name", name), ("vendor", reg_str(HKEY_LOCAL_MACHINE, BIOS_KEY, "BaseBoardManufacturer").unwrap_or_default())])
            }
            "uptime" => {
                let m = s.uptime_ms / 60_000;
                let (d, h, mi) = (m / 1440, m / 60 % 24, m % 60);
                let mut parts = Vec::new();
                if d > 0 {
                    parts.push(format!("{d} day{}", if d == 1 { "" } else { "s" }));
                }
                if h > 0 {
                    parts.push(format!("{h} hour{}", if h == 1 { "" } else { "s" }));
                }
                parts.push(format!("{mi} min{}", if mi == 1 { "" } else { "s" }));
                o("Uptime", "{pretty}", vec![("pretty", parts.join(", ")), ("days", d.to_string()), ("hours", h.to_string()), ("minutes", mi.to_string())])
            }
            "age" => {
                let installed = reg_dword(HKEY_LOCAL_MACHINE, NT_KEY, "InstallDate")? as i64;
                let days = ((self.now.utc_ms / 1000 - installed) / 86_400).max(0);
                o("OS Age", "{days} days", vec![("days", days.to_string()), ("years", format!("{:.1}", days as f64 / 365.25))])
            }
            "packages" => o("Packages", "{count} (programs)", vec![("count", s.pack.to_string())]),
            "shell" => {
                let (name, version) = s.class.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((s.class.clone(), String::new()));
                let pretty = match name.as_str() {
                    "pwsh" => "PowerShell".to_string(),
                    "powershell" => "Windows PowerShell".to_string(),
                    _ => name.clone(),
                };
                o("Shell", "{name} {version}", vec![("name", pretty), ("version", version), ("exe", name)])
            }
            "terminal" => o("Terminal", "{name} {version}", vec![("name", "Etherm".into()), ("version", env!("CARGO_PKG_VERSION").into())]),
            "font" => {
                (!self.font.is_empty()).then_some(())?;
                o("Font", "{name} ({size}pt)", vec![("name", self.font.clone()), ("size", format!("{}", self.font_pt))])
            }
            "de" => o("DE", "{name}", vec![("name", "Fluent".into())]),
            "wm" => o("WM", "{name}", vec![("name", "Desktop Window Manager".into())]),
            "lm" => None,
            "theme" | "wmtheme" => {
                const P: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
                let mode = |v: &str| if reg_dword(HKEY_CURRENT_USER, P, v).unwrap_or(1) == 0 { "Dark" } else { "Light" };
                let accent = reg_dword(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\DWM", "AccentColor").map(|c| format!("#{:02x}{:02x}{:02x}", c & 255, c >> 8 & 255, c >> 16 & 255)).unwrap_or_default();
                o("Theme", "System: {system}, Apps: {apps}", vec![("system", mode("SystemUsesLightTheme").into()), ("apps", mode("AppsUseLightTheme").into()), ("accent", accent)])
            }
            "cpu" => {
                let mhz = reg_dword(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "~MHz").unwrap_or(0);
                let freq = if mhz > 0 { format!("{:.2} GHz", mhz as f64 / 1000.0) } else { String::new() };
                let fmt = if mhz > 0 { "{name} ({threads}) @ {freq}" } else { "{name} ({threads})" };
                o("CPU", fmt, vec![("name", s.cpu.clone()), ("threads", s.threads.to_string()), ("freq", freq)])
            }
            "gpu" => {
                (!s.gpu.is_empty()).then_some(())?;
                let vram = reg_qword(GPU_KEY, "HardwareInformation.qwMemorySize").map(size).unwrap_or_default();
                o("GPU", "{name}", vec![("name", s.gpu.clone()), ("vram", vram)])
            }
            "memory" => {
                let m = mem()?;
                let used = m.ullTotalPhys - m.ullAvailPhys;
                o("Memory", "{used} / {total} ({percent})", self.usage(used, m.ullTotalPhys))
            }
            "swap" => {
                let m = mem()?;
                let total = m.ullTotalPageFile.saturating_sub(m.ullTotalPhys);
                let used = (m.ullTotalPageFile - m.ullAvailPageFile).saturating_sub(m.ullTotalPhys - m.ullAvailPhys).min(total);
                (total > 0).then_some(())?;
                o("Swap", "{used} / {total} ({percent})", self.usage(used, total))
            }
            "disk" => {
                let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
                let (used, total, fs) = disk(&drive)?;
                let mut f = self.usage(used, total);
                f.push(("mount", format!("{drive}\\")));
                f.push(("fs", fs));
                o("Disk", "{used} / {total} ({percent}) - {fs}", f)
            }
            "display" => {
                let (w, h, hz) = display()?;
                o("Display", "{width}x{height} @ {hz} Hz", vec![("width", w.to_string()), ("height", h.to_string()), ("hz", hz.to_string())])
            }
            "battery" => {
                let (p, status) = battery()?;
                let mut f = vec![("status", status.to_string()), ("percent", self.pct(p as f64 / 100.0)), ("bar", self.bar(p as f64 / 100.0))];
                f.push(("value", p.to_string()));
                o("Battery", "{percent} [{status}]", f)
            }
            "locale" => o("Locale", "{name}", vec![("name", reg_str(HKEY_CURRENT_USER, r"Control Panel\International", "LocaleName")?)]),
            "timezone" => o("Time zone", "{name}", vec![("name", reg_str(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation", "TimeZoneKeyName")?)]),
            "keyboard" => {
                let id = reg_str(HKEY_CURRENT_USER, r"Keyboard Layout\Preload", "1")?;
                let sub = reg_str(HKEY_CURRENT_USER, r"Keyboard Layout\Substitutes", &id).unwrap_or(id);
                let name = reg_str(HKEY_LOCAL_MACHINE, &format!(r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts\{sub}"), "Layout Text")?;
                o("Keyboard", "{name}", vec![("name", name)])
            }
            "localip" => o("Local IP", "{ip}", vec![("ip", local_ip()?)]),
            "processes" => o("Processes", "{count}", vec![("count", processes()?.to_string())]),
            "datetime" | "date" | "time" => {
                let (y, mo, d, h, mi, se, wd) = self.local();
                const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
                const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
                let (key, fmt) = match kind {
                    "date" => ("Date", "{year}-{month}-{day}"),
                    "time" => ("Time", "{hour}:{minute}"),
                    _ => ("Date & Time", "{year}-{month}-{day} {hour}:{minute}:{second}"),
                };
                o(
                    key,
                    fmt,
                    vec![
                        ("year", y.to_string()),
                        ("month", format!("{mo:02}")),
                        ("day", format!("{d:02}")),
                        ("hour", format!("{h:02}")),
                        ("h", h.to_string()),
                        ("hour12", ((h + 11) % 12 + 1).to_string()),
                        ("ampm", if h < 12 { "AM" } else { "PM" }.into()),
                        ("minute", format!("{mi:02}")),
                        ("second", format!("{se:02}")),
                        ("weekday", DAYS[wd].into()),
                        ("month-name", MONTHS[mo as usize - 1].into()),
                        ("day-ordinal", format!("{d}{}", athanor::ordinal(d))),
                    ],
                )
            }
            "cwd" => {
                let home = std::env::var("USERPROFILE").unwrap_or_default();
                let p = self.cwd.to_string_lossy().into_owned();
                let short = if !home.is_empty() && p.to_lowercase().starts_with(&home.to_lowercase()) { format!("~{}", &p[home.len()..]) } else { p.clone() };
                o("Folder", "{path}", vec![("path", short), ("full", p), ("name", self.cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())])
            }
            "git" => o("Git", "{branch}", vec![("branch", git_branch(&self.cwd)?)]),
            "moon" => {
                let sky = athanor::sky(self.now);
                o("Moon", "{phase}, {age} days", vec![("phase", sky.phase.into()), ("age", format!("{:.0}", sky.age)), ("lit", format!("{:.0}%", sky.lit * 100.0))])
            }
            "planet" => {
                let sky = athanor::sky(self.now);
                o("Hour", "Day of {day}, hour of {hour}", vec![("day", sky.day_planet.into()), ("hour", sky.hour_planet.into()), ("time", if sky.is_day { "day" } else { "night" }.into())])
            }
            // Lo que cuenta el cover de athanor, para usarlo en un diseño.
            "athanor" => {
                let sky = athanor::sky(self.now);
                let moon = if matches!(sky.phase, "new" | "full") { format!("Moon {}", sky.phase) } else { format!("Moon {}, {} days old", sky.phase, sky.age.floor() as i64) };
                let up = s.uptime_ms / 60_000;
                let pct = |k: &str| self.fraction(k).map(|f| format!("{}%", (f * 100.0).round_ties_even())).unwrap_or_default();
                o(
                    "Room",
                    "{room}",
                    vec![
                        ("room", athanor::room(sky.hour_planet).into()),
                        ("folder", self.cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.cwd.to_string_lossy().into_owned())),
                        ("exits", s.exits.join(", ")),
                        ("moon", moon),
                        ("sun", if sky.is_day { "Sol" } else { "Nox" }.into()),
                        ("light", if sky.is_day { "day" } else { "night" }.into()),
                        ("course", pct("sun")),
                        ("disk", pct("disk")),
                        ("load", pct("memory")),
                        ("sigil", athanor::sigil(&s.computer).1),
                        ("memory", if s.mem_total > 0 { format!("{} GB", (s.mem_total as f64 / (1u64 << 30) as f64).round()) } else { String::new() }),
                        ("awake", format!("{}d {}h {}m", up / 1440, up / 60 % 24, up % 60)),
                    ],
                )
            }
            "card" => {
                let (y, mo, d, ..) = self.local();
                let c = athanor::card(y, mo, d);
                o("Card", "{number} {name}", vec![("number", c[0].into()), ("name", c[1].into()), ("attribution", c[2].into()), ("meaning", c[3].into())])
            }
            _ => None,
        }
    }

    /// Fecha y hora local: (año, mes, dia, hora, minuto, segundo, dia de la semana con domingo 0).
    pub fn local(&self) -> (i64, u32, u32, i64, i64, i64, usize) {
        let local = self.now.utc_ms + self.now.offset_min as i64 * 60_000;
        let days = local.div_euclid(86_400_000);
        let ms = local.rem_euclid(86_400_000) / 1000;
        let (y, m, d) = athanor::civil_from_days(days);
        (y, m, d, ms / 3600, ms / 60 % 60, ms % 60, (days + 4).rem_euclid(7) as usize)
    }
}

/// Lo que dicen los fabricantes cuando no completaron el dato.
fn junk(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    l.is_empty() || ["system product name", "system manufacturer", "to be filled by o.e.m.", "default string", "not applicable", "system version", "o.e.m."].contains(&l.as_str())
}

fn reg_qword(key: &str, value: &str) -> Option<u64> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_QWORD};
    let (k, v) = (sysinfo::wide(key), sysinfo::wide(value));
    let mut data = 0u64;
    let mut len = 8u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_QWORD, None, Some((&mut data as *mut u64).cast()), Some(&mut len)) };
    (r == ERROR_SUCCESS && data > 0).then_some(data)
}

fn mem() -> Option<windows::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok().map(|_| m).filter(|m| m.ullTotalPhys > 0)
}

fn disk(drive: &str) -> Option<(u64, u64, String)> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumeInformationW};
    let root = sysinfo::wide(&format!("{}\\", drive.trim_end_matches('\\')));
    let (mut free, mut total) = (0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    let mut fs = [0u16; 32];
    let _ = unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut fs)) };
    let end = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
    (total > 0).then(|| (total - free, total, String::from_utf16_lossy(&fs[..end])))
}

fn display() -> Option<(u32, u32, u32)> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
    let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut dm) }.ok().ok()?;
    (dm.dmPelsWidth > 0).then_some((dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency))
}

fn battery() -> Option<(u8, &'static str)> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    // 128: sin bateria; 255: no se sabe.
    if s.BatteryFlag & 128 != 0 || s.BatteryLifePercent > 100 {
        return None;
    }
    let status = match (s.ACLineStatus, s.BatteryFlag & 8 != 0) {
        (_, true) => "Charging",
        (1, _) => "AC connected",
        _ => "Discharging",
    };
    Some((s.BatteryLifePercent, status))
}

/// La IP de la interfaz por la que se sale (un socket UDP "conectado" no manda nada).
fn local_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then(|| ip.to_string())
}

fn processes() -> Option<usize> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut n = 0;
        if Process32FirstW(snap, &mut e).is_ok() {
            n += 1;
            while Process32NextW(snap, &mut e).is_ok() {
                n += 1;
            }
        }
        let _ = CloseHandle(snap);
        (n > 0).then_some(n)
    }
}

/// La rama de git de la carpeta (o de una de arriba), leyendo `.git/HEAD`.
fn git_branch(dir: &Path) -> Option<String> {
    let mut d = Some(dir);
    while let Some(p) = d {
        let git = p.join(".git");
        let head = if git.is_file() {
            // Worktree: `gitdir: <ruta>`.
            let to = std::fs::read_to_string(&git).ok()?;
            std::fs::read_to_string(PathBuf::from(to.trim().strip_prefix("gitdir:")?.trim()).join("HEAD")).ok()?
        } else if git.is_dir() {
            std::fs::read_to_string(git.join("HEAD")).ok()?
        } else {
            d = p.parent();
            continue;
        };
        let head = head.trim();
        return Some(match head.strip_prefix("ref: refs/heads/") {
            Some(b) => b.to_string(),
            None => head.chars().take(7).collect(),
        });
    }
    None
}

/// Un formato con sus campos: `{nombre}` se reemplaza; `{#color}` cambia el color (`{#}` vuelve al del
/// valor); un campo que no existe queda tal cual.
pub fn expand(format: &str, fields: &[(&str, String)], color: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(format.len() + 32);
    let mut rest = format;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let name = &after[..j];
        if let Some(c) = name.strip_prefix('#') {
            if c.is_empty() {
                out.push(VALUE);
            } else if let Some(sgr) = color(c) {
                out.push_str(&sgr);
            }
        } else if let Some((_, v)) = fields.iter().find(|(k, _)| *k == name) {
            out.push_str(v);
        } else {
            out.push('{');
            out.push_str(name);
            out.push('}');
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

/// Ancho en celdas de un texto con secuencias de color (los iconos de Nerd Font ocupan una).
pub fn width(s: &str) -> usize {
    let mut n = 0;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            if c.is_ascii_alphabetic() {
                esc = false;
            }
            continue;
        }
        match c {
            '\x1b' => esc = true,
            VALUE => {}
            c if (c as u32) < 32 => {}
            c if is_wide(c) => n += 2,
            _ => n += 1,
        }
    }
    n
}

fn is_wide(c: char) -> bool {
    let c = c as u32;
    (0x1100..=0x115F).contains(&c) || (0x2E80..=0xA4CF).contains(&c) || (0xAC00..=0xD7A3).contains(&c) || (0xF900..=0xFAFF).contains(&c) || (0xFF00..=0xFF60).contains(&c) || (0x1F300..=0x1F64F).contains(&c) || (0x1F900..=0x1F9FF).contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        let exe = std::env::current_exe().unwrap();
        Ctx::read(&exe, "pwsh", &std::env::temp_dir())
    }

    #[test]
    fn modules_read_fast_and_say_something() {
        let c = ctx();
        let t = std::time::Instant::now();
        for (k, _) in crate::config::sections::cover::MODULES {
            if let Some(o) = c.module(k) {
                let v = expand(o.format, &o.fields, |_| None);
                println!("{k:10} {:12} {v:?}", o.key);
            }
        }
        // Sin WMI ni procesos: todo junto en pocos milisegundos.
        assert!(t.elapsed().as_millis() < 300, "{:?}", t.elapsed());
        for k in ["os", "kernel", "uptime", "memory", "disk", "cpu", "datetime", "terminal", "shell"] {
            assert!(c.module(k).is_some(), "{k}");
        }
    }

    #[test]
    fn formats_expand() {
        let f = vec![("name", "Win".to_string()), ("n", "3".to_string())];
        assert_eq!(expand("{name} x{n} {nope}", &f, |_| None), "Win x3 {nope}");
        assert_eq!(expand("{#red}a{#}b", &f, |c| (c == "red").then(|| "\x1b[31m".into())), format!("\x1b[31ma{VALUE}b"));
        assert_eq!(expand("open {", &f, |_| None), "open {");
        assert_eq!(width("\x1b[32mab\x1b[0m󰌢 漢"), 6);
    }
}
