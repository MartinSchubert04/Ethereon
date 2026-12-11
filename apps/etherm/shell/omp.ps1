    # 1. El prompt de Etherm (shell/omp.ps1; solo esta si hay uno): oh-my-posh con su config. Como el
    #    perfil en Etherm, sin esperar a `oh-my-posh init` (~0,1 s): se usa la linea que dejo una sesion
    #    anterior (omp-etherm.txt) con una copia de su cache de sesion. Si no hay o es mas vieja que la
    #    config, se genera una vez.
    if ($omp) {
        if ($e.Omp -ne $omp.Id -or $e.Session -ne $env:POSH_SESSION_ID) {
            $config = $omp.Path
            $cache = "$env:LOCALAPPDATA\etherm\omp-etherm.txt"
            $run = $null
            foreach ($try in 0, 1) {
                try {
                    $c = [IO.FileInfo]::new($cache); $f = [IO.FileInfo]::new($config)
                    if ($c.Exists -and $f.Exists -and $c.LastWriteTimeUtc -gt $f.LastWriteTimeUtc) {
                        $t = [IO.File]::ReadAllLines($cache)
                        if ($t.Count -eq 2 -and $t[0] -eq $config -and $t[1] -match '^\$env:POSH_SESSION_ID = "(?<id>[^"]+)";& ''(?<file>[^'']+)''\s*$' -and [IO.File]::Exists($Matches.file)) {
                            $dir = [IO.Path]::GetDirectoryName($Matches.file)
                            $id = [guid]::NewGuid()
                            [IO.File]::Copy("$dir\pwsh.$($Matches.id).omp.cache", "$dir\pwsh.$id.omp.cache")
                            $run = @("$id", $Matches.file)
                            break
                        }
                    }
                } catch {}
                if ($try -eq 0) {
                    # Una sesion que no dibuja prompts, solo para la linea (asi su cache no cambia mientras se copia).
                    try {
                        $line = (& oh-my-posh.exe init pwsh --config $config) -join ''
                        if ($LASTEXITCODE -eq 0 -and $line -match "& '[^']+'\s*$") {
                            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($cache))
                            [IO.File]::WriteAllText("$cache.$PID", "$config`n$($line.Trim())")
                            [IO.File]::Move("$cache.$PID", $cache, $true)
                        }
                    } catch {}
                }
            }
            if ($run) {
                $env:POSH_SESSION_ID = $run[0]
                $code = [IO.File]::ReadAllText($run[1])
                # Al arrancar, el prompt de continuacion lo pide el OnIdle del perfil (ver su Complete-ShellTheme).
                $secondary = 'Set-PSReadLineOption -ContinuationPrompt ((Invoke-Utf8Posh @("print", "secondary", "--shell=$script:ShellName")) -join "`n")'
                if ($global:__ompSecondary -and $code.Contains($secondary)) { $code = $code.Replace($secondary, '') }
                & ([scriptblock]::Create($code)) | Out-Null
            } else {
                try { oh-my-posh init pwsh --config $config | Invoke-Expression | Out-Null } catch {}
            }
            $e.Omp = $omp.Id
            $e.Session = $env:POSH_SESSION_ID
        }
    }
