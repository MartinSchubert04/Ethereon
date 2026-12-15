# Generado por Etherm (etherm.toml: [psreadline], [prompt]). Etherm lo reescribe: las opciones se
# cambian en Etherm (Ctrl+,) o en etherm.toml, no aca. Lo carga el bloque "etherm" del perfil de
# PowerShell, solo dentro de Etherm; Ctrl+Alt+Shift+F11 lo vuelve a cargar.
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
& {
    $omp = $null
    $plain = $false
    $mode = $null
    $options = [ordered]@{
        PredictionSource = 'HistoryAndPlugin'
        BellStyle = 'Visual'
        ShowToolTips = $false
        CompletionQueryItems = 50
        HistorySearchCursorMovesToEnd = $true
        HistorySearchCaseSensitive = $false
        HistorySaveStyle = 'SaveAtExit'
    }
    $colors = [ordered]@{
        Default = '#a77fdc'
        Command = '#a77fdc'
        Parameter = '#a77fdc'
        String = '#a77fdc'
        Variable = '#a77fdc'
        Operator = '#a77fdc'
        Number = '#a77fdc'
        Keyword = '#a77fdc'
        Member = '#a77fdc'
        Type = '#a77fdc'
        Comment = '#a77fdc'
        Error = '#a77fdc'
        Emphasis = '#a77fdc'
        Selection = ([char]27 + '[48;2;167;127;220m')
        ContinuationPrompt = '#a77fdc'
        InlinePrediction = '#a77fdc'
        ListPrediction = '#a77fdc'
        ListPredictionSelected = ([char]27 + '[48;2;167;127;220m')
        ListPredictionTooltip = '#a77fdc'
    }
    $keys = [ordered]@{
        'UpArrow' = 'HistorySearchBackward'
        'DownArrow' = 'HistorySearchForward'
        'Tab' = 'MenuComplete'
        'Ctrl+RightArrow' = 'ForwardWord'
        '"' = @('SmartInsertQuote', {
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
    })
        '''' = @('SmartInsertQuote', {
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
    })
        '(' = @('InsertPairedBraces', {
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
    })
        '{' = @('InsertPairedBraces', {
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
    })
        '[' = @('InsertPairedBraces', {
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
    })
        ')' = @('SmartCloseBraces', {
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($line[$cursor] -eq $key.KeyChar) { [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1) }
        else { [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$($key.KeyChar)") }
    })
        ']' = @('SmartCloseBraces', {
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($line[$cursor] -eq $key.KeyChar) { [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1) }
        else { [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$($key.KeyChar)") }
    })
        '}' = @('SmartCloseBraces', {
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        if ($line[$cursor] -eq $key.KeyChar) { [Microsoft.PowerShell.PSConsoleReadLine]::SetCursorPosition($cursor + 1) }
        else { [Microsoft.PowerShell.PSConsoleReadLine]::Insert("$($key.KeyChar)") }
    })
        'Backspace' = @('SmartBackspace', {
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
    })
        'Alt+w' = @('SaveInHistory', {
        param($key, $arg)
        $line = $null; $cursor = $null
        [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$line, [ref]$cursor)
        [Microsoft.PowerShell.PSConsoleReadLine]::AddToHistory($line)
        [Microsoft.PowerShell.PSConsoleReadLine]::RevertLine()
    })
        'Alt+(' = @('ParenthesizeSelection', {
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
    })
        'Alt+''' = @('ToggleQuoteArgument', {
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
    })
        'Alt+%' = @('ExpandAliases', {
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
    })
    }
    $toggle = $null
    # --- Lo fijo (apps/etherm/shell/runtime.ps1): aplica lo de arriba y deshace lo que ya no esta ---
    # Corre despues del perfil y toca solo lo que se eligio en Etherm. $global:__etherm recuerda, por
    # sesion, el valor que tenia cada cosa antes de que Etherm la tocara (el de tu perfil): cuando una
    # opcion vuelve a "auto", vuelve ese valor.
    $e = $global:__etherm
    if (-not $e) { $e = $global:__etherm = @{ Base = @{}; Colors = @{}; Keys = @{}; Omp = $null; Session = $null } }
    # El `theme` del perfil (athanor): su Complete-ShellTheme, la segunda mitad de Set-ShellTheme, pone
    # los colores y el prompt del tema encima de los de Etherm. Se envuelve una vez por sesion: antes
    # vuelven los colores que Etherm habia tapado (asi los del tema nuevo quedan como los del perfil,
    # los que vuelven con "auto") y despues se carga de nuevo este archivo. Sin esa funcion, nada.
    if (-not $e.Theme -and ($f = ${function:global:Complete-ShellTheme})) {
        $e.Theme = $f
        ${function:global:Complete-ShellTheme} = {
            $e = $global:__etherm
            $again = -not $e.Busy -and $global:__shellThemePending
            if ($again) {
                $o = [Microsoft.PowerShell.PSConsoleReadLine]::GetOptions()
                foreach ($k in @($e.Colors.Keys)) { $o.$(if ($k -eq 'Default') { 'DefaultTokenColor' } else { "${k}Color" }) = $e.Colors[$k] }
                $e.Colors.Clear()
                $e.Omp = $null
            }
            & $e.Theme @args
            if ($again -and [IO.File]::Exists($global:__ethermPs1)) { . $global:__ethermPs1 }
        }
    }
    $o = [Microsoft.PowerShell.PSConsoleReadLine]::GetOptions()
    # Lo que hace hoy una tecla: el nombre de una funcion de PSReadLine, @(nombre, descripcion,
    # scriptblock) si es un atajo propio (del perfil, de oh-my-posh) o '' si no hace nada. El
    # scriptblock de un atajo propio no es publico: se lee de la tabla de PSReadLine (si cambiara en
    # otra version, al deshacer la tecla queda libre).
    $now = {
        param($chord, $h)
        if (-not $h) { try { $h = @([Microsoft.PowerShell.PSConsoleReadLine]::GetKeyHandlers([string[]]$chord))[0] } catch {} }
        if (-not $h -or -not $h.Function) { return '' }
        if ($h.Group -ne 'Custom') { return "$($h.Function)" }
        $sb = $null
        try {
            $t = [Microsoft.PowerShell.PSConsoleReadLine]
            $r = $t.GetField('_singleton', [Reflection.BindingFlags]'NonPublic,Static').GetValue($null)
            foreach ($kv in $t.GetField('_dispatchTable', [Reflection.BindingFlags]'NonPublic,Instance').GetValue($r).GetEnumerator()) {
                if ("$($kv.Key)" -eq $h.Key) { $sb = $kv.Value.ScriptBlock; break }
            }
        } catch {}
        if ($sb) { , @("$($h.Function)", "$($h.Description)", $sb) } else { '' }
    }
    # Pone una tecla: una funcion, '' (libre), @(nombre, scriptblock) o lo que devolvio $now.
    $bind = {
        param($chord, $v)
        if ($v -is [string]) {
            if ($v) { Set-PSReadLineKeyHandler -Chord $chord -Function $v } else { Remove-PSReadLineKeyHandler -Chord $chord }
        } elseif ($v.Count -eq 3) {
            Set-PSReadLineKeyHandler -Chord $chord -BriefDescription $v[0] -Description $v[1] -ScriptBlock $v[2]
        } else {
            Set-PSReadLineKeyHandler -Chord $chord -BriefDescription $v[0] -ScriptBlock $v[1]
        }
    }

    # 0. Sin oh-my-posh (`[prompt] engine = "off"`): se descarga su modulo (eso devuelve el prompt de
    #    PowerShell y las teclas que tomo, Enter, Ctrl+c, Espacio) y queda PS C:\carpeta>, con las
    #    marcas que mandaba oh-my-posh: OSC 133 (A, B, D;codigo; C al aceptar la linea) y la carpeta
    #    (OSC 9;9). Se mira cada vez: `theme` vuelve a cargar oh-my-posh. Al sacarlo, vuelve el prompt
    #    del perfil (o el de Etherm, mas abajo).
    if ($plain) {
        if (-not $e.Plain) { $e.Plain = @{ ReadLine = ${function:global:PSConsoleHostReadLine} } }
        if (Get-Module oh-my-posh-core) { Remove-Module oh-my-posh-core -Force -ErrorAction Ignore }
        $e.Omp = $null
        ${function:global:prompt} = {
            $code = if ($?) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { 1 }
            $esc = [char]27; $bel = [char]7
            $loc = $executionContext.SessionState.Path.CurrentLocation
            $s = ''
            if ($global:__ethermRan) { $s += "$esc]133;D;$code$bel" }
            $global:__ethermRan = $false
            if ($loc.Provider.Name -eq 'FileSystem') { $s += "$esc]9;9;`"$($loc.ProviderPath)`"$bel" }
            "$s$esc]133;A${bel}PS $loc$('>' * ($nestedPromptLevel + 1)) $esc]133;B$bel"
        }
        if ($e.Plain.ReadLine) {
            ${function:global:PSConsoleHostReadLine} = {
                $line = & $global:__etherm.Plain.ReadLine
                $global:__ethermRan = $true
                [Console]::Write("$([char]27)]133;C$([char]7)")
                $line
            }
        }
    } elseif ($e.Plain) {
        if ($e.Plain.ReadLine) { ${function:global:PSConsoleHostReadLine} = $e.Plain.ReadLine }
        $e.Plain = $null
        if (-not $omp -and (Test-Path Function:\Set-ShellTheme)) { $e.Busy = 1; try { $null = Set-ShellTheme } finally { $e.Busy = $null } }
    }

    # (el prompt de Etherm: sin uno, queda el del perfil)
    if (-not $omp -and $e.Omp) {
        # Vuelve el prompt del perfil (con sus colores; los de Etherm se ponen de nuevo abajo).
        $e.Omp = $null
        if (Test-Path Function:\Set-ShellTheme) { $e.Busy = 1; try { $null = Set-ShellTheme } finally { $e.Busy = $null } }
    }

    # 2. El modo de edicion: cambiarlo borra todos los atajos. Los propios (los del perfil, como Ctrl+f
    #    y Ctrl+Alt+Shift+F12, los de oh-my-posh y los de Etherm) se vuelven a poner; lo que tenian
    #    antes las teclas de las recetas se vuelve a leer en el modo nuevo (paso 5).
    if ($mode -and -not $e.Base.Contains('EditMode')) { $e.Base['EditMode'] = "$($o.EditMode)" }
    $want = if ($mode) { $mode } else { $e.Base['EditMode'] }
    if (-not $mode) { $e.Base.Remove('EditMode') }
    if ($want -and "$($o.EditMode)" -ne $want) {
        $own = [ordered]@{}
        foreach ($h in [Microsoft.PowerShell.PSConsoleReadLine]::GetKeyHandlers()) {
            if ($h.Group -eq 'Custom' -and -not $e.Keys.Contains($h.Key)) { $v = & $now $h.Key $h; if ($v -isnot [string]) { $own[$h.Key] = $v } }
        }
        Set-PSReadLineOption -EditMode $want
        foreach ($c in $own.Keys) { & $bind $c $own[$c] }
        foreach ($c in @($e.Keys.Keys)) { if ($e.Keys[$c] -is [string]) { $e.Keys.Remove($c) } }
    }

    # 3. Opciones.
    $set = @{}
    foreach ($k in $options.Keys) {
        if (-not $e.Base.Contains($k)) { $e.Base[$k] = $o.$k }
        $set[$k] = $options[$k]
    }
    foreach ($k in @($e.Base.Keys)) {
        if ($k -ne 'EditMode' -and -not $options.Contains($k)) { $set[$k] = $e.Base[$k]; $e.Base.Remove($k) }
    }
    if ($set.Count) {
        try { Set-PSReadLineOption @set -ErrorAction Stop }
        catch { foreach ($k in $set.Keys) { $one = @{ $k = $set[$k] }; try { Set-PSReadLineOption @one -ErrorAction Stop } catch {} } }
    }

    # 4. Colores, uno por uno sobre los del perfil (la propiedad de Default es DefaultTokenColor).
    foreach ($k in $colors.Keys) {
        $p = if ($k -eq 'Default') { 'DefaultTokenColor' } else { "${k}Color" }
        if (-not $e.Colors.Contains($k)) { $e.Colors[$k] = $o.$p }
        $o.$p = $colors[$k]
    }
    foreach ($k in @($e.Colors.Keys)) {
        if (-not $colors.Contains($k)) {
            $p = if ($k -eq 'Default') { 'DefaultTokenColor' } else { "${k}Color" }
            $o.$p = $e.Colors[$k]
            $e.Colors.Remove($k)
        }
    }

    # 5. Atajos (las recetas y la tecla de la vista de predicciones). Al sacar uno, la tecla vuelve a
    #    lo que hacia antes (una funcion de PSReadLine o el atajo de tu perfil).
    if ($null -ne $toggle) {
        # La tecla de la vista se mueve: el atajo del perfil que cambia PredictionViewStyle (Ctrl+f)
        # queda libre (o, si ya lo estaba por Etherm, sigue asi) y la nueva hace lo mismo que F2.
        $was = @($e.Keys.Keys | Where-Object { $e.Keys[$_] -isnot [string] -and "$($e.Keys[$_][2])" -match 'PredictionViewStyle' })
        foreach ($h in [Microsoft.PowerShell.PSConsoleReadLine]::GetKeyHandlers()) {
            if ($h.Group -eq 'Custom' -and $h.Key -notin $was) { $v = & $now $h.Key $h; if ($v -isnot [string] -and "$($v[2])" -match 'PredictionViewStyle') { $was += $h.Key } }
        }
        foreach ($c in $was) { if ($c -ne $toggle) { $keys[$c] = '' } }
        if ($toggle) { $keys[$toggle] = 'SwitchPredictionView' }
    }
    # Sin oh-my-posh: si alguna tecla todavia la tiene (un perfil que lo cargo de nuevo), vuelve a la
    # funcion de PSReadLine; al volver oh-my-posh, la recupera como cualquier otra.
    if ($plain) {
        $std = @{ 'Enter' = 'AcceptLine'; 'Ctrl+c' = 'CopyOrCancelLine'; 'Spacebar' = 'SelfInsert' }
        $mine = @($e.Keys.Keys | Where-Object { $e.Keys[$_] -isnot [string] -and "$($e.Keys[$_][0])" -like 'OhMyPosh*' })
        foreach ($h in [Microsoft.PowerShell.PSConsoleReadLine]::GetKeyHandlers()) {
            if ($h.Group -eq 'Custom' -and "$($h.Function)" -like 'OhMyPosh*') { $mine += $h.Key }
        }
        foreach ($c in $mine) { if (-not $keys.Contains($c)) { $keys[$c] = if ($std.Contains($c)) { $std[$c] } else { '' } } }
    }
    foreach ($c in $keys.Keys) {
        if (-not $e.Keys.Contains($c)) { $e.Keys[$c] = & $now $c }
        & $bind $c $keys[$c]
    }
    foreach ($c in @($e.Keys.Keys)) {
        if (-not $keys.Contains($c)) { & $bind $c $e.Keys[$c]; $e.Keys.Remove($c) }
    }
}
