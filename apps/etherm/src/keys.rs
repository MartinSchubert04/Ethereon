//! Los atajos de Etherm: que hace cada combinacion de teclas (`Action`) y el mapa por defecto, el
//! de siempre. La ventana (main.rs, `on_key`) busca la tecla aca antes de mandarla a la shell.
//!
//! Dos clases: las de las pestañas (`Action::anywhere`) valen aunque la shell de la pestaña haya
//! terminado o la busqueda este abierta; el resto solo en la terminal. Lo que no esta en el mapa
//! va a la shell (input.rs), incluido Shift+Enter (Alt+Enter para PSReadLine).
//!
//! Los atajos del usuario (`[keys]` en etherm.toml) los agrega el paquete A2 en `Keymap::new`.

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
    #[allow(dead_code)]
    Send(String),
    /// Modo pistas (hints.rs, paquete C): etiquetas para copiar URLs, rutas, IPs sin el mouse.
    Hints,
}

#[allow(dead_code)]
impl Action {
    /// Vale aunque la shell haya terminado o la busqueda este abierta (las de las pestañas).
    pub fn anywhere(&self) -> bool {
        matches!(self, Action::NewTab | Action::CloseTab | Action::NextTab | Action::PrevTab | Action::GoToTab(_) | Action::LastTab)
    }

    /// El nombre en `[keys]` (`"ctrl+shift+t" = "new_tab"`).
    pub fn id(&self) -> String {
        match self {
            Action::GoToTab(n) => format!("go_to_tab_{}", n + 1),
            Action::Send(s) => format!("send:{s}"),
            a => ACTIONS.iter().find(|(_, b)| b == a).map(|(n, _)| n.to_string()).unwrap_or_default(),
        }
    }

    pub fn parse(id: &str) -> Option<Action> {
        if let Some(n) = id.strip_prefix("go_to_tab_").and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=8).contains(n)) {
            return Some(Action::GoToTab(n - 1));
        }
        ACTIONS.iter().find(|(n, _)| *n == id).map(|(_, a)| a.clone())
    }
}

/// Las acciones sin parametro y su nombre.
const ACTIONS: [(&str, Action); 24] = [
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

impl Chord {
    pub fn matches(&self, vk: u16, m: Mods) -> bool {
        self.vk == vk && self.ctrl == m.ctrl && self.shift.is_none_or(|s| s == m.shift) && self.alt.is_none_or(|a| a == m.alt)
    }
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub chord: Chord,
    pub action: Action,
}

#[derive(Clone, Debug)]
pub struct Keymap {
    /// En orden: gana la primera que coincide.
    pub bindings: Vec<Binding>,
}

/// Los atajos de siempre (README, "Keys").
fn defaults() -> Vec<Binding> {
    let b = |vk: u16, ctrl: bool, shift: Option<bool>, alt: Option<bool>, action: Action| Binding { chord: Chord { vk, ctrl, shift, alt }, action };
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
        // Paquete C: Ctrl Shift Space, modo pistas (como Quick Select de WezTerm).
        ctrl(input::VK_SPACE, Some(true), Action::Hints),
    ]);
    v
}

impl Keymap {
    /// El mapa de `cfg`: el de siempre (y, cuando A2 lo agregue, encima los de `[keys]`).
    pub fn new(_cfg: &Config) -> Keymap {
        Keymap { bindings: defaults() }
    }

    /// La accion de la tecla. `anywhere`: solo las que valen en cualquier estado.
    pub fn find(&self, vk: u16, m: Mods, anywhere: bool) -> Option<&Action> {
        self.bindings.iter().filter(|b| !anywhere || b.action.anywhere()).find(|b| b.chord.matches(vk, m)).map(|b| &b.action)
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
                crate::highlight::toggle(&mut t.v.highlighter, &t.shell.name, &self.cfg);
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
    }
}
