# >>> etherm-perf: arranque mas rapido (docs/etherm-perf.md en Ethereon, rama etherm-perf). Borrar
# este bloque (hasta "<<< etherm-perf") lo deshace; con el archivo %LOCALAPPDATA%\etherm-perf\off no
# hace nada (para medir el perfil original).
# 1. `oh-my-posh init pwsh` abre oh-my-posh.exe dos veces (250-400 ms cada una con el antivirus): una
#    para imprimir una linea que es siempre la misma salvo el id de sesion y otra, dentro del script
#    que esa linea carga, para el prompt de continuacion (`>>`), que tambien es siempre el mismo. Se
#    guarda una copia del script con ese prompt ya escrito y la linea, por tema y paleta, en
#    %LOCALAPPDATA%\etherm-perf, y se reusan con un id nuevo. Despues del primer prompt, en otro hilo,
#    se vuelven a generar para la proxima sesion (por si se actualizo oh-my-posh). No guarda nada
#    secreto: un id al azar, rutas y el texto del prompt de continuacion.
# 2. `chcp 65001` abre chcp.com (~100 ms) para lo que [Console]::InputEncoding y OutputEncoding ya
#    hicieron (las dos llaman a SetConsoleCP / SetConsoleOutputCP). Solo se saltea ese caso.
# 3. En Etherm, Ctrl+Alt+Shift+F12 vuelve a dibujar el prompt: el Etherm de repuesto (etherm
#    --resident) la manda al mostrarse, porque su prompt (y su hora) es de cuando se abrio.
if (-not (Test-Path "$env:LOCALAPPDATA\etherm-perf\off")) {
    # Genera la linea y la copia del script; devuelve la linea.
    $global:EthermPerfOmp = {
        param($exe, $config, $cache)
        $line = (& $exe init pwsh --config $config) -join ''
        if ($LASTEXITCODE -ne 0 -or $line -notmatch "& '([^']+)'\s*$") { return }
        $script = $Matches[1]
        $src = [IO.File]::ReadAllText($script)
        $call = 'Set-PSReadLineOption -ContinuationPrompt ((Invoke-Utf8Posh @("print", "secondary", "--shell=$script:ShellName")) -join "`n")'
        if ($src.Contains($call)) {
            $second = (& $exe print secondary --shell=pwsh --config $config) -join "`n"
            if ($LASTEXITCODE -eq 0) {
                $b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($second))
                $copy = [IO.Path]::ChangeExtension($cache, '.ps1')
                [IO.File]::WriteAllText("$copy.$PID", $src.Replace($call, "Set-PSReadLineOption -ContinuationPrompt ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('$b64')))"), [Text.UTF8Encoding]::new($true))
                [IO.File]::Move("$copy.$PID", $copy, $true)
                $line = $line.Replace("& '$script'", "& '$copy'")
            }
        }
        [IO.File]::WriteAllText("$cache.$PID", $line)
        [IO.File]::Move("$cache.$PID", $cache, $true)
        $line
    }
    function global:oh-my-posh {
        $exe = "$env:LOCALAPPDATA\Microsoft\WindowsApps\oh-my-posh.exe"
        if (-not (Test-Path $exe)) { $exe = (Get-Command oh-my-posh.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source }
        if ($args.Count -ne 4 -or $args[0] -ne 'init' -or $args[1] -ne 'pwsh' -or $args[2] -ne '--config') { return & $exe @args }
        $config = "$($args[3])"
        $dir = "$env:LOCALAPPDATA\etherm-perf"
        $cache = Join-Path $dir ("omp-" + [IO.Path]::GetFileNameWithoutExtension($config) + "-$env:ATHANOR_PALETTE.txt")
        # Vale si es posterior al ultimo cambio del tema y el script que carga sigue estando.
        $c = Get-Item -LiteralPath $cache -ErrorAction SilentlyContinue
        $t = Get-Item -LiteralPath $config -ErrorAction SilentlyContinue
        $line = if ($c -and $t -and $c.LastWriteTimeUtc -gt $t.LastWriteTimeUtc) { [IO.File]::ReadAllText($cache) }
        if ($line -match "& '([^']+)'\s*$" -and (Test-Path -LiteralPath $Matches[1])) {
            # Para la proxima sesion, en otro hilo, cuando esta ya esta libre.
            $global:EthermPerfOmpArgs = @($exe, $config, $cache)
            $null = Register-EngineEvent PowerShell.OnIdle -MaxTriggerCount 1 -Action {
                $ps = [powershell]::Create()
                $null = $ps.AddScript($global:EthermPerfOmp.ToString())
                foreach ($a in $global:EthermPerfOmpArgs) { $null = $ps.AddArgument($a) }
                $null = $ps.BeginInvoke()
            }
        } else {
            $null = New-Item -ItemType Directory -Force $dir
            $line = try { & $global:EthermPerfOmp $exe $config $cache } catch { $null }
            if (-not $line) { return & $exe @args }
        }
        $line -replace 'POSH_SESSION_ID = "[^"]*"', "POSH_SESSION_ID = `"$([guid]::NewGuid())`""
    }
    if ($env:TERM_PROGRAM -eq 'Etherm') {
        Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F12' -ScriptBlock { [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt() }
    }
    function global:chcp {
        Remove-Item function:global:chcp
        if ($args.Count -eq 1 -and "$($args[0])" -eq '65001' -and [Console]::OutputEncoding.CodePage -eq 65001 -and [Console]::InputEncoding.CodePage -eq 65001) { return }
        chcp.com @args
    }
}
# <<< etherm-perf

