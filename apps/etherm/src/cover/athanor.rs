//! El cover de athanor, nativo: la misma salida que `~/.config/athanor/splash.ps1` en Windows
//! Terminal (la rama `wt`), byte por byte, para meterla en la emulacion antes de que exista la
//! shell. PowerShell tarda en dibujarlo porque primero carga el perfil y oh-my-posh; Etherm lo
//! tiene en los primeros cuadros.
//!
//! Lo que muestra: el grabado (Sixel, recoloreado con la paleta), el sigilo del host (SHA-256 del
//! nombre del equipo), el reloj con digitos de Jacquard, la fecha, la hora planetaria (orden
//! caldeo), la luna, la sala estilo MUD segun el planeta de la hora, la ficha del personaje con
//! los datos del equipo (sysinfo.rs), las cuatro barras y la carta del dia.
//!
//! `render` es una funcion pura de (datos, columnas, filas, hora) -> bytes VT, para probarla;
//! `prepare` junta los datos (lee archivos, elige la imagen y actualiza `splash-seen.txt` igual que
//! el script, asi el cover de PowerShell y el de Etherm comparten la lista de reproduccion).
//!
//! Lo que el script hace raro se copia tal cual, para que los dos digan lo mismo. (Hasta diciembre
//! de 2026 el script hacia `[Math]::Min(1, $x)`, que elige la sobrecarga de enteros y redondeaba
//! `$x`: el dia duraba siempre 12 horas. Se corrigio en los dos, ver `sun_times`.)
//!
//! Con ETHERM_TEST=1 no se toca `splash-seen.txt` (las pruebas no avanzan la lista), y un mismo
//! proceso elige el grabado una sola vez: el repuesto, que rehace el cover cada minuto, sigue con
//! el mismo en vez de avanzar la lista.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::sysinfo::{self, SysInfo};

const IMG_COLS: usize = 64;
/// Filas de la imagen (640x800 px a 10x20 px por celda); el cursor queda en `IMG_ROWS + 2`.
pub const IMG_ROWS: usize = 40;
const PANEL_COL: usize = 71;
pub const MIN_COLS: usize = 120;
pub const MIN_ROWS: usize = 43;
const SIDE_COL: usize = 123;
const SIDE_WIDTH: usize = 40;
const LAT: f64 = -34.60;
const LON: f64 = -58.38;

const CHALDEAN: [&str; 7] = ["Saturn", "Jupiter", "Mars", "Sun", "Venus", "Mercury", "Moon"];
/// Planeta que rige cada dia, domingo primero (indice en CHALDEAN).
const DAY_RULER: [usize; 7] = [3, 6, 2, 5, 1, 4, 0];
const SYNODIC: f64 = 29.530588853;

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const FULL: char = '\u{2588}';
const UPPER: char = '\u{2580}';
const LOWER: char = '\u{2584}';
const SHADE: char = '\u{2591}';
const HZ: char = '\u{2500}';
const VT: char = '\u{2502}';

/// Los digitos grandes del reloj (athanor y el `big` de los diseños): 18 filas de pixeles, dos por celda.
/// Cifras de caja alta, todas del mismo ancho y alto (filas 2 a 15, sin rasgos que suban o bajen), para
/// que la hora quede alineada y no salte al cambiar. Trazos de dos pixeles; las barras empiezan en fila
/// par, asi caen enteras en una celda.
pub(super) const DIGITS: [(char, [&str; 18]); 11] = [
    ('0', [".........", ".........", "..#####..", ".#######.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".#######.", "..#####..", ".........", "........."]),
    ('1', [".........", ".........", "...###...", "..####...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "..######.", "..######.", ".........", "........."]),
    ('2', [".........", ".........", "..#####..", ".#######.", ".##...##.", "......##.", "......##.", ".....###.", "...####..", "..###....", ".###.....", ".##......", ".##......", ".##......", ".#######.", ".#######.", ".........", "........."]),
    ('3', [".........", ".........", "..#####..", ".#######.", ".##...##.", "......##.", "......##.", "......##.", "...#####.", "...#####.", "......##.", "......##.", "......##.", ".##...##.", ".#######.", "..#####..", ".........", "........."]),
    ('4', [".........", ".........", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".#######.", ".#######.", "......##.", "......##.", "......##.", "......##.", "......##.", "......##.", ".........", "........."]),
    ('5', [".........", ".........", ".#######.", ".#######.", ".##......", ".##......", ".##......", ".##......", ".######..", ".#######.", "......##.", "......##.", "......##.", ".##...##.", ".#######.", "..#####..", ".........", "........."]),
    ('6', [".........", ".........", "..#####..", ".#######.", ".##...##.", ".##......", ".##......", ".##......", ".######..", ".#######.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".#######.", "..#####..", ".........", "........."]),
    ('7', [".........", ".........", ".#######.", ".#######.", "......##.", "......##.", ".....##..", ".....##..", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", "....##...", ".........", "........."]),
    ('8', [".........", ".........", "..#####..", ".#######.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", "..#####..", ".#######.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".#######.", "..#####..", ".........", "........."]),
    ('9', [".........", ".........", "..#####..", ".#######.", ".##...##.", ".##...##.", ".##...##.", ".##...##.", ".#######.", "..######.", "......##.", "......##.", "......##.", ".##...##.", ".#######.", "..#####..", ".........", "........."]),
    (':', ["....", "....", "....", "....", "....", "....", ".##.", ".##.", "....", "....", ".##.", ".##.", "....", "....", "....", "....", "....", "...."]),
];

const ARCANA: [&str; 22] = [
    "0|The Fool|Air|beginnings, a leap",
    "I|The Magician|Mercury|will, craft",
    "II|The High Priestess|Moon|secrets, intuition",
    "III|The Empress|Venus|abundance",
    "IV|The Emperor|Aries|order, authority",
    "V|The Hierophant|Taurus|tradition, teaching",
    "VI|The Lovers|Gemini|choice, union",
    "VII|The Chariot|Cancer|drive, victory",
    "VIII|Strength|Leo|courage, patience",
    "IX|The Hermit|Virgo|solitude, search",
    "X|Wheel of Fortune|Jupiter|turning luck",
    "XI|Justice|Libra|balance, truth",
    "XII|The Hanged Man|Water|surrender, a new view",
    "XIII|Death|Scorpio|endings, change",
    "XIV|Temperance|Sagittarius|mixing, measure",
    "XV|The Devil|Capricorn|bondage, appetite",
    "XVI|The Tower|Mars|upheaval",
    "XVII|The Star|Aquarius|hope, renewal",
    "XVIII|The Moon|Pisces|illusion, dreams",
    "XIX|The Sun|Sun|joy, clarity",
    "XX|Judgement|Fire|awakening",
    "XXI|The World|Saturn|completion",
];

pub(super) fn room(planet: &str) -> &'static str {
    match planet {
        "Sun" => "Gold light slants across the workbench.",
        "Moon" => "Silver light pools on the desk.",
        "Mars" => "The furnace is hot and the bellows are working.",
        "Mercury" => "Quicksilver beads roll across open ledgers.",
        "Jupiter" => "Tall shelves groan under bound volumes.",
        "Venus" => "Copper vessels gleam among green glass.",
        _ => "Lead-grey dust lies on the unsorted stock.",
    }
}

// --- Fechas (sin dependencias: dias civiles de Howard Hinnant) ---

/// Dias desde 1970-01-01 del dia civil (y, m, d).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// 0 = domingo (como DayOfWeek de .NET). El 1970-01-01 fue jueves.
fn weekday(days: i64) -> usize {
    (days + 4).rem_euclid(7) as usize
}

/// El momento del cover: UTC y la diferencia con la hora local. Se usa la misma diferencia para
/// amanecer y atardecer (en Argentina no hay horario de verano; en otro lado solo cambia algo la
/// noche del cambio de hora).
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub utc_ms: i64,
    pub offset_min: i32,
}

impl Now {
    pub fn current() -> Self {
        let (utc_ms, offset_min) = sysinfo::now();
        Self { utc_ms, offset_min }
    }

    /// Hora local en (y, m, d, h, min) para los tests.
    #[cfg(test)]
    pub fn local(y: i64, m: u32, d: u32, h: i64, min: i64, s: i64, offset_min: i32) -> Self {
        let local = (days_from_civil(y, m, d) * 86400 + h * 3600 + min * 60 + s) * 1000;
        Self { utc_ms: local - offset_min as i64 * 60_000, offset_min }
    }

    fn local_ms(&self) -> i64 {
        self.utc_ms + self.offset_min as i64 * 60_000
    }
}

/// Amanecer y atardecer del dia local `days`, en segundos locales desde 1970 (Get-SunTimes).
fn sun_times(days: i64, offset_s: f64) -> (f64, f64) {
    use std::f64::consts::PI;
    let (y, _, _) = civil_from_days(days);
    let n = (days - days_from_civil(y, 1, 1) + 1) as f64;
    let decl = -23.44 * (2.0 * PI / 365.0 * (n + 10.0)).cos() * PI / 180.0;
    let x = -(LAT * PI / 180.0).tan() * decl.tan();
    // [Math]::Max(-1.0, [Math]::Min(1.0, $x)) en el script. Con 1 y -1 enteros PowerShell elegia la
    // sobrecarga de enteros, redondeaba $x a 0 y el dia duraba siempre 12 horas.
    let x = x.clamp(-1.0, 1.0);
    let ha = x.acos() * 180.0 / PI;
    let b = 2.0 * PI * (n - 81.0) / 364.0;
    let eq = 9.87 * (2.0 * b).sin() - 7.53 * b.cos() - 1.5 * b.sin();
    let noon = 12.0 - LON / 15.0 - eq / 60.0;
    let utc = days as f64 * 86400.0;
    (utc + (noon - ha / 15.0) * 3600.0 + offset_s, utc + (noon + ha / 15.0) * 3600.0 + offset_s)
}

#[derive(Debug, PartialEq)]
pub struct Sky {
    pub day_planet: &'static str,
    pub hour_planet: &'static str,
    pub is_day: bool,
    /// Fraccion recorrida del dia (o de la noche).
    pub course: f64,
    /// Edad de la luna en dias.
    pub age: f64,
    pub phase: &'static str,
    /// Fraccion iluminada.
    pub lit: f64,
}

pub fn sky(now: Now) -> Sky {
    let off = now.offset_min as f64 * 60.0;
    let t = now.local_ms() as f64 / 1000.0;
    let today = now.local_ms().div_euclid(86_400_000);
    let (mut rise, mut set) = sun_times(today, off);
    // Antes del amanecer sigue el dia anterior.
    if t < rise {
        (rise, set) = sun_times(today - 1, off);
    }
    let is_day = t < set;
    let daylight = (set - rise) / 3600.0;
    let (span, start) = if is_day { (daylight / 12.0, rise) } else { ((24.0 - daylight) / 12.0, set) };
    let mut hour = ((t - start) / 3600.0 / span).floor() as i64;
    if !is_day {
        hour += 12;
    }
    let ruler = DAY_RULER[weekday((rise / 86400.0).floor() as i64)];
    let new_moon = (days_from_civil(2000, 1, 6) * 86400 + 18 * 3600 + 14 * 60) as f64 * 1000.0;
    let age = ((now.utc_ms as f64 - new_moon) / 86_400_000.0) % SYNODIC;
    let phase = if age < 1.0 || age > SYNODIC - 1.0 {
        "new"
    } else if (age - SYNODIC / 2.0).abs() < 1.0 {
        "full"
    } else if age < SYNODIC / 2.0 {
        "waxing"
    } else {
        "waning"
    };
    Sky {
        day_planet: CHALDEAN[ruler],
        hour_planet: CHALDEAN[(ruler as i64 + hour).rem_euclid(7) as usize],
        is_day,
        course: (t - start) / 3600.0 / (span * 12.0),
        age,
        phase,
        lit: (1.0 - (2.0 * std::f64::consts::PI * age / SYNODIC).cos()) / 2.0,
    }
}

pub fn ordinal(d: u32) -> &'static str {
    if (11..=13).contains(&(d % 100)) {
        return "th";
    }
    match d % 10 {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    }
}

/// Carta del dia: arcano mayor elegido por el SHA-256 de la fecha local `yyyy-MM-dd`.
pub fn card(y: i64, m: u32, d: u32) -> [&'static str; 4] {
    let seed = Sha256::digest(format!("{y:04}-{m:02}-{d:02}").as_bytes());
    let mut it = ARCANA[seed[0] as usize % ARCANA.len()].split('|');
    [it.next().unwrap(), it.next().unwrap(), it.next().unwrap(), it.next().unwrap()]
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s // sin el relleno '=', como el TrimEnd('=') del script
}

/// Sigilo del host: las 5 filas del identicon (simetrico, 5x5) y la huella "NeRXi...ljU".
pub fn sigil(computer: &str) -> ([String; 5], String) {
    let hash = Sha256::digest(computer.as_bytes());
    let rows = std::array::from_fn(|y| {
        [0, 1, 2, 1, 0].iter().map(|&x| if hash[y * 3 + x] & 1 == 1 { format!("{FULL}{FULL}") } else { "  ".into() }).collect()
    });
    let b64 = base64(&hash);
    let tag = format!("{}...{}", &b64[..5], &b64[b64.len() - 3..]);
    (rows, tag)
}

/// Parte el texto en lineas de hasta `width` (Wrap del script).
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut line = String::new();
    for w in text.split(' ') {
        let (ll, wl) = (line.chars().count(), w.chars().count());
        if !line.is_empty() && ll + 1 + wl > width {
            lines.push(std::mem::replace(&mut line, w.to_string()));
        } else if !line.is_empty() {
            line.push(' ');
            line.push_str(w);
        } else {
            line = w.to_string();
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Corta con un punto si no entra (Clip del script).
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() > width {
        text.chars().take(width - 1).chain(Some('.')).collect()
    } else {
        text.to_string()
    }
}

fn rgb(hex: &str) -> [u32; 3] {
    let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    [n >> 16, (n >> 8) & 255, n & 255]
}

fn fg(hex: &str) -> String {
    let [r, g, b] = rgb(hex);
    format!("\x1b[38;2;{r};{g};{b}m")
}

/// Los colores de la paleta activa que usa el cover (de `palettes.json`).
#[derive(Clone, Debug)]
pub struct Palette {
    pub active: String,
    pub fg: String,
    pub dim: String,
    pub sigil: String,
    pub border: String,
    pub terra: String,
    pub aqua: String,
    /// Tinta y papel del grabado.
    pub plate: [String; 2],
    pub light: bool,
}

impl Palette {
    pub fn from_json(p: &serde_json::Value) -> Option<Self> {
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let plate = p.get("plate")?.as_array()?;
        Some(Self {
            active: s("active")?,
            fg: s("fg")?,
            dim: s("dim")?,
            sigil: s("sigil")?,
            border: s("border")?,
            terra: s("terra")?,
            aqua: s("aqua")?,
            plate: [plate.first()?.as_str()?.to_string(), plate.get(1)?.as_str()?.to_string()],
            light: p.get("light").and_then(|v| v.as_bool()).unwrap_or(false),
        })
    }
}

/// Todo lo que necesita `render`.
#[derive(Clone, Debug)]
pub struct Inputs {
    pub sys: SysInfo,
    pub pal: Palette,
    /// Nombre de la carpeta de la sala ("Desktop").
    pub room: String,
    /// Como se llama el grabado elegido (sin extension).
    pub image: String,
    /// El `.six` elegido (o `.ink.six` en paletas claras), sin recolorear.
    pub six: Vec<u8>,
    /// En lugar del grabado (`[cover.media]` con el preset athanor): una imagen viva.
    pub art: Option<Vec<u8>>,
}

/// Le pone al grabado el color de la paleta: cada `.six` pinta un solo color (`#1;2;r;g;b`, en
/// porcentajes) y deja el resto transparente.
pub(super) fn recolor(six: &[u8], pal: &Palette) -> Vec<u8> {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::bytes::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::bytes::Regex::new(r"#1;2;[0-9]+;[0-9]+;[0-9]+").unwrap());
    let hex = if pal.light { &pal.plate[0] } else { &pal.plate[1] };
    // [int]($_ / 2.55) de PowerShell redondea al par.
    let pct = rgb(hex).map(|c| (c as f64 / 2.55).round_ties_even() as u32);
    let to = format!("#1;2;{};{};{}", pct[0], pct[1], pct[2]);
    re.replace_all(six, regex::bytes::NoExpand(to.as_bytes())).into_owned()
}

/// La salida del cover: el texto con posiciones absolutas, el grabado arriba a la izquierda y el
/// cursor en la fila `IMG_ROWS + 2`. None si la ventana es mas chica que 120x43 (el script no
/// dibuja nada).
pub fn render(inp: &Inputs, cols: usize, rows: usize, now: Now) -> Option<Vec<u8>> {
    if cols < MIN_COLS || rows < MIN_ROWS {
        return None;
    }
    let p = &inp.pal;
    let s = &inp.sys;
    let (amber, cream, dim, sigil_c, rule) = (fg(&p.active), fg(&p.fg), fg(&p.dim), fg(&p.sigil), fg(&p.border));
    let bold = "\x1b[1m";
    let mut sb = String::with_capacity(16 * 1024);
    let at = |sb: &mut String, row: usize, col: usize, text: &str| {
        let _ = write!(sb, "\x1b[{row};{col}H{text}\x1b[0m");
    };

    let local = now.local_ms();
    let days = local.div_euclid(86_400_000);
    let ms = local.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let sky = sky(now);

    // --- Sigilo del host ---
    let (sig_rows, tag) = sigil(&s.computer);
    let bar12: String = std::iter::repeat_n(HZ, 12).collect();
    at(&mut sb, 4, PANEL_COL, &format!("{sigil_c}\u{250C}{bar12}\u{2510}"));
    for (i, line) in sig_rows.iter().enumerate() {
        at(&mut sb, 5 + i, PANEL_COL, &format!("{sigil_c}{VT} {line} {VT}"));
    }
    at(&mut sb, 10, PANEL_COL, &format!("{sigil_c}\u{2514}{bar12}\u{2518}"));
    at(&mut sb, 5, PANEL_COL + 16, &format!("{dim}{}", s.computer.to_lowercase()));
    at(&mut sb, 6, PANEL_COL + 16, &format!("{dim}host sigil, from"));
    at(&mut sb, 7, PANEL_COL + 16, &format!("{dim}SHA256:{tag}"));

    // --- Reloj: dos filas de pixeles por celda ---
    let clock = format!("{}:{:02}", ms / 3_600_000, ms / 60_000 % 60);
    for r in 0..9 {
        let mut line = String::new();
        for ch in clock.chars() {
            let Some((_, g)) = DIGITS.iter().find(|(c, _)| *c == ch) else { continue };
            let (top, bot) = (g[r * 2].as_bytes(), g[r * 2 + 1].as_bytes());
            for x in 0..top.len() {
                let (t, u) = (top[x] == b'#', bot.get(x) == Some(&b'#'));
                line.push(match (t, u) {
                    (true, true) => FULL,
                    (true, false) => UPPER,
                    (false, true) => LOWER,
                    _ => ' ',
                });
            }
        }
        at(&mut sb, 14 + r, PANEL_COL, &format!("{cream}{line}"));
    }

    // --- Fecha, hora planetaria y luna ---
    let dow = weekday(days);
    at(&mut sb, 25, PANEL_COL, &format!("{bold}{cream}{}, the {d}{} of {}", DAYS[dow], ordinal(d), MONTHS[m as usize - 1]));
    at(&mut sb, 26, PANEL_COL, &format!("{amber}Day of the {}, hour of {}", sky.day_planet, sky.hour_planet));
    let moon = if sky.phase == "new" || sky.phase == "full" {
        format!("Moon {}", sky.phase)
    } else {
        format!("Moon {}, {} days old", sky.phase, sky.age.floor() as i64)
    };
    at(&mut sb, 27, PANEL_COL, &format!("{dim}{moon}"));

    for r in 1..=IMG_ROWS {
        at(&mut sb, r, IMG_COLS + 4, &format!("{rule}{VT}"));
    }

    // --- Tercera columna (solo si la ventana es ancha) ---
    if cols >= SIDE_COL + SIDE_WIDTH - 1 {
        for r in 1..=IMG_ROWS {
            at(&mut sb, r, SIDE_COL - 3, &format!("{rule}{VT}"));
        }
        let (green, verdigris) = (fg(&p.terra), fg(&p.aqua));

        // Sala estilo MUD: la carpeta de la sesion y sus subcarpetas como salidas.
        let mut row = 4;
        at(&mut sb, row, SIDE_COL, &format!("{amber}~ {} ~", clip(&inp.room, SIDE_WIDTH - 4)));
        row += 1;
        for l in wrap(&format!("{} A terminal hums here.", room(sky.hour_planet)), SIDE_WIDTH) {
            at(&mut sb, row, SIDE_COL, &format!("{cream}{l}"));
            row += 1;
        }
        if !s.exits.is_empty() {
            for l in wrap(&format!("Obvious exits: {}", s.exits.join(", ")), SIDE_WIDTH).iter().take(2) {
                at(&mut sb, row, SIDE_COL, &format!("{dim}{l}"));
                row += 1;
            }
        }

        // Ficha del personaje.
        let up = s.uptime_ms / 1000;
        // '{0:N0} GB': redondeo comun (lejos del cero); sin separador de miles (nadie tiene 1000 GB).
        let mind = (s.mem_total > 0).then(|| format!("{} GB", (s.mem_total as f64 / (1u64 << 30) as f64).round()));
        let sheet: [(&str, Option<String>); 9] = [
            ("Race", Some(s.os.clone())),
            ("Kernel", Some(s.kernel.clone())),
            ("Class", Some(s.class.clone())),
            ("Vessel", Some(s.cpu.clone())),
            ("Str", Some(format!("{} threads", s.threads))),
            ("Sight", Some(s.gpu.clone())),
            ("Mind", mind),
            ("Pack", Some(format!("{} items", s.pack))),
            ("Awake", Some(format!("{}d {}h {}m", up / 86400, up / 3600 % 24, up / 60 % 60))),
        ];
        let mut row = 10;
        for (k, v) in sheet {
            let Some(v) = v.filter(|v| !v.is_empty()) else { continue };
            at(&mut sb, row, SIDE_COL, &format!("{amber}{k:<8}{cream}{}", clip(&v, SIDE_WIDTH - 8)));
            row += 1;
        }

        // Cuatro barras: curso del sol (o de la noche), luz de la luna, disco y memoria.
        let pct = |x: f64| format!("{}%", (x * 100.0).round_ties_even() as i64);
        let mut bar_row = 21;
        let mut bar = |sb: &mut String, name: &str, frac: f64, color: &str, note: String| {
            let n = (frac.clamp(0.0, 1.0) * 16.0).round_ties_even() as usize;
            bar_row += 1;
            let fill: String = std::iter::repeat_n(FULL, n).collect();
            let empty: String = std::iter::repeat_n(SHADE, 16 - n).collect();
            at(sb, bar_row, SIDE_COL, &format!("{amber}{name:<8}{color}{fill}{rule}{empty}{dim} {note}"));
        };
        let (name, word) = if sky.is_day { ("Sol", "day ") } else { ("Nox", "night ") };
        bar(&mut sb, name, sky.course, &amber, format!("{word}{}", pct(sky.course)));
        bar(&mut sb, "Luna", sky.lit, &cream, format!("lit {}", pct(sky.lit)));
        if let Some(disk) = s.disk_used {
            bar(&mut sb, "Terra", disk, &green, format!("disk {}", pct(disk)));
        }
        if s.mem_total > 0 {
            let mem = s.mem_load as f64 / 100.0;
            bar(&mut sb, "Aqua", mem, &verdigris, format!("mem {}", pct(mem)));
        }

        // Carta del dia, con su atribucion de la Golden Dawn.
        let c = card(y, m, d);
        at(&mut sb, 28, SIDE_COL, &format!("{dim}The card of the day"));
        at(&mut sb, 29, SIDE_COL, &format!("{bold}{cream}{}  {}", c[0], c[1]));
        at(&mut sb, 30, SIDE_COL, &format!("{amber}{}{dim} - {}", c[2], c[3]));
    }

    // --- Salida: el texto, el grabado desde arriba a la izquierda y el cursor debajo ---
    let mut out = sb.into_bytes();
    out.extend_from_slice(b"\x1b[H");
    match &inp.art {
        Some(art) => out.extend_from_slice(art),
        None => out.extend_from_slice(&recolor(&inp.six, p)),
    }
    let _ = write!(StrVec(&mut out), "\x1b[{};1H", IMG_ROWS + 2);
    Some(out)
}

/// Para escribir con `write!` al final de un Vec<u8>.
struct StrVec<'a>(&'a mut Vec<u8>);
impl std::fmt::Write for StrVec<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

// --- Lo que lee y escribe archivos ---

pub(super) fn athanor_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".config").join("athanor"))
}

pub(super) fn first_line(p: &Path) -> Option<String> {
    let s = std::fs::read_to_string(p).ok()?;
    let l = s.lines().next()?.trim().to_string();
    (!l.is_empty()).then_some(l)
}

/// Lista de reproduccion: no repite una imagen hasta haber mostrado todas, y al empezar una vuelta
/// nueva no arranca por la ultima. Devuelve la elegida y la lista nueva de vistas (comparaciones
/// sin distinguir mayusculas, como -notcontains y -ne).
pub fn pick(images: &[String], seen: &[String], r: u64) -> (String, Vec<String>) {
    let same = |a: &String, b: &String| a.eq_ignore_ascii_case(b);
    let mut seen = seen.to_vec();
    let mut pool: Vec<&String> = images.iter().filter(|i| !seen.iter().any(|s| same(s, i))).collect();
    if pool.is_empty() {
        let last = seen.last().cloned().unwrap_or_default();
        seen.clear();
        pool = images.iter().filter(|i| !same(i, &last)).collect();
        if pool.is_empty() {
            pool = images.iter().collect();
        }
    }
    let chosen = pool[(r % pool.len() as u64) as usize].clone();
    seen.push(chosen.clone());
    (chosen, seen)
}

/// Que grabado muestra la vista previa de settings: el que eligio el proceso y, con `next`, los
/// siguientes, sin anotar nada.
#[derive(Default)]
pub struct Peek {
    pub next: bool,
    seen: Vec<String>,
}

/// El grabado que ya eligio este proceso.
static CHOSEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Elige el grabado: el que ya eligio este proceso (si sigue estando) o el siguiente de la lista
/// de reproduccion. En ese caso anota la lista nueva en `seen_file`, salvo con `advance` en false
/// (ETHERM_TEST=1: las pruebas no avanzan la lista del usuario).
fn choose(seen_file: &Path, images: &[String], earlier: Option<&String>, advance: bool, r: u64) -> String {
    if let Some(e) = earlier.filter(|e| images.contains(e)) {
        return e.clone();
    }
    let seen: Vec<String> = std::fs::read_to_string(seen_file).map(|s| s.lines().map(str::to_string).collect()).unwrap_or_default();
    let (chosen, seen) = pick(images, &seen, r);
    if advance {
        // Set-Content: una linea por nombre, con CRLF.
        let _ = std::fs::write(seen_file, seen.iter().map(|s| format!("{s}\r\n")).collect::<String>());
    }
    chosen
}

fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

/// El tema de athanor esta activo (misma regla que config.rs: archivo `theme`, athanor si falta).
fn athanor_theme(dir: &Path) -> bool {
    first_line(&dir.join("theme")).unwrap_or_else(|| "athanor".into()) == "athanor"
}

/// Junta los datos del cover. `start` es la carpeta donde arranca la shell. Elige la imagen y
/// actualiza `splash-seen.txt` (como el script, aunque despues falte el `.six`; ver `choose`).
/// Con `any`, aunque el tema de athanor sea otro (el preset athanor elegido a mano). Con `peek`
/// (la vista previa) no cambia ni la lista ni el grabado del proceso.
pub fn prepare(program: &Path, shell_name: &str, start: &Path, cols: usize, rows: usize, any: bool, peek: Option<&mut Peek>) -> Option<Inputs> {
    if cols < MIN_COLS || rows < MIN_ROWS {
        return None;
    }
    let dir = athanor_dir()?;
    if !any && !athanor_theme(&dir) {
        return None;
    }
    // La carpeta de grabados de athanor (`splash/`, el nombre es de athanor).
    let engravings = dir.join("splash");
    // Get-ChildItem -Filter *.png, en el orden del sistema de archivos.
    let images: Vec<String> = std::fs::read_dir(&engravings)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.to_ascii_lowercase().ends_with(".png"))
        .collect();
    if images.is_empty() {
        return None;
    }
    let pal_name = first_line(&dir.join("palette")).unwrap_or_else(|| "srcery".into());
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("palettes.json")).ok()?).ok()?;
    let pal = Palette::from_json(all.get(&pal_name)?)?;

    // La sala: si la sesion arranca en $HOME, el escritorio (el perfil hace `cd desktop`).
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let room = if home.as_deref().is_some_and(|h| same_dir(h, start)) { start.join("Desktop") } else { start.to_path_buf() };
    let sys = sysinfo::read(program, shell_name, &room);
    let room_name = room.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| room.to_string_lossy().into_owned());

    // ATHANOR_IMAGE fija una imagen (pruebas) y no toca la lista.
    let fixed = std::env::var("ATHANOR_IMAGE").ok().and_then(|b| images.iter().find(|i| i.len() == b.len() + 4 && i[..b.len()].eq_ignore_ascii_case(&b)).cloned());
    let chosen = match (fixed, peek) {
        (Some(f), _) => f,
        (None, Some(p)) => {
            if p.seen.is_empty() {
                p.seen.extend(CHOSEN.lock().unwrap().clone().filter(|c| images.contains(c)));
            }
            match p.seen.last().filter(|c| !p.next && images.contains(c)) {
                Some(c) => c.clone(),
                None => {
                    let (c, seen) = pick(&images, &p.seen, random());
                    p.seen = seen;
                    c
                }
            }
        }
        (None, None) => {
            let mut earlier = CHOSEN.lock().unwrap();
            let chosen = choose(&dir.join("splash-seen.txt"), &images, earlier.as_ref(), !crate::test_mode(), random());
            *earlier = Some(chosen.clone());
            chosen
        }
    };
    let stem = &chosen[..chosen.len() - 4];
    let six = std::fs::read(engravings.join(format!("{stem}{}", if pal.light { ".ink.six" } else { ".six" }))).ok()?;
    Some(Inputs { sys, pal, room: room_name, image: stem.to_string(), six, art: None })
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

pub fn is_powershell(name: &str) -> bool {
    name == "pwsh" || name == "powershell"
}

/// Carpeta donde arranca la shell: si es PowerShell y arrancaria en $HOME, el escritorio (lo mismo
/// que hace el perfil con `cd desktop`, pero antes, para que el cover y el prompt ya digan Desktop).
pub fn start_dir(shell: &crate::pty::Shell, cwd: Option<PathBuf>) -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let start = cwd.clone().filter(|d| d.is_dir()).or(home.clone());
    match (start, home) {
        (Some(s), Some(h)) if is_powershell(&shell.name) && same_dir(&s, &h) && h.join("Desktop").is_dir() => Some(h.join("Desktop")),
        _ => cwd,
    }
}

/// El cover que se esta armando en otro hilo.
pub struct Pending(Option<std::sync::mpsc::Receiver<Option<Vec<u8>>>>);

/// El cover no estuvo a tiempo.
#[derive(Debug, PartialEq)]
pub struct Late;

impl Pending {
    pub const NONE: Pending = Pending(None);

    pub fn build(f: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Pending {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let run = move || {
            let _ = tx.send(f());
        };
        Pending(std::thread::Builder::new().name("cover".into()).spawn(run).ok().map(|_| rx))
    }

    pub fn wait(self) -> Option<Vec<u8>> {
        self.0?.recv().ok()?
    }

    /// Como `wait`, pero hasta `max`. Si el hilo que lo arma se cayo, no hay cover y no se espera.
    pub fn wait_for(self, max: std::time::Duration) -> Result<Option<Vec<u8>>, Late> {
        use std::sync::mpsc::RecvTimeoutError::*;
        let Some(rx) = self.0 else { return Ok(None) };
        match rx.recv_timeout(max) {
            Ok(b) => Ok(b),
            Err(Disconnected) => Ok(None),
            Err(Timeout) => Err(Late),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_digits_line_up() {
        for (c, g) in DIGITS {
            let w = g[0].len();
            assert!(g.iter().all(|r| r.len() == w && r.bytes().all(|b| b == b'.' || b == b'#')), "{c}: rows");
            let ink: Vec<usize> = (0..18).filter(|&r| g[r].contains('#')).collect();
            if c == ':' {
                assert_eq!(w, 4);
                assert_eq!(ink, [6, 7, 10, 11], "colon");
                continue;
            }
            // Todas del mismo ancho y alto: de la fila 2 a la 15, sin huecos y sin nada afuera.
            assert_eq!(w, 9, "{c}: width");
            assert_eq!(ink, (2..16).collect::<Vec<_>>(), "{c}: rows with ink");
            assert!(g.iter().all(|r| !r.starts_with('#') && !r.ends_with('#')), "{c}: margin");
        }
        let chars: String = DIGITS.iter().map(|(c, _)| *c).collect();
        assert_eq!(chars, "0123456789:");
    }

    const BA: i32 = -180; // Buenos Aires, UTC-3

    /// Los valores esperados salen de correr las mismas partes de splash.ps1 en pwsh.
    #[test]
    fn planetary_hours_like_the_script() {
        let cases = [
            ((2026, 12, 10, 17, 33, 0), ("Jupiter", "Venus", true, 83)),
            ((2026, 12, 11, 3, 10, 0), ("Jupiter", "Saturn", false, 74)),
            ((2026, 6, 21, 12, 0, 0), ("Sun", "Saturn", true, 41)),
            ((2027, 1, 1, 23, 59, 0), ("Venus", "Moon", false, 40)),
            ((2026, 3, 3, 8, 0, 0), ("Mars", "Sun", true, 10)),
            ((2026, 12, 22, 6, 15, 0), ("Mars", "Mars", true, 4)),
            ((2026, 9, 13, 19, 45, 30), ("Sun", "Mars", false, 9)),
            // De dia a las 19:30 en diciembre y de noche a las 7:30 en junio (con el dia de 12
            // horas eran al reves).
            ((2026, 12, 10, 19, 30, 0), ("Jupiter", "Mercury", true, 97)),
            ((2026, 6, 21, 7, 30, 0), ("Saturn", "Mars", false, 96)),
        ];
        for ((y, mo, d, h, mi, s), (dp, hp, day, course)) in cases {
            let sky = sky(Now::local(y, mo, d, h, mi, s, BA));
            assert_eq!((sky.day_planet, sky.hour_planet, sky.is_day), (dp, hp, day), "{y}-{mo}-{d} {h}:{mi}");
            assert_eq!((sky.course * 100.0).round_ties_even() as i64, course, "{y}-{mo}-{d} {h}:{mi}");
        }
    }

    #[test]
    fn sun_times_like_the_script() {
        // Hora local (ToString('HH:mm:ss.fff') trunca): 2026-12-10 amanecer 05:39:13.704, atardecer
        // 19:55:35.352; 2026-06-21 08:04:37.850 y 17:45:24.549.
        let ms = |h: i64, m: i64, s: i64, ms: i64| ((h * 60 + m) * 60 + s) * 1000 + ms;
        for ((y, mo, d), rise_want, set_want) in [((2026, 12, 10), ms(5, 39, 13, 704), ms(19, 55, 35, 352)), ((2026, 6, 21), ms(8, 4, 37, 850), ms(17, 45, 24, 549))] {
            let days = days_from_civil(y, mo, d);
            let (rise, set) = sun_times(days, BA as f64 * 60.0);
            let rise_ms = ((rise - days as f64 * 86400.0) * 1000.0).floor() as i64;
            let set_ms = ((set - days as f64 * 86400.0) * 1000.0).floor() as i64;
            assert!((rise_ms - rise_want).abs() <= 1, "{y}-{mo}-{d} rise {rise_ms} vs {rise_want}");
            assert!((set_ms - set_want).abs() <= 1, "{y}-{mo}-{d} set {set_ms} vs {set_want}");
        }
    }

    /// El dia no dura siempre 12 horas (el error de `[Math]::Min(1, $x)` con enteros).
    #[test]
    fn days_follow_the_seasons() {
        let hours = |y, m, d| {
            let (rise, set) = sun_times(days_from_civil(y, m, d), BA as f64 * 60.0);
            (set - rise) / 3600.0
        };
        assert!(hours(2026, 12, 21) > 14.0, "{}", hours(2026, 12, 21));
        assert!(hours(2026, 6, 21) < 10.0, "{}", hours(2026, 6, 21));
        assert!((hours(2026, 3, 20) - 12.0).abs() < 0.3, "{}", hours(2026, 3, 20));
    }

    #[test]
    fn moon_like_the_script() {
        let cases = [
            ((2026, 12, 10, 17, 33, 0), 1.41044, "waxing", 2),
            ((2026, 12, 11, 3, 10, 0), 1.811134, "waxing", 4),
            ((2026, 6, 21, 12, 0, 0), 6.362723, "waxing", 39),
            ((2027, 1, 1, 23, 59, 0), 23.678495, "waning", 34),
            ((2026, 3, 3, 8, 0, 0), 14.318412, "full", 100),
            ((2026, 12, 22, 6, 15, 0), 12.939606, "waxing", 96),
        ];
        for ((y, mo, d, h, mi, s), age, phase, lit) in cases {
            let sky = sky(Now::local(y, mo, d, h, mi, s, BA));
            assert!((sky.age - age).abs() < 1e-5, "{y}-{mo}-{d}: {} vs {age}", sky.age);
            assert_eq!(sky.phase, phase);
            assert_eq!((sky.lit * 100.0).round_ties_even() as i64, lit);
        }
    }

    #[test]
    fn ordinals() {
        let got: Vec<_> = [1, 2, 3, 4, 10, 11, 12, 13, 21, 22, 23, 31].iter().map(|&d| ordinal(d)).collect();
        assert_eq!(got, ["st", "nd", "rd", "th", "th", "th", "th", "th", "st", "nd", "rd", "st"]);
    }

    #[test]
    fn cards_like_the_script() {
        assert_eq!(card(2026, 12, 10)[1], "The High Priestess");
        assert_eq!(card(2026, 12, 11)[1], "Strength");
        assert_eq!(card(2026, 6, 21)[1], "The Sun");
        assert_eq!(card(2027, 1, 1)[1], "Judgement");
        assert_eq!(card(2026, 3, 3)[1], "The Tower");
        assert_eq!(card(2026, 12, 22)[1], "The Hierophant");
        assert_eq!(card(2026, 9, 13)[1], "Temperance");
    }

    #[test]
    fn sigils_like_the_script() {
        let show = |rows: &[String; 5]| rows.iter().map(|r| r.chars().step_by(2).map(|c| if c == FULL { '#' } else { '.' }).collect::<String>()).collect::<Vec<_>>().join("/");
        let (rows, tag) = sigil("DCS-LT-MSCHUBER");
        assert_eq!((show(&rows).as_str(), tag.as_str()), ("#.#.#/.#.#./...../...../.....", "NeRXi...ljU"));
        let (rows, tag) = sigil("ETHEREON");
        assert_eq!((show(&rows).as_str(), tag.as_str()), ("..#../.###./..#../...../.###.", "rKLtt...jvM"));
        let (rows, tag) = sigil("pc");
        assert_eq!((show(&rows).as_str(), tag.as_str()), ("..#../#.#.#/.###./##.##/#.#.#", "2EY70...BIg"));
    }

    #[test]
    fn playlist() {
        let imgs: Vec<String> = ["a.png", "b.png", "c.png"].iter().map(|s| s.to_string()).collect();
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Falta una: sale esa.
        assert_eq!(pick(&imgs, &s(&["a.png", "B.PNG"]), 7), ("c.png".into(), s(&["a.png", "B.PNG", "c.png"])));
        // Vuelta completa: empieza de nuevo sin repetir la ultima.
        for r in 0..6 {
            let (c, seen) = pick(&imgs, &s(&["a.png", "b.png", "c.png"]), r);
            assert_ne!(c, "c.png");
            assert_eq!(seen, vec![c]);
        }
    }

    /// Las pruebas (advance = false) no tocan la lista; un proceso que ya eligio sigue con esa.
    #[test]
    fn choose_writes_the_playlist_only_when_asked() {
        let dir = std::env::temp_dir().join(format!("etherm-choose-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("splash-seen.txt");
        let imgs: Vec<String> = ["a.png", "b.png", "c.png"].iter().map(|s| s.to_string()).collect();
        std::fs::write(&file, "a.png\r\nb.png\r\n").unwrap();
        assert_eq!(choose(&file, &imgs, None, false, 0), "c.png");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a.png\r\nb.png\r\n");
        let b = "b.png".to_string();
        assert_eq!(choose(&file, &imgs, Some(&b), true, 0), "b.png");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a.png\r\nb.png\r\n");
        assert_eq!(choose(&file, &imgs, None, true, 0), "c.png");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "a.png\r\nb.png\r\nc.png\r\n");
        // Si la que habia elegido ya no esta, elige otra.
        let gone = "z.png".to_string();
        assert_ne!(choose(&file, &imgs, Some(&gone), false, 0), "z.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample() -> Inputs {
        Inputs {
            sys: SysInfo {
                computer: "DCS-LT-MSCHUBER".into(),
                os: "Windows 11 Pro".into(),
                kernel: "10.0.26300.10248".into(),
                class: "pwsh 7.7.1".into(),
                cpu: "13th Gen Intel Core i7-13700H".into(),
                threads: 20,
                gpu: "Intel(R) UHD Graphics".into(),
                pack: 211,
                mem_total: 16_674_258_944,
                mem_load: 75,
                uptime_ms: (4 * 3600 + 35 * 60 + 10) * 1000,
                disk_used: Some(0.77),
                exits: vec!["Correo".into(), "DCS".into(), "Martin".into(), "TeamsVerde".into()],
            },
            pal: Palette {
                active: "#FBB829".into(),
                fg: "#FCE8C3".into(),
                dim: "#918175".into(),
                sigil: "#FBB829".into(),
                border: "#3C3A36".into(),
                terra: "#8f9a5a".into(),
                aqua: "#7aa08c".into(),
                plate: ["#1C1B19".into(), "#BAA67F".into()],
                light: false,
            },
            room: "Desktop".into(),
            image: "dore-angel".into(),
            six: b"\x1bP0;1;0q\"1;1;640;800#1;2;73;65;50#1!23?-\x1b\\".to_vec(),
            art: None,
        }
    }

    /// Lo que se ve en la captura de referencia (10 de diciembre de 2026, 17:33).
    #[test]
    fn renders_the_reference() {
        let out = render(&sample(), 164, 46, Now::local(2026, 12, 10, 17, 33, 0, BA)).unwrap();
        let s = String::from_utf8(out).unwrap();
        for want in [
            "\x1b[25;71H\x1b[1m\x1b[38;2;252;232;195mThursday, the 10th of December\x1b[0m",
            "\x1b[26;71H\x1b[38;2;251;184;41mDay of the Jupiter, hour of Venus\x1b[0m",
            "\x1b[27;71H\x1b[38;2;145;129;117mMoon waxing, 1 days old\x1b[0m",
            "\x1b[5;87H\x1b[38;2;145;129;117mdcs-lt-mschuber\x1b[0m",
            "\x1b[7;87H\x1b[38;2;145;129;117mSHA256:NeRXi...ljU\x1b[0m",
            "\x1b[4;123H\x1b[38;2;251;184;41m~ Desktop ~\x1b[0m",
            "\x1b[5;123H\x1b[38;2;252;232;195mCopper vessels gleam among green glass.\x1b[0m",
            "\x1b[6;123H\x1b[38;2;252;232;195mA terminal hums here.\x1b[0m",
            "\x1b[7;123H\x1b[38;2;145;129;117mObvious exits: Correo, DCS, Martin,\x1b[0m",
            "\x1b[8;123H\x1b[38;2;145;129;117mTeamsVerde\x1b[0m",
            "\x1b[10;123H\x1b[38;2;251;184;41mRace    \x1b[38;2;252;232;195mWindows 11 Pro\x1b[0m",
            "\x1b[16;123H\x1b[38;2;251;184;41mMind    \x1b[38;2;252;232;195m16 GB\x1b[0m",
            "\x1b[18;123H\x1b[38;2;251;184;41mAwake   \x1b[38;2;252;232;195m0d 4h 35m\x1b[0m",
            " day 83%\x1b[0m",
            " lit 2%\x1b[0m",
            " disk 77%\x1b[0m",
            " mem 75%\x1b[0m",
            "\x1b[29;123H\x1b[1m\x1b[38;2;252;232;195mII  The High Priestess\x1b[0m",
            "\x1b[30;123H\x1b[38;2;251;184;41mMoon\x1b[38;2;145;129;117m - secrets, intuition\x1b[0m",
            // Grabado recoloreado con el papel de srcery (#BAA67F -> 73;65;50) y el cursor abajo.
            "\x1b[H\x1bP0;1;0q\"1;1;640;800#1;2;73;65;50#1!23?-\x1b\\\x1b[42;1H",
        ] {
            assert!(s.contains(want), "missing {want:?}");
        }
        assert!(s.ends_with("\x1b[42;1H"));
        // Sin tercera columna si no entra; nada si la ventana es chica.
        let narrow = String::from_utf8(render(&sample(), 140, 46, Now::local(2026, 12, 10, 17, 33, 0, BA)).unwrap()).unwrap();
        assert!(!narrow.contains("Race"));
        assert!(render(&sample(), 164, 42, Now::local(2026, 12, 10, 17, 33, 0, BA)).is_none());
    }

    #[test]
    fn light_palettes_use_ink() {
        let mut inp = sample();
        inp.pal.light = true;
        inp.pal.plate = ["#2b241c".into(), "#ece1c6".into()];
        let s = String::from_utf8(render(&inp, 164, 46, Now::local(2026, 12, 10, 17, 33, 0, BA)).unwrap()).unwrap();
        // 0x2b/2.55 = 16.86 -> 17; 0x24/2.55 = 14.1 -> 14; 0x1c/2.55 = 10.98 -> 11
        assert!(s.contains("#1;2;17;14;11#1"));
    }

    /// Lo que cuesta armar el cover de verdad (`cargo test -p etherm timing -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn timing() {
        let pwsh = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join(r"Microsoft\WindowsApps\pwsh.exe")).unwrap();
        let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        std::env::set_var("ATHANOR_IMAGE", "dore-satan-rises");
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            let sys = sysinfo::read(&pwsh, "pwsh", &home.join("Desktop"));
            let t1 = t0.elapsed();
            let inp = prepare(&pwsh, "pwsh", &home, 164, 46, false, None).unwrap();
            let t2 = t0.elapsed();
            let out = render(&inp, 164, 46, Now::current()).unwrap();
            let t3 = t0.elapsed();
            println!("sysinfo {:?}  prepare (sysinfo + files) {:?}  render {:?}  ({} bytes) {:?}", t1, t2 - t1, t3 - t2, out.len(), sys.class);
            // SPLASH_DUMP=archivo guarda la salida, para compararla byte a byte con la de splash.ps1.
            if let Some(p) = std::env::var_os("SPLASH_DUMP") {
                std::fs::write(p, &out).unwrap();
            }
        }
    }
}
