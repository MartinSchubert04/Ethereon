//! Los atajos de Etherm: que hace cada combinacion de teclas (`Action`) y el mapa por defecto, el
//! de siempre. La ventana (main.rs, `on_key`) busca la tecla aca antes de mandarla a la shell.
//!
//! Dos clases: las de las pestañas (`Action::anywhere`) valen aunque la shell de la pestaña haya
//! terminado o la busqueda este abierta; el resto solo en la terminal. Lo que no esta en el mapa
//! va a la shell (input.rs), incluido Shift+Enter (Alt+Enter para PSReadLine).
//!
//! Los del usuario (`[keys]` en etherm.toml) van antes que los de siempre (gana el primero que
//! coincide): `"ctrl+shift+t" = "new_tab"`, `"ctrl+alt+u" = "new_tab:ubuntu"` (un perfil),
//! `"shift+enter" = { send = "\u001b\r" }` (texto a la shell) y `"ctrl+v" = "none"` (esa tecla
//! vuelve a la shell). Las combinaciones del usuario son exactas (Ctrl+V no es Ctrl+Shift+V).

use alacritty_terminal::grid::Scroll;

use crate::config::Config;
use crate::input::{self, Mods};
use crate::App;

/// Lo que puede hacer un atajo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    /// Ctrl 1..8 (0 = la primera).
    GoToTab(u8),
    LastTab,
    /// Copiar lo seleccionado.
    Copy,
    /// Ctrl+C: copia si hay algo seleccionado; si no, va a la shell (cortar el comando).
    CopyOrPass,
    Paste,
    Find,
    NewWindow,
    ToggleHighlight,
    ToggleHud,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Prompt anterior / siguiente (marcas OSC 133, ver marks.rs); sin marcas va a la shell.
    PrevPrompt,
    NextPrompt,
    ScrollLineUp,
    ScrollLineDown,
    ScrollPageUp,
    ScrollPageDown,
    ScrollTop,
    ScrollBottom,
    /// Manda este texto a la shell (como `sendInput` de Windows Terminal).
    Send(String),
    /// El cajon de settings (Ctrl+,).
    Settings,
    /// Settings sobre la pestaña de ahora (Ctrl+Shift+S): en "This tab", sin muestra ni vista previa
    /// del cover; cada cambio se ve en la terminal de verdad.
    SettingsLive,
    /// La paleta de comandos (Ctrl+Shift+P).
    Palette,
    /// Pestaña nueva con ese perfil (`new_tab:ubuntu`).
    NewTabProfile(String),
    /// `"none"` en `[keys]`: la tecla vuelve a la shell aunque tenga un atajo por defecto.
    Unbound,
    /// Modo pistas (hints.rs, paquete C): etiquetas para copiar URLs, rutas, IPs sin el mouse.
    Hints,
}

impl Action {
    /// Vale aunque la shell haya terminado o la busqueda este abierta (las de las pestañas y las
    /// de las pantallas de Etherm).
    pub fn anywhere(&self) -> bool {
        matches!(self, Action::NewTab | Action::CloseTab | Action::NextTab | Action::PrevTab | Action::GoToTab(_) | Action::LastTab | Action::Settings | Action::SettingsLive | Action::Palette | Action::NewTabProfile(_))
    }

    /// El nombre en `[keys]` (`"ctrl+shift+t" = "new_tab"`).
    pub fn id(&self) -> String {
        match self {
            Action::GoToTab(n) => format!("go_to_tab_{}", n + 1),
            Action::Send(s) => format!("send:{s}"),
            Action::NewTabProfile(p) => format!("new_tab:{p}"),
            Action::Unbound => "none".into(),
            a => ACTIONS.iter().find(|(_, b)| b == a).map(|(n, _)| n.to_string()).unwrap_or_default(),
        }
    }

    pub fn parse(id: &str) -> Option<Action> {
        if let Some(n) = id.strip_prefix("go_to_tab_").and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=8).contains(n)) {
            return Some(Action::GoToTab(n - 1));
        }
        if let Some(p) = id.strip_prefix("new_tab:").filter(|p| !p.is_empty()) {
            return Some(Action::NewTabProfile(p.to_string()));
        }
        if let Some(t) = id.strip_prefix("send:") {
            return Some(Action::Send(t.to_string()));
        }
        if id == "none" {
            return Some(Action::Unbound);
        }
        ACTIONS.iter().find(|(n, _)| *n == id).map(|(_, a)| a.clone())
    }

    /// Lo que dice la interfaz (settings, paleta de comandos).
    pub fn label(&self) -> String {
        match self {
            Action::GoToTab(n) => format!("Go to tab {}", n + 1),
            Action::Send(s) => format!("Type {}", escape(s)),
            Action::NewTabProfile(p) => format!("New tab: {p}"),
            Action::Unbound => "Nothing (to the shell)".into(),
            a => LABELS.iter().find(|(b, _)| b == a).map(|(_, l)| l.to_string()).unwrap_or_else(|| a.id()),
        }
    }
}

/// Texto con los caracteres de control a la vista (`\e`, `\r`, `\n`, `\t`, `\xNN`), para
/// mostrar y editar lo que manda un atajo `send`.
pub fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\x1b' => out.push_str("\\e"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Al reves de `escape`.
pub fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('e') => out.push('\x1b'),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('x') => {
                let h: String = [it.next(), it.next()].into_iter().flatten().collect();
                if let Ok(v) = u8::from_str_radix(&h, 16) {
                    out.push(v as char);
                }
            }
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// Las acciones con nombre, en el orden de la pagina Keys de settings.
const LABELS: [(Action, &str); 27] = [
    (Action::Settings, "Settings"),
    (Action::SettingsLive, "Settings on this tab, live"),
    (Action::Palette, "Command palette"),
    (Action::NewTab, "New tab"),
    (Action::CloseTab, "Close tab"),
    (Action::NextTab, "Next tab"),
    (Action::PrevTab, "Previous tab"),
    (Action::LastTab, "Last tab"),
    (Action::NewWindow, "New window"),
    (Action::Copy, "Copy"),
    (Action::CopyOrPass, "Copy, or interrupt with no selection"),
    (Action::Paste, "Paste"),
    (Action::Find, "Find"),
    (Action::Hints, "Hints: copy a URL, path or IP from the screen"),
    (Action::ToggleHighlight, "Output highlighting on or off"),
    (Action::ToggleHud, "Performance panel"),
    (Action::ZoomIn, "Zoom in"),
    (Action::ZoomOut, "Zoom out"),
    (Action::ZoomReset, "Reset zoom"),
    (Action::PrevPrompt, "Previous prompt"),
    (Action::NextPrompt, "Next prompt"),
    (Action::ScrollLineUp, "Scroll up a line"),
    (Action::ScrollLineDown, "Scroll down a line"),
    (Action::ScrollPageUp, "Scroll up a page"),
    (Action::ScrollPageDown, "Scroll down a page"),
    (Action::ScrollTop, "Scroll to the top"),
    (Action::ScrollBottom, "Scroll to the bottom"),
];

/// Las acciones que se pueden asignar, en orden (las de ir a una pestaña aparte).
pub fn actions() -> impl Iterator<Item = Action> {
    LABELS.iter().map(|(a, _)| a.clone()).chain((0..8).map(Action::GoToTab))
}

/// Las acciones sin parametro y su nombre.
const ACTIONS: [(&str, Action); 27] = [
    ("settings", Action::Settings),
    ("settings_live", Action::SettingsLive),
    ("palette", Action::Palette),
    ("new_tab", Action::NewTab),
    ("close_tab", Action::CloseTab),
    ("next_tab", Action::NextTab),
    ("prev_tab", Action::PrevTab),
    ("last_tab", Action::LastTab),
    ("copy", Action::Copy),
    ("copy_or_pass", Action::CopyOrPass),
    ("paste", Action::Paste),
    ("find", Action::Find),
    ("new_window", Action::NewWindow),
    ("toggle_highlight", Action::ToggleHighlight),
    ("toggle_hud", Action::ToggleHud),
    ("zoom_in", Action::ZoomIn),
    ("zoom_out", Action::ZoomOut),
    ("zoom_reset", Action::ZoomReset),
    ("prev_prompt", Action::PrevPrompt),
    ("next_prompt", Action::NextPrompt),
    ("scroll_line_up", Action::ScrollLineUp),
    ("scroll_line_down", Action::ScrollLineDown),
    ("scroll_page_up", Action::ScrollPageUp),
    ("scroll_page_down", Action::ScrollPageDown),
    ("scroll_top", Action::ScrollTop),
    ("scroll_bottom", Action::ScrollBottom),
    ("hints", Action::Hints),
];

/// Una combinacion. `None` en Shift o Alt: da lo mismo (como las de siempre: Ctrl+V pega con o sin
/// Shift, Ctrl+Alt+V tambien).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub vk: u16,
    pub ctrl: bool,
    pub shift: Option<bool>,
    pub alt: Option<bool>,
}

/// Nombres de teclas en `[keys]` (y en la interfaz) que no son una letra, un numero o F1-F24.
const KEY_NAMES: [(u16, &str, &str); 36] = [
    (0x08, "backspace", "Backspace"),
    (0x09, "tab", "Tab"),
    (0x0D, "enter", "Enter"),
    (0x1B, "esc", "Esc"),
    (0x20, "space", "Space"),
    (0x21, "pageup", "PgUp"),
    (0x22, "pagedown", "PgDn"),
    (0x23, "end", "End"),
    (0x24, "home", "Home"),
    (0x25, "left", "Left"),
    (0x26, "up", "Up"),
    (0x27, "right", "Right"),
    (0x28, "down", "Down"),
    (0x2D, "insert", "Ins"),
    (0x2E, "delete", "Del"),
    (0xBB, "plus", "+"),
    (0xBD, "minus", "-"),
    (0xBC, "comma", ","),
    (0xBE, "period", "."),
    (0xBF, "slash", "/"),
    (0xC0, "backtick", "`"),
    (0xBA, "semicolon", ";"),
    (0xDE, "quote", "'"),
    (0xDB, "bracketleft", "["),
    (0xDC, "backslash", "\\"),
    (0xDD, "bracketright", "]"),
    (0x6B, "numpad_add", "Num +"),
    (0x6D, "numpad_sub", "Num -"),
    (0x6A, "numpad_mul", "Num *"),
    (0x6F, "numpad_div", "Num /"),
    (0x13, "pause", "Pause"),
    (0x91, "scrolllock", "ScrLk"),
    (0x2C, "printscreen", "PrtSc"),
    (0x5D, "menu", "Menu"),
    (0x60, "numpad0", "Num 0"),
    (0x6E, "numpad_dot", "Num ."),
];

/// Nombre de una tecla virtual: `id` para `[keys]`, o la etiqueta de la interfaz.
pub fn key_name(vk: u16, id: bool) -> Option<String> {
    match vk {
        0x41..=0x5A | 0x30..=0x39 => {
            let c = vk as u8 as char;
            Some(if id { c.to_ascii_lowercase().to_string() } else { c.to_string() })
        }
        0x70..=0x87 => Some(format!("{}{}", if id { "f" } else { "F" }, vk - 0x6F)),
        0x61..=0x69 => Some(if id { format!("numpad{}", vk - 0x60) } else { format!("Num {}", vk - 0x60) }),
        _ => KEY_NAMES.iter().find(|k| k.0 == vk).map(|k| if id { k.1 } else { k.2 }.to_string()),
    }
}

pub(crate) fn key_from(name: &str) -> Option<u16> {
    let b = name.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as u16);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x6F + n);
    }
    if let Some(n) = name.strip_prefix("numpad").and_then(|n| n.parse::<u16>().ok()).filter(|n| *n <= 9) {
        return Some(0x60 + n);
    }
    let alias = match name {
        "return" => "enter",
        "escape" => "esc",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        "del" => "delete",
        "ins" => "insert",
        "equal" | "=" => "plus",
        "-" => "minus",
        "," => "comma",
        "." => "period",
        "`" | "grave" => "backtick",
        n => n,
    };
    KEY_NAMES.iter().find(|k| k.1 == alias).map(|k| k.0)
}

impl Chord {
    pub fn matches(&self, vk: u16, m: Mods) -> bool {
        self.vk == vk && self.ctrl == m.ctrl && self.shift.is_none_or(|s| s == m.shift) && self.alt.is_none_or(|a| a == m.alt)
    }

    /// Exacta, la de una tecla apretada.
    pub fn exact(vk: u16, m: Mods) -> Chord {
        Chord { vk, ctrl: m.ctrl, shift: Some(m.shift), alt: Some(m.alt) }
    }

    /// `"ctrl+shift+t"` (exacta: sin Shift es sin Shift).
    pub fn parse(s: &str) -> Result<Chord, String> {
        let s = s.trim().to_ascii_lowercase();
        let (mut ctrl, mut shift, mut alt, mut vk) = (false, false, false, None);
        // "ctrl++" es Ctrl con la tecla +.
        let parts: Vec<&str> = if s.ends_with("++") { s[..s.len() - 2].split('+').chain(["plus"]).collect() } else { s.split('+').collect() };
        for p in parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
            match p {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" => alt = true,
                k => {
                    if vk.is_some() {
                        return Err(format!("\"{s}\": more than one key"));
                    }
                    vk = Some(key_from(k).ok_or_else(|| format!("\"{s}\": unknown key \"{k}\""))?);
                }
            }
        }
        let vk = vk.ok_or_else(|| format!("\"{s}\": no key"))?;
        Ok(Chord { vk, ctrl, shift: Some(shift), alt: Some(alt) })
    }

    fn mods_text(&self, id: bool) -> String {
        let mut out = String::new();
        let (c, a, s) = if id { ("ctrl+", "alt+", "shift+") } else { ("Ctrl+", "Alt+", "Shift+") };
        if self.ctrl {
            out += c;
        }
        if self.alt == Some(true) {
            out += a;
        }
        if self.shift == Some(true) {
            out += s;
        }
        out
    }

    /// La clave en `[keys]`: `ctrl+shift+t`.
    pub fn id(&self) -> String {
        self.mods_text(true) + &key_name(self.vk, true).unwrap_or_else(|| format!("vk{}", self.vk))
    }

    /// Para mostrar: `Ctrl+Shift+T`.
    pub fn label(&self) -> String {
        self.mods_text(false) + &key_name(self.vk, false).unwrap_or_else(|| format!("Key {}", self.vk))
    }

    /// Se pisan: hay una tecla que activa las dos.
    pub fn overlaps(&self, o: &Chord) -> bool {
        let opt = |a: Option<bool>, b: Option<bool>| a.is_none() || b.is_none() || a == b;
        self.vk == o.vk && self.ctrl == o.ctrl && opt(self.shift, o.shift) && opt(self.alt, o.alt)
    }
}

/// Lo que puede haber en una entrada de `[keys]`.
pub fn binding_action(v: &crate::config::Value) -> Result<Action, String> {
    use crate::config::Value;
    match v {
        Value::Str(s) => Action::parse(s).ok_or_else(|| format!("unknown action \"{s}\"")),
        Value::Table(_) => match v.get("send").and_then(|s| s.as_str()) {
            Some(t) => Ok(Action::Send(t.to_string())),
            None => Err("expected an action name, \"none\" or { send = \"text\" }".into()),
        },
        _ => Err("expected an action name, \"none\" or { send = \"text\" }".into()),
    }
}

/// Como se escribe la accion en `[keys]`.
pub fn binding_value(a: &Action) -> crate::config::Value {
    use crate::config::Value;
    match a {
        Action::Send(t) => Value::Table(vec![("send".into(), Value::Str(t.clone()))]),
        a => Value::Str(a.id()),
    }
}

/// Teclas que Etherm le manda a PSReadLine por su cuenta (ver main.rs y el bloque del perfil):
/// asignarlas a otra cosa rompe eso.
pub const RESERVED: [(u16, &str); 2] = [(0x7B, "redraws the prompt (Etherm sends it to PowerShell)"), (0x7A, "re-applies Etherm's PSReadLine settings")];

#[derive(Clone, Debug)]
pub struct Binding {
    pub chord: Chord,
    pub action: Action,
    /// Viene de `[keys]` (si no, es de las de siempre).
    pub user: bool,
}

#[derive(Clone, Debug)]
pub struct Keymap {
    /// En orden: gana la primera que coincide.
    pub bindings: Vec<Binding>,
    /// Entradas de `[keys]` que no se entienden (las muestra la pagina Keys de settings).
    pub problems: Vec<String>,
}

/// Los atajos de siempre (README, "Keys").
fn defaults() -> Vec<Binding> {
    let b = |vk: u16, ctrl: bool, shift: Option<bool>, alt: Option<bool>, action: Action| Binding { chord: Chord { vk, ctrl, shift, alt }, action, user: false };
    let tab = |vk: u16, shift: bool, action: Action| b(vk, true, Some(shift), Some(false), action);
    let ctrl = |vk: u16, shift: Option<bool>, action: Action| b(vk, true, shift, None, action);
    let mut v = vec![
        // Pestañas: Ctrl sin Alt.
        tab(0x54, true, Action::NewTab),             // Ctrl Shift T
        tab(0x57, true, Action::CloseTab),           // Ctrl Shift W
        tab(input::VK_TAB, false, Action::NextTab),  // Ctrl Tab
        tab(input::VK_TAB, true, Action::PrevTab),   // Ctrl Shift Tab
    ];
    for n in 0..8u8 {
        v.push(tab(0x31 + n as u16, false, Action::GoToTab(n))); // Ctrl 1..8
    }
    v.push(tab(0x39, false, Action::LastTab)); // Ctrl 9: la ultima
    v.extend([
        ctrl(0x43, Some(true), Action::Copy),      // Ctrl Shift C
        ctrl(0x43, Some(false), Action::CopyOrPass), // Ctrl C
        ctrl(0x56, None, Action::Paste),           // Ctrl V, Ctrl Shift V
        ctrl(0x46, Some(true), Action::Find),      // Ctrl Shift F
        ctrl(0x4E, Some(true), Action::NewWindow), // Ctrl Shift N
        ctrl(0x48, Some(true), Action::ToggleHighlight), // Ctrl Shift H
        ctrl(input::VK_F12, Some(true), Action::ToggleHud), // Ctrl Shift F12
        // Zoom: Ctrl + / Ctrl - / Ctrl 0 (los del teclado numerico tambien).
        ctrl(0xBB, None, Action::ZoomIn),
        ctrl(0x6B, None, Action::ZoomIn),
        ctrl(0xBD, None, Action::ZoomOut),
        ctrl(0x6D, None, Action::ZoomOut),
        ctrl(0x30, Some(false), Action::ZoomReset),
        ctrl(0x60, Some(false), Action::ZoomReset),
        ctrl(input::VK_UP, Some(false), Action::PrevPrompt),
        ctrl(input::VK_DOWN, Some(false), Action::NextPrompt),
        ctrl(input::VK_UP, Some(true), Action::ScrollLineUp),
        ctrl(input::VK_DOWN, Some(true), Action::ScrollLineDown),
        ctrl(input::VK_HOME, Some(true), Action::ScrollTop),
        ctrl(input::VK_END, Some(true), Action::ScrollBottom),
        // Shift PgUp / PgDn, sin Ctrl.
        b(input::VK_PRIOR, false, Some(true), None, Action::ScrollPageUp),
        b(input::VK_NEXT, false, Some(true), None, Action::ScrollPageDown),
        // Las pantallas de Etherm: Ctrl+, y Ctrl+Shift+P (como VS Code y Windows Terminal).
        tab(0xBC, false, Action::Settings),
        tab(0x50, true, Action::Palette),
        // Ctrl Shift S: settings sobre esta pestaña. Sin el protocolo de kitty ni win32-input, la
        // shell recibe lo mismo que con Ctrl S (0x13), que sigue yendo a la shell.
        tab(0x53, true, Action::SettingsLive),
        // Paquete C: Ctrl Shift Space, modo pistas (como Quick Select de WezTerm).
        ctrl(input::VK_SPACE, Some(true), Action::Hints),
    ]);
    v
}

impl Keymap {
    /// El mapa de `cfg`: los de `[keys]` primero (ganan) y despues los de siempre.
    pub fn new(cfg: &Config) -> Keymap {
        let mut bindings = Vec::new();
        let mut problems = Vec::new();
        for (k, v) in cfg.keys.keys.entries() {
            match (Chord::parse(k), binding_action(v)) {
                (Ok(chord), Ok(action)) => bindings.push(Binding { chord, action, user: true }),
                (Err(e), _) | (_, Err(e)) => problems.push(format!("[keys] {k}: {e}")),
            }
        }
        bindings.extend(defaults());
        Keymap { bindings, problems }
    }

    /// La accion de la tecla. `anywhere`: solo las que valen en cualquier estado. Una tecla
    /// sacada con `"none"` no tiene accion (va a la shell).
    pub fn find(&self, vk: u16, m: Mods, anywhere: bool) -> Option<&Action> {
        let b = self.bindings.iter().find(|b| b.chord.matches(vk, m))?;
        (b.action != Action::Unbound && (!anywhere || b.action.anywhere())).then_some(&b.action)
    }

    /// Las combinaciones que hacen `a` de verdad (las tapadas por otra que gana, no).
    pub fn chords_of(&self, a: &Action) -> Vec<Chord> {
        let mut out = Vec::new();
        for (i, b) in self.bindings.iter().enumerate() {
            if b.action != *a {
                continue;
            }
            // Tapada por completo si una anterior exacta (o mas amplia) coincide con lo mismo.
            let shadowed = self.bindings[..i].iter().any(|o| o.chord.vk == b.chord.vk && o.chord.ctrl == b.chord.ctrl && (o.chord.shift.is_none() || o.chord.shift == b.chord.shift) && (o.chord.alt.is_none() || o.chord.alt == b.chord.alt));
            if !shadowed {
                out.push(b.chord);
            }
        }
        out
    }

    /// Que mas hace esta combinacion (para avisar al grabar una): otras acciones, el atajo global y
    /// las teclas reservadas.
    pub fn conflicts(&self, c: &Chord, for_action: &Action, hotkey: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for b in &self.bindings {
            if b.action != *for_action && b.action != Action::Unbound && b.chord.overlaps(c) {
                let l = b.action.label();
                if !out.contains(&l) && self.chords_of(&b.action).iter().any(|x| x.overlaps(c)) {
                    out.push(l);
                }
            }
        }
        if let Ok(Some(h)) = crate::hotkey::parse(hotkey) {
            use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
            let same = h.vk == c.vk as u32 && h.mods & MOD_WIN.0 == 0 && (h.mods & MOD_CONTROL.0 != 0) == c.ctrl && (h.mods & MOD_ALT.0 != 0) == (c.alt == Some(true)) && (h.mods & MOD_SHIFT.0 != 0) == (c.shift == Some(true));
            if same {
                out.push("the global hotkey".into());
            }
        }
        if c.ctrl && c.alt == Some(true) && c.shift == Some(true) {
            if let Some((_, why)) = RESERVED.iter().find(|r| r.0 == c.vk) {
                out.push(format!("reserved: {why}"));
            }
        }
        out
    }
}

impl App {
    /// Hace la accion. `false`: no aplica ahora (Ctrl+C sin seleccion, Ctrl+Arriba sin marcas) y
    /// la tecla sigue hacia la shell.
    pub(crate) fn run_action(&mut self, a: &Action) -> bool {
        match a {
            Action::NewTab => self.new_tab(None),
            Action::CloseTab => self.close_tab(self.active),
            Action::NextTab => self.cycle(false),
            Action::PrevTab => self.cycle(true),
            Action::GoToTab(n) => self.activate(*n as usize),
            Action::LastTab => self.activate(self.tabs.len() - 1),
            Action::Copy => {
                self.copy();
            }
            Action::CopyOrPass => return self.has_selection() && self.copy(),
            Action::Paste => self.paste(),
            Action::Find => self.search_open(),
            Action::NewWindow => self.new_window(),
            Action::ToggleHighlight => {
                let t = &mut self.tabs[self.active];
                crate::highlight::toggle(&mut t.v.highlighter, &t.shell.name, &crate::config::effective(&self.cfg, &t.shell.profile));
                self.render();
            }
            Action::Hints => self.hints_open(),
            Action::ToggleHud => {
                self.toggle_hud();
                self.render();
            }
            Action::ZoomIn => {
                self.zoom += 1;
                self.set_font();
            }
            Action::ZoomOut => {
                self.zoom -= 1;
                self.set_font();
            }
            Action::ZoomReset => {
                self.zoom = 0;
                self.set_font();
            }
            Action::PrevPrompt => return self.jump_prompt(true),
            Action::NextPrompt => return self.jump_prompt(false),
            Action::ScrollLineUp => return self.scroll(Scroll::Delta(1)),
            Action::ScrollLineDown => return self.scroll(Scroll::Delta(-1)),
            Action::ScrollTop => return self.scroll(Scroll::Top),
            Action::ScrollBottom => return self.scroll(Scroll::Bottom),
            Action::ScrollPageUp | Action::ScrollPageDown => {
                let page = self.rows as i32 - 1;
                return self.scroll(Scroll::Delta(if *a == Action::ScrollPageUp { page } else { -page }));
            }
            Action::Send(text) => {
                let b = text.clone().into_bytes();
                self.write(&b);
            }
            Action::Settings => self.settings_toggle(None),
            Action::SettingsLive => self.settings_live_toggle(),
            Action::Palette => self.palette_open(),
            Action::NewTabProfile(p) => self.new_tab_profile(p),
            Action::Unbound => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(ctrl: bool, shift: bool, alt: bool) -> Mods {
        Mods { ctrl, shift, alt }
    }

    /// Las de siempre (main.rs de etherm-v0.3.0).
    #[test]
    fn default_map() {
        let k = Keymap::new(&Config::default());
        let f = |vk, mods, any| k.find(vk, mods, any).cloned();
        assert_eq!(f(0x54, m(true, true, false), true), Some(Action::NewTab));
        assert_eq!(f(0x54, m(true, true, true), true), None); // Ctrl Alt Shift T: no
        assert_eq!(f(0x31, m(true, false, false), true), Some(Action::GoToTab(0)));
        assert_eq!(f(0x39, m(true, false, false), true), Some(Action::LastTab));
        assert_eq!(f(0x43, m(true, false, false), true), None); // solo las de pestañas
        assert_eq!(f(0x43, m(true, false, false), false), Some(Action::CopyOrPass));
        assert_eq!(f(0x56, m(true, true, true), false), Some(Action::Paste)); // Alt da igual
        assert_eq!(f(0x6B, m(true, true, false), false), Some(Action::ZoomIn));
        assert_eq!(f(0x30, m(true, true, false), false), None);
        assert_eq!(f(input::VK_PRIOR, m(false, true, true), false), Some(Action::ScrollPageUp));
        assert_eq!(f(input::VK_PRIOR, m(true, true, false), false), None);
        assert_eq!(f(input::VK_RETURN, m(false, true, false), false), None); // Shift Enter: a la shell
        for (n, a) in ACTIONS.iter() {
            assert_eq!(Action::parse(n).as_ref(), Some(a));
            assert_eq!(a.id(), *n);
        }
        assert_eq!(Action::parse("go_to_tab_3"), Some(Action::GoToTab(2)));
        assert_eq!(f(0xBC, m(true, false, false), true), Some(Action::Settings));
        assert_eq!(f(0x50, m(true, true, false), true), Some(Action::Palette));
        assert_eq!(f(0x53, m(true, true, false), true), Some(Action::SettingsLive));
        assert_eq!(f(0x53, m(true, false, false), false), None); // Ctrl S: a la shell
        assert_eq!(f(0x53, m(true, true, true), true), None);
        assert_eq!(f(input::VK_SPACE, m(true, true, false), false), Some(Action::Hints));
        assert_eq!(f(input::VK_SPACE, m(true, false, false), false), None); // Ctrl Space: a la shell
        // Ninguna de las de siempre tapa a otra (misma tecla y Ctrl, Shift y Alt compatibles).
        let d = defaults();
        let meet = |a: Option<bool>, b: Option<bool>| a.is_none() || b.is_none() || a == b;
        for (i, x) in d.iter().enumerate() {
            for y in &d[i + 1..] {
                let (p, q) = (x.chord, y.chord);
                assert!(!(p.vk == q.vk && p.ctrl == q.ctrl && meet(p.shift, q.shift) && meet(p.alt, q.alt)), "{:?} y {:?}", x.action, y.action);
            }
        }
        for a in actions() {
            assert_eq!(Action::parse(&a.id()), Some(a.clone()));
            assert!(!a.label().is_empty());
        }
    }

    #[test]
    fn chords_parse_and_print() {
        for s in ["ctrl+shift+t", "ctrl+comma", "alt+f4", "shift+enter", "ctrl+alt+shift+f11", "ctrl+plus", "ctrl+numpad1", "f13"] {
            assert_eq!(Chord::parse(s).unwrap().id(), s);
        }
        assert_eq!(Chord::parse("Ctrl++").unwrap().id(), "ctrl+plus");
        assert_eq!(Chord::parse("ctrl+shift+t").unwrap().label(), "Ctrl+Shift+T");
        assert!(Chord::parse("ctrl+shift").is_err());
        assert!(Chord::parse("ctrl+a+b").is_err());
        assert!(Chord::parse("ctrl+nope").is_err());
    }

    /// `[keys]`: las del usuario ganan, son exactas, `none` devuelve la tecla a la shell y `send`
    /// manda texto.
    #[test]
    fn user_keys() {
        let (cfg, issues) = crate::config::file::parse("[keys]\n\"ctrl+t\" = \"new_tab\"\n\"ctrl+v\" = \"none\"\n\"ctrl+alt+u\" = \"new_tab:ubuntu\"\n\"shift+enter\" = { send = \"\\u001b\\r\" }\n\"ctrl+q\" = \"nada\"\n");
        assert!(issues.is_empty(), "{issues:?}");
        let k = Keymap::new(&cfg);
        let f = |vk, mods, any| k.find(vk, mods, any).cloned();
        assert_eq!(f(0x54, m(true, false, false), true), Some(Action::NewTab));
        assert_eq!(f(0x54, m(true, true, false), true), Some(Action::NewTab)); // la de siempre sigue
        assert_eq!(f(0x56, m(true, false, false), false), None);
        assert_eq!(f(0x56, m(true, true, false), false), Some(Action::Paste)); // Ctrl+Shift+V sigue
        assert_eq!(f(0x55, m(true, false, true), true), Some(Action::NewTabProfile("ubuntu".into())));
        assert_eq!(f(input::VK_RETURN, m(false, true, false), false), Some(Action::Send("\x1b\r".into())));
        assert_eq!(k.problems.len(), 1);
        assert_eq!(k.chords_of(&Action::NewTab).len(), 2);
        // Ctrl+V sin Shift quedo tapada; Ctrl+Shift+V (la misma de siempre, con Shift libre) no.
        assert_eq!(k.chords_of(&Action::Paste).len(), 1);
        let c = Chord::parse("ctrl+shift+w").unwrap();
        assert_eq!(k.conflicts(&c, &Action::NewTab, "Ctrl+Alt+T"), vec!["Close tab".to_string()]);
        assert_eq!(k.conflicts(&Chord::parse("ctrl+alt+t").unwrap(), &Action::NewTab, "Ctrl+Alt+T"), vec!["the global hotkey".to_string()]);
        assert!(k.conflicts(&Chord::parse("ctrl+alt+shift+f12").unwrap(), &Action::NewTab, "off").iter().any(|c| c.starts_with("reserved")));
        assert_eq!(unescape(&escape("\x1b\r\\x")), "\x1b\r\\x");
        assert_eq!(escape("\x1b\r"), "\\e\\r");
    }
}
