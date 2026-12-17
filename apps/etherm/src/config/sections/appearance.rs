//! Apariencia: preset y esquema, fuente, cursor, ventana, pestañas y barra de titulo
//! (`[appearance]`, `[font]`, `[cursor]`, `[window]`, `[tabs]`, `[titlebar]`).
//!
//! De fabrica, una terminal comun (preset `modern`); el aspecto de athanor es otro preset. Todo lo
//! que adorna viene apagado.
//!
//! Donde se lee cada cosa:
//! - lo que cambia las fuentes (peso, cursiva, alto de linea, ancho de celda, caracteristicas)
//!   viaja en `Style::font_x` (`FontExtra`, lo arma `presets::resolve`) hasta `render::make_fonts`;
//! - el resto lo leen view.rs, chrome.rs y render.rs de `view::look()`, la copia de estas tablas
//!   que la ventana publica al cargar la config (`view::set_look`).

use crate::config::schema::{choice, settings, Auto};
use crate::config::schemes::ColorRef;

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
        Modern = "modern" "Modern",
        // Hasta etherm-v0.9.1 se llamaba "auto" y era el de fabrica.
        Athanor = "athanor" | "auto" "athanor (follows its theme)",
        Ethereon = "ethereon" "Ethereon",
        AthanorPxplus = "athanor-pxplus" "athanor (PxPlus)",
        DarkPlus = "dark-plus" "Dark+",
        NoPreset = "none" "None (Ethereon values)",
    }
}

choice! {
    /// La cursiva (SGR 3).
    pub enum Italic {
        Font = "font" "From the font",
        Synthetic = "synthetic" "Slanted (synthetic)",
        Upright = "none" "Upright",
    }
}

choice! {
    /// La forma del cursor cuando la aplicacion no pide otra (DECSCUSR).
    pub enum CursorShape {
        Block = "block" "Block",
        Bar = "bar" "Bar",
        Underline = "underline" "Underline",
        Hollow = "hollow" "Hollow block",
    }
}

choice! {
    /// El cursor con la ventana sin foco.
    pub enum Unfocused {
        Hollow = "hollow" "Hollow block",
        Same = "same" "Same as focused",
        Hidden = "hidden" "Hidden",
    }
}

choice! {
    pub enum Scrollbar {
        Auto = "auto" "While scrolling",
        Always = "always" "Always",
        Never = "never" "Never",
    }
}

choice! {
    /// Lo que se ve detras de la ventana cuando no es opaca (Windows 11).
    pub enum Backdrop {
        Off = "none" "None",
        Acrylic = "acrylic" "Acrylic",
        Mica = "mica" "Mica",
        MicaAlt = "mica-alt" "Mica Alt",
    }
}

choice! {
    pub enum TabIcon {
        Terminal = "terminal" "Terminal",
        Shell = "shell" "Shell logo",
        Hidden = "none" "None",
    }
}

choice! {
    pub enum CloseButton {
        Auto = "auto" "Always (narrow tabs: active or hovered)",
        Hover = "hover" "On hover",
        Active = "active" "Active and hovered tab",
        Never = "never" "Never",
    }
}

choice! {
    pub enum TabTitle {
        Folder = "folder" "Folder",
        Osc = "osc" "Title the shell sets",
        Shell = "shell" "Shell name",
    }
}

settings! {
    /// [appearance]
    pub struct Appearance in appearance, section Appearance {
        preset: Preset = Preset::Modern, Kind::Choice(Preset::CHOICES), apply PALETTE | FONT | GRID,
            "Preset", "Where the options left on auto take their values from. Modern: a plain dark terminal. athanor: follows athanor's theme (Ethereon's look with the athanor theme, Dark+ otherwise) and brings its splash.";
        scheme: Auto<String> = Auto::Preset, Kind::Scheme, apply PALETTE,
            "Color scheme", "A built-in scheme, athanor:<palette> (read live from athanor's palettes.json) or a file in schemes/. auto: the preset's.";
        scheme_light: String = String::new(), Kind::Scheme, apply PALETTE,
            "Light mode scheme", "Used instead of the color scheme while Windows apps are in light mode. Empty: always the color scheme.";
        minimum_contrast: f64 = 1.0, Kind::Float { min: 1.0, max: 21.0, step: 0.5, unit: ":1" }, apply CHROME,
            "Minimum contrast", "Text darker or lighter than this contrast ratio against its background is pushed toward black or white until it reaches it. 1: off; 4.5: WCAG AA.";
        bold_is_bright: bool = true, Kind::Bool, apply CHROME,
            "Bold is bright", "Bold text in one of the 8 basic colors uses its bright version, like Windows Terminal.";
        faint_mix: f64 = 0.34, Kind::Float { min: 0.0, max: 0.9, step: 0.01, unit: "" }, apply CHROME,
            "Faint text", "How far faint text (SGR 2) moves toward the background.";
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
        weight: u16 = 400, Kind::Int { min: 100, max: 900, step: 50, unit: "" }, apply FONT,
            "Weight", "Weight of normal text: 400 regular, 300 light, 500 medium. Fonts without that weight use the closest one.";
        bold_weight: u16 = 700, Kind::Int { min: 100, max: 900, step: 50, unit: "" }, apply FONT,
            "Bold weight", "Weight of bold text (SGR 1).";
        italic: Italic = Italic::Font, Kind::Choice(Italic::CHOICES), apply FONT,
            "Italic", "From the font: its italic face (slanted by Windows if it has none, except pixel fonts). Slanted: always slanted by Windows. Upright: italic text is drawn upright.";
        line_height: f64 = 1.0, Kind::Float { min: 0.8, max: 2.0, step: 0.05, unit: "×" }, apply FONT | GRID,
            "Line height", "Multiplies the cell height the font measures; the text stays centered.";
        cell_width: f64 = 1.0, Kind::Float { min: 0.8, max: 1.6, step: 0.05, unit: "×" }, apply FONT | GRID,
            "Cell width", "Multiplies the cell width the font measures (letter spacing); the text stays centered.";
        features: Vec<String> = Vec::new(), Kind::Features, apply FONT,
            "Font features", "OpenType features that swap single glyphs: zero (slashed zero), ss01-ss20, cv01-cv99. A minus sign turns one off (-calt). Ligatures are not supported.";
    }

    /// [cursor]
    pub struct Cursor in cursor, section Cursor {
        shape: CursorShape = CursorShape::Block, Kind::Choice(CursorShape::CHOICES), apply CHROME,
            "Shape", "Programs can still change it (vim, PSReadLine's vi mode); this is the shape they go back to.";
        blink: bool = true, Kind::Bool, apply CHROME,
            "Blink", "The cursor blinks while the window has focus; typing shows it again.";
        blink_ms: u32 = 530, Kind::Int { min: 100, max: 2000, step: 10, unit: "ms" }, apply CHROME,
            "Blink interval", "Time the cursor stays on, and then off.";
        color: ColorRef = ColorRef::Cursor, Kind::Color, apply CHROME,
            "Color", "cursor: the color scheme's. Or any color: #rrggbb, fg, accent, ansi:4...";
        text_color: ColorRef = ColorRef::Bg, Kind::Color, apply CHROME,
            "Text color", "The letter under the block cursor. bg: the background color.";
        unfocused: Unfocused = Unfocused::Hollow, Kind::Choice(Unfocused::CHOICES), apply CHROME,
            "Without focus", "How the cursor looks while another window has the focus.";
    }

    /// [window]
    pub struct Window in window, section Window {
        cols: Auto<u16> = Auto::Preset, Kind::Int { min: 20, max: 500, step: 1, unit: "cols" }, apply RESTART,
            "Columns", "Width of a new window, in cells.";
        rows: Auto<u16> = Auto::Preset, Kind::Int { min: 5, max: 200, step: 1, unit: "rows" }, apply RESTART,
            "Rows", "Height of a new window, in cells.";
        margin: f64 = 12.0, Kind::Float { min: 0.0, max: 64.0, step: 1.0, unit: "px" }, apply GRID | CHROME,
            "Panel margin", "Space between the window's edge and the terminal panel.";
        padding_top: f64 = 10.0, Kind::Float { min: 0.0, max: 64.0, step: 1.0, unit: "px" }, apply GRID | CHROME,
            "Padding top", "Space inside the panel, above the text.";
        padding_right: f64 = 4.0, Kind::Float { min: 0.0, max: 64.0, step: 1.0, unit: "px" }, apply GRID | CHROME,
            "Padding right", "Space inside the panel, right of the text.";
        padding_bottom: f64 = 4.0, Kind::Float { min: 0.0, max: 64.0, step: 1.0, unit: "px" }, apply GRID | CHROME,
            "Padding bottom", "Space inside the panel, below the text.";
        padding_left: f64 = 12.0, Kind::Float { min: 0.0, max: 64.0, step: 1.0, unit: "px" }, apply GRID | CHROME,
            "Padding left", "Space inside the panel, left of the text (the prompt marks live there).";
        border: bool = true, Kind::Bool, apply CHROME,
            "Panel border", "The 1 px line around the terminal panel.";
        radius: f64 = 6.0, Kind::Float { min: 0.0, max: 24.0, step: 1.0, unit: "px" }, apply CHROME,
            "Panel corners", "Corner radius of the terminal panel.";
        scrollbar: Scrollbar = Scrollbar::Auto, Kind::Choice(Scrollbar::CHOICES), apply CHROME,
            "Scrollbar", "While scrolling: shown while you scroll and while the view is not at the bottom.";
        opacity: f64 = 1.0, Kind::Float { min: 0.2, max: 1.0, step: 0.05, unit: "" }, apply WINDOW | CHROME,
            "Background opacity", "Below 1 the background lets the desktop (or the backdrop) through; text stays opaque.";
        backdrop: Backdrop = Backdrop::Off, Kind::Choice(Backdrop::CHOICES), apply WINDOW | CHROME,
            "Backdrop", "Windows 11's blurred material behind a see-through background (set the opacity below 1). Mica only shows while the window is active.";
        unfocused_dim: f64 = 0.0, Kind::Float { min: 0.0, max: 0.6, step: 0.05, unit: "" }, apply CHROME,
            "Dim without focus", "Fades the terminal toward its background while another window has the focus. 0: off.";
    }

    /// [tabs]
    pub struct Tabs in tabs, section Tabs {
        icon: TabIcon = TabIcon::Terminal, Kind::Choice(TabIcon::CHOICES), apply CHROME,
            "Tab icon", "Terminal: the same icon on every tab. Shell logo: PowerShell, Git Bash, Linux (WSL) or the console (cmd).";
        title: TabTitle = TabTitle::Folder, Kind::Choice(TabTitle::CHOICES), apply CHROME,
            "Tab title", "Folder: the shell's folder, after it stays there 15 s. Title the shell sets: the window title programs send (OSC 0/2), the folder until they do.";
        close_button: CloseButton = CloseButton::Auto, Kind::Choice(CloseButton::CHOICES), apply CHROME,
            "Close button", "When tabs show their ×. Middle click and Ctrl Shift W always close.";
        max_width: f64 = 240.0, Kind::Float { min: 80.0, max: 480.0, step: 10.0, unit: "px" }, apply CHROME,
            "Maximum width", "Widest a tab gets before its title is cut with …";
        new_tab_label: bool = true, Kind::Bool, apply CHROME,
            "New tab label", "Off: the + button without its \"New tab\" text.";
        menu_button: bool = true, Kind::Bool, apply CHROME,
            "Menu button", "The ≡ button left of the tabs. Off: its actions keep their shortcuts (Ctrl Shift T, Ctrl Shift N).";
        badge_activity: bool = false, Kind::Bool, apply CHROME,
            "Activity dot", "A dot on background tabs that printed something since you last looked.";
        badge_exit: bool = false, Kind::Bool, apply CHROME,
            "Failed command dot", "A red dot on tabs whose last command failed (needs the shell's OSC 133 marks, as oh-my-posh sends).";
    }

    /// [titlebar]
    pub struct Titlebar in titlebar, section Tabs {
    }
}

/// Lo de `[font]` que cambia el atlas ademas de familia, tamaño, suavizado y modo (que ya estan en
/// `Style`). Parte de `Style::font_differs`.
#[derive(Clone, Debug, PartialEq)]
pub struct FontExtra {
    pub weight: u16,
    pub bold_weight: u16,
    pub italic: Italic,
    pub line_height: f32,
    pub cell_width: f32,
    /// Etiquetas OpenType de 4 letras, con `-` delante para apagarla.
    pub features: Vec<String>,
}

impl Default for FontExtra {
    fn default() -> Self {
        FontExtra::from(&Font::default())
    }
}

impl From<&Font> for FontExtra {
    fn from(f: &Font) -> Self {
        FontExtra {
            weight: f.weight.clamp(1, 999),
            bold_weight: f.bold_weight.clamp(1, 999),
            italic: f.italic,
            line_height: (f.line_height as f32).clamp(0.5, 3.0),
            cell_width: (f.cell_width as f32).clamp(0.5, 3.0),
            features: f.features.iter().filter(|t| feature_tag(t).is_some()).cloned().collect(),
        }
    }
}

#[cfg(test)]
impl FontExtra {
    /// Lo de siempre: sin nada de esto el atlas sale igual que en etherm-v0.3.0.
    pub fn is_default(&self) -> bool {
        *self == FontExtra::default()
    }
}

/// Una caracteristica OpenType escrita en la config (`zero`, `ss01`, `-calt`): su etiqueta de 4
/// bytes y si va prendida. `None` si no es una etiqueta valida.
pub fn feature_tag(s: &str) -> Option<([u8; 4], bool)> {
    let s = s.trim();
    let (name, on) = match s.strip_prefix('-') {
        Some(n) => (n, false),
        None => (s.strip_prefix('+').unwrap_or(s), true),
    };
    let b = name.as_bytes();
    if b.is_empty() || b.len() > 4 || !b.iter().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let mut t = [b' '; 4];
    t[..b.len()].copy_from_slice(b);
    Some((t, on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_tags() {
        assert_eq!(feature_tag("zero"), Some((*b"zero", true)));
        assert_eq!(feature_tag("-calt"), Some((*b"calt", false)));
        assert_eq!(feature_tag("ss01"), Some((*b"ss01", true)));
        assert_eq!(feature_tag("cv"), Some((*b"cv  ", true)));
        assert_eq!(feature_tag("toolong"), None);
        assert_eq!(feature_tag("ss-1"), None);
        let mut f = Font::default();
        f.features = vec!["zero".into(), "bad tag".into()];
        assert_eq!(FontExtra::from(&f).features, ["zero"]);
        assert!(FontExtra::default().is_default());
    }
}
