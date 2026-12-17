//! Lo de la aplicacion y sus ventanas que no es apariencia: `[keys]`, `[hotkey]`, `[startup]`,
//! `[profiles]` y `[profile.<nombre>]` (la tabla `[window]`, tamaño y panel, esta en appearance.rs).
//!
//! - `[keys]`: solo los atajos que cambian (`"ctrl+shift+t" = "new_tab"`, `{ send = "..." }`,
//!   `"none"` lo saca); los interpreta keys.rs.
//! - `[hotkey]`: el atajo global del repuesto (hotkey.rs; el archivo viejo `hotkey` se sigue leyendo
//!   si `combo` no esta), si abre una ventana nueva o despliega una desde arriba, y el arranque con
//!   Windows (la interfaz escribe la clave Run del registro, no solo esta opcion).
//! - `[profile.<id>]`: perfiles (pty.rs): linea de comandos, carpeta, variables y cualquier tabla
//!   de opciones que pisa la config para esas pestañas (`[profile.lab.appearance] scheme = "..."`).

use crate::config::schema::{choice, settings, Value};

choice! {
    /// Que hace el atajo global.
    pub enum HotkeyMode {
        NewWindow = "new-window" "New window",
        Toggle = "toggle" "Dropdown",
    }
}

choice! {
    pub enum Splash {
        Auto = "auto" "Auto",
        Off = "off" "Off",
    }
}

choice! {
    /// Con que dibuja la ventana nueva (ver `render::Kind`).
    pub enum Gpu {
        Auto = "auto" "Automatic",
        Gpu = "gpu" "Graphics card",
        Warp = "warp" "Software (WARP)",
    }
}

settings! {
    /// [keys]: atajos, solo los que cambian (ver keys.rs).
    pub struct Keys in keys as "", section Keys {
        keys: Value = Value::Table(Vec::new()), Kind::Map, apply KEYS,
            "Shortcuts", "Only the shortcuts that differ from the defaults, as \"ctrl+shift+t\" = \"new_tab\". { send = \"text\" } types text into the shell; \"none\" removes a default.";
    }

    /// [hotkey]
    pub struct Hotkey in hotkey, section StartupHotkey {
        combo: String = crate::hotkey::DEFAULT.to_string(), Kind::Combo, apply HOTKEY,
            "Global hotkey", "Shows Etherm from anywhere while it waits in the background (Start with Windows, or etherm --resident). off turns it off.";
        mode: HotkeyMode = HotkeyMode::NewWindow, Kind::Choice(HotkeyMode::CHOICES), apply HOTKEY,
            "Hotkey opens", "New window: every press opens one. Dropdown: one window slides down from the top of the screen and hides on the next press or when it loses focus.";
        toggle_height: f32 = 0.45, Kind::Float { min: 0.2, max: 1.0, step: 0.05, unit: "" }, apply HOTKEY,
            "Dropdown height", "Height of the dropdown window, as a fraction of the screen (0.45 = 45 %).";
        autostart: bool = false, Kind::Bool, apply HOTKEY,
            "Start with Windows", "Keeps a hidden Etherm ready from logon (about 300 MB), so the hotkey shows a window in a few milliseconds.";
    }

    /// [startup]
    pub struct Startup in startup, section StartupHotkey {
        splash: Splash = Splash::Auto, Kind::Choice(Splash::CHOICES), apply RESTART,
            "Splash", "The splash at the top of a new window: what it shows is set in the Splash section (by default athanor's or illusi0n's, following athanor's theme). Off: never; the prompt starts at the top.";
        load_time: bool = false, Kind::Bool, apply NEW_TABS,
            "Startup time", "PowerShell tabs print how long PowerShell and your profile took to load, and the total since Etherm started (like PowerShell's \"Loading personal and system profiles took ...ms\").", since "0.7.0";
        start_dir: String = "desktop-if-home".to_string(), Kind::Path, apply NEW_TABS,
            "Start folder", "desktop-if-home (PowerShell opens in Desktop instead of the home folder), home, inherit (the folder Etherm was started in) or a path. A tab opened from another starts in that tab's folder.";
        gpu: Gpu = Gpu::Auto, Kind::Choice(Gpu::CHOICES), apply RESTART,
            "Renderer", "Automatic draws the first frames in software (ready sooner) and switches to the graphics card when it is ready.";
    }

    /// [profiles]
    pub struct Profiles in profiles, section Profiles {
        default: String = "pwsh".to_string(), Kind::Text, apply NEW_TABS,
            "Default profile", "The profile of a new window: pwsh, powershell, bash, wsl, cmd or the id of one of yours.";
    }

    /// [profile.<id>]
    pub struct ProfileDefs in profile_defs as "", section Profiles {
        profile: Value = Value::Table(Vec::new()), Kind::Map, apply NEW_TABS | PALETTE | FONT | GRID | HIGHLIGHT | CHROME,
            "Profiles", "One table per profile: command, name, cwd, env, and any settings table it overrides for its tabs ([profile.lab.appearance] scheme = \"...\").";
    }
}
