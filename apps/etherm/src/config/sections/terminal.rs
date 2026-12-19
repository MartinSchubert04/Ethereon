//! La salida y lo que se hace con ella: `[terminal]`, `[selection]`, `[paste]`, `[highlight]`
//! (con `[highlight.groups]`, `[highlight.tones]` y `[[highlight.rule]]`), `[links]` (con
//! `[[links.rule]]`), `[hints]` (con `[[hints.pattern]]`), `[search]`, `[bell]`, `[commands]` y
//! `[[triggers.rule]]`.
//!
//! Los valores por defecto son el
//! comportamiento de etherm-v0.3.0; lo nuevo viene apagado.
//!
//! Las listas (reglas, patrones, disparadores) son un tipo propio que implementa `Field`: el
//! archivo se valida al leerlo (una expresion regular mal escrita es un error con su linea, como
//! cualquier valor que no sirve) y la regla ya compilada viaja en la config, asi el hilo del
//! resaltado no la compila de nuevo.

use regex::{Regex, RegexBuilder};

use crate::config::schema::{choice, settings, Auto, Field, Value};
use crate::config::schemes::ColorRef;

choice! {
    /// OSC 52: un programa copia al portapapeles. Leerlo nunca (seria un canal para espiar).
    pub enum Osc52 {
        Write = "write" "Apps can copy (OSC 52)",
        Off = "off" "Off",
    }
}

choice! {
    /// Reglas de resaltado segun la shell.
    pub enum HlProfile {
        Auto = "auto" "By shell (PowerShell and cmd: Windows; bash and WSL: Linux)",
        Windows = "windows" "Windows",
        Linux = "linux" "Linux",
        Network = "network" "Network gear (switches, routers)",
    }
}

choice! {
    pub enum RightClick {
        CopyOrPaste = "copy-or-paste" "Copy if there is a selection, else paste",
        Paste = "paste" "Paste",
        Copy = "copy" "Copy",
        Nothing = "none" "Nothing",
    }
}

choice! {
    /// Pegar con varias lineas: avisar antes.
    pub enum WarnLines {
        Off = "off" "Never",
        Auto = "auto" "When the app did not ask for bracketed paste (each line would run)",
        Always = "always" "Always",
    }
}

choice! {
    /// Pegar sin texto pero con una imagen en el portapapeles: la tecla que se manda a la aplicacion.
    pub enum PasteImage {
        AltV = "alt-v" "Send Alt+V (Claude Code pastes the image)",
        CtrlV = "ctrl-v" "Send Ctrl+V",
        Nothing = "none" "Nothing",
    }
}

choice! {
    /// Soltar archivos o carpetas del Explorador en la terminal: lo que se escribe (dragdrop.rs).
    pub enum DropPaths {
        Auto = "auto" "Paths for the shell in front (/mnt/c/... in WSL, /c/... in Git Bash)",
        Windows = "windows" "Windows paths, like Windows Terminal",
        Off = "off" "Off (dropping does nothing)",
    }
}

choice! {
    /// Lo que hace la etiqueta tipeada en el modo pistas (con Shift, pegar; con Alt, abrir).
    pub enum HintAction {
        Copy = "copy" "Copy",
        Paste = "paste" "Paste into the shell",
        Open = "open" "Open (links and paths)",
    }
}

choice! {
    pub enum SearchCase {
        Smart = "smart" "Smart (ignore case unless the text has capitals)",
        Sensitive = "sensitive" "Match case",
        Insensitive = "insensitive" "Ignore case",
    }
}

choice! {
    /// Cuanto tardo cada comando y como termino, al lado de su prompt.
    pub enum CmdInfo {
        Off = "off" "Off",
        Last = "last" "Last command",
        All = "all" "Every command",
    }
}

settings! {
    /// [terminal]
    pub struct Terminal in terminal, section Advanced {
        scrollback: usize = 10_000, Kind::Int { min: 0, max: 1_000_000, step: 1000, unit: "lines" }, apply NONE,
            "Scrollback", "Lines kept above the screen in each tab. Lowering it drops the oldest lines of open tabs.";
        wheel_lines: u8 = 3, Kind::Int { min: 1, max: 20, step: 1, unit: "lines" }, apply NONE,
            "Lines per wheel notch", "How far one notch of the mouse wheel scrolls the history.";
        osc52: Osc52 = Osc52::Write, Kind::Choice(Osc52::CHOICES), apply NONE,
            "Clipboard from apps", "Programs (vim, tmux, over SSH too) can put text on the clipboard with OSC 52. Reading the clipboard is never allowed.";
    }

    /// [selection]
    pub struct Selection in selection, section SelectionPaste {
        copy_on_select: bool = false, Kind::Bool, apply NONE,
            "Copy on select", "Copy as soon as the mouse button is released, like PuTTY and xterm.";
        smart: bool = false, Kind::Bool, apply NONE,
            "Smart double click", "Double click takes a whole URL, IP (with mask or port), MAC, path, UUID or e-mail instead of the word between delimiters.";
        word_delimiters: String = alacritty_terminal::term::SEMANTIC_ESCAPE_CHARS.to_string(), Kind::Text, apply NONE,
            "Word delimiters", "Characters that end a word for double click.";
        right_click: RightClick = RightClick::CopyOrPaste, Kind::Choice(RightClick::CHOICES), apply NONE,
            "Right click", "What the right button does (like Windows Terminal by default).";
    }

    /// [paste]
    pub struct Paste in paste, section SelectionPaste {
        bracketed: bool = true, Kind::Bool, apply NONE,
            "Bracketed paste", "Mark pasted text when the app asks for it (PSReadLine, bash, vim), so it is inserted instead of run line by line. Escape characters inside are always removed.";
        warn_multiline: WarnLines = WarnLines::Off, Kind::Choice(WarnLines::CHOICES), apply NONE,
            "Confirm multi-line paste", "Ask before pasting text with more than one line.";
        warn_bytes: u32 = 0, Kind::Int { min: 0, max: 100_000_000, step: 1024, unit: "bytes" }, apply NONE,
            "Confirm large paste", "Ask before pasting more than this. 0: never.";
        warn_dangerous: bool = false, Kind::Bool, apply NONE,
            "Confirm risky commands", "Ask before pasting sudo, su, rm -rf, mkfs, dd, shutdown, reboot, format, Remove-Item -Recurse, or network gear's reload, write erase and erase startup-config.";
        warn_regex: String = String::new(), Kind::Regex, apply NONE,
            "Confirm when it matches", "Also ask when the pasted text matches this regular expression (e.g. prod|10\\.1\\.).";
        trim_final_newline: bool = false, Kind::Bool, apply NONE,
            "Drop the final newline", "A copied line that ends in a newline is pasted without it, so it does not run by itself.";
        strip_controls: bool = false, Kind::Bool, apply NONE,
            "Remove control characters", "Besides escape, remove every other control character (except tab and newlines) from pasted text.";
        image: PasteImage = PasteImage::AltV, Kind::Choice(PasteImage::CHOICES), apply NONE,
            "Paste an image", "When the clipboard has an image and no text, Ctrl+V sends this key so the app reads the image itself (Claude Code on Windows pastes images with Alt+V).";
        drop: DropPaths = DropPaths::Auto, Kind::Choice(DropPaths::CHOICES), apply NONE,
            "Dropped files", "Files and folders dropped from Explorer are typed at the cursor, quoted for the shell (PowerShell, cmd, WSL, Git Bash). Dropped text is pasted. Not on a remote shell (ssh): its files are elsewhere.";
    }

    /// [highlight]
    pub struct Highlight in highlight, section Highlighting {
        enabled: bool = true, Kind::Bool, apply HIGHLIGHT,
            "Highlight output", "Color IPs, MACs, URLs, errors, prompts and more in text that arrives without colors of its own. Ctrl+Shift+H turns it on or off in a tab.";
        profile: HlProfile = HlProfile::Auto, Kind::Choice(HlProfile::CHOICES), apply HIGHLIGHT,
            "Rules", "Which built-in rules apply. Network gear: device prompts, IOS syslog severities, interface states and counters, configuration lines.";
        rule: HlRules = HlRules::default(), Kind::List, apply HIGHLIGHT,
            "Your rules", "[[highlight.rule]] tables, before the built-in ones: regex, fg, bg (a color, a scheme reference or red/green/yellow/blue/magenta/cyan/dim), bold, italic, underline (single/double/curl/dotted/dashed), group (capture group to paint), case (smart/sensitive/insensitive), shells (e.g. [\"pwsh\"]; empty: all), name, enabled.";
    }

    /// [highlight.groups]
    pub struct HighlightGroups in highlight_groups as "highlight.groups", section Highlighting {
        prompt: bool = true, Kind::Bool, apply HIGHLIGHT, "Prompts", "PS C:\\>, user@host:~$ (red for root) and device prompts.";
        error: bool = true, Kind::Bool, apply HIGHLIGHT, "Errors", "error, failed, denied, refused, timed out, PowerShell exceptions.";
        warning: bool = true, Kind::Bool, apply HIGHLIGHT, "Warnings", "warning, deprecated, retrying, degraded, expired.";
        success: bool = true, Kind::Bool, apply HIGHLIGHT, "Success", "ok, success, connected, established, healthy, done.";
        ip: bool = true, Kind::Bool, apply HIGHLIGHT, "IP addresses", "IPv4 with an optional mask, IPv6.";
        mac: bool = true, Kind::Bool, apply HIGHLIGHT, "MAC addresses", "aa:bb:cc:dd:ee:ff, aa-bb-..., and Cisco's aabb.ccdd.eeff.";
        url: bool = true, Kind::Bool, apply HIGHLIGHT, "URLs", "http and https links.";
        time: bool = true, Kind::Bool, apply HIGHLIGHT, "Times", "10:42:07 and 10:42:07.123.";
        path: bool = true, Kind::Bool, apply HIGHLIGHT, "Paths", "C:\\... in Windows shells, /... in Linux ones.";
        ping: bool = true, Kind::Bool, apply HIGHLIGHT, "ping", "Windows ping replies, timeouts, TTL and times.";
        iface: bool = true, Kind::Bool, apply HIGHLIGHT, "Interfaces", "eth0, ens192, wlan0, docker0, wg0 (Linux) and Gi1/0/24, Te1/1/1, Po10, Vlan20, ge-0/0/0, ether1 (network gear).";
        systemd: bool = true, Kind::Bool, apply HIGHLIGHT, "systemctl status", "active (running), inactive (dead) and the field names.";
        perms: bool = true, Kind::Bool, apply HIGHLIGHT, "Permissions", "ls -l modes (drwxr-xr-x).";
        loglevel: bool = true, Kind::Bool, apply HIGHLIGHT, "Log levels", "ERROR, WARN, INFO, DEBUG in Linux logs; IOS %FACILITY-N-MNEMONIC by severity.";
        network: bool = false, Kind::Bool, apply HIGHLIGHT, "Network gear in every shell", "The network rules also in PowerShell, cmd, bash and WSL tabs (for ssh to switches and routers): up/down, err-disabled, counters, interface names, config lines. Always on with the Network gear rules.";
    }

    /// [highlight.tones]
    pub struct HighlightTones in highlight_tones as "highlight.tones", section Highlighting {
        red: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Red", "Errors, root prompts. auto: bright red (ansi:9) on a dark background, ansi:1 on a light one.";
        green: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Green", "Success, prompts. auto: ansi:10 on dark, ansi:2 on light.";
        yellow: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Yellow", "Warnings. auto: ansi:11 on dark, ansi:3 on light.";
        blue: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Blue", "URLs and paths. auto: ansi:12 on dark, ansi:4 on light.";
        magenta: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Magenta", "MACs and interfaces. auto: ansi:13 on dark, ansi:5 on light.";
        cyan: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Cyan", "IPs, TTL and times of ping. auto: ansi:14 on dark, ansi:6 on light.";
        dim: Auto<ColorRef> = Auto::Preset, Kind::Color, apply HIGHLIGHT, "Dim", "Clock times, comments, field names. auto: ansi:8.";
    }

    /// [links]
    pub struct Links in links, section LinksHints {
        enabled: bool = true, Kind::Bool, apply NONE,
            "Links", "Underline links under the mouse; Ctrl+click opens them. OSC 8 links and http, https, ftp and file URLs.";
        paths: bool = false, Kind::Bool, apply NONE,
            "File paths", "Windows paths (C:\\..., \\\\server\\share\\...) are links too, with an optional :line:col. Programs and scripts are shown in Explorer, never run.";
        editor: String = String::new(), Kind::Text, apply NONE,
            "Editor for path:line", "Command that opens a path with a line, e.g. code -g \"{path}:{line}:{col}\" or notepad++ -n{line} \"{path}\". Empty: the path opens with its Windows app.";
        rule: LinkRules = LinkRules::default(), Kind::List, apply NONE,
            "Your link rules", "[[links.rule]] tables: regex and url, a template with $0 (the match), $1... (groups) that must start with http:// or https://, e.g. regex = 'INC\\d{7}', url = 'https://servicedesk.example/incident/$0'.";
    }

    /// [hints]
    pub struct Hints in hints, section LinksHints {
        action: HintAction = HintAction::Copy, Kind::Choice(HintAction::CHOICES), apply NONE,
            "Label action", "What typing a label does in hints mode (Ctrl+Shift+Space). With Shift it pastes into the shell, with Alt it opens.";
        alphabet: String = "asdfghjklqwertyuiopzxcvbnm".to_string(), Kind::Text, apply NONE,
            "Label letters", "Letters for the labels, the easiest first. Matches nearest the cursor get the shortest labels.";
        url: bool = true, Kind::Bool, apply NONE, "URLs", "Mark URLs in hints mode.";
        path: bool = true, Kind::Bool, apply NONE, "Paths", "Mark Windows and Linux paths in hints mode.";
        ip: bool = true, Kind::Bool, apply NONE, "IP addresses", "Mark IPv4 (with mask or port) and IPv6 in hints mode.";
        mac: bool = true, Kind::Bool, apply NONE, "MAC addresses", "Mark MACs in hints mode.";
        iface: bool = true, Kind::Bool, apply NONE, "Interfaces", "Mark interface names (Gi1/0/24, eth0) in hints mode.";
        uuid: bool = true, Kind::Bool, apply NONE, "UUIDs", "Mark UUIDs in hints mode.";
        hash: bool = true, Kind::Bool, apply NONE, "Hashes", "Mark hex hashes of 7 to 64 digits (git commits, checksums) in hints mode.";
        email: bool = false, Kind::Bool, apply NONE, "E-mail addresses", "Mark e-mail addresses in hints mode.";
        number: bool = true, Kind::Bool, apply NONE, "Numbers", "Mark numbers of 3 or more digits (PIDs, ports, VLANs) in hints mode.";
        pattern: HintPatterns = HintPatterns::default(), Kind::List, apply NONE,
            "Your patterns", "[[hints.pattern]] tables: regex, group (capture group to take), name, enabled. They go before the built-in ones.";
    }

    /// [search]
    pub struct Search in search, section Advanced {
        regex: bool = false, Kind::Bool, apply NONE,
            "Regular expressions", "Search text is a regular expression. Alt+R switches it in the search bar.";
        case: SearchCase = SearchCase::Smart, Kind::Choice(SearchCase::CHOICES), apply NONE,
            "Case", "Alt+C switches it in the search bar.";
        highlight_all: bool = true, Kind::Bool, apply NONE,
            "Highlight all matches", "Mark every match on screen, not only the current one.";
    }

    /// [bell]
    pub struct Bell in bell, section Bell {
        flash: bool = true, Kind::Bool, apply NONE,
            "Flash", "The window flashes for 120 ms.";
        taskbar: bool = true, Kind::Bool, apply NONE,
            "Taskbar", "If the window is not in front, its taskbar button blinks.";
        sound: bool = false, Kind::Bool, apply NONE,
            "Sound", "Windows' default beep.";
        background_tabs: bool = false, Kind::Bool, apply NONE,
            "From tabs behind", "The bell of a tab that is not showing also sounds and blinks the taskbar (it never flashes the window).";
    }

    /// [commands]
    pub struct Commands in commands, section Bell {
        show_time: CmdInfo = CmdInfo::Off, Kind::Choice(CmdInfo::CHOICES), apply CHROME,
            "Duration by the prompt", "How long each command took and its exit code, at the right of its prompt line (needs the shell's OSC 133 marks: oh-my-posh sends them).";
        min_time_s: f32 = 0.0, Kind::Float { min: 0.0, max: 3600.0, step: 0.5, unit: "s" }, apply CHROME,
            "Shortest duration shown", "Commands quicker than this show nothing (unless they failed).";
        notify_after_s: u32 = 0, Kind::Int { min: 0, max: 86_400, step: 5, unit: "s" }, apply NONE,
            "Notify long commands", "When a command that took at least this long ends while you are elsewhere (another window or tab), blink the taskbar. 0: off.";
        notify_sound: bool = false, Kind::Bool, apply NONE,
            "Notify with sound", "Also beep when a long command ends.";
    }

    /// [[triggers.rule]]
    pub struct Triggers in triggers, section Bell {
        rule: TriggerList = TriggerList::default(), Kind::List, apply NONE,
            "Triggers", "[[triggers.rule]] tables: when a new output line matches regex, do action: any of \"taskbar\" (blink the taskbar button while you are elsewhere), \"sound\", \"flash\", \"bell\" (the bell settings). Fields: regex, action, case, name, enabled. They never run commands or type anything.";
    }
}

// --- Listas ---

/// Limites (plan §6): las reglas se compilan en otro hilo, pero no sin tope.
const MAX_ITEMS: usize = 200;
const MAX_REGEX: usize = 1024;

/// Una tabla de una lista: sus campos, sin claves de mas.
struct Item<'a> {
    fields: &'a [(String, Value)],
    ctx: String,
}

impl<'a> Item<'a> {
    fn new(v: &'a Value, list: &str, i: usize, allowed: &[&str]) -> Result<Item<'a>, String> {
        let ctx = format!("{list} #{}", i + 1);
        let Value::Table(fields) = v else { return Err(format!("{ctx}: expected a table")) };
        if let Some((k, _)) = fields.iter().find(|(k, _)| !allowed.contains(&k.as_str())) {
            return Err(format!("{ctx}: unknown field {k} (fields: {})", allowed.join(", ")));
        }
        Ok(Item { fields, ctx })
    }

    fn get<T: Field>(&self, key: &str, default: T) -> Result<T, String> {
        match self.fields.iter().find(|(k, _)| k == key) {
            Some((_, v)) => T::from_value(v).map_err(|e| format!("{}: {key}: {e}", self.ctx)),
            None => Ok(default),
        }
    }

    fn regex(&self, case: Case) -> Result<(String, Regex), String> {
        let src: String = self.get("regex", String::new())?;
        if src.is_empty() {
            return Err(format!("{}: regex is missing", self.ctx));
        }
        let re = compile(&src, case).map_err(|e| format!("{}: regex: {e}", self.ctx))?;
        Ok((src, re))
    }
}

fn list<'a>(v: &'a Value, what: &str) -> Result<&'a [Value], String> {
    match v {
        Value::List(l) if l.len() > MAX_ITEMS => Err(format!("at most {MAX_ITEMS} {what}")),
        Value::List(l) => Ok(l),
        _ => Err(format!("expected a list of tables ([[...]]), found {}", v.type_name())),
    }
}

choice! {
    /// Mayusculas en las expresiones de las listas.
    pub enum Case {
        Smart = "smart" "Ignore case unless the regex has capitals",
        Sensitive = "sensitive" "Match case",
        Insensitive = "insensitive" "Ignore case",
    }
}

/// Tiene mayusculas propias (no las de `\S`, `\W`, `\p{Lu}`...): para el caso "smart".
pub fn has_capitals(src: &str) -> bool {
    let mut it = src.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            // \p{..} y \P{..}: la clase entera.
            if let Some(n) = it.next() {
                if n == 'p' || n == 'P' {
                    let rest: String = it.clone().collect();
                    if rest.starts_with('{') {
                        let skip = rest.find('}').map(|i| i + 1).unwrap_or(0);
                        for _ in 0..skip {
                            it.next();
                        }
                    } else {
                        it.next();
                    }
                }
            }
            continue;
        }
        if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// Compila con el tope de tamaño y el caso pedido.
pub fn compile(src: &str, case: Case) -> Result<Regex, String> {
    if src.len() > MAX_REGEX {
        return Err(format!("longer than {MAX_REGEX} characters"));
    }
    let ci = match case {
        Case::Smart => !has_capitals(src),
        Case::Sensitive => false,
        Case::Insensitive => true,
    };
    RegexBuilder::new(src).case_insensitive(ci).size_limit(1 << 20).dfa_size_limit(1 << 20).build().map_err(|e| {
        // El error de regex ocupa varias lineas (con flechitas): la ultima dice que paso.
        e.to_string().lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("invalid").trim().trim_start_matches("error: ").to_string()
    })
}

/// Un color de una regla: un tono del resaltado (sigue a `[highlight.tones]`) o un color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    Tone(crate::highlight::Tone),
    Color(ColorRef),
}

impl Ink {
    fn parse(s: &str) -> Option<Ink> {
        use crate::highlight::Tone;
        Some(match s {
            "red" => Ink::Tone(Tone::Red),
            "green" => Ink::Tone(Tone::Green),
            "yellow" => Ink::Tone(Tone::Yellow),
            "blue" => Ink::Tone(Tone::Blue),
            "magenta" => Ink::Tone(Tone::Magenta),
            "cyan" => Ink::Tone(Tone::Cyan),
            "dim" => Ink::Tone(Tone::Dim),
            _ => Ink::Color(ColorRef::parse(s)?),
        })
    }

    fn text(&self) -> String {
        use crate::highlight::Tone;
        match self {
            Ink::Tone(t) => match t {
                Tone::Red => "red",
                Tone::Green => "green",
                Tone::Yellow => "yellow",
                Tone::Blue => "blue",
                Tone::Magenta => "magenta",
                Tone::Cyan => "cyan",
                Tone::Dim => "dim",
            }
            .into(),
            Ink::Color(c) => c.to_text(),
        }
    }
}

/// `""`: sin color.
impl Field for Option<Ink> {
    fn to_value(&self) -> Value {
        Value::Str(self.map(|i| i.text()).unwrap_or_default())
    }
    fn from_value(v: &Value) -> Result<Self, String> {
        match v.as_str() {
            Some("") => Ok(None),
            Some(s) => Ink::parse(s).map(Some).ok_or_else(|| format!("\"{s}\" is not a color: use #rrggbb, fg, bg, dim, accent, ansi:0..15 or red, green, yellow, blue, magenta, cyan, dim")),
            None => Err(format!("expected a color, found {}", v.type_name())),
        }
    }
}

choice! {
    pub enum Underline {
        Off = "none" "None",
        Single = "single" "Single",
        Double = "double" "Double",
        Curl = "curl" "Curly",
        Dotted = "dotted" "Dotted",
        Dashed = "dashed" "Dashed",
    }
}

/// Una regla de resaltado del usuario (`[[highlight.rule]]`).
#[derive(Clone, Debug)]
pub struct HlRule {
    pub name: String,
    pub regex: String,
    /// Compilada al leer el archivo (con `case`).
    pub re: Regex,
    pub fg: Option<Ink>,
    pub bg: Option<Ink>,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub group: usize,
    pub case: Case,
    pub shells: Vec<String>,
    pub enabled: bool,
}

impl PartialEq for HlRule {
    fn eq(&self, o: &Self) -> bool {
        (&self.name, &self.regex, self.fg, self.bg, self.bold, self.italic, self.underline, self.group, self.case, &self.shells, self.enabled)
            == (&o.name, &o.regex, o.fg, o.bg, o.bold, o.italic, o.underline, o.group, o.case, &o.shells, o.enabled)
    }
}

/// Arma la tabla con los campos que no tienen su valor por defecto (y siempre `regex`).
fn table(pairs: Vec<(&str, Value, bool)>) -> Value {
    Value::Table(pairs.into_iter().filter(|p| p.2).map(|(k, v, _)| (k.to_string(), v)).collect())
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct HlRules(pub Vec<HlRule>);

impl Field for HlRules {
    fn to_value(&self) -> Value {
        Value::List(
            self.0
                .iter()
                .map(|r| {
                    table(vec![
                        ("name", r.name.to_value(), !r.name.is_empty()),
                        ("regex", r.regex.to_value(), true),
                        ("fg", r.fg.to_value(), r.fg.is_some()),
                        ("bg", r.bg.to_value(), r.bg.is_some()),
                        ("bold", r.bold.to_value(), r.bold),
                        ("italic", r.italic.to_value(), r.italic),
                        ("underline", r.underline.to_value(), r.underline != Underline::Off),
                        ("group", r.group.to_value(), r.group != 0),
                        ("case", r.case.to_value(), r.case != Case::Smart),
                        ("shells", r.shells.to_value(), !r.shells.is_empty()),
                        ("enabled", r.enabled.to_value(), !r.enabled),
                    ])
                })
                .collect(),
        )
    }

    fn from_value(v: &Value) -> Result<Self, String> {
        const FIELDS: &[&str] = &["name", "regex", "fg", "bg", "bold", "italic", "underline", "group", "case", "shells", "enabled"];
        let mut out = Vec::new();
        for (i, v) in list(v, "rules")?.iter().enumerate() {
            let it = Item::new(v, "rule", i, FIELDS)?;
            let case = it.get("case", Case::Smart)?;
            let (regex, re) = it.regex(case)?;
            let group: usize = it.get("group", 0)?;
            if group >= re.captures_len() {
                return Err(format!("{}: group {group}: the regex has {} groups", it.ctx, re.captures_len() - 1));
            }
            let r = HlRule {
                name: it.get("name", String::new())?,
                regex,
                re,
                fg: it.get("fg", None)?,
                bg: it.get("bg", None)?,
                bold: it.get("bold", false)?,
                italic: it.get("italic", false)?,
                underline: it.get("underline", Underline::Off)?,
                group,
                case,
                shells: it.get("shells", Vec::new())?,
                enabled: it.get("enabled", true)?,
            };
            if r.fg.is_none() && r.bg.is_none() && !r.bold && !r.italic && r.underline == Underline::Off {
                return Err(format!("{}: give it fg, bg, bold, italic or underline", it.ctx));
            }
            out.push(r);
        }
        Ok(HlRules(out))
    }
}

/// Una regla de enlaces (`[[links.rule]]`): lo que coincide con `regex` lleva a `url`.
#[derive(Clone, Debug)]
pub struct LinkRule {
    pub name: String,
    pub regex: String,
    pub re: Regex,
    pub url: String,
    pub case: Case,
    pub enabled: bool,
}

impl PartialEq for LinkRule {
    fn eq(&self, o: &Self) -> bool {
        (&self.name, &self.regex, &self.url, self.case, self.enabled) == (&o.name, &o.regex, &o.url, o.case, o.enabled)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LinkRules(pub Vec<LinkRule>);

impl Field for LinkRules {
    fn to_value(&self) -> Value {
        Value::List(
            self.0
                .iter()
                .map(|r| {
                    table(vec![
                        ("name", r.name.to_value(), !r.name.is_empty()),
                        ("regex", r.regex.to_value(), true),
                        ("url", r.url.to_value(), true),
                        ("case", r.case.to_value(), r.case != Case::Smart),
                        ("enabled", r.enabled.to_value(), !r.enabled),
                    ])
                })
                .collect(),
        )
    }

    fn from_value(v: &Value) -> Result<Self, String> {
        let mut out = Vec::new();
        for (i, v) in list(v, "rules")?.iter().enumerate() {
            let it = Item::new(v, "link rule", i, &["name", "regex", "url", "case", "enabled"])?;
            let case = it.get("case", Case::Smart)?;
            let (regex, re) = it.regex(case)?;
            let url: String = it.get("url", String::new())?;
            // Solo web: una plantilla no puede abrir archivos ni programas.
            let lower = url.to_ascii_lowercase();
            if !(lower.starts_with("https://") || lower.starts_with("http://")) {
                return Err(format!("{}: url must start with http:// or https://", it.ctx));
            }
            out.push(LinkRule { name: it.get("name", String::new())?, regex, re, url, case, enabled: it.get("enabled", true)? });
        }
        Ok(LinkRules(out))
    }
}

/// Un patron de pistas del usuario (`[[hints.pattern]]`).
#[derive(Clone, Debug)]
pub struct HintPattern {
    pub name: String,
    pub regex: String,
    pub re: Regex,
    pub group: usize,
    pub enabled: bool,
}

impl PartialEq for HintPattern {
    fn eq(&self, o: &Self) -> bool {
        (&self.name, &self.regex, self.group, self.enabled) == (&o.name, &o.regex, o.group, o.enabled)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct HintPatterns(pub Vec<HintPattern>);

impl Field for HintPatterns {
    fn to_value(&self) -> Value {
        Value::List(
            self.0
                .iter()
                .map(|p| {
                    table(vec![
                        ("name", p.name.to_value(), !p.name.is_empty()),
                        ("regex", p.regex.to_value(), true),
                        ("group", p.group.to_value(), p.group != 0),
                        ("enabled", p.enabled.to_value(), !p.enabled),
                    ])
                })
                .collect(),
        )
    }

    fn from_value(v: &Value) -> Result<Self, String> {
        let mut out = Vec::new();
        for (i, v) in list(v, "patterns")?.iter().enumerate() {
            let it = Item::new(v, "hint pattern", i, &["name", "regex", "group", "enabled"])?;
            let (regex, re) = it.regex(Case::Sensitive)?;
            let group: usize = it.get("group", 0)?;
            if group >= re.captures_len() {
                return Err(format!("{}: group {group}: the regex has {} groups", it.ctx, re.captures_len() - 1));
            }
            out.push(HintPattern { name: it.get("name", String::new())?, regex, re, group, enabled: it.get("enabled", true)? });
        }
        Ok(HintPatterns(out))
    }
}

/// Lo que hace un disparador. Nunca ejecuta ni escribe nada (plan §7).
pub mod trig {
    pub const TASKBAR: u8 = 1;
    pub const SOUND: u8 = 2;
    pub const FLASH: u8 = 4;
    pub const BELL: u8 = 8;
    pub const NAMES: [(&str, u8); 4] = [("taskbar", TASKBAR), ("sound", SOUND), ("flash", FLASH), ("bell", BELL)];
}

/// Un disparador (`[[triggers.rule]]`): una linea nueva de la salida que coincide avisa.
#[derive(Clone, Debug)]
pub struct Trigger {
    pub name: String,
    pub regex: String,
    pub re: Regex,
    /// `trig::*`.
    pub action: u8,
    pub case: Case,
    pub enabled: bool,
}

impl PartialEq for Trigger {
    fn eq(&self, o: &Self) -> bool {
        (&self.name, &self.regex, self.action, self.case, self.enabled) == (&o.name, &o.regex, o.action, o.case, o.enabled)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct TriggerList(pub Vec<Trigger>);

impl Field for TriggerList {
    fn to_value(&self) -> Value {
        Value::List(
            self.0
                .iter()
                .map(|t| {
                    let acts: Vec<String> = trig::NAMES.iter().filter(|(_, b)| t.action & b != 0).map(|(n, _)| n.to_string()).collect();
                    table(vec![
                        ("name", t.name.to_value(), !t.name.is_empty()),
                        ("regex", t.regex.to_value(), true),
                        ("action", acts.to_value(), true),
                        ("case", t.case.to_value(), t.case != Case::Smart),
                        ("enabled", t.enabled.to_value(), !t.enabled),
                    ])
                })
                .collect(),
        )
    }

    fn from_value(v: &Value) -> Result<Self, String> {
        let mut out = Vec::new();
        for (i, v) in list(v, "triggers")?.iter().enumerate() {
            let it = Item::new(v, "trigger", i, &["name", "regex", "action", "case", "enabled"])?;
            let case = it.get("case", Case::Smart)?;
            let (regex, re) = it.regex(case)?;
            // Una accion o una lista: action = "taskbar" o action = ["taskbar", "sound"].
            let acts: Vec<String> = match it.fields.iter().find(|(k, _)| k == "action").map(|(_, v)| v) {
                Some(Value::Str(s)) => vec![s.clone()],
                Some(_) => it.get("action", Vec::new())?,
                None => vec!["taskbar".into()],
            };
            let mut action = 0;
            for a in &acts {
                action |= trig::NAMES.iter().find(|(n, _)| *n == a.as_str()).map(|(_, b)| *b).ok_or_else(|| format!("{}: action \"{a}\": use taskbar, sound, flash or bell", it.ctx))?;
            }
            if action == 0 {
                return Err(format!("{}: action is empty", it.ctx));
            }
            out.push(Trigger { name: it.get("name", String::new())?, regex, re, action, case, enabled: it.get("enabled", true)? });
        }
        Ok(TriggerList(out))
    }
}

/// Valida lo que no es de un solo tipo: el alfabeto de las pistas y la expresion de pegar. Se
/// llama desde los usos (un valor malo ahi cae a su valor por defecto, no rompe el archivo).
pub fn alphabet(cfg: &crate::config::Config) -> Vec<char> {
    let mut v: Vec<char> = Vec::new();
    for c in cfg.hints.alphabet.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() && !v.contains(&c) {
            v.push(c);
        }
    }
    if v.len() < 2 {
        v = "asdfghjklqwertyuiopzxcvbnm".chars().collect();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::file::parse;

    #[test]
    fn lists_parse_and_roundtrip() {
        let text = r##"
[[highlight.rule]]
regex = '\bprod-[\w-]+\b'
fg = "ansi:11"
bold = true

[[highlight.rule]]
name = "vlan"
regex = 'vlan (\d+)'
group = 1
bg = "red"
underline = "curl"
shells = ["pwsh"]

[[links.rule]]
regex = 'INC\d{7}'
url = "https://desk.example/incident/$0"

[[hints.pattern]]
regex = 'pod/([a-z0-9-]+)'
group = 1

[[triggers.rule]]
regex = "BUILD FAILED"
action = ["taskbar", "sound"]
"##;
        let (cfg, issues) = parse(text);
        assert!(issues.is_empty(), "{issues:?}");
        let r = &cfg.highlight.rule.0;
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].fg, Some(Ink::Color(ColorRef::Ansi(11))));
        assert!(r[0].bold && r[1].group == 1 && r[1].underline == Underline::Curl);
        assert_eq!(r[1].bg, Some(Ink::Tone(crate::highlight::Tone::Red)));
        // Smart: sin mayusculas propias ignora el caso (\b y \w no cuentan).
        assert!(r[0].re.is_match("PROD-db1"));
        assert_eq!(cfg.triggers.rule.0[0].action, trig::TASKBAR | trig::SOUND);
        assert!(cfg.triggers.rule.0[0].re.is_match("BUILD FAILED"));
        assert!(!cfg.triggers.rule.0[0].re.is_match("build failed"));
        // Lo que se escribe vuelve a dar lo mismo.
        let (back, issues) = parse(&crate::config::file::print_config(&cfg, false));
        assert!(issues.is_empty(), "{issues:?}");
        assert!(back == cfg);
    }

    #[test]
    fn bad_lists_are_errors_with_places() {
        for (text, want) in [
            ("[[highlight.rule]]\nregex = '(oops'\nfg = 'red'\n", "regex"),
            ("[[highlight.rule]]\nregex = 'x'\n", "give it fg"),
            ("[[highlight.rule]]\nregex = 'x'\nfg = 'purple'\n", "not a color"),
            ("[[highlight.rule]]\nregex = 'x'\nfg = 'red'\ncolour = 1\n", "unknown field colour"),
            ("[[highlight.rule]]\nregex = 'x'\nfg = 'red'\ngroup = 2\n", "groups"),
            ("[[links.rule]]\nregex = 'x'\nurl = 'file:///C:/Windows/calc.exe'\n", "http"),
            ("[[triggers.rule]]\nregex = 'x'\naction = 'run'\n", "taskbar"),
        ] {
            let (_, issues) = parse(text);
            assert!(issues.len() == 1 && issues[0].error && issues[0].line > 0, "{text}: {issues:?}");
            assert!(issues[0].message.contains(want), "{text}: {}", issues[0].message);
        }
    }

    #[test]
    fn smart_case() {
        assert!(!has_capitals(r"\bfoo\S+\W\p{Lu}"));
        assert!(has_capitals(r"Foo"));
        assert!(has_capitals(r"\bERROR\b"));
        assert!(compile("error", Case::Smart).unwrap().is_match("ERROR"));
        assert!(!compile("Error", Case::Smart).unwrap().is_match("ERROR"));
        assert!(compile(&"a".repeat(2000), Case::Smart).is_err());
    }
}
