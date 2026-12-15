//! Lo que lee la shell: `[prompt]` (oh-my-posh), `[psreadline]` y sus subtablas.
//!
//! Todas llevan `apply SHELL`: al cambiar se
//! regenera `shell/etherm.ps1` (y `etherm.omp.json`) y las pestañas de PowerShell lo vuelven a leer
//! con la tecla de recarga (`crate::shell`). Casi todas son `Auto`: `"auto"` es "lo que ponga tu
//! perfil" (no se escribe nada para esa opcion), asi sin ninguna puesta la sesion es la de siempre.

use crate::config::schema::{choice, settings, Auto};
use crate::config::schemes::ColorRef;

choice! {
    /// De donde sale el prompt.
    pub enum Engine {
        Theme = "athanor" "Your oh-my-posh theme (athanor)",
        Custom = "custom" "Etherm's copy (shell\\prompt.omp.json)",
        File = "file" "An oh-my-posh config file (Prompt file)",
        Off = "off" "Off: PowerShell's own prompt, without oh-my-posh",
    }
}

choice! {
    /// `path` de oh-my-posh: como se muestra la carpeta.
    pub enum PathStyle {
        Full = "full" "Full path",
        Folder = "folder" "Folder name only",
        AgnosterShort = "agnoster_short" "Last folders (…/a/b)",
        Mixed = "mixed" "Short parents, full last folder",
        Letter = "letter" "First letter of each parent",
        Unique = "unique" "Shortest unique parents",
    }
}

choice! {
    pub enum PredictionSource {
        None = "none" "Off",
        History = "history" "History",
        Plugin = "plugin" "Plugins",
        HistoryAndPlugin = "history-and-plugin" "History and plugins",
    }
}

choice! {
    pub enum PredictionView {
        Inline = "inline" "Inline (gray text after the cursor)",
        List = "list" "List under the line",
    }
}

choice! {
    pub enum EditMode {
        Windows = "windows" "Windows",
        Emacs = "emacs" "Emacs",
        Vi = "vi" "Vi",
    }
}

choice! {
    /// Como se ve el modo de Vi (comando / insercion).
    pub enum ViIndicator {
        None = "none" "Nothing",
        Prompt = "prompt" "Prompt color",
        Cursor = "cursor" "Cursor size (console)",
        Etherm = "etherm" "Cursor shape: block in command mode, bar when inserting",
    }
}

choice! {
    pub enum BellStyle {
        None = "none" "None",
        Visual = "visual" "Visual",
        Audible = "audible" "Sound",
    }
}

choice! {
    pub enum HistorySave {
        Incrementally = "incrementally" "After each command",
        AtExit = "at-exit" "When the shell exits",
        Nothing = "nothing" "Never",
    }
}

settings! {
    /// [prompt]
    pub struct Prompt in prompt, section Prompt {
        engine: Engine = Engine::Theme, Kind::Choice(Engine::CHOICES), apply SHELL,
            "Prompt", "Your oh-my-posh theme stays untouched. Etherm's copy is made from it the first time you pick it (shell\\prompt.omp.json next to etherm.toml) and is yours to edit. A config file uses any oh-my-posh JSON you have (Prompt file). The options below apply on top of any of them. Off: PowerShell's plain PS C:\\folder> prompt, with Etherm's prompt marks.";
        config: String = String::new(), Kind::Path, apply SHELL,
            "Prompt file", "The oh-my-posh config used by \"An oh-my-posh config file\": a JSON theme, like the ones in oh-my-posh's themes folder. ~ and %VARIABLES% work. Edits to the file apply to open tabs. You can also drop the file on the window.", since "0.7.0";
        transient: Auto<String> = Auto::Preset, Kind::Text, apply SHELL,
            "Transient prompt", "After a command runs, its prompt is replaced by this short one (oh-my-posh template, e.g. \"❯ \"). Empty: off. auto: what the theme says.";
        newline: Auto<bool> = Auto::Preset, Kind::Bool, apply SHELL,
            "Blank line before the prompt", "auto: what the theme says.";
        right: bool = true, Kind::Bool, apply SHELL,
            "Right prompt", "The block on the right (exit code, duration, time).";
        symbol: Auto<String> = Auto::Preset, Kind::Text, apply SHELL,
            "Prompt symbol", "The last piece of the left prompt (athanor: \"❯ \"), as an oh-my-posh template. auto: the theme's.";
        path_style: Auto<PathStyle> = Auto::Preset, Kind::Choice(PathStyle::CHOICES), apply SHELL,
            "Folder", "How the current folder is shown. auto: the theme's.";
        time_format: Auto<String> = Auto::Preset, Kind::Text, apply SHELL,
            "Time format", "Go layout, like oh-my-posh: 15:04 (24 h), 3:04PM, 15:04:05. auto: the theme's.";
        git_fetch_status: Auto<bool> = Auto::Preset, Kind::Bool, apply SHELL,
            "Git: changed files", "Counts changed and staged files in the git segment; off is faster in big repositories. auto: the theme's.";
        console_title: Auto<String> = Auto::Preset, Kind::Text, apply SHELL,
            "Window title", "oh-my-posh template for the title the shell sets (e.g. \"{{ .Folder }}\"). auto: the theme's.";
    }

    /// [prompt.show]: que segmentos van. Los del tema (`true`) se pueden sacar; los demas se agregan
    /// con la plantilla de `shell::prompt::CATALOG`.
    pub struct PromptShow in prompt_show as "prompt.show", section Prompt {
        user: bool = true, Kind::Bool, apply SHELL,
            "User", "The session segment (user name; user@host over SSH).";
        path: bool = true, Kind::Bool, apply SHELL,
            "Folder", "The current folder.";
        git: bool = true, Kind::Bool, apply SHELL,
            "Git", "Branch, upstream and changes.";
        python: bool = true, Kind::Bool, apply SHELL,
            "Python", "Virtual environment and version, in Python folders.";
        node: bool = true, Kind::Bool, apply SHELL,
            "Node", "Node.js version, in Node folders.";
        status: bool = true, Kind::Bool, apply SHELL,
            "Exit code", "✗ and the code when the last command failed (right prompt).";
        duration: bool = true, Kind::Bool, apply SHELL,
            "Duration", "How long the last command took, over 2 s (right prompt).";
        time: bool = true, Kind::Bool, apply SHELL,
            "Time", "The clock (right prompt).";
        admin: bool = false, Kind::Bool, apply SHELL,
            "Administrator", "A shield when the shell runs as administrator.";
        os: bool = false, Kind::Bool, apply SHELL,
            "System", "The operating system's icon.";
        shell: bool = false, Kind::Bool, apply SHELL,
            "Shell", "The shell's name (pwsh).";
        dotnet: bool = false, Kind::Bool, apply SHELL,
            ".NET", "The .NET SDK version, in .NET folders.";
        go: bool = false, Kind::Bool, apply SHELL,
            "Go", "The Go version, in Go folders.";
        rust: bool = false, Kind::Bool, apply SHELL,
            "Rust", "The Rust version, in Rust folders.";
        docker: bool = false, Kind::Bool, apply SHELL,
            "Docker", "The Docker context, when it is not the default.";
        kubectl: bool = false, Kind::Bool, apply SHELL,
            "Kubernetes", "kubectl's context and namespace.";
        aws: bool = false, Kind::Bool, apply SHELL,
            "AWS", "The AWS profile and region.";
        az: bool = false, Kind::Bool, apply SHELL,
            "Azure", "The Azure subscription.";
        battery: bool = false, Kind::Bool, apply SHELL,
            "Battery", "Battery level, on a laptop (right prompt).";
        sysinfo: bool = false, Kind::Bool, apply SHELL,
            "Memory", "Memory in use (right prompt).";
    }

    /// [prompt.colors]: los colores con nombre del tema (`p:accent` en athanor.omp.json).
    pub struct PromptColors in prompt_colors as "prompt.colors", section Prompt {
        accent: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Accent", "The @, the git branch and the prompt symbol. auto: the theme's palette (athanor follows `theme`).";
        muted: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "User color", "The user name.";
        fg: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Folder color", "The folder.";
        dim: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Secondary", "\"on\", the duration and the time.";
        warn: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Changes", "The branch when there are uncommitted changes.";
        red: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Error", "The exit code and the symbol after a failed command.";
        green: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Languages", "Python and Node versions.";
        lime: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Ahead", "The branch when it has commits to push.";
        cyan: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Diverged", "The branch when it is both ahead and behind.";
    }

    /// [psreadline]
    pub struct PsReadLine in psreadline, section PsReadLine {
        prediction_source: Auto<PredictionSource> = Auto::Preset, Kind::Choice(PredictionSource::CHOICES), apply SHELL,
            "Predictions", "Where suggestions come from. auto: what your profile leaves (PSReadLine's default: history and plugins).";
        prediction_view: Auto<PredictionView> = Auto::Preset, Kind::Choice(PredictionView::CHOICES), apply SHELL,
            "Prediction view", "Inline: the rest of the command in gray, Right arrow accepts it. List: a dropdown of suggestions under the line. auto: what your profile leaves (inline).";
        prediction_key: Auto<String> = Auto::Preset, Kind::Combo, apply SHELL,
            "Switch view key", "Switches between inline and list while typing (F2 does it too). auto: your profile's (Ctrl+F); none: no key. Setting a key moves your profile's switch to it.";
        edit_mode: Auto<EditMode> = Auto::Preset, Kind::Choice(EditMode::CHOICES), apply SHELL,
            "Edit mode", "Key bindings: Windows, Emacs or Vi. Your profile's own keys (Ctrl+F, oh-my-posh's) and the recipes below stay.";
        vi_indicator: Auto<ViIndicator> = Auto::Preset, Kind::Choice(ViIndicator::CHOICES), apply SHELL,
            "Vi mode indicator", "How the Vi mode shows (only in Vi edit mode).";
        bell: Auto<BellStyle> = Auto::Preset, Kind::Choice(BellStyle::CHOICES), apply SHELL,
            "Bell", "What PSReadLine does on an error (e.g. backspace at the start of the line). auto: your profile's (sound).";
        show_tooltips: Auto<bool> = Auto::Preset, Kind::Bool, apply SHELL,
            "Completion tooltips", "Shows the description of the selected completion.";
        completion_query_items: Auto<u32> = Auto::Preset, Kind::Int { min: 1, max: 10000, step: 10, unit: "items" }, apply SHELL,
            "Ask before listing", "With more completions than this, PSReadLine asks before showing them all.";
        word_delimiters: Auto<String> = Auto::Preset, Kind::Text, apply SHELL,
            "Word delimiters", "Characters that end a word for Ctrl+Left / Ctrl+Backspace.";
        history_max: Auto<u32> = Auto::Preset, Kind::Int { min: 100, max: 1000000, step: 1000, unit: "lines" }, apply SHELL,
            "History size", "How many commands PSReadLine keeps.";
        history_no_duplicates: Auto<bool> = Auto::Preset, Kind::Bool, apply SHELL,
            "No duplicates in history search", "Up arrow skips repeated commands.";
        history_cursor_to_end: Auto<bool> = Auto::Preset, Kind::Bool, apply SHELL,
            "Cursor to the end in history search", "With prefix search, the cursor goes to the end of each recalled line.";
        history_case_sensitive: Auto<bool> = Auto::Preset, Kind::Bool, apply SHELL,
            "Case-sensitive history search", "Up / Down and Ctrl+R tell upper and lower case apart.";
        history_save: Auto<HistorySave> = Auto::Preset, Kind::Choice(HistorySave::CHOICES), apply SHELL,
            "Save history", "When commands are written to the history file.";
        history_ignore: String = String::new(), Kind::Regex, apply SHELL,
            "Don't save lines matching", "A .NET regular expression; matching commands are not saved to history (e.g. password|secret|token|apikey). Empty: save everything.";
    }

    /// [psreadline.colors]: un color por token. `auto`: el que pone tu perfil (o el de PSReadLine).
    pub struct PsReadLineColors in psreadline_colors as "psreadline.colors", section PsReadLine {
        default: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Text", "Tokens without a color of their own.";
        command: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Command", "Get-ChildItem, git, ls.";
        parameter: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Parameter", "-Path, -Recurse.";
        string: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "String", "'text' and \"text\".";
        variable: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Variable", "$HOME, $_.";
        operator: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Operator", "| -gt = +.";
        number: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Number", "42, 1MB.";
        keyword: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Keyword", "foreach, if, function.";
        member: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Member", ".Length, ::Now.";
        type_name: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Type", "[int], [IO.File].";
        comment: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Comment", "# notes.";
        error: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Error", "Text that does not parse (an unclosed quote).";
        emphasis: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Emphasis", "The match while searching history (Ctrl+R).";
        selection: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Selection", "Background of selected text (Shift+arrows).";
        continuation_prompt: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Continuation prompt", "The >> of a command that goes on in the next line.";
        inline_prediction: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "Inline prediction", "The suggestion after the cursor.";
        list_prediction: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "List prediction", "The > marker of each suggestion in the list view.";
        list_prediction_selected: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "List selection", "Background of the chosen suggestion in the list view.";
        list_prediction_tooltip: Auto<ColorRef> = Auto::Preset, Kind::Color, apply SHELL,
            "List tooltip", "The description next to a suggestion in the list view.";
    }

    /// [psreadline.recipes]: atajos de un catalogo revisado (`shell::recipes`), sacados del
    /// SamplePSReadLineProfile.ps1 de Microsoft.
    pub struct PsReadLineRecipes in psreadline_recipes as "psreadline.recipes", section PsReadLine {
        history_prefix_search: bool = false, Kind::Bool, apply SHELL,
            "History prefix search", "Up / Down recall only commands that start with what is typed.";
        menu_complete: bool = false, Kind::Bool, apply SHELL,
            "Completion menu on Tab", "Tab shows every completion in a menu to pick from, instead of cycling.";
        accept_word: bool = false, Kind::Bool, apply SHELL,
            "Accept a suggestion word by word", "Ctrl+Right takes the next word of the inline suggestion.";
        smart_pairs: bool = false, Kind::Bool, apply SHELL,
            "Smart quotes and brackets", "Typing ( [ { ' \" inserts the pair, typing the closer skips over it, Backspace deletes both.";
        save_in_history: bool = false, Kind::Bool, apply SHELL,
            "Save line without running", "Alt+W saves the line in history and clears it.";
        parenthesize: bool = false, Kind::Bool, apply SHELL,
            "Parenthesize", "Alt+( wraps the selection, or the whole line, in parentheses.";
        toggle_quotes: bool = false, Kind::Bool, apply SHELL,
            "Toggle quotes", "Alt+' cycles the argument under the cursor through 'single', \"double\" and no quotes.";
        expand_aliases: bool = false, Kind::Bool, apply SHELL,
            "Expand aliases", "Alt+% replaces aliases on the line with the full command (ls -> Get-ChildItem).";
    }
}
