# Lo que el perfil de PowerShell del usuario (el del escritorio, i5-12600KF; Documents\PowerShell\
# Microsoft.PowerShell_profile.ps1) y athanor\splash.ps1 hacen para Etherm, copiado aca para poder
# rehacerlo (docs/etherm-perf.md, "Second machine"). No se corre tal cual: cada bloque va en el lugar
# que dice su comentario. Todo depende de TERM_PROGRAM=Etherm, asi que Windows Terminal, WezTerm,
# Ethereon y VS Code siguen igual. Respaldos de antes: *.bak-etherm al lado de cada archivo.
# (bench/profile-block.ps1 es el bloque del perfil de la notebook, otro perfil.)

# --- 1. Arriba, donde se limpiaba la pantalla ---
# Etherm (TERM_PROGRAM=Etherm) ya dibujo el splash antes de abrir la shell: limpiar lo borraria.
$interactive = -not [Console]::IsOutputRedirected
$etherm = $env:TERM_PROGRAM -eq 'Etherm'
if ($interactive -and -not $etherm) { Clear-Host }

# --- 2. Set-ShellTheme: Etherm usa el tema athanor ---
#   $isAthanor = ... -or $env:TERM_PROGRAM -eq 'Etherm' -or $env:WT_SESSION ...

# --- 3. Set-ShellTheme, en lugar de lanzar `oh-my-posh init` (Etherm, con -Defer) ---
# En Etherm no hay saludo que tape la espera de `oh-my-posh init` (~0,1 s): se usa la linea que
# imprimio otra sesion, que es siempre la misma salvo el id de sesion, con una copia del tema ya
# leido que oh-my-posh guarda por sesion (pwsh.<id>.omp.cache, al lado de su script; sin esa copia
# `print primary` no encuentra el tema y dibuja el de fabrica). Vale si es posterior al ultimo
# cambio del tema (asi editar el .omp.json la invalida) y estan los dos archivos. Despues del primer
# prompt se vuelve a generar en otro hilo (bloque 4), con una sesion que no dibuja prompts.
$cached = $null
if ($env:TERM_PROGRAM -eq 'Etherm' -and $Defer) {
    $cache = "$env:LOCALAPPDATA\etherm\omp-$poshTheme.txt"
    $global:__ompCacheRefresh = @{ Config = $config; Cache = $cache }
    try {
        $c = [IO.FileInfo]::new($cache); $cfg = [IO.FileInfo]::new($config)
        if ($c.Exists -and $cfg.Exists -and $c.LastWriteTimeUtc -gt $cfg.LastWriteTimeUtc) {
            $line = [IO.File]::ReadAllText($cache)
            if ($line -match '^\$env:POSH_SESSION_ID = "(?<id>[^"]+)";& ''(?<file>[^'']+)''\s*$' -and [IO.File]::Exists($Matches.file)) {
                $dir = [IO.Path]::GetDirectoryName($Matches.file)
                $id = [guid]::NewGuid()
                [IO.File]::Copy("$dir\pwsh.$($Matches.id).omp.cache", "$dir\pwsh.$id.omp.cache")
                $cached = "`$env:POSH_SESSION_ID = `"$id`";& '$($Matches.file)'"
            }
        }
    } catch {}
}
#   if (-not $cached) { <el Process.Start de oh-my-posh init de siempre> }
#   $global:__shellThemePending = @{ ...; Cached = $cached }
# Y en Complete-ShellTheme:
#   $initScript = $t.Cached     (antes: $null; si hay proceso, su salida la reemplaza)

# --- 4. Adentro de la accion de PowerShell.OnIdle (despues del primer prompt) ---
if ($global:__ompCacheRefresh) {
    $r = $global:__ompCacheRefresh
    $global:__ompCacheRefresh = $null
    $ps = [powershell]::Create()
    $null = $ps.AddScript({
        param($config, $cache)
        $line = (& oh-my-posh.exe init pwsh --config $config) -join ''
        if ($LASTEXITCODE -eq 0 -and $line -match "& '[^']+'\s*$") {
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($cache))
            [IO.File]::WriteAllText("$cache.$PID", $line.Trim())
            [IO.File]::Move("$cache.$PID", $cache, $true)
        }
    }).AddArgument($r.Config).AddArgument($r.Cache)
    $null = $ps.BeginInvoke()
}

# --- 5. Con los otros atajos de PSReadLine ---
# El Etherm de repuesto (etherm --resident) la manda al mostrarse si cambio el minuto: su prompt (y
# su hora) es de cuando se abrio.
if ($etherm) {
    Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F12' -ScriptBlock { [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt() }
}

# --- 6. El saludo: en Etherm no (el splash lo dibuja Etherm; `theme` si lo vuelve a mostrar) ---
if ($interactive -and -not $etherm) { Show-Greeting }

# --- splash.ps1: Etherm muestra el grabado con Sixel, como Windows Terminal ---
#   $term = ... elseif ($env:WT_SESSION -or ... -or $env:TERM_PROGRAM -eq 'Etherm') { 'wt' } ...

# --- 7. Al final del perfil: el bloque de Etherm (shell/hook.ps1) ---
# No se copia a mano: lo agrega "Connect to my profile" en los settings de Etherm (PSReadLine; o
# `etherm --connect-profile`), que muestra el cambio y deja el perfil de antes en un .bak-etherm-*;
# "Disconnect" (`etherm --disconnect-profile`) lo saca. Carga ~\.config\etherm\shell\etherm.ps1, el
# archivo que Etherm genera con las opciones de PSReadLine y del prompt (sin opciones no existe), y
# registra Ctrl+Alt+Shift+F11, que Etherm manda para volver a leerlo cuando cambian.