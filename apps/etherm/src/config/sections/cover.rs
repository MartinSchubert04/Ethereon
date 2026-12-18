//! El cover (cover/): `[cover]`, `[cover.media]`, `[cover.info]`, `[[cover.effect]]` y
//! `[[cover.module]]`.
//!
//! Como `[appearance] preset`: `preset` elige un punto de partida (athanor, illusi0n, fetch...) y
//! cada opcion en `auto` sale de el; lo que se pone a mano gana. Las listas vacias (efectos y
//! modulos) tambien son las del preset. Ver cover/presets.rs.

use crate::config::schema::{choice, settings, Auto, ItemField, Value};
use crate::config::schemes::ColorRef;

choice! {
    pub enum Preset {
        Auto = "auto" "Auto",
        Athanor = "athanor" "athanor",
        Illusion = "illusi0n" "illusi0n (black hole + fetch)",
        Fetch = "fetch" "System info with an image",
        Dashboard = "dashboard" "Dashboard",
        Minimal = "minimal" "A few lines",
        Media = "media" "Only the image",
        Design = "design" "A design (files)",
        Off = "off" "Off",
    }
}

choice! {
    pub enum Layout {
        Left = "left" "Image on the left",
        Right = "right" "Image on the right",
        Top = "top" "Image above",
        Media = "media" "Image only",
        Info = "info" "Info only",
    }
}

choice! {
    pub enum VAlign {
        Top = "top" "Top",
        Center = "center" "Center",
    }
}

choice! {
    pub enum Tabs {
        First = "first" "First tab of a window",
        All = "all" "Every new tab",
    }
}

choice! {
    pub enum Render {
        Pixels = "pixels" "Pixels",
        Half = "half" "Half blocks ▀ (1x2)",
        Quadrant = "quadrant" "Quadrants ▚ (2x2)",
        Sextant = "sextant" "Sextants (2x3)",
        Octant = "octant" "Octants (2x4)",
        Braille = "braille" "Braille ⣿ (2x4 dots)",
        Ascii = "ascii" "Characters by brightness",
        Edges = "edges" "Characters with edges / \\ | _",
        Shade = "shade" "Shades ░▒▓█",
    }
}

choice! {
    pub enum Colors {
        Full = "full" "Full color",
        Scheme = "scheme" "The scheme's 16 colors",
        Duotone = "duotone" "Two colors",
        Mono = "mono" "One color",
        Gray = "gray" "Gray",
        Levels = "levels" "Few levels per channel",
    }
}

choice! {
    pub enum Dither {
        None = "none" "None",
        Bayer2 = "bayer2" "Bayer 2x2",
        Bayer4 = "bayer4" "Bayer 4x4",
        Bayer8 = "bayer8" "Bayer 8x8",
        Noise = "noise" "Noise (steady in video)",
        Floyd = "floyd" "Floyd–Steinberg",
        Atkinson = "atkinson" "Atkinson",
        Sierra = "sierra" "Sierra Lite",
        Jjn = "jjn" "Jarvis–Judice–Ninke",
        Stucki = "stucki" "Stucki",
        Burkes = "burkes" "Burkes",
    }
}

choice! {
    pub enum Fit {
        Contain = "contain" "Fit inside",
        Cover = "cover" "Fill and crop",
        Stretch = "stretch" "Stretch",
    }
}

choice! {
    pub enum Animate {
        Always = "always" "While it is on screen",
        Once = "once" "Once, then stop",
        Off = "off" "First frame only",
    }
}

choice! {
    pub enum Generator {
        None = "none" "None (use the file)",
        BlackHole = "blackhole" "Black hole",
        Plasma = "plasma" "Plasma",
        Starfield = "starfield" "Starfield",
        Matrix = "matrix" "Digital rain",
        Fire = "fire" "Fire",
        Donut = "donut" "Spinning donut",
        Life = "life" "Game of life",
        Tunnel = "tunnel" "Tunnel",
        Metaballs = "metaballs" "Metaballs",
        Reaction = "reaction" "Reaction-diffusion",
        Voronoi = "voronoi" "Voronoi cells",
        Waves = "waves" "Water ripples",
    }
}

choice! {
    pub enum BoxStyle {
        None = "none" "None",
        Single = "single" "┌─┐",
        Round = "round" "╭─╮",
        Double = "double" "╔═╗",
        Heavy = "heavy" "┏━┓",
        Dashed = "dashed" "┌╌┐",
        Ascii = "ascii" "+-+",
    }
}

choice! {
    pub enum Tree {
        None = "none" "Nothing",
        Double = "double" "│ ├ … └ └",
        Single = "single" "├ … └",
        Round = "round" "├ … ╰",
    }
}

choice! {
    pub enum Align {
        Left = "left" "Left",
        Center = "center" "Center",
        Right = "right" "Right",
    }
}

/// Los efectos de `[[cover.effect]]` (cover/style.rs).
pub const EFFECTS: &[(&str, &str)] = &[
    ("crt", "CRT (lines, mask, flicker)"),
    ("scanlines", "Scanlines"),
    ("chromatic", "Color fringes"),
    ("glitch", "Glitch"),
    ("vhs", "VHS"),
    ("grain", "Film grain"),
    ("vignette", "Vignette"),
    ("roll", "Rolling bar"),
    ("bloom", "Glow"),
    ("edges", "Edges only"),
    ("engrave", "Engraving"),
    ("halftone", "Halftone dots"),
    ("pixelate", "Pixelate"),
    ("posterize", "Posterize"),
    ("sharpen", "Sharpen"),
    ("mirror", "Mirror"),
    ("flip", "Upside down"),
    ("rainbow", "Hue cycle"),
    ("pulse", "Pulse"),
];

/// Los modulos de `[[cover.module]]` (cover/info.rs).
pub const MODULES: &[(&str, &str)] = &[
    ("title", "user@host"),
    ("separator", "Line"),
    ("break", "Empty line"),
    ("text", "Text"),
    ("box", "Box start (format: title)"),
    ("end", "Box end"),
    ("colors", "Color blocks"),
    ("os", "OS"),
    ("host", "Computer"),
    ("kernel", "Kernel"),
    ("uptime", "Uptime"),
    ("age", "OS age"),
    ("packages", "Packages"),
    ("shell", "Shell"),
    ("terminal", "Terminal"),
    ("font", "Font"),
    ("theme", "Theme"),
    ("cpu", "CPU"),
    ("gpu", "GPU"),
    ("memory", "Memory"),
    ("swap", "Swap"),
    ("disk", "Disk"),
    ("display", "Display"),
    ("battery", "Battery"),
    ("power", "Power plan"),
    ("locale", "Locale"),
    ("timezone", "Time zone"),
    ("keyboard", "Keyboard layout"),
    ("localip", "Local IP"),
    ("datetime", "Date and time"),
    ("date", "Date"),
    ("time", "Time"),
    ("cwd", "Folder"),
    ("git", "Git branch"),
    ("moon", "Moon"),
    ("planet", "Planetary hour"),
    ("card", "Card of the day"),
    ("athanor", "Room of the hour"),
    ("user", "User"),
    ("processes", "Processes"),
    ("bios", "BIOS"),
    ("board", "Motherboard"),
];

settings! {
    /// [cover]
    pub struct Cover in cover, section Cover {
        preset: Preset = Preset::Auto, Kind::Choice(Preset::CHOICES), apply NEW_TABS,
            "Preset", "Starting point; everything set below wins over it. Auto: no cover, unless the look is the athanor preset (then athanor's or illusi0n's, following its theme) or you set something below.", since "0.9.0";
        design: String = String::new(), Kind::Text, apply NEW_TABS,
            "Design", "With the preset Design: a folder of ~\\.config\\etherm\\designs with a design.json (texts, data, images, shaders), or the path of one. Edits to its files show in the next tab.", since "0.11.0";
        overlay: Auto<String> = Auto::Preset, Kind::Text, apply NEW_TABS,
            "Overlay", "Shaders over the whole terminal, always moving (a pet, rain, a CRT). Auto: the ones of the design in use (they draw its art). A design's name: that one's instead, so the design's own art is gone; to keep it and add something, use Live overlay. Off: none. Edits show at once.", since "0.11.0";
        render: String = String::new(), Kind::Text, apply NEW_TABS,
            "Render", "How the design is drawn: one of its own modes (HD, dots...) or one that works with any design: Original, ASCII (letters by brightness), Dither (a few colors, pixel art) or Dots. Empty: the design's default. Each design remembers its own (render_by_design).", since "0.17.0";
        render_by_design: Value = Value::Table(Vec::new()), Kind::Map, apply NEW_TABS,
            "Render by design", "The render mode each design was last given, as sailboat = \"hd\". It wins over Render for that design.", since "0.17.0";
        layout: Auto<Layout> = Auto::Preset, Kind::Choice(Layout::CHOICES), apply NEW_TABS,
            "Layout", "Where the image goes next to the info.", since "0.9.0";
        valign: Auto<VAlign> = Auto::Preset, Kind::Choice(VAlign::CHOICES), apply NEW_TABS,
            "Vertical alignment", "Aligns the shorter of image and info to the other.", since "0.9.0";
        gap: Auto<u16> = Auto::Preset, Kind::Int { min: 0, max: 40, step: 1, unit: "cols" }, apply NEW_TABS,
            "Gap", "Columns between the image and the info.", since "0.9.0";
        padding_top: Auto<u16> = Auto::Preset, Kind::Int { min: 0, max: 20, step: 1, unit: "rows" }, apply NEW_TABS,
            "Top padding", "Empty rows above the cover.", since "0.9.0";
        padding_left: Auto<u16> = Auto::Preset, Kind::Int { min: 0, max: 40, step: 1, unit: "cols" }, apply NEW_TABS,
            "Left padding", "Empty columns before the cover.", since "0.9.0";
        tabs: Tabs = Tabs::First, Kind::Choice(Tabs::CHOICES), apply NEW_TABS,
            "Show in", "The first tab of each window, or every new tab.", since "0.9.0";
        shells: Vec<String> = vec!["pwsh".to_string(), "powershell".to_string()], Kind::Text, apply NEW_TABS,
            "Shells", "Profiles that get the cover (pwsh, powershell, bash, wsl, cmd or a profile id). Empty: all.", since "0.9.0";
        keep_on_clear: bool = true, Kind::Bool, apply NONE,
            "Keep on clear", "Clearing the screen (clear, cls, Ctrl+L) removes the commands and their output, not the cover: it stays at the top, still moving, with the prompt below it as in a new tab.", since "0.14.0";
    }

    /// [live]
    pub struct Live in live, section Cover {
        overlay: String = String::new(), Kind::Text, apply NEW_TABS,
            "Live overlay", "A design that lives over the whole terminal all the time (a pet, a world behind the text, effects on what you type), on top of the cover's own overlay instead of replacing it: the cover keeps its art. Empty: none. Edits show at once.", since "0.19.0";
    }

    /// [cover.media]
    pub struct CoverMedia in cover_media as "cover.media", section Cover {
        source: Auto<String> = Auto::Preset, Kind::Path, apply NEW_TABS,
            "Image", "A PNG, JPEG, GIF, WebP, MP4, WebM, MOV or .six file, or a folder (one of its files each time). ~ and %VARS% work.", since "0.9.0";
        generator: Auto<Generator> = Auto::Preset, Kind::Choice(Generator::CHOICES), apply NEW_TABS,
            "Animation", "A generated animation instead of a file.", since "0.9.0";
        width: Auto<u16> = Auto::Preset, Kind::Int { min: 4, max: 300, step: 1, unit: "cols" }, apply NEW_TABS,
            "Width", "Most columns the image takes.", since "0.9.0";
        height: Auto<u16> = Auto::Preset, Kind::Int { min: 2, max: 200, step: 1, unit: "rows" }, apply NEW_TABS,
            "Height", "Most rows the image takes.", since "0.9.0";
        fit: Auto<Fit> = Auto::Preset, Kind::Choice(Fit::CHOICES), apply NEW_TABS,
            "Fit", "How the image fills its place.", since "0.9.0";
        render: Auto<Render> = Auto::Preset, Kind::Choice(Render::CHOICES), apply NEW_TABS,
            "Drawn with", "Pixels, or terminal symbols like chafa (two colors per cell).", since "0.9.0";
        fg_only: Auto<bool> = Auto::Preset, Kind::Bool, apply NEW_TABS,
            "Only foreground", "Symbols color only themselves; the terminal background shows between them (chafa --fg-only).", since "0.9.0";
        threshold: Auto<f32> = Auto::Preset, Kind::Float { min: 0.0, max: 1.0, step: 0.01, unit: "" }, apply NEW_TABS,
            "Threshold", "With Only foreground: dots darker than this stay off.", since "0.9.0";
        colors: Auto<Colors> = Auto::Preset, Kind::Choice(Colors::CHOICES), apply NEW_TABS,
            "Colors", "Full color or a reduced set.", since "0.9.0";
        levels: u8 = 4, Kind::Int { min: 2, max: 16, step: 1, unit: "" }, apply NEW_TABS,
            "Levels", "For Few levels per channel.", since "0.9.0";
        color: Auto<ColorRef> = Auto::Preset, Kind::Color, apply NEW_TABS,
            "Ink", "For One color and Two colors: the light color.", since "0.9.0";
        color2: Auto<ColorRef> = Auto::Preset, Kind::Color, apply NEW_TABS,
            "Paper", "For Two colors: the dark color.", since "0.9.0";
        dither: Auto<Dither> = Auto::Preset, Kind::Choice(Dither::CHOICES), apply NEW_TABS,
            "Dithering", "Ordered patterns stay still in video; error diffusion looks finer on still images.", since "0.9.0";
        ramp: String = " .:-=+*#%@".to_string(), Kind::Text, apply NEW_TABS,
            "Characters", "For Characters by brightness: darkest first.", since "0.9.0";
        brightness: f32 = 0.0, Kind::Float { min: -1.0, max: 1.0, step: 0.05, unit: "" }, apply NEW_TABS,
            "Brightness", "Added to every pixel: -1 is black, 1 is white.", since "0.9.0";
        contrast: f32 = 1.0, Kind::Float { min: 0.0, max: 3.0, step: 0.05, unit: "" }, apply NEW_TABS,
            "Contrast", "1 leaves the image as it is.", since "0.9.0";
        saturation: f32 = 1.0, Kind::Float { min: 0.0, max: 3.0, step: 0.05, unit: "" }, apply NEW_TABS,
            "Saturation", "0 is gray, 1 leaves the image as it is.", since "0.9.0";
        gamma: f32 = 1.0, Kind::Float { min: 0.2, max: 5.0, step: 0.05, unit: "" }, apply NEW_TABS,
            "Gamma", "Above 1 lightens the dark parts; below 1 darkens them.", since "0.9.0";
        hue: f32 = 0.0, Kind::Float { min: -180.0, max: 180.0, step: 5.0, unit: "°" }, apply NEW_TABS,
            "Hue shift", "Turns every color around the color wheel.", since "0.9.0";
        invert: bool = false, Kind::Bool, apply NEW_TABS,
            "Invert", "Swap light and dark.", since "0.9.0";
        animate: Auto<Animate> = Auto::Preset, Kind::Choice(Animate::CHOICES), apply NEW_TABS,
            "Animation", "Videos, GIFs and animations keep moving while on screen; they pause when scrolled away, in a tab behind or minimized.", since "0.9.0";
        speed: f32 = 1.0, Kind::Float { min: 0.1, max: 4.0, step: 0.1, unit: "x" }, apply NEW_TABS,
            "Speed", "1 is the speed of the video or the animation.", since "0.9.0";
        fps: Auto<u16> = Auto::Preset, Kind::Int { min: 1, max: 60, step: 1, unit: "fps" }, apply NEW_TABS,
            "Frame rate", "For generated animations and for still images with moving effects.", since "0.9.0";
    }

    /// [[cover.effect]]
    pub struct CoverEffects in cover_effects as "cover", section Cover {
        effect: Value = Value::List(Vec::new()), Kind::Items(&[
            ItemField { key: "name", label: "Effect", kind: Kind::Choice(EFFECTS), default: "\"scanlines\"" },
            ItemField { key: "strength", label: "Strength", kind: Kind::Float { min: 0.0, max: 1.0, step: 0.05, unit: "" }, default: "0.5" },
            ItemField { key: "enabled", label: "On", kind: Kind::Bool, default: "true" },
        ]), apply NEW_TABS,
            "Effects", "Effects on the image, applied in order. Empty: the preset's.", since "0.9.0";
    }

    /// [cover.info]
    pub struct CoverInfo in cover_info as "cover.info", section Cover {
        separator: Auto<String> = Auto::Preset, Kind::Text, apply NEW_TABS,
            "Separator", "Between key and value.", since "0.9.0";
        key_width: Auto<u16> = Auto::Preset, Kind::Int { min: 0, max: 40, step: 1, unit: "cols" }, apply NEW_TABS,
            "Key width", "Pads keys so values line up. 0: no padding.", since "0.9.0";
        key_color: Auto<ColorRef> = Auto::Preset, Kind::Color, apply NEW_TABS,
            "Key color", "For the keys of every line; a line can set its own.", since "0.9.0";
        value_color: Auto<ColorRef> = Auto::Preset, Kind::Color, apply NEW_TABS,
            "Value color", "For what comes after the key.", since "0.9.0";
        title_color: Auto<ColorRef> = Auto::Preset, Kind::Color, apply NEW_TABS,
            "Title color", "Box titles and the user@host line.", since "0.9.0";
        box_style: Auto<BoxStyle> = Auto::Preset, Kind::Choice(BoxStyle::CHOICES), apply NEW_TABS,
            "Boxes", "The lines of the box modules.", since "0.9.0";
        box_sides: Auto<bool> = Auto::Preset, Kind::Bool, apply NEW_TABS,
            "Box sides", "Off: only the top and bottom lines.", since "0.9.0";
        box_width: Auto<u16> = Auto::Preset, Kind::Int { min: 0, max: 200, step: 1, unit: "cols" }, apply NEW_TABS,
            "Box width", "0: as wide as the widest line.", since "0.9.0";
        box_color: Auto<ColorRef> = Auto::Preset, Kind::Color, apply NEW_TABS,
            "Box color", "For the box lines and the separator.", since "0.9.0";
        title_align: Auto<Align> = Auto::Preset, Kind::Choice(Align::CHOICES), apply NEW_TABS,
            "Title position", "Where a box title goes on its top line.", since "0.9.0";
        tree: Auto<Tree> = Auto::Preset, Kind::Choice(Tree::CHOICES), apply NEW_TABS,
            "Tree", "What {tree} in a key becomes (the last line of a box gets the closing one).", since "0.9.0";
        bar_width: u16 = 12, Kind::Int { min: 2, max: 60, step: 1, unit: "cols" }, apply NEW_TABS,
            "Bar width", "For {bar} in a format.", since "0.9.0";
        bar_chars: String = "█░".to_string(), Kind::Text, apply NEW_TABS,
            "Bar characters", "Filled then empty, like █░ or ■·.", since "0.9.0";
    }

    /// [[cover.module]]
    pub struct CoverModules in cover_modules as "cover", section Cover {
        module: Value = Value::List(Vec::new()), Kind::Items(&[
            ItemField { key: "type", label: "Module", kind: Kind::Choice(MODULES), default: "\"os\"" },
            ItemField { key: "key", label: "Key", kind: Kind::Text, default: "''" },
            ItemField { key: "format", label: "Format", kind: Kind::Text, default: "''" },
            ItemField { key: "key_color", label: "Key color", kind: Kind::Text, default: "''" },
            ItemField { key: "value_color", label: "Value color", kind: Kind::Text, default: "''" },
            ItemField { key: "enabled", label: "On", kind: Kind::Bool, default: "true" },
        ]), apply NEW_TABS,
            "Info lines", "The lines next to the image, in order. Empty: the preset's. Key and format take {placeholders} ({name}, {used}, {percent}, {bar}...); {tree} in a key becomes │ ├ or └ └.", since "0.9.0";
    }
}
