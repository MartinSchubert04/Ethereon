# >>> etherm >>>
# Etherm: las opciones de PSReadLine y del prompt que se eligen en Etherm (Ctrl+,) estan en un archivo
# que genera Etherm (~\.config\etherm\shell\etherm.ps1; sin opciones no existe). Ctrl+Alt+Shift+F11,
# que manda Etherm cuando cambian, lo vuelve a leer. Lo agrego "Connect to my profile" de Etherm (el
# perfil de antes quedo en un .bak-etherm-*); "Disconnect" lo saca. Fuera de Etherm no hace nada.
if ($env:TERM_PROGRAM -eq 'Etherm') {
    $global:__ethermPs1 = if ($env:ETHERM_CONFIG_DIR) { "$env:ETHERM_CONFIG_DIR\shell\etherm.ps1" } else { "$HOME\.config\etherm\shell\etherm.ps1" }
    Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F11' -ScriptBlock {
        $global:__ethermNow = 1
        try { if ([IO.File]::Exists($global:__ethermPs1)) { . $global:__ethermPs1 } } finally { $global:__ethermNow = $null }
        [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt()
    }
    if ([IO.File]::Exists($global:__ethermPs1)) { . $global:__ethermPs1 }
}
# <<< etherm <<<
