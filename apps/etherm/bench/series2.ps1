# La serie de la segunda PC de docs/etherm-perf.md: N vueltas intercaladas de cada variante, una
# linea JSON por corrida en $Out (ver examples/startbench.rs); analyze.py saca medianas y p90.
#
#   pwsh -NoProfile -File series2.ps1 -Runs 10 -Out final2.jsonl -Bin <carpeta con etherm.exe, OpenConsole,
#        conpty.dll y startbench.exe> -Base <carpeta con el etherm v0.2.0>
#
# Variantes (todas con el perfil real del usuario):
# - wt: Windows Terminal en un escritorio aparte (`--desktop`), para que nunca aparezca delante del
#   usuario. Solo si no hay ningun WindowsTerminal.exe abierto: con uno abierto, `wt -w new` abre la
#   ventana en ese proceso, en el escritorio del usuario.
# - etherm-020: Etherm v0.2.0 sin repuesto.
# - etherm-gpu: este Etherm sin repuesto, con la placa de video desde el principio (ETHERM_WARP=0).
# - etherm: este Etherm sin repuesto (primer cuadro con WARP).
# - spare: `etherm --reuse` con el repuesto esperando (t0 = antes de CreateProcess del cliente).
# - hotkey: el repuesto recibe WM_HOTKEY (t0 = antes de PostMessage; ver docs/etherm-perf.md).
# Todo Etherm corre con ETHERM_TEST=1: al fondo de las ventanas y sin tomar el foco.
param([int]$Runs = 10, [string]$Out, [string]$Bin, [string]$Base)

$bench = "$Bin\startbench.exe"
$prompt = "prompt=$([char]0x276F) "
$trace = Join-Path (Split-Path $Out) 'hotkey-trace.txt'
Remove-Item Env:NO_COLOR, Env:TERM, Env:ETHERM_NO_SPARE, Env:ETHERM_WARP -ErrorAction SilentlyContinue

# startbench sale con 3 si una ventana de la prueba quedo al frente: se corta la serie.
function Check { if ($LASTEXITCODE -eq 3) { throw 'una ventana de la prueba quedo al frente' } }
function Etherm($name, $exe, [string[]]$extra) {
    & $bench --name $name --runs 1 --key --show noact --env ETHERM_TEST=1 --watch $prompt --class EthermWindow --out $Out @extra -- $exe | Out-Null
    Check
}
function Wt {
    if (Get-Process WindowsTerminal -ErrorAction SilentlyContinue) { Write-Host 'wt: hay un Windows Terminal abierto, se saltea'; return }
    & $bench --name wt --runs 1 --key --desktop etherm-bench --class CASCADIA_HOSTING_WINDOW_CLASS --out $Out -- wt.exe -w new | Out-Null
    Check
}
function Wait-Spare {
    # Que el repuesto nuevo este oculto con su shell ya en el prompt.
    Start-Sleep -Seconds 5
}

# El repuesto (y los que se lanzan solos despues) con el entorno de prueba: nunca registra el atajo
# real (en modo prueba solo lee ETHERM_HOTKEY) y anota sus fases en $trace al recibir WM_HOTKEY.
$env:ETHERM_TEST = '1'; $env:ETHERM_HOTKEY_TRACE = $trace
Start-Process "$Bin\etherm.exe" -ArgumentList '--resident' | Out-Null
Remove-Item Env:ETHERM_TEST, Env:ETHERM_HOTKEY_TRACE
Wait-Spare

try {
for ($i = 1; $i -le $Runs; $i++) {
    Wt
    Etherm 'etherm-020' "$Base\etherm.exe" @('--env', 'ETHERM_NO_SPARE=1')
    Etherm 'etherm-gpu' "$Bin\etherm.exe" @('--env', 'ETHERM_NO_SPARE=1', '--env', 'ETHERM_WARP=0')
    Etherm 'etherm' "$Bin\etherm.exe" @('--env', 'ETHERM_NO_SPARE=1')
    Etherm 'spare' "$Bin\etherm.exe" @('--reuse')
    Wait-Spare
    & $bench --name hotkey --runs 1 --key --hotkey $trace --watch $prompt --class EthermWindow --out $Out -- "$Bin\etherm.exe" | Out-Null
    Check
    Wait-Spare
    Write-Host "vuelta $i"
}
} finally {
    # Cierra el repuesto que quedo.
    $env:ETHERM_TEST = '1'
    & "$Bin\etherm.exe" --resident=off
}
