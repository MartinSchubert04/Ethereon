//! El catalogo de atajos de PSReadLine que se pueden prender desde Etherm (`[psreadline.recipes]`).
//! Cada uno es fijo y revisado, sacado del `SamplePSReadLineProfile.ps1` de Microsoft (que viene con
//! PSReadLine): desde la interfaz no se escribe codigo de PowerShell, solo se elige de aca.
//!
//! Las funciones de PSReadLine van por nombre (`Set-PSReadLineKeyHandler -Function`); las que
//! necesitan codigo, como bloque de script tal cual el ejemplo, con los nombres de tipo completos
//! (el ejemplo usa `using namespace`, que en un archivo cargado con `.` no se puede poner en el medio).

use crate::config::sections::shell::PsReadLineRecipes;

/// Que hace una tecla.
pub enum Handler {
    /// Una funcion de PSReadLine.
    Function(&'static str),
    /// Nombre corto (lo que muestra `Get-PSReadLineKeyHandler`) y el bloque de script.
    Script(&'static str, &'static str),
}

pub struct Recipe {
    /// El nombre de la opcion en `[psreadline.recipes]`.
    pub id: &'static str,
    pub keys: &'static [(&'static str, Handler)],
}

const SMART_QUOTE: &str = r#"{
        param($key, $arg)
        $quote = $key.KeyChar
        $selectionStart = $null; $selectionLength = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetSelectionState([ref]$selectionStart, [ref]$selectionLength)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($selectionStart -ne -1) {
            [Microsoft.PowerShell.PSConsoleReadLine]::Replace($selectionStart, $selectionLength, $quote + $line.SubString($selectionStart, $selectionLength) + $quote)
            [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($selectionStart + $selectionLength + 2)
            return
        }
        $ast = $null; $tokens = $null; $parseErrors = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$ast, [ref]$tokens, [ref]$parseErrors, [ref]$null)
        $token = $null
        foreach ($t in $tokens) {
            if ($cursor -lt $t.Extent.StartOffset) { continue }
            if ($cursor -lt $t.Extent.EndOffset) {
                $token = $t
                $s = $t -as [System.Management.Automation.Language.StringExpandableToken]
                if ($s) { foreach ($n in $s.NestedTokens) { if ($cursor -ge $n.Extent.StartOffset -and $cursor -lt $n.Extent.EndOffset) { $token = $n } } }
                break
            }
        }
        $kind = [System.Management.Automation.Language.TokenKind]
        if ($token -is [System.Management.Automation.Language.StringToken] -and $token.Kind -ne $kind::Generic) {
            if ($token.Extent.StartOffset -eq $cursor) {
                [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$quote$quote ")
                [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1)
                return
            }
            if ($token.Extent.EndOffset -eq ($cursor + 1) -and $line[$cursor] -eq $quote) {
                [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1)
                return
            }
        }
        if ($null -eq $token -or $token.Kind -eq $kind::RParen -or $token.Kind -eq $kind::RCurly -or $token.Kind -eq $kind::RBracket) {
            if ($line[0..$cursor].Where{ $_ -eq $quote }.Count % 2 -eq 1) {
                [Microsoft.PowerShell.PSConsoleReadLine]::Insert($quote)
            } else {
                [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$quote$quote")
                [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1)
            }
            return
        }
        if ($token.Extent.StartOffset -eq $cursor) {
            if ($token.Kind -eq $kind::Generic -or $token.Kind -eq $kind::Identifier -or $token.Kind -eq $kind::Variable -or $token.TokenFlags.HasFlag([System.Management.Automation.Language.TokenFlags]::Keyword)) {
                $end = $token.Extent.EndOffset
                $len = $end - $cursor
                [Microsoft.PowerShell.PSConsoleReadLine]::Replace($cursor, $len, $quote + $line.SubString($cursor, $len) + $quote)
                [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($end + 2)
                return
            }
        }
        [Microsoft.PowerShell.PSConsoleReadLine]::Insert($quote)
    }"#;

const PAIRED_BRACES: &str = r#"{
        param($key, $arg)
        $close = switch ($key.KeyChar) { '(' { [char]')' } '{' { [char]'}' } '[' { [char]']' } }
        $selectionStart = $null; $selectionLength = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetSelectionState([ref]$selectionStart, [ref]$selectionLength)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($selectionStart -ne -1) {
            [Microsoft.PowerShell.PSConsoleReadLine]::Replace($selectionStart, $selectionLength, $key.KeyChar + $line.SubString($selectionStart, $selectionLength) + $close)
            [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($selectionStart + $selectionLength + 2)
        } else {
            [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$($key.KeyChar)$close")
            [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1)
        }
    }"#;

const CLOSE_BRACES: &str = r#"{
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($line[$cursor] -eq $key.KeyChar) { [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1) }
        else { [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$($key.KeyChar)") }
    }"#;

const SMART_BACKSPACE: &str = r#"{
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($cursor -gt 0) {
            $toMatch = $null
            if ($cursor -lt $line.Length) {
                switch ($line[$cursor]) { '"' { $toMatch = '"' } "'" { $toMatch = "'" } ')' { $toMatch = '(' } ']' { $toMatch = '[' } '}' { $toMatch = '{' } }
            }
            if ($null -ne $toMatch -and $line[$cursor - 1] -eq $toMatch) { [Microsoft.PowerShell.PSConsoleReadLine]::Delete($cursor - 1, 2) }
            else { [Microsoft.PowerShell.PSConsoleReadLine]::BackwardDeleteChar($key, $arg) }
        }
    }"#;

const SAVE_IN_HISTORY: &str = r#"{
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        [Microsoft.PowerShell.PSConsoleReadLine]::AddToHistory($line)
        [Microsoft.PowerShell.PSConsoleReadLine]::RevertLine()
    }"#;

const PARENTHESIZE: &str = r#"{
        param($key, $arg)
        $selectionStart = $null; $selectionLength = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetSelectionState([ref]$selectionStart, [ref]$selectionLength)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($selectionStart -ne -1) {
            [Microsoft.PowerShell.PSConsoleReadLine]::Replace($selectionStart, $selectionLength, '(' + $line.SubString($selectionStart, $selectionLength) + ')')
            [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($selectionStart + $selectionLength + 2)
        } else {
            [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0, $line.Length, '(' + $line + ')')
            [Microsoft.PowerShell.PSConsoleReadLine]::EndOfLine()
        }
    }"#;

const TOGGLE_QUOTES: &str = r#"{
        param($key, $arg)
        $ast = $null; $tokens = $null; $errors = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$ast, [ref]$tokens, [ref]$errors, [ref]$cursor)
        $change = $null
        for ($i = 0; $i -lt $tokens.Count; $i++) {
            $x = $tokens[$i].Extent
            if ($x.StartOffset -le $cursor -and $x.EndOffset -ge $cursor) {
                $change = $tokens[$i]
                if ($x.EndOffset -eq $cursor -and $i + 1 -lt $tokens.Count -and $tokens[$i + 1].Extent.StartOffset -eq $cursor) { $change = $tokens[$i + 1] }
                break
            }
        }
        if ($null -ne $change) {
            $text = $change.Extent.Text
            if ($text.Length -ge 2 -and $text[0] -eq '"' -and $text[-1] -eq '"') { $new = $text.Substring(1, $text.Length - 2) }
            elseif ($text.Length -ge 2 -and $text[0] -eq "'" -and $text[-1] -eq "'") { $new = '"' + $text.Substring(1, $text.Length - 2) + '"' }
            else { $new = "'" + $text + "'" }
            [Microsoft.PowerShell.PSConsoleReadLine]::Replace($change.Extent.StartOffset, $text.Length, $new)
        }
    }"#;

const EXPAND_ALIASES: &str = r#"{
        param($key, $arg)
        $ast = $null; $tokens = $null; $errors = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$ast, [ref]$tokens, [ref]$errors, [ref]$cursor)
        $shift = 0
        foreach ($token in $tokens) {
            if ($token.TokenFlags -band [System.Management.Automation.Language.TokenFlags]::CommandName) {
                $alias = $ExecutionContext.InvokeCommand.GetCommand($token.Extent.Text, 'Alias')
                if ($null -ne $alias -and $null -ne $alias.ResolvedCommandName) {
                    $len = $token.Extent.EndOffset - $token.Extent.StartOffset
                    [Microsoft.PowerShell.PSConsoleReadLine]::Replace($token.Extent.StartOffset + $shift, $len, $alias.ResolvedCommandName)
                    $shift += $alias.ResolvedCommandName.Length - $len
                }
            }
        }
    }"#;

pub static CATALOG: &[Recipe] = &[
    Recipe { id: "history_prefix_search", keys: &[("UpArrow", Handler::Function("HistorySearchBackward")), ("DownArrow", Handler::Function("HistorySearchForward"))] },
    Recipe { id: "menu_complete", keys: &[("Tab", Handler::Function("MenuComplete"))] },
    Recipe { id: "accept_word", keys: &[("Ctrl+RightArrow", Handler::Function("ForwardWord"))] },
    Recipe {
        id: "smart_pairs",
        keys: &[
            ("\"", Handler::Script("SmartInsertQuote", SMART_QUOTE)),
            ("'", Handler::Script("SmartInsertQuote", SMART_QUOTE)),
            ("(", Handler::Script("InsertPairedBraces", PAIRED_BRACES)),
            ("{", Handler::Script("InsertPairedBraces", PAIRED_BRACES)),
            ("[", Handler::Script("InsertPairedBraces", PAIRED_BRACES)),
            (")", Handler::Script("SmartCloseBraces", CLOSE_BRACES)),
            ("]", Handler::Script("SmartCloseBraces", CLOSE_BRACES)),
            ("}", Handler::Script("SmartCloseBraces", CLOSE_BRACES)),
            ("Backspace", Handler::Script("SmartBackspace", SMART_BACKSPACE)),
        ],
    },
    Recipe { id: "save_in_history", keys: &[("Alt+w", Handler::Script("SaveInHistory", SAVE_IN_HISTORY))] },
    Recipe { id: "parenthesize", keys: &[("Alt+(", Handler::Script("ParenthesizeSelection", PARENTHESIZE))] },
    Recipe { id: "toggle_quotes", keys: &[("Alt+'", Handler::Script("ToggleQuoteArgument", TOGGLE_QUOTES))] },
    Recipe { id: "expand_aliases", keys: &[("Alt+%", Handler::Script("ExpandAliases", EXPAND_ALIASES))] },
];

/// Si la receta `id` esta prendida.
pub fn enabled(r: &PsReadLineRecipes, id: &str) -> bool {
    match id {
        "history_prefix_search" => r.history_prefix_search,
        "menu_complete" => r.menu_complete,
        "accept_word" => r.accept_word,
        "smart_pairs" => r.smart_pairs,
        "save_in_history" => r.save_in_history,
        "parenthesize" => r.parenthesize,
        "toggle_quotes" => r.toggle_quotes,
        "expand_aliases" => r.expand_aliases,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::sections::shell::PsReadLineRecipes;

    /// Cada opcion de `[psreadline.recipes]` tiene su receta y al reves.
    #[test]
    fn catalog_matches_settings() {
        let keys: Vec<&str> = PsReadLineRecipes::SETTINGS.iter().map(|s| s.key.rsplit('.').next().unwrap()).collect();
        let ids: Vec<&str> = CATALOG.iter().map(|r| r.id).collect();
        assert_eq!(keys, ids);
        for s in PsReadLineRecipes::SETTINGS {
            let mut c = crate::config::Config::default();
            (s.set)(&mut c, &crate::config::Value::Bool(true)).unwrap();
            let id = s.key.rsplit('.').next().unwrap();
            assert!(enabled(&c.psreadline_recipes, id) && !enabled(&PsReadLineRecipes::default(), id), "{id}");
        }
        // Ninguna tecla repetida entre recetas.
        let mut seen = std::collections::HashSet::new();
        for r in CATALOG {
            for (k, _) in r.keys {
                assert!(seen.insert(*k), "tecla repetida {k}");
            }
        }
    }
}
