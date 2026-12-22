//! El cover configurable (`[cover]`): una imagen (archivo, video o animacion generada, con su
//! estilo) al lado de lineas de informacion tipo fastfetch, en cajas y con arbol.
//!
//! `start` decide que se dibuja: el preset athanor usa athanor.rs (identico al script, con la
//! imagen cambiada si `[cover.media]` dice otra); los demas pasan por `plan` (preset + lo que puso
//! el usuario) y `render` (texto con posiciones absolutas + la imagen viva).
//!
//! La imagen es una imagen viva (live.rs): se escribe una vez en la grilla y sigue moviendose sola.
//! El repuesto rehace el cover cada minuto con la misma clave, asi que reusa la misma imagen.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::anim;
use super::gen::{self, Gen};
use super::info::{self, Ctx};
use super::live::{self, Frame, Live, Source};
use super::media::{self, Raw};
use super::style::{self, Effect, Fx, Img, Quantizer, Style, CH, CW};
use crate::config::schema::{Auto, Value};
use crate::config::schemes::{resolve_color, ColorRef};
use crate::config::sections::cover as cs;
use crate::config::{Config, Palette, Style as Look};

// --- Lo que se va a dibujar ---

#[derive(Clone, Debug, PartialEq)]
pub enum Src {
    File(PathBuf),
    Gen(gen::Kind),
    /// El grabado de athanor (su nombre con el color, y el `.six` ya con ese color), cuando
    /// `[cover.media]` le cambia el estilo.
    Engraving(String, Arc<Vec<u8>>),
    /// Una imagen de un diseño (design.rs): varias con transicion, o un shader.
    Design(Arc<anim::Spec>),
}

impl Src {
    /// Que imagen es, tal como esta ahora (si el archivo cambia, es otra).
    pub fn key(&self) -> String {
        match self {
            Src::File(f) => {
                let mtime = std::fs::metadata(f).and_then(|x| x.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                format!("{}@{mtime}", f.display())
            }
            Src::Gen(k) => format!("gen:{k:?}"),
            Src::Engraving(n, _) => format!("engraving:{n}"),
            Src::Design(d) => d.key.clone(),
        }
    }

    /// `max`: hasta cuantos pixeles, para un archivo; `size` y `fps`: los de una animacion.
    pub fn open(&self, max: (u32, u32), size: (u32, u32), fps: u16) -> Box<dyn Raw> {
        match self {
            Src::File(f) => media::open(f, max),
            Src::Gen(k) => Box::new(Gen::new(*k, size.0, size.1, fps as u32)),
            Src::Engraving(_, six) => media::sixel(six),
            Src::Design(d) => Box::new(anim::Player::new(d.clone())),
        }
    }

    /// Ocupa su lugar entero, sin mirar la forma de la imagen (las animaciones y los diseños).
    pub fn fills(&self) -> bool {
        matches!(self, Src::Gen(_) | Src::Design(_))
    }

    /// No termina nunca (y por eso no se guarda la vuelta).
    fn endless(&self) -> bool {
        match self {
            Src::Gen(_) => true,
            Src::Design(d) => d.moves(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MediaPlan {
    pub src: Src,
    /// Lo maximo que ocupa, en celdas.
    pub width: u16,
    pub height: u16,
    pub style: Style,
    pub animate: cs::Animate,
    pub speed: f32,
    pub fps: u16,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub kind: String,
    pub key: Option<String>,
    pub format: Option<String>,
    pub key_color: Option<u32>,
    pub value_color: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub layout: cs::Layout,
    pub valign: cs::VAlign,
    pub gap: u16,
    pub pad_top: u16,
    pub pad_left: u16,
    pub media: Option<MediaPlan>,
    pub sep: String,
    pub key_width: u16,
    pub key_color: u32,
    pub value_color: u32,
    pub title_color: u32,
    pub box_style: cs::BoxStyle,
    pub box_sides: bool,
    pub box_width: u16,
    pub box_color: u32,
    pub title_align: cs::Align,
    pub tree: cs::Tree,
    pub bar_width: u16,
    pub bar_chars: (char, char),
    pub lines: Vec<Line>,
    pub ansi: [u32; 16],
}

/// Lo que pone cada preset en las opciones que quedan en `auto`.
pub(super) struct Preset {
    layout: cs::Layout,
    valign: cs::VAlign,
    gap: u16,
    pad_top: u16,
    pad_left: u16,
    source: &'static str,
    generator: cs::Generator,
    pub(super) width: u16,
    pub(super) height: u16,
    fit: cs::Fit,
    pub(super) render: cs::Render,
    fg_only: bool,
    threshold: f32,
    colors: cs::Colors,
    color: ColorRef,
    color2: ColorRef,
    pub(super) dither: cs::Dither,
    animate: cs::Animate,
    fps: u16,
    effects: &'static [(&'static str, f32)],
    sep: &'static str,
    key_width: u16,
    key_color: ColorRef,
    value_color: ColorRef,
    title_color: ColorRef,
    box_style: cs::BoxStyle,
    box_sides: bool,
    box_width: u16,
    box_color: ColorRef,
    title_align: cs::Align,
    tree: cs::Tree,
    /// (tipo, clave, formato, color de la clave)
    lines: &'static [(&'static str, &'static str, &'static str, &'static str)],
}

pub(super) const BASE: Preset = Preset {
    layout: cs::Layout::Left,
    valign: cs::VAlign::Top,
    gap: 3,
    pad_top: 1,
    pad_left: 2,
    source: "",
    generator: cs::Generator::BlackHole,
    width: 34,
    height: 17,
    fit: cs::Fit::Contain,
    render: cs::Render::Pixels,
    fg_only: false,
    threshold: 0.2,
    colors: cs::Colors::Full,
    color: ColorRef::Accent,
    color2: ColorRef::Bg,
    dither: cs::Dither::Noise,
    animate: cs::Animate::Always,
    fps: 30,
    effects: &[],
    sep: ": ",
    key_width: 0,
    key_color: ColorRef::Accent,
    value_color: ColorRef::Fg,
    title_color: ColorRef::Accent,
    box_style: cs::BoxStyle::Round,
    box_sides: true,
    box_width: 0,
    box_color: ColorRef::Ansi(8),
    title_align: cs::Align::Left,
    tree: cs::Tree::Double,
    lines: FETCH_LINES,
};

const FETCH_LINES: &[(&str, &str, &str, &str)] = &[
    ("title", "", "", ""),
    ("separator", "", "", ""),
    ("os", "", "", ""),
    ("host", "", "", ""),
    ("kernel", "", "", ""),
    ("uptime", "", "", ""),
    ("packages", "", "", ""),
    ("shell", "", "", ""),
    ("display", "", "", ""),
    ("terminal", "", "", ""),
    ("font", "", "", ""),
    ("theme", "", "", ""),
    ("cpu", "", "", ""),
    ("gpu", "", "", ""),
    ("memory", "", "", ""),
    ("swap", "", "", ""),
    ("disk", "", "", ""),
    ("localip", "", "", ""),
    ("battery", "", "", ""),
    ("locale", "", "", ""),
    ("break", "", "", ""),
    ("colors", "", "{blocks}", ""),
];

/// El fastfetch de illusi0n (`~/.config/fastfetch/config.jsonc`), con el agujero negro de anifetch.
const ILLUSION: Preset = Preset {
    valign: cs::VAlign::Center,
    pad_left: 1,
    source: r"~\.config\fastfetch\blackhole.mp4",
    width: 55,
    height: 50,
    render: cs::Render::Braille,
    fg_only: true,
    dither: cs::Dither::None,
    key_color: ColorRef::Ansi(2),
    title_color: ColorRef::Fg,
    box_style: cs::BoxStyle::Single,
    box_sides: false,
    box_width: 66,
    title_align: cs::Align::Center,
    lines: &[
        ("break", "", "", ""),
        ("box", "", "Hardware", ""),
        ("host", "󰌢  PC", "", "ansi:2"),
        ("cpu", "{tree}󰻠 ", "", "ansi:2"),
        ("gpu", "{tree}󰍹 ", "", "ansi:2"),
        ("memory", "{tree}󰑭 ", "", "ansi:2"),
        ("disk", "{tree}󰋊 ", "", "ansi:2"),
        ("end", "", "", ""),
        ("break", "", "", ""),
        ("box", "", "Software", ""),
        ("os", "  OS", "", "ansi:3"),
        ("kernel", "{tree}󰌽 ", "", "ansi:3"),
        ("bios", "{tree}󰖡 ", "", "ansi:3"),
        ("packages", "{tree}󰏗 ", "", "ansi:3"),
        ("shell", "{tree}󰞷 ", "", "ansi:3"),
        ("break", "", "", ""),
        ("de", "󰧨  DE", "", "ansi:4"),
        ("lm", "{tree}󰍁 ", "", "ansi:4"),
        ("wm", "{tree}󱂬 ", "", "ansi:4"),
        ("wmtheme", "{tree}󰉦 ", "", "ansi:4"),
        ("terminal", "{tree}󰆍 ", "", "ansi:4"),
        ("end", "", "", ""),
        ("break", "", "", ""),
        ("box", "", "Uptime / Age / DT", ""),
        ("age", "  ›  OS Age  ", "", "ansi:5"),
        ("uptime", "  ›  Uptime  ", "", "ansi:5"),
        ("datetime", "  ›  DateTime  ", "", "ansi:5"),
        ("end", "", "", ""),
        ("colors", "", "  {circles}", ""),
    ],
    ..BASE
};

const DASHBOARD: Preset = Preset {
    generator: cs::Generator::Plasma,
    width: 30,
    height: 15,
    render: cs::Render::Half,
    dither: cs::Dither::None,
    effects: &[("scanlines", 0.4)],
    key_width: 10,
    tree: cs::Tree::Single,
    lines: &[
        ("title", "", "", ""),
        ("box", "", "System", ""),
        ("os", "{tree} OS", "{name}", ""),
        ("kernel", "{tree} Kernel", "{version}", ""),
        ("shell", "{tree} Shell", "", ""),
        ("uptime", "{tree} Uptime", "", ""),
        ("end", "", "", ""),
        ("box", "", "Usage", ""),
        ("cpu", "{tree} CPU", "{name}", ""),
        ("memory", "{tree} Memory", "{bar} {percent}", ""),
        ("swap", "{tree} Swap", "{bar} {percent}", ""),
        ("disk", "{tree} Disk", "{bar} {percent}", ""),
        ("battery", "{tree} Battery", "{bar} {percent}", ""),
        ("end", "", "", ""),
        ("box", "", "Today", ""),
        ("datetime", "{tree} Date", "{weekday}, {month-name} {day-ordinal}", ""),
        ("moon", "{tree} Moon", "", ""),
        ("planet", "{tree} Hour", "", ""),
        ("card", "{tree} Card", "", ""),
        ("end", "", "", ""),
    ],
    ..BASE
};

const MINIMAL: Preset = Preset {
    layout: cs::Layout::Info,
    lines: &[("title", "", "", ""), ("os", "", "", ""), ("uptime", "", "", ""), ("shell", "", "", "")],
    ..BASE
};

const MEDIA: Preset = Preset { layout: cs::Layout::Media, generator: cs::Generator::Matrix, width: 60, height: 12, render: cs::Render::Half, lines: &[], ..BASE };

/// El preset de verdad. `auto`: con la apariencia de athanor, el cover de su tema
/// (`~/.config/athanor/theme`); si no, fetch si el usuario configuro algo del cover y nada si no.
pub fn chosen(cfg: &Config) -> cs::Preset {
    match cfg.cover.preset {
        cs::Preset::Auto if !cfg.cover.design.trim().is_empty() => cs::Preset::Design,
        cs::Preset::Auto => {
            let theme = super::athanor_dir().filter(|_| cfg.appearance.preset.follows_athanor()).and_then(|d| if d.is_dir() { Some(super::first_line(&d.join("theme")).unwrap_or_else(|| "athanor".into())) } else { None });
            match theme.as_deref() {
                Some("athanor") => cs::Preset::Athanor,
                Some("illusi0n") => cs::Preset::Illusion,
                _ if customized(cfg) => cs::Preset::Fetch,
                _ => cs::Preset::Off,
            }
        }
        p => p,
    }
}

fn customized(cfg: &Config) -> bool {
    cfg.cover_media != Default::default() || cfg.cover_info != Default::default() || has_items(&cfg.cover_modules.module) || has_items(&cfg.cover_effects.effect)
}

fn has_items(v: &Value) -> bool {
    matches!(v, Value::List(l) if !l.is_empty())
}

pub(super) fn color_name(s: &str) -> Option<ColorRef> {
    let s = s.trim().to_ascii_lowercase();
    const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
    if let Some(n) = NAMES.iter().position(|n| *n == s) {
        return Some(ColorRef::Ansi(n as u8));
    }
    if let Some(n) = s.strip_prefix("bright-").or_else(|| s.strip_prefix("bright_")).and_then(|b| NAMES.iter().position(|n| *n == b)) {
        return Some(ColorRef::Ansi(n as u8 + 8));
    }
    if s == "gray" || s == "grey" {
        return Some(ColorRef::Ansi(8));
    }
    ColorRef::parse(&s)
}

/// `~` y `%VARS%` en una ruta.
pub fn expand_path(s: &str) -> PathBuf {
    let mut out = String::new();
    let mut rest = s.trim();
    if let Some(r) = rest.strip_prefix('~') {
        out.push_str(&std::env::var("USERPROFILE").unwrap_or_default());
        rest = r;
    }
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    PathBuf::from(out)
}

fn effect(name: &str) -> Option<Effect> {
    Some(match name {
        "crt" => Effect::Crt,
        "scanlines" => Effect::Scanlines,
        "chromatic" => Effect::Chromatic,
        "glitch" => Effect::Glitch,
        "vhs" => Effect::Vhs,
        "grain" => Effect::Grain,
        "vignette" => Effect::Vignette,
        "roll" => Effect::Roll,
        "bloom" => Effect::Bloom,
        "edges" => Effect::Edges,
        "engrave" => Effect::Engrave,
        "halftone" => Effect::Halftone,
        "pixelate" => Effect::Pixelate,
        "posterize" => Effect::Posterize,
        "sharpen" => Effect::Sharpen,
        "mirror" => Effect::Mirror,
        "flip" => Effect::Flip,
        "rainbow" => Effect::Rainbow,
        "pulse" => Effect::Pulse,
        _ => return None,
    })
}

fn gen_kind(g: cs::Generator) -> Option<gen::Kind> {
    Some(match g {
        cs::Generator::None => return None,
        cs::Generator::BlackHole => gen::Kind::BlackHole,
        cs::Generator::Plasma => gen::Kind::Plasma,
        cs::Generator::Starfield => gen::Kind::Starfield,
        cs::Generator::Matrix => gen::Kind::Matrix,
        cs::Generator::Fire => gen::Kind::Fire,
        cs::Generator::Donut => gen::Kind::Donut,
        cs::Generator::Life => gen::Kind::Life,
        cs::Generator::Tunnel => gen::Kind::Tunnel,
        cs::Generator::Metaballs => gen::Kind::Metaballs,
        cs::Generator::Reaction => gen::Kind::Reaction,
        cs::Generator::Voronoi => gen::Kind::Voronoi,
        cs::Generator::Waves => gen::Kind::Waves,
    })
}

/// La imagen que dice `[cover.media]` sobre la del preset. None: sin imagen (no hay archivo y no
/// hay animacion).
fn media_plan(cfg: &Config, p: &Preset, pal: &Palette) -> Option<MediaPlan> {
    Some(styled(cfg, p, pal, media_src(cfg, p)?))
}

fn media_src(cfg: &Config, p: &Preset) -> Option<Src> {
    let m = &cfg.cover_media;
    // Una animacion puesta a mano gana; un archivo puesto a mano gana sobre la del preset.
    Some(match (m.generator, m.source.get()) {
        (Auto::Set(g), _) if g != cs::Generator::None => Src::Gen(gen_kind(g)?),
        (_, Some(s)) if !s.trim().is_empty() => Src::File(pick(&expand_path(s))?),
        _ => {
            let file = (!p.source.is_empty()).then(|| expand_path(p.source)).filter(|f| f.exists());
            match file {
                Some(f) => Src::File(pick(&f)?),
                None => Src::Gen(gen_kind(p.generator)?),
            }
        }
    })
}

/// `src` con el estilo de `[cover.media]` y `[[cover.effect]]` sobre el del preset.
pub(super) fn styled(cfg: &Config, p: &Preset, pal: &Palette, src: Src) -> MediaPlan {
    let m = &cfg.cover_media;
    let c = |r: ColorRef| resolve_color(&r, pal);
    let mode = match m.render.or(p.render) {
        cs::Render::Pixels => style::Mode::Pixels,
        cs::Render::Half => style::Mode::Half,
        cs::Render::Quadrant => style::Mode::Quadrant,
        cs::Render::Sextant => style::Mode::Sextant,
        cs::Render::Octant => style::Mode::Octant,
        cs::Render::Braille => style::Mode::Braille,
        cs::Render::Ascii => style::Mode::Ascii,
        cs::Render::Edges => style::Mode::AsciiEdges,
        cs::Render::Shade => style::Mode::Shade,
    };
    let colors = match m.colors.or(p.colors) {
        cs::Colors::Full => style::Colors::Full,
        cs::Colors::Scheme => style::Colors::Theme,
        cs::Colors::Duotone => style::Colors::Duotone,
        cs::Colors::Mono => style::Colors::Ink,
        cs::Colors::Gray => style::Colors::Gray,
        cs::Colors::Levels => style::Colors::Levels(m.levels.clamp(2, 16)),
    };
    let dither = match m.dither.or(p.dither) {
        cs::Dither::None => style::Dither::None,
        cs::Dither::Bayer2 => style::Dither::Bayer2,
        cs::Dither::Bayer4 => style::Dither::Bayer4,
        cs::Dither::Bayer8 => style::Dither::Bayer8,
        cs::Dither::Noise => style::Dither::Noise,
        cs::Dither::Floyd => style::Dither::Floyd,
        cs::Dither::Atkinson => style::Dither::Atkinson,
        cs::Dither::Sierra => style::Dither::Sierra,
        cs::Dither::Jjn => style::Dither::Jjn,
        cs::Dither::Stucki => style::Dither::Stucki,
        cs::Dither::Burkes => style::Dither::Burkes,
    };
    let fit = match m.fit.or(p.fit) {
        cs::Fit::Contain => style::Fit::Contain,
        cs::Fit::Cover => style::Fit::Cover,
        cs::Fit::Stretch => style::Fit::Stretch,
    };
    let effects: Vec<Fx> = match &cfg.cover_effects.effect {
        Value::List(l) if !l.is_empty() => l
            .iter()
            .filter(|v| v.get("enabled").and_then(|e| if let Value::Bool(b) = e { Some(*b) } else { None }).unwrap_or(true))
            .filter_map(|v| {
                let e = effect(v.get("name")?.as_str()?)?;
                let strength = match v.get("strength") {
                    Some(Value::Float(f)) => *f as f32,
                    Some(Value::Int(i)) => *i as f32,
                    _ => 0.5,
                };
                Some(Fx { effect: e, strength: strength.clamp(0.0, 1.0) })
            })
            .collect(),
        _ => p.effects.iter().filter_map(|(n, s)| Some(Fx { effect: effect(n)?, strength: *s })).collect(),
    };
    let style = Style {
        mode,
        colors,
        dither,
        fg_only: m.fg_only.or(p.fg_only),
        threshold: m.threshold.or(p.threshold),
        fit,
        brightness: m.brightness,
        contrast: m.contrast,
        saturation: m.saturation,
        gamma: m.gamma,
        hue: m.hue,
        invert: m.invert,
        ink: c(m.color.or(p.color)),
        paper: c(m.color2.or(p.color2)),
        palette: pal.ansi.to_vec(),
        ramp: if m.ramp.chars().count() >= 2 { m.ramp.clone() } else { " .:-=+*#%@".into() },
        effects,
    };
    MediaPlan { src, width: m.width.or(p.width).max(2), height: m.height.or(p.height).max(1), style, animate: m.animate.or(p.animate), speed: m.speed.clamp(0.1, 4.0), fps: m.fps.or(p.fps).clamp(1, 60) }
}

/// Si el usuario cambio algo de como se ve la imagen (no cual es).
fn restyled(cfg: &Config) -> bool {
    let m = cs::CoverMedia { source: Auto::Preset, generator: Auto::Preset, ..cfg.cover_media.clone() };
    m != Default::default() || has_items(&cfg.cover_effects.effect)
}

/// De una carpeta, uno de sus archivos (el mismo durante todo el proceso, asi el repuesto no cambia
/// de imagen cada minuto); de un archivo, el archivo.
fn pick(p: &Path) -> Option<PathBuf> {
    if !p.is_dir() {
        return p.is_file().then(|| p.to_path_buf());
    }
    static CHOSEN: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());
    let mut c = CHOSEN.lock().unwrap();
    if let Some((_, f)) = c.iter().find(|(d, _)| d == p) {
        return Some(f.clone());
    }
    let files = media::folder(p);
    if files.is_empty() {
        return None;
    }
    let r = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as usize).unwrap_or(0);
    let f = files[(r / 1000) % files.len()].clone();
    c.push((p.to_path_buf(), f.clone()));
    Some(f)
}

fn table(preset: cs::Preset) -> &'static Preset {
    match preset {
        cs::Preset::Illusion => &ILLUSION,
        cs::Preset::Dashboard => &DASHBOARD,
        cs::Preset::Minimal => &MINIMAL,
        cs::Preset::Media => &MEDIA,
        _ => &BASE,
    }
}

/// Lo que vale ahora una opcion de `[cover]` que esta en `auto` (para mostrarlo en settings y para
/// que un deslizador arranque de ahi). Sin cover, lo de `fetch`, que es lo que saldria al tocarla.
pub fn auto_value(cfg: &Config, key: &str) -> Option<Value> {
    use crate::config::schema::Field;
    let preset = chosen(cfg);
    let p = table(preset);
    let athanor = preset == cs::Preset::Athanor;
    if let Some(k) = key.strip_prefix("cover.media.") {
        return Some(match k {
            "width" if athanor => Value::Int(64),
            "height" if athanor => Value::Int(super::IMG_ROWS as i64),
            "width" => p.width.to_value(),
            "height" => p.height.to_value(),
            "fit" => p.fit.to_value(),
            "render" => p.render.to_value(),
            "fg_only" => p.fg_only.to_value(),
            "threshold" => p.threshold.to_value(),
            "colors" => p.colors.to_value(),
            "color" => p.color.to_value(),
            "color2" => p.color2.to_value(),
            "dither" => p.dither.to_value(),
            "animate" => p.animate.to_value(),
            "fps" => p.fps.to_value(),
            _ => return None,
        });
    }
    // Lo demas es de los otros presets: el de athanor tiene su disposicion.
    if athanor || preset == cs::Preset::Design {
        return None;
    }
    Some(match key.strip_prefix("cover.")? {
        "layout" => p.layout.to_value(),
        "valign" => p.valign.to_value(),
        "gap" => p.gap.to_value(),
        "padding_top" => p.pad_top.to_value(),
        "padding_left" => p.pad_left.to_value(),
        "info.separator" => Value::Str(p.sep.into()),
        "info.key_width" => p.key_width.to_value(),
        "info.key_color" => p.key_color.to_value(),
        "info.value_color" => p.value_color.to_value(),
        "info.title_color" => p.title_color.to_value(),
        "info.box_style" => p.box_style.to_value(),
        "info.box_sides" => p.box_sides.to_value(),
        "info.box_width" => p.box_width.to_value(),
        "info.box_color" => p.box_color.to_value(),
        "info.title_align" => p.title_align.to_value(),
        "info.tree" => p.tree.to_value(),
        _ => return None,
    })
}

/// El preset con lo que puso el usuario encima.
pub fn plan(cfg: &Config, preset: cs::Preset, pal: &Palette) -> Plan {
    let p = table(preset);
    let s = &cfg.cover;
    let i = &cfg.cover_info;
    let c = |r: ColorRef| resolve_color(&r, pal);
    let layout = s.layout.or(p.layout);
    let lines = match &cfg.cover_modules.module {
        Value::List(l) if !l.is_empty() => l
            .iter()
            .filter(|v| !matches!(v.get("enabled"), Some(Value::Bool(false))))
            .filter_map(|v| {
                let text = |k: &str| v.get(k).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(str::to_string);
                Some(Line {
                    kind: text("type")?.to_ascii_lowercase(),
                    key: text("key"),
                    format: text("format"),
                    key_color: text("key_color").and_then(|x| color_name(&x)).map(c),
                    value_color: text("value_color").and_then(|x| color_name(&x)).map(c),
                })
            })
            .collect(),
        _ => p
            .lines
            .iter()
            .map(|(t, k, f, kc)| Line {
                kind: t.to_string(),
                key: (!k.is_empty()).then(|| k.to_string()),
                format: (!f.is_empty()).then(|| f.to_string()),
                key_color: color_name(kc).map(c),
                value_color: None,
            })
            .collect(),
    };
    let bar: Vec<char> = i.bar_chars.chars().collect();
    Plan {
        layout,
        valign: s.valign.or(p.valign),
        gap: s.gap.or(p.gap),
        pad_top: s.padding_top.or(p.pad_top),
        pad_left: s.padding_left.or(p.pad_left),
        media: if layout == cs::Layout::Info { None } else { media_plan(cfg, p, pal) },
        sep: i.separator.or(p.sep.to_string()),
        key_width: i.key_width.or(p.key_width),
        key_color: c(i.key_color.or(p.key_color)),
        value_color: c(i.value_color.or(p.value_color)),
        title_color: c(i.title_color.or(p.title_color)),
        box_style: i.box_style.or(p.box_style),
        box_sides: i.box_sides.or(p.box_sides),
        box_width: i.box_width.or(p.box_width),
        box_color: c(i.box_color.or(p.box_color)),
        title_align: i.title_align.or(p.title_align),
        tree: i.tree.or(p.tree),
        bar_width: i.bar_width.clamp(2, 60),
        bar_chars: (bar.first().copied().unwrap_or('█'), bar.get(1).copied().unwrap_or('░')),
        lines,
        ansi: pal.ansi,
    }
}

// --- La imagen ---

/// Una fuente de imagenes con su estilo: lo que corre en el hilo de la imagen viva.
struct Styled {
    raw: Box<dyn Raw>,
    /// Los primeros cuadros, ya decodificados (para saber el tamaño).
    ahead: VecDeque<(Img, u32)>,
    /// Imagen quieta con efectos que se mueven: se repite con `t`.
    still: Option<Img>,
    style: Style,
    q: Quantizer,
    cols: usize,
    rows: usize,
    t: u32,
    animate: cs::Animate,
    endless: bool,
    frame_ms: u32,
}

impl Source for Styled {
    fn next(&mut self) -> Option<(Frame, u32)> {
        if let Some(img) = &self.still {
            let f = style::render(img, self.cols, self.rows, &self.style, &self.q, self.t);
            self.t = self.t.wrapping_add(1);
            return Some((f, self.frame_ms));
        }
        if self.animate == cs::Animate::Off && self.t > 0 {
            return None;
        }
        let (img, dur) = match self.ahead.pop_front() {
            Some(x) => x,
            None => self.raw.next()?,
        };
        let f = style::render(&img, self.cols, self.rows, &self.style, &self.q, self.t);
        self.t = self.t.wrapping_add(1);
        Some((f, dur))
    }
    fn rewind(&mut self) -> bool {
        self.animate == cs::Animate::Always && self.raw.rewind()
    }
    fn repeats(&self) -> bool {
        !self.endless && !self.style.animated()
    }
    fn once(&self) -> bool {
        self.animate == cs::Animate::Once
    }
}

/// A que tamaño se genera una animacion para `bw` x `bh` celdas: puntos casi cuadrados, sin pasarse
/// de lo que mira el modo ni de 40 mil (se agranda al dibujar).
pub fn gen_size(bw: u16, bh: u16, s: &Style) -> (u32, u32) {
    let (pw, ph) = (bw as f32 * CW as f32, bh as f32 * CH as f32);
    let mut gw = (bw as usize * s.mode.sub().0).min(320) as f32;
    let mut gh = gw * ph / pw;
    let area = gw * gh;
    if area > 40_000.0 {
        let k = (40_000.0 / area).sqrt();
        gw *= k;
        gh *= k;
    }
    (gw.round().max(8.0) as u32, gh.round().max(8.0) as u32)
}

/// Cuantas celdas ocupa una imagen de `img` pixeles en un lugar de `bw` x `bh`.
pub fn fit_cells(fit: style::Fit, img: (u32, u32), bw: u16, bh: u16) -> (u16, u16) {
    if fit != style::Fit::Contain {
        return (bw, bh);
    }
    let (iw, ih) = (img.0.max(1) as f32, img.1.max(1) as f32);
    let s = (bw as f32 * CW as f32 / iw).min(bh as f32 * CH as f32 / ih);
    (((iw * s / CW as f32).round() as u16).clamp(1, bw), ((ih * s / CH as f32).round() as u16).clamp(1, bh))
}

/// La imagen viva del plan, y su tamaño en celdas. `max` acota filas y columnas (lo que entra).
pub fn media_live(m: &MediaPlan, max_cols: u16, max_rows: u16) -> Option<Arc<Live>> {
    let (bw, bh) = (m.width.min(max_cols).max(1), m.height.min(max_rows).max(1));
    let src_key = m.src.key();
    let key = format!("{src_key}|{bw}x{bh}|{}|{:?}|{}|{}", m.style.key(), m.animate, m.speed, m.fps);
    if let Some(l) = live::find(&key) {
        return Some(l);
    }
    let (sw, sh) = m.style.mode.sub();
    let frame_ms = 1000 / m.fps.max(1) as u32;
    let (raw, mut ahead, cols, rows, endless): (Box<dyn Raw>, VecDeque<(Img, u32)>, u16, u16, bool) = match &m.src {
        s if s.fills() => (s.open((0, 0), gen_size(bw, bh, &m.style), m.fps), VecDeque::new(), bw, bh, s.endless()),
        _ => {
            let dec = (((bw as usize * sw * 3).min(bw as usize * CW)) as u32, ((bh as usize * sh * 3).min(bh as usize * CH)) as u32);
            let mut raw = m.src.open(dec, (0, 0), m.fps);
            let first = raw.next()?;
            let (cols, rows) = fit_cells(m.style.fit, (first.0.w, first.0.h), bw, bh);
            let mut ahead = VecDeque::from([first]);
            if let Some(second) = raw.next() {
                ahead.push_back(second);
            } else {
                raw.rewind();
            }
            (raw, ahead, cols, rows, false)
        }
    };
    let still = if !endless && ahead.len() == 1 && m.style.animated() && m.animate != cs::Animate::Off { ahead.pop_front().map(|x| x.0) } else { None };
    let endless = endless || still.is_some();
    let q = Quantizer::new(&m.style);
    let src = Styled { raw, ahead, still, style: m.style.clone(), q, cols: cols as usize, rows: rows as usize, t: 0, animate: m.animate, endless, frame_ms };
    live::obtain(&key, cols, rows, m.speed, move || Some(Box::new(src)))
}

/// Los cuadros de una imagen de un diseño con su estilo, sin imagen viva ni reloj (`--check-design`).
pub(super) fn frames(m: &MediaPlan) -> Box<dyn Source> {
    let raw: Box<dyn Raw> = match &m.src {
        Src::Design(d) => Box::new(anim::Player::eager(d.clone())),
        s => s.open((m.width as u32 * CW as u32, m.height as u32 * CH as u32), gen_size(m.width, m.height, &m.style), m.fps),
    };
    Box::new(Styled { raw, ahead: VecDeque::new(), still: None, style: m.style.clone(), q: Quantizer::new(&m.style), cols: m.width as usize, rows: m.height as usize, t: 0, animate: m.animate, endless: true, frame_ms: 1000 / m.fps.max(1) as u32 })
}

// --- El texto ---

pub(super) struct Boxes {
    pub(super) tl: char,
    pub(super) tr: char,
    pub(super) bl: char,
    pub(super) br: char,
    pub(super) h: char,
    pub(super) v: char,
}

pub(super) fn boxes(s: cs::BoxStyle) -> Option<Boxes> {
    let b = |tl, tr, bl, br, h, v| Some(Boxes { tl, tr, bl, br, h, v });
    match s {
        cs::BoxStyle::None => None,
        cs::BoxStyle::Single => b('┌', '┐', '└', '┘', '─', '│'),
        cs::BoxStyle::Round => b('╭', '╮', '╰', '╯', '─', '│'),
        cs::BoxStyle::Double => b('╔', '╗', '╚', '╝', '═', '║'),
        cs::BoxStyle::Heavy => b('┏', '┓', '┗', '┛', '━', '┃'),
        cs::BoxStyle::Dashed => b('┌', '┐', '└', '┘', '╌', '╎'),
        cs::BoxStyle::Ascii => b('+', '+', '+', '+', '-', '|'),
    }
}

pub(super) fn sgr(rgb: u32) -> String {
    format!("\x1b[38;2;{};{};{}m", rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255)
}

/// Corta un texto con colores a `w` celdas.
pub(super) fn clip(s: &str, w: usize) -> String {
    if info::width(s) <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut n = 0;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            out.push(c);
            esc = c.is_ascii_alphabetic() == false;
            continue;
        }
        if c == '\x1b' {
            esc = true;
            out.push(c);
            continue;
        }
        let cw = info::width(c.encode_utf8(&mut [0; 4]));
        if n + cw > w {
            break;
        }
        n += cw;
        out.push(c);
    }
    out
}

/// Una fila de texto ya armada.
pub(super) struct Row {
    pub(super) text: String,
    pub(super) width: usize,
}

/// Las lineas de informacion, con cajas y arbol.
pub(super) fn info_rows(plan: &Plan, ctx: &Ctx) -> Vec<Row> {
    let color = |c: &str| color_name(c).map(|r| sgr(match r {
        ColorRef::Ansi(n) => plan.ansi[n as usize & 15],
        ColorRef::Rgb(c) | ColorRef::Rgba(c, _) => c,
        ColorRef::Fg | ColorRef::Cursor => plan.value_color,
        _ => plan.key_color,
    })).or_else(|| match c {
        "bold" => Some("\x1b[1m".into()),
        "dim" => Some("\x1b[2m".into()),
        "italic" => Some("\x1b[3m".into()),
        "underline" => Some("\x1b[4m".into()),
        _ => None,
    });
    // 1. Cada modulo con su dato (sin dato no hay linea, como en fastfetch).
    enum It {
        Plain(String),
        Kv { key: String, kc: u32, value: String, vc: u32 },
        Box(String),
        End,
        Break,
        Sep,
    }
    let mut items: Vec<It> = Vec::new();
    for l in &plan.lines {
        let it = match l.kind.as_str() {
            "break" => It::Break,
            "box" => It::Box(l.format.clone().or(l.key.clone()).unwrap_or_default()),
            "end" => It::End,
            "separator" => It::Sep,
            "text" => It::Plain(format!("{}{}", sgr(l.value_color.unwrap_or(plan.value_color)), info::expand(l.format.as_deref().unwrap_or(""), &[], color).replace(info::VALUE, &sgr(l.value_color.unwrap_or(plan.value_color))))),
            "colors" => {
                let row = |sym: &str, from: usize| (from..from + 8).map(|i| format!("{}{sym}", sgr(plan.ansi[i]))).collect::<String>();
                let fields = vec![
                    ("circles", row("● ", 0)),
                    ("squares", row("■ ", 0)),
                    ("diamonds", row("◆ ", 0)),
                    ("blocks", row("███", 0)),
                    ("bright", row("███", 8)),
                ];
                let f = l.format.as_deref().unwrap_or("{blocks}");
                let text = info::expand(f, &fields, color);
                items.push(It::Plain(text));
                if f.trim() == "{blocks}" {
                    items.push(It::Plain(row("███", 8)));
                }
                continue;
            }
            k => {
                let Some(out) = ctx.module(k) else { continue };
                let vc = l.value_color.unwrap_or(plan.value_color);
                let value = info::expand(l.format.as_deref().unwrap_or(out.format), &out.fields, color).trim_end().replace(info::VALUE, &sgr(vc));
                if value.trim().is_empty() || info::width(&value) == 0 {
                    continue;
                }
                if k == "title" {
                    It::Plain(format!("{}\x1b[1m{value}", sgr(l.key_color.unwrap_or(plan.title_color))))
                } else {
                    It::Kv { key: l.key.clone().unwrap_or_else(|| out.key.to_string()), kc: l.key_color.unwrap_or(plan.key_color), value, vc }
                }
            }
        };
        items.push(it);
    }
    // 2. `{tree}`: la ultima linea antes de un fin de caja, una linea vacia o una caja cierra el arbol.
    let (mid, last) = match plan.tree {
        cs::Tree::None => ("", ""),
        cs::Tree::Double => ("│ ├", "└ └"),
        cs::Tree::Single => ("├", "└"),
        cs::Tree::Round => ("├", "╰"),
    };
    let n = items.len();
    for i in 0..n {
        let closes = items[i + 1..].iter().find(|x| !matches!(x, It::Sep)).is_none_or(|x| matches!(x, It::End | It::Break | It::Box(_)));
        if let It::Kv { key, .. } = &mut items[i] {
            if key.contains("{tree}") {
                *key = key.replace("{tree}", if closes { last } else { mid });
            }
        }
    }
    // 3. Texto de cada fila.
    let mut rows: Vec<(String, Option<char>)> = Vec::new();
    let mut last_width = 0;
    for it in items {
        match it {
            It::Break => rows.push((String::new(), None)),
            It::End => rows.push((String::new(), Some('e'))),
            It::Box(title) => rows.push((title, Some('b'))),
            It::Sep => rows.push((String::new(), Some('s'))),
            It::Plain(t) => {
                last_width = info::width(&t);
                rows.push((t, None));
            }
            It::Kv { key, kc, value, vc } => {
                let text = if key == " " || key.is_empty() {
                    format!("{}{value}", sgr(vc))
                } else {
                    let pad = (plan.key_width as usize).saturating_sub(info::width(&key));
                    format!("{}{key}{}\x1b[39m{}{}{value}", sgr(kc), " ".repeat(pad), plan.sep, sgr(vc))
                };
                last_width = info::width(&text);
                rows.push((text, None));
            }
        }
        if let Some((_, Some('s'))) = rows.last() {
            let w = last_width.max(4);
            rows.last_mut().unwrap().0 = format!("{}{}", sgr(plan.box_color), "─".repeat(w));
            rows.last_mut().unwrap().1 = None;
        }
    }
    // 4. Las cajas: el ancho fijo o el de la fila mas ancha de adentro.
    let bx = boxes(plan.box_style);
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let (text, mark) = &rows[i];
        if *mark == Some('b') {
            let end = rows[i + 1..].iter().position(|r| r.1 == Some('e')).map(|p| i + 1 + p).unwrap_or(rows.len());
            let inner: Vec<&String> = rows[i + 1..end].iter().map(|r| &r.0).collect();
            let widest = inner.iter().map(|t| info::width(t)).max().unwrap_or(0);
            let w = if plan.box_width > 0 { plan.box_width as usize } else { widest + if plan.box_sides { 4 } else { 2 } }.max(info::width(text) + 4);
            let bc = sgr(plan.box_color);
            match &bx {
                Some(b) => {
                    let tw = info::width(text);
                    let room = w - 2 - tw;
                    let left = match plan.title_align {
                        cs::Align::Left => 1.min(room),
                        cs::Align::Center => room / 2,
                        cs::Align::Right => room.saturating_sub(1),
                    };
                    let h = |n: usize| b.h.to_string().repeat(n);
                    let title = if text.is_empty() { String::new() } else { format!("{}{text}{bc}", sgr(plan.title_color)) };
                    out.push(Row { text: format!("{bc}{}{}{title}{}{}", b.tl, h(left), h(room - left), b.tr), width: w });
                    for t in &inner {
                        if plan.box_sides {
                            let t = clip(t, w - 4);
                            let pad = w - 4 - info::width(&t);
                            out.push(Row { text: format!("{bc}{} \x1b[0m{t}\x1b[0m{}{bc} {}", b.v, " ".repeat(pad), b.v), width: w });
                        } else {
                            out.push(Row { text: (*t).clone(), width: info::width(t) });
                        }
                    }
                    if end < rows.len() {
                        out.push(Row { text: format!("{bc}{}{}{}", b.bl, h(w - 2), b.br), width: w });
                    }
                }
                None => {
                    if !text.is_empty() {
                        out.push(Row { text: format!("{}\x1b[1m{text}", sgr(plan.title_color)), width: info::width(text) });
                    }
                    for t in &inner {
                        out.push(Row { text: (*t).clone(), width: info::width(t) });
                    }
                }
            }
            i = end + 1;
            continue;
        }
        if *mark != Some('e') {
            out.push(Row { text: text.clone(), width: info::width(text) });
        }
        i += 1;
    }
    out
}

/// De donde sale la imagen viva del plan: `media_live`, o la de la vista previa.
pub type Art<'a> = dyn FnMut(&MediaPlan, u16, u16) -> Option<Arc<Live>> + 'a;

/// El cover entero: texto con posiciones absolutas y la imagen viva. None si no hay nada.
pub fn render(plan: &Plan, ctx: &Ctx, cols: u16, rows: u16, art: &mut Art) -> Option<Vec<u8>> {
    let (cols, rows) = (cols as usize, rows as usize);
    let pad_top = plan.pad_top as usize;
    let pad_left = plan.pad_left as usize;
    // Lugar para el prompt: dos filas abajo.
    let room = rows.saturating_sub(pad_top + 2);
    if room < 2 || cols < 10 {
        return None;
    }
    let info = if plan.layout == cs::Layout::Media { Vec::new() } else { info_rows(plan, ctx) };
    let iw = info.iter().map(|r| r.width).max().unwrap_or(0);
    let gap = plan.gap as usize;
    // Al costado si entra; si no, arriba.
    let mut layout = plan.layout;
    let side_cols = |mc: usize| pad_left + mc + gap + iw;
    let want = plan.media.as_ref().map(|m| m.width as usize).unwrap_or(0);
    if matches!(layout, cs::Layout::Left | cs::Layout::Right) && side_cols(want.min(cols / 2)) > cols {
        layout = cs::Layout::Top;
    }
    let max_media_rows = match layout {
        cs::Layout::Top => room.saturating_sub(info.len() + 1).max(room / 2),
        _ => room,
    };
    let max_media_cols = match layout {
        cs::Layout::Left | cs::Layout::Right => cols.saturating_sub(pad_left + gap + iw).max(4),
        _ => cols.saturating_sub(pad_left).max(4),
    };
    let live = plan.media.as_ref().filter(|_| layout != cs::Layout::Info).and_then(|m| art(m, max_media_cols.min(255) as u16, max_media_rows.min(255) as u16));
    let (mc, mr) = live.as_ref().map(|l| (l.cols as usize, l.rows as usize)).unwrap_or((0, 0));
    if live.is_none() && info.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(8 * 1024);
    use std::fmt::Write as _;
    let (mut media_at, mut info_at, info_w) = ((pad_top + 1, pad_left + 1), (pad_top + 1, pad_left + 1), cols.saturating_sub(pad_left));
    let mut info_w = info_w;
    let ir = info.len().min(room);
    let used = match (layout, live.is_some()) {
        (cs::Layout::Left, true) | (cs::Layout::Right, true) => {
            let (m_off, i_off) = match plan.valign {
                cs::VAlign::Top => (0, 0),
                cs::VAlign::Center if mr < ir => ((ir - mr) / 2, 0),
                cs::VAlign::Center => (0, (mr - ir) / 2),
            };
            if layout == cs::Layout::Left {
                media_at = (pad_top + 1 + m_off, pad_left + 1);
                info_at = (pad_top + 1 + i_off, pad_left + mc + gap + 1);
            } else {
                info_at = (pad_top + 1 + i_off, pad_left + 1);
                media_at = (pad_top + 1 + m_off, pad_left + iw + gap + 1);
            }
            info_w = cols.saturating_sub(info_at.1 - 1);
            (m_off + mr).max(i_off + ir)
        }
        (cs::Layout::Top, true) => {
            info_at = (pad_top + mr + 2, pad_left + 1);
            mr + 1 + ir.min(room.saturating_sub(mr + 1))
        }
        (_, true) => mr,
        (_, false) => ir,
    };
    let last_row = pad_top + used;
    for (k, r) in info.iter().enumerate() {
        let row = info_at.0 + k;
        if row > last_row || row > rows.saturating_sub(2) {
            break;
        }
        let _ = write!(out, "\x1b[{row};{}H{}\x1b[0m", info_at.1, clip(&r.text, info_w));
    }
    if let Some(l) = &live {
        let _ = write!(out, "\x1b[{};{}H{}", media_at.0, media_at.1, live::osc(l.id));
    }
    let _ = write!(out, "\x1b[0m\x1b[{};1H", (last_row + 2).min(rows));
    Some(out.into_bytes())
}

// --- Cuando y donde ---

/// Si el cover va en esta shell (`[cover] shells`: vacio son todas).
pub fn wants(cfg: &Config, shell: &crate::pty::Shell) -> bool {
    let list = &cfg.cover.shells;
    list.is_empty() || list.iter().any(|s| s.eq_ignore_ascii_case(&shell.name) || s.eq_ignore_ascii_case(&shell.profile))
}

/// Si el preset lleva imagen (para avisar que no se encontro).
pub fn shows_media(cfg: &Config, preset: cs::Preset) -> bool {
    let own = if preset == cs::Preset::Minimal { cs::Layout::Info } else { cs::Layout::Left };
    !matches!(preset, cs::Preset::Off | cs::Preset::Design) && cfg.cover.layout.or(own) != cs::Layout::Info
}

/// Para que ventana se arma el cover.
#[derive(Clone)]
pub struct Want {
    pub cfg: Config,
    pub pal: Palette,
    pub font: String,
    pub font_pt: f32,
    pub shell: crate::pty::Shell,
    pub start: PathBuf,
    pub cols: u16,
    pub rows: u16,
    /// Los datos de la ultima vez y cuando se leyeron (`ctx_lately`).
    pub(super) lately: Arc<std::sync::Mutex<Option<(std::time::Instant, Arc<Ctx>)>>>,
}

impl Want {
    pub fn new(cfg: &Config, look: &Look, shell: &crate::pty::Shell, cwd: Option<&Path>, cols: u16, rows: u16) -> Option<Self> {
        let start = cwd.filter(|d| d.is_dir()).map(Path::to_path_buf).or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))?;
        Some(Want { cfg: cfg.clone(), pal: look.palette.clone(), font: look.fonts.first().cloned().unwrap_or_default(), font_pt: look.size_pt, shell: shell.clone(), start, cols, rows, lately: Default::default() })
    }

    /// Los datos para las lineas de informacion.
    pub(super) fn ctx(&self) -> Ctx {
        let mut c = Ctx::read(&self.shell.program, &self.shell.name, &self.start);
        c.font = self.font.clone();
        c.font_pt = self.font_pt;
        c
    }

    /// Los datos para un diseño, los mismos por unos segundos: al arrastrar el borde de la ventana el
    /// cover se rehace en cada paso, y leerlos es casi todo lo que tarda (ademas, los numeros no bailan).
    pub(super) fn ctx_lately(&self) -> Arc<Ctx> {
        let mut l = self.lately.lock().unwrap_or_else(|e| e.into_inner());
        match &*l {
            Some((at, c)) if at.elapsed() < std::time::Duration::from_secs(10) => c.clone(),
            _ => {
                let c = Arc::new(self.ctx());
                *l = Some((std::time::Instant::now(), c.clone()));
                c
            }
        }
    }
}

/// Los bytes del cover de `preset`. `peek`: para la vista previa (ver `Peek`).
pub fn compose(w: &Want, preset: cs::Preset, peek: Option<&mut super::Peek>, art: &mut Art) -> Option<Vec<u8>> {
    let cfg = &w.cfg;
    if preset == cs::Preset::Athanor {
        // El de athanor; con una imagen puesta a mano, esa en lugar del grabado, y con otro estilo
        // (dithering, caracteres, efectos), el grabado con ese estilo.
        let mut inp = super::prepare(&w.shell.program, &w.shell.name, &w.start, w.cols as usize, w.rows as usize, cfg.cover.preset == cs::Preset::Athanor, peek)?;
        let m = &cfg.cover_media;
        let own = m.source.get().is_some_and(|s| !s.trim().is_empty()) || m.generator.get().is_some_and(|g| *g != cs::Generator::None);
        if own || restyled(cfg) {
            let mut p = BASE;
            p.width = 64;
            p.height = super::IMG_ROWS as u16;
            let mp = if own {
                media_plan(cfg, &p, &w.pal)
            } else {
                let plate = if inp.pal.light { &inp.pal.plate[0] } else { &inp.pal.plate[1] };
                let src = Src::Engraving(format!("{}{plate}", inp.image), Arc::new(super::recolor(&inp.six, &inp.pal)));
                Some(styled(cfg, &p, &w.pal, src))
            };
            if let Some(l) = mp.and_then(|mp| art(&mp, 64, super::IMG_ROWS as u16)) {
                inp.art = Some(live::osc(l.id).into_bytes());
            }
        }
        return super::render(&inp, w.cols as usize, w.rows as usize, super::Now::current());
    }
    if preset == cs::Preset::Design {
        return super::design::compose(w, art);
    }
    let plan = plan(cfg, preset, &w.pal);
    let mut ctx = w.ctx();
    ctx.bar_width = plan.bar_width as usize;
    ctx.bar_chars = plan.bar_chars;
    render(&plan, &ctx, w.cols, w.rows, art)
}

/// Lo que arma el cover de una pestaña: con esto se vuelve a armar para otro tamaño (despues de un
/// clear lo dibuja de nuevo, ver `[cover] keep_on_clear` en emu.rs).
pub struct Recipe {
    want: Want,
    preset: cs::Preset,
    /// Lo que tardo en armarse la ultima vez, en microsegundos (0: nunca se armo).
    cost: std::sync::atomic::AtomicU64,
    /// Para rehacerlo de a uno (`emu::Refit::later`).
    pub turn: std::sync::Mutex<()>,
}

impl Recipe {
    /// El cover para `cols` x `rows` (tarda: datos de la maquina, imagenes). None: no entra.
    pub fn build(&self, cols: u16, rows: u16) -> Option<Vec<u8>> {
        let mut w = self.want.clone();
        w.cols = cols;
        w.rows = rows;
        let t = std::time::Instant::now();
        let b = compose(&w, self.preset, None, &mut media_live);
        self.cost.store(t.elapsed().as_micros().max(1) as u64, std::sync::atomic::Ordering::Relaxed);
        b
    }

    /// Lo que tardo la ultima vez.
    pub fn cost(&self) -> Option<std::time::Duration> {
        let us = self.cost.load(std::sync::atomic::Ordering::Relaxed);
        (us > 0).then(|| std::time::Duration::from_micros(us))
    }

    /// El cover para una ventana que cambio a `cols` x `rows`, y el tamaño para el que se armo: un
    /// diseño que no entra va en su minimo (la grilla corta lo que sobra, `Emu::redraw_cover`).
    pub fn refit(&self, cols: u16, rows: u16) -> Option<(Vec<u8>, (u16, u16))> {
        if let Some(b) = self.build(cols, rows) {
            return Some((b, (cols, rows)));
        }
        if self.preset != cs::Preset::Design {
            return None;
        }
        let (min, _) = super::design::glance(&self.want.cfg, &self.want.pal);
        let to = (cols.max(min.0), rows.max(min.1));
        Some((self.build(to.0, to.1)?, to))
    }

    /// Lo arma en otro hilo mientras se crea la ventana (o la pestaña).
    pub fn start(self: &Arc<Self>, cols: u16, rows: u16) -> super::Pending {
        let r = self.clone();
        super::Pending(std::thread::Builder::new().name("cover".into()).spawn(move || r.build(cols, rows)).ok())
    }
}

/// Como armar el cover de una pestaña con esta config y esta shell; None si no lleva.
pub fn recipe(cfg: &Config, look: &Look, shell: &crate::pty::Shell, cwd: Option<&Path>) -> Option<Arc<Recipe>> {
    if cfg.startup.cover == crate::config::sections::window::Cover::Off || !wants(cfg, shell) {
        return None;
    }
    let preset = chosen(cfg);
    if preset == cs::Preset::Off {
        return None;
    }
    let want = Want::new(cfg, look, shell, cwd, 0, 0)?;
    Some(Arc::new(Recipe { want, preset, cost: Default::default(), turn: Default::default() }))
}

/// Arma el cover en otro hilo mientras se crea la ventana (o la pestaña).
pub fn start(cfg: &Config, look: &Look, shell: &crate::pty::Shell, cwd: Option<&Path>, cols: u16, rows: u16) -> super::Pending {
    match recipe(cfg, look, shell, cwd) {
        Some(r) => r.start(cols, rows),
        None => super::Pending(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cada opcion `auto` del cover dice cuanto vale (menos las que no tienen un valor: el archivo y
    /// la animacion).
    #[test]
    fn autos_have_a_value() {
        let mut cfg = Config::default();
        cfg.cover.preset = cs::Preset::Illusion;
        for s in crate::config::sections::all().filter(|s| s.key.starts_with("cover.") && (s.get)(&cfg) == Value::Str("auto".into())) {
            if matches!(s.key, "cover.preset" | "cover.overlay" | "cover.media.source" | "cover.media.generator") {
                continue;
            }
            let v = auto_value(&cfg, s.key).unwrap_or_else(|| panic!("{}", s.key));
            (s.set)(&mut cfg.clone(), &v).unwrap();
        }
        assert_eq!(auto_value(&cfg, "cover.media.width"), Some(Value::Int(55)));
    }

    /// De fabrica no hay cover, aunque este athanor instalado; con algo puesto a mano, fetch.
    #[test]
    fn no_cover_by_default() {
        let mut cfg = Config::default();
        assert_eq!(chosen(&cfg), cs::Preset::Off);
        cfg.cover_media.generator = Auto::Set(cs::Generator::Plasma);
        assert_eq!(chosen(&cfg), cs::Preset::Fetch);
        cfg.cover.preset = cs::Preset::Off;
        assert_eq!(chosen(&cfg), cs::Preset::Off);
    }

    fn pal() -> Palette {
        Palette { ansi: std::array::from_fn(|i| 0x101010 * i as u32), fg: 0xcccccc, bg: 0x1e1e1e, cursor: 0xffffff, selection: 0x264f78, dim: 0x808080, accent: 0x3b8eea, light: false }
    }

    fn ctx() -> Ctx {
        let exe = std::env::current_exe().unwrap();
        Ctx::read(&exe, "pwsh", &std::env::temp_dir())
    }

    /// `cargo test --release -p etherm bench_refit -- --ignored --nocapture`: cuanto tarda rehacer el
    /// cover de la config del usuario al cambiar el ancho (menos de 5 ms: antes de dibujar el cuadro).
    #[test]
    #[ignore]
    fn bench_refit() {
        let l = crate::config::load_all(None);
        let shell = crate::pty::resolve(&[]).unwrap();
        let want = Want::new(&l.cfg, &l.style, &shell, None, 0, 0).unwrap();
        let r = Recipe { want, preset: chosen(&l.cfg), cost: Default::default(), turn: Default::default() };
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let ctx = r.want.ctx();
            let read = t.elapsed();
            let dir = super::super::design::find(&l.cfg.cover.design);
            let Some((d, _)) = dir.and_then(|d| super::super::design::Design::load_mode(&d, &r.want.pal, "").ok()) else { break };
            let load = t.elapsed() - read;
            super::super::design::build(&d, &ctx, 200, 50, &mut |_, _, _| None);
            println!("data {read:?}, design.json {load:?}, layers {:?}", t.elapsed() - read - load);
        }
        for cols in [200, 190, 180, 170, 160, 150, 140, 130, 120, 100] {
            let b = r.refit(cols, 50);
            println!("{cols}: {:?} {:?}", r.cost().unwrap(), b.map(|b| (b.0.len(), b.1)));
        }
    }

    fn plain(b: &[u8]) -> String {
        let s = String::from_utf8_lossy(b);
        let re = regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]|\x1b\][^\x07]*\x07").unwrap();
        re.replace_all(&s, "|").into_owned()
    }

    #[test]
    fn illusion_draws_the_fastfetch_boxes() {
        let mut cfg = Config::default();
        cfg.cover.preset = cs::Preset::Illusion;
        // Sin video: el agujero negro generado.
        cfg.cover_media.generator = Auto::Set(cs::Generator::BlackHole);
        let plan = plan(&cfg, cs::Preset::Illusion, &pal());
        let rows = info_rows(&plan, &ctx());
        let text: Vec<String> = rows.iter().map(|r| plain(r.text.as_bytes())).collect();
        let hw = text.iter().find(|t| t.contains("Hardware")).expect("caja Hardware");
        assert!(hw.contains("┌") && hw.contains("┐"));
        assert_eq!(rows.iter().find(|r| plain(r.text.as_bytes()).contains("Hardware")).unwrap().width, 66);
        assert!(text.iter().any(|t| t.contains("│ ├󰻠 ")), "{text:#?}");
        assert!(text.iter().any(|t| t.contains("└ └")), "{text:#?}");
        assert!(text.iter().any(|t| t.contains("●")));
        let out = render(&plan, &ctx(), 160, 50, &mut media_live).unwrap();
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains("\x1b]9271;live;"), "lleva la imagen viva");
    }

    #[test]
    fn every_preset_renders_in_small_and_big_windows() {
        for p in [cs::Preset::Fetch, cs::Preset::Dashboard, cs::Preset::Minimal, cs::Preset::Media, cs::Preset::Illusion] {
            let mut cfg = Config::default();
            cfg.cover.preset = p;
            cfg.cover_media.generator = Auto::Set(cs::Generator::Plasma);
            let plan = plan(&cfg, p, &pal());
            for (c, r) in [(40u16, 12u16), (80, 24), (220, 60)] {
                let out = render(&plan, &ctx(), c, r, &mut media_live);
                let out = out.unwrap_or_default();
                // Nada fuera de la ventana: ninguna posicion pasa de la ultima fila.
                let re = regex::Regex::new(r"\x1b\[(\d+);(\d+)H").unwrap();
                for cap in re.captures_iter(&String::from_utf8_lossy(&out)) {
                    let row: u16 = cap[1].parse().unwrap();
                    assert!(row <= r, "{p:?} {c}x{r}: fila {row}");
                }
            }
        }
    }

    #[test]
    fn user_modules_and_colors_win() {
        let mut cfg = Config::default();
        cfg.cover.preset = cs::Preset::Minimal;
        cfg.cover_modules.module = Value::List(vec![Value::Table(vec![
            ("type".into(), Value::Str("text".into())),
            ("format".into(), Value::Str("{#red}hola{#} mundo".into())),
        ])]);
        let plan = plan(&cfg, cs::Preset::Minimal, &pal());
        assert_eq!(plan.lines.len(), 1);
        let rows = info_rows(&plan, &ctx());
        assert_eq!(plain(rows[0].text.as_bytes()).replace('|', ""), "hola mundo");
        assert!(rows[0].text.contains("\x1b[38;2;16;16;16m"), "rojo de la paleta (ansi:1)");
        assert_eq!(expand_path("~\\x").to_string_lossy(), format!("{}\\x", std::env::var("USERPROFILE").unwrap()));
    }

    #[test]
    fn the_real_black_hole_video_plays() {
        let f = expand_path(r"~\.config\fastfetch\blackhole.mp4");
        if !f.exists() {
            return;
        }
        let mut cfg = Config::default();
        cfg.cover.preset = cs::Preset::Illusion;
        let plan = plan(&cfg, cs::Preset::Illusion, &pal());
        let m = plan.media.clone().unwrap();
        assert_eq!(m.src, Src::File(f));
        let t = std::time::Instant::now();
        let l = media_live(&m, 55, 50).unwrap();
        // 2560x1080 en 55 columnas: unas 12 filas, como anifetch.
        assert_eq!(l.cols, 55);
        assert!((11..=13).contains(&l.rows), "{}", l.rows);
        println!("primer cuadro en {:?}", t.elapsed());
        let mut tries = 0;
        while l.current(std::time::Instant::now()).is_none() && tries < 200 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            tries += 1;
        }
        let c = l.current(std::time::Instant::now()).unwrap();
        assert!(c.next.is_some(), "se mueve");
        let mut buf = Vec::new();
        let px = c.frame.unpack(&mut buf);
        assert!(px.iter().filter(|p| **p >> 24 != 0).count() > 100, "dibuja puntos");
    }
}
