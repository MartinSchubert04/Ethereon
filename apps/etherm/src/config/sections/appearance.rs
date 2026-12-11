//! Apariencia: preset y esquema, fuente, cursor, ventana, pestañas y barra de titulo
//! (`[appearance]`, `[font]`, `[cursor]`, `[window]`, `[tabs]`, `[titlebar]`).
//!
//! Dueño: paquete B (docs/ETHERM-SETTINGS-PLAN.md §8.2). Las opciones que ya estan son las que
//! decide el preset (presets.rs): cualquier otra de estas tablas se agrega aca.

use crate::config::schema::{choice, settings, Auto};

choice! {
    /// Como se miden las celdas y se dibuja el texto (ver `Style::xterm`).
    pub enum Render {
        Xterm = "xterm" "Like xterm.js (Ethereon)",
        Native = "native" "Native",
    }
}

choice! {
    pub enum Antialias {
        Grayscale = "grayscale" "Grayscale",
        Aliased = "aliased" "None (aliased)",
    }
}

choice! {
    /// Preset: valores de fuente, esquema y tamaño que toman las opciones en `auto` (§3.3).
    pub enum Preset {
        Auto = "auto" "Automatic (athanor theme)",
        Ethereon = "ethereon" "Ethereon",
        AthanorPxplus = "athanor-pxplus" "athanor (PxPlus)",
        DarkPlus = "dark-plus" "Dark+",
        NoPreset = "none" "None (Ethereon values)",
    }
}

settings! {
    /// [appearance]
    pub struct Appearance in appearance, section Appearance {
        preset: Preset = Preset::Auto, Kind::Choice(Preset::CHOICES), apply PALETTE | FONT | GRID,
            "Preset", "Where the options left on auto take their values from. Automatic follows athanor's theme: Ethereon's look with the athanor theme, Dark+ otherwise.";
        scheme: Auto<String> = Auto::Preset, Kind::Scheme, apply PALETTE,
            "Color scheme", "A built-in scheme, athanor:<palette> (read live from athanor's palettes.json) or a file in schemes/. auto: the preset's.";
    }

    /// [font]
    pub struct Font in font, section Font {
        family: Auto<String> = Auto::Preset, Kind::Font, apply FONT | GRID,
            "Family", "The terminal font. JetBrains Mono and Symbols Nerd Font Mono come inside Etherm.";
        fallback: Auto<Vec<String>> = Auto::Preset, Kind::FontList, apply FONT | GRID,
            "Fallback", "Fonts used, in order, for characters the main one does not have. Windows' fallback comes last.";
        size: Auto<f32> = Auto::Preset, Kind::Float { min: 5.0, max: 72.0, step: 0.5, unit: "pt" }, apply FONT | GRID,
            "Size", "Points. Ctrl + / Ctrl - zoom on top of this; Ctrl 0 goes back to it.";
        render: Auto<Render> = Auto::Preset, Kind::Choice(Render::CHOICES), apply FONT | GRID,
            "Rendering", "Like xterm.js: cells measured and text drawn as in Ethereon, box drawing by hand. Native: the font's own metrics and glyphs.";
        antialias: Auto<Antialias> = Auto::Preset, Kind::Choice(Antialias::CHOICES), apply FONT,
            "Antialiasing", "Aliased keeps pixel fonts sharp.";
    }

    /// [cursor]
    pub struct Cursor in cursor, section Cursor {
    }

    /// [window]
    pub struct Window in window, section Window {
        cols: Auto<u16> = Auto::Preset, Kind::Int { min: 20, max: 500, step: 1, unit: "cols" }, apply RESTART,
            "Columns", "Width of a new window, in cells.";
        rows: Auto<u16> = Auto::Preset, Kind::Int { min: 5, max: 200, step: 1, unit: "rows" }, apply RESTART,
            "Rows", "Height of a new window, in cells.";
    }

    /// [tabs]
    pub struct Tabs in tabs, section Tabs {
    }

    /// [titlebar]
    pub struct Titlebar in titlebar, section Tabs {
    }
}
