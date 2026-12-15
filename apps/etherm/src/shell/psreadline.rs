//! `etherm.ps1`: lo que la shell hace con `[psreadline]`, sus subtablas y el prompt (plan §5.2).
//!
//! El archivo es un bloque `& { ... }` (sus variables no quedan en la sesion) con lo que cambia
//! segun la config arriba (`$omp`, `$mode`, `$options`, `$colors`, `$keys`) y lo fijo abajo
//! (`apps/etherm/shell/runtime.ps1`: aplicar y deshacer lo que ya no esta). Nada sale de la config
//! sin escapar: los textos van como literales entre comillas simples (con `''`, tambien para las
//! comillas tipograficas, que PowerShell toma como simples), los colores se arman de numeros y el
//! codigo de los atajos sale solo del catalogo (recipes.rs).

use crate::config::schema::Auto;
use crate::config::sections::shell::{BellStyle, Engine, HistorySave, PredictionSource, PredictionView, PsReadLineColors, ViIndicator};
use crate::config::{resolve_color, ColorRef, Config, Palette};

use super::recipes::{self, Handler};

/// Lo fijo del archivo.
const RUNTIME: &str = include_str!("../../shell/runtime.ps1");
/// El paso del prompt de Etherm: va en el lugar de `# @OMP@` solo si hay uno (el resto del tiempo
/// PowerShell no tiene que leerlo).
const OMP: &str = include_str!("../../shell/omp.ps1");
/// Lo primero del archivo cuando no hay prompt de Etherm: en una sesion que recien abre (sin
/// `$global:__etherm`) y sin `$global:__ethermNow` (que pone Ctrl+Alt+Shift+F11), deja el resto para
/// un evento que corre cuando PSReadLine ya dibujo el prompt y espera teclas (`_readLineReady`; los
/// eventos tambien corren mientras PSReadLine arranca, y ahi se vuelve a esperar 100 ms).
const STUB: &str = "\
if (-not $global:__etherm -and -not $global:__ethermNow) {
    try {
        $global:__ethermTimer = [Timers.Timer]::new(100); $global:__ethermTimer.AutoReset = $false
        $null = Register-ObjectEvent -InputObject $global:__ethermTimer -EventName Elapsed -SourceIdentifier Etherm.Apply -Action {
            $ready = $true
            try {
                $t = [Microsoft.PowerShell.PSConsoleReadLine]
                $ready = $t.GetField('_readLineReady', [Reflection.BindingFlags]'NonPublic,Instance').GetValue($t.GetField('_singleton', [Reflection.BindingFlags]'NonPublic,Static').GetValue($null))
            } catch {}
            if (-not $ready) { $global:__ethermTimer.Start(); return }
            Unregister-Event -SourceIdentifier Etherm.Apply -ErrorAction Ignore
            $global:__ethermTimer.Dispose()
            $global:__ethermNow = 1
            try { if ([IO.File]::Exists($global:__ethermPs1)) { . $global:__ethermPs1 } } finally { $global:__ethermNow = $null }
        }
        $global:__ethermTimer.Start()
        return
    } catch {}
}
";

/// Una combinacion de Etherm (`Ctrl+F`, `Alt+Shift+V`, `F2`) como la escribe PSReadLine: ahi
/// `Ctrl+F` es Ctrl+Shift+F, asi que una letra va en minuscula y, con Shift, en mayuscula y sin el
/// Shift. `none` o vacio: ninguna. Solo letras, numeros y `+`: lo que no se reconoce no se usa.
pub fn chord(combo: &str) -> Option<String> {
    let c = combo.trim();
    if c.is_empty() || c.eq_ignore_ascii_case("none") || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '+') {
        return None;
    }
    let parts: Vec<&str> = c.split('+').collect();
    let (key, mods) = parts.split_last()?;
    let has = |m: &str| mods.iter().any(|x| x.eq_ignore_ascii_case(m));
    if key.is_empty() || mods.iter().any(|m| !["ctrl", "alt", "shift"].contains(&m.to_ascii_lowercase().as_str())) {
        return None;
    }
    let mut out = String::new();
    for (m, name) in [("ctrl", "Ctrl"), ("alt", "Alt")] {
        if has(m) {
            out.push_str(name);
            out.push('+');
        }
    }
    if key.len() == 1 && key.chars().all(|ch| ch.is_ascii_alphabetic()) {
        out.push_str(&if has("shift") { key.to_ascii_uppercase() } else { key.to_ascii_lowercase() });
    } else {
        if has("shift") {
            out.push_str("Shift+");
        }
        let mut k = key.chars();
        out.extend(k.next().map(|f| f.to_ascii_uppercase()));
        out.push_str(k.as_str());
    }
    Some(out)
}

/// Un token de PSReadLine: su nombre en `-Colors`, si el color es de fondo y donde esta en la config.
pub struct Token {
    pub name: &'static str,
    pub background: bool,
    pub get: fn(&PsReadLineColors) -> &Auto<ColorRef>,
}

pub static TOKENS: &[Token] = &[
    Token { name: "Default", background: false, get: |c| &c.default },
    Token { name: "Command", background: false, get: |c| &c.command },
    Token { name: "Parameter", background: false, get: |c| &c.parameter },
    Token { name: "String", background: false, get: |c| &c.string },
    Token { name: "Variable", background: false, get: |c| &c.variable },
    Token { name: "Operator", background: false, get: |c| &c.operator },
    Token { name: "Number", background: false, get: |c| &c.number },
    Token { name: "Keyword", background: false, get: |c| &c.keyword },
    Token { name: "Member", background: false, get: |c| &c.member },
    Token { name: "Type", background: false, get: |c| &c.type_name },
    Token { name: "Comment", background: false, get: |c| &c.comment },
    Token { name: "Error", background: false, get: |c| &c.error },
    Token { name: "Emphasis", background: false, get: |c| &c.emphasis },
    Token { name: "Selection", background: true, get: |c| &c.selection },
    Token { name: "ContinuationPrompt", background: false, get: |c| &c.continuation_prompt },
    Token { name: "InlinePrediction", background: false, get: |c| &c.inline_prediction },
    Token { name: "ListPrediction", background: false, get: |c| &c.list_prediction },
    Token { name: "ListPredictionSelected", background: true, get: |c| &c.list_prediction_selected },
    Token { name: "ListPredictionTooltip", background: false, get: |c| &c.list_prediction_tooltip },
];

/// Un literal de PowerShell entre comillas simples. Adentro solo hay que duplicar las comillas
/// simples, y PowerShell cuenta como tales tambien ‘ ’ ‚ ‛.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

fn hex(c: u32) -> String {
    format!("'#{:06x}'", c & 0xFF_FFFF)
}

/// El color del token como lo toma `-Colors`: `'#rrggbb'` (texto) o la secuencia de fondo.
pub fn color_value(c: &ColorRef, pal: &Palette, background: bool) -> String {
    let rgb = resolve_color(c, pal) & 0xFF_FFFF;
    if background {
        format!("([char]27 + '[48;2;{};{};{}m')", rgb >> 16, (rgb >> 8) & 255, rgb & 255)
    } else {
        hex(rgb)
    }
}

fn bool_ps(b: bool) -> &'static str {
    if b {
        "$true"
    } else {
        "$false"
    }
}

/// `Set-PSReadLineOption` de cada opcion puesta, en el orden del registro.
fn options(cfg: &Config) -> Vec<(&'static str, String)> {
    let p = &cfg.psreadline;
    let mut o: Vec<(&'static str, String)> = Vec::new();
    if let Some(v) = p.prediction_source.get() {
        let s = match v {
            PredictionSource::None => "None",
            PredictionSource::History => "History",
            PredictionSource::Plugin => "Plugin",
            PredictionSource::HistoryAndPlugin => "HistoryAndPlugin",
        };
        o.push(("PredictionSource", quote(s)));
    }
    if let Some(v) = p.prediction_view.get() {
        o.push(("PredictionViewStyle", quote(if *v == PredictionView::List { "ListView" } else { "InlineView" })));
    }
    if let Some(v) = p.vi_indicator.get() {
        let s = match v {
            ViIndicator::None => "None",
            ViIndicator::Prompt => "Prompt",
            ViIndicator::Cursor => "Cursor",
            ViIndicator::Etherm => "Script",
        };
        o.push(("ViModeIndicator", quote(s)));
        if *v == ViIndicator::Etherm {
            // DECSCUSR: bloque en modo comando, barra al insertar (Etherm lo dibuja).
            o.push(("ViModeChangeHandler", "{ if ($args[0] -eq 'Command') { [Console]::Write([char]27 + '[1 q') } else { [Console]::Write([char]27 + '[5 q') } }".into()));
        }
    }
    if let Some(v) = p.bell.get() {
        o.push(("BellStyle", quote(match v {
            BellStyle::None => "None",
            BellStyle::Visual => "Visual",
            BellStyle::Audible => "Audible",
        })));
    }
    if let Some(v) = p.show_tooltips.get() {
        o.push(("ShowToolTips", bool_ps(*v).into()));
    }
    if let Some(v) = p.completion_query_items.get() {
        o.push(("CompletionQueryItems", v.to_string()));
    }
    if let Some(v) = p.word_delimiters.get() {
        o.push(("WordDelimiters", quote(v)));
    }
    if let Some(v) = p.history_max.get() {
        o.push(("MaximumHistoryCount", v.to_string()));
    }
    if let Some(v) = p.history_no_duplicates.get() {
        o.push(("HistoryNoDuplicates", bool_ps(*v).into()));
    }
    if let Some(v) = p.history_cursor_to_end.get() {
        o.push(("HistorySearchCursorMovesToEnd", bool_ps(*v).into()));
    }
    if let Some(v) = p.history_case_sensitive.get() {
        o.push(("HistorySearchCaseSensitive", bool_ps(*v).into()));
    }
    if let Some(v) = p.history_save.get() {
        o.push(("HistorySaveStyle", quote(match v {
            HistorySave::Incrementally => "SaveIncrementally",
            HistorySave::AtExit => "SaveAtExit",
            HistorySave::Nothing => "SaveNothing",
        })));
    }
    if !p.history_ignore.is_empty() {
        // Lo que coincide no se guarda; lo demas sigue la regla de PSReadLine (que ya deja fuera
        // del archivo lo que parece una contraseña).
        o.push((
            "AddToHistoryHandler",
            format!(
                "{{ param([string]$line) if ($line -match {}) {{ [Microsoft.PowerShell.AddToHistoryOption]::SkipAdding }} else {{ [Microsoft.PowerShell.PSConsoleReadLine]::GetDefaultAddToHistoryOption($line) }} }}",
                quote(&p.history_ignore)
            ),
        ));
    }
    o
}

/// Hay algo de PSReadLine puesto.
pub fn any(cfg: &Config) -> bool {
    let d = Config::default();
    cfg.psreadline != d.psreadline || cfg.psreadline_colors != d.psreadline_colors || cfg.psreadline_recipes != d.psreadline_recipes
}

/// Alguna opcion de color sigue al esquema (`fg`, `ansi:3`...): hay que regenerar si cambia.
pub fn uses_palette(cfg: &Config) -> bool {
    TOKENS.iter().any(|t| matches!((t.get)(&cfg.psreadline_colors).get(), Some(c) if !matches!(c, ColorRef::Rgb(_) | ColorRef::Rgba(..))))
}

/// El prompt que tiene que cargar la shell: la config de oh-my-posh y su id (cambia con el
/// contenido, asi la recarga sabe si hay que volver a iniciar oh-my-posh).
pub struct Omp<'a> {
    pub path: &'a str,
    pub id: &'a str,
}

/// El texto de `etherm.ps1`.
pub fn script(cfg: &Config, pal: &Palette, omp: Option<Omp>) -> String {
    let mut s = String::from(
        "# Generado por Etherm (etherm.toml: [psreadline], [prompt]). Etherm lo reescribe: las opciones se\n\
         # cambian en Etherm (Ctrl+,) o en etherm.toml, no aca. Lo carga el bloque \"etherm\" del perfil de\n\
         # PowerShell, solo dentro de Etherm; Ctrl+Alt+Shift+F11 lo vuelve a cargar.\n",
    );
    // Sin oh-my-posh: el prompt de PowerShell tiene que estar antes del primero, como uno de Etherm.
    let plain = cfg.prompt.engine == Engine::Off;
    let empty = !any(cfg) && omp.is_none() && !plain;
    if empty {
        // Sin opciones: solo deshace lo que haya hecho en esta sesion (una sesion nueva no hace nada).
        s.push_str("if (-not $global:__etherm) { return }\n");
    } else if omp.is_none() && !plain {
        // Al abrir, lo de PSReadLine espera a que el prompt este en pantalla: aplicarlo en frio cuesta
        // ~70 ms de PowerShell y no cambia nada hasta que se escribe. Un evento propio (el OnIdle del
        // perfil se da de baja con todos sus suscriptores) lo corre cuando PSReadLine espera teclas.
        s.push_str(STUB);
    }
    s.push_str("& {\n");
    match &omp {
        Some(o) => s.push_str(&format!("    $omp = @{{ Path = {}; Id = {} }}\n", quote(o.path), quote(o.id))),
        None => s.push_str("    $omp = $null\n"),
    }
    s.push_str(if plain { "    $plain = $true\n" } else { "    $plain = $false\n" });
    let mode = cfg.psreadline.edit_mode.get().map(|m| format!("{m:?}"));
    match mode {
        Some(m) => s.push_str(&format!("    $mode = {}\n", quote(&m))),
        None => s.push_str("    $mode = $null\n"),
    }
    s.push_str("    $options = [ordered]@{");
    let opts = options(cfg);
    if opts.is_empty() {
        s.push_str("}\n");
    } else {
        s.push('\n');
        for (k, v) in opts {
            s.push_str(&format!("        {k} = {v}\n"));
        }
        s.push_str("    }\n");
    }
    s.push_str("    $colors = [ordered]@{");
    let cols: Vec<(&str, String)> = TOKENS.iter().filter_map(|t| (t.get)(&cfg.psreadline_colors).get().map(|c| (t.name, color_value(c, pal, t.background)))).collect();
    if cols.is_empty() {
        s.push_str("}\n");
    } else {
        s.push('\n');
        for (k, v) in cols {
            s.push_str(&format!("        {k} = {v}\n"));
        }
        s.push_str("    }\n");
    }
    s.push_str("    $keys = [ordered]@{");
    let mut any_key = false;
    for r in recipes::CATALOG.iter().filter(|r| recipes::enabled(&cfg.psreadline_recipes, r.id)) {
        for (chord, h) in r.keys {
            if !any_key {
                s.push('\n');
                any_key = true;
            }
            match h {
                Handler::Function(f) => s.push_str(&format!("        {} = {}\n", quote(chord), quote(f))),
                Handler::Script(name, code) => s.push_str(&format!("        {} = @({}, {})\n", quote(chord), quote(name), code)),
            }
        }
    }
    s.push_str(if any_key { "    }\n" } else { "}\n" });
    // La tecla que cambia la vista: $null = la del perfil; '' = ninguna.
    match cfg.psreadline.prediction_key.get() {
        Some(k) => s.push_str(&format!("    $toggle = {}\n", quote(&chord(k).unwrap_or_default()))),
        None => s.push_str("    $toggle = $null\n"),
    }
    let omp = omp.map(|_| OMP.replace("\r\n", "\n"));
    let omp_step = if let Some(o) = &omp { o.trim_end_matches('\n') } else { "    # (el prompt de Etherm: sin uno, queda el del perfil)" };
    // (Con autocrlf, los .ps1 pueden llegar con CRLF: el archivo sale siempre con LF.)
    s.push_str(&RUNTIME.replace("\r\n", "\n").replace("    # @OMP@", omp_step));
    s.push_str("}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schemes::ETHEREON_NEOVIM;

    #[test]
    fn quoting() {
        assert_eq!(quote("abc"), "'abc'");
        assert_eq!(quote("it's"), "'it''s'");
        assert_eq!(quote("$HOME `n \"x\""), "'$HOME `n \"x\"'");
        assert_eq!(quote("a\u{2019}b"), "'a\u{2019}\u{2019}b'");
        assert_eq!(quote("l1\nl2"), "'l1\nl2'");
    }

    #[test]
    fn colors() {
        let p = ETHEREON_NEOVIM.palette();
        assert_eq!(color_value(&ColorRef::Rgb(0x123456), &p, false), "'#123456'");
        assert_eq!(color_value(&ColorRef::Rgba(0x123456, 0x80), &p, false), "'#123456'");
        assert_eq!(color_value(&ColorRef::Ansi(2), &p, false), "'#98c379'");
        assert_eq!(color_value(&ColorRef::Rgb(0x010203), &p, true), "([char]27 + '[48;2;1;2;3m')");
    }

    /// Cada token del registro esta una vez.
    #[test]
    fn tokens_cover_the_table() {
        assert_eq!(TOKENS.len(), PsReadLineColors::SETTINGS.len());
        let mut c = PsReadLineColors::default();
        c.type_name = Auto::Set(ColorRef::Fg);
        assert_eq!(TOKENS.iter().filter(|t| (t.get)(&c).get().is_some()).map(|t| t.name).collect::<Vec<_>>(), ["Type"]);
    }

    /// Las combinaciones de Etherm, como las escribe PSReadLine.
    #[test]
    fn chords() {
        assert_eq!(chord("Ctrl+F").as_deref(), Some("Ctrl+f"));
        assert_eq!(chord("Ctrl+Shift+F").as_deref(), Some("Ctrl+F"));
        assert_eq!(chord("Alt+Shift+RightArrow").as_deref(), Some("Alt+Shift+RightArrow"));
        assert_eq!(chord("f2").as_deref(), Some("F2"));
        assert_eq!(chord("none"), None);
        assert_eq!(chord("Ctrl+'"), None);
        assert_eq!(chord("Hyper+F"), None);
    }
}