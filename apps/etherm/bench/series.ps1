# La serie final de docs/etherm-perf.md: N vueltas intercaladas de cada variante (asi el ruido de la
# maquina, que cambia de minuto a minuto, cae parejo en todas). Escribe una linea JSON por corrida en
# $Out (ver examples/startbench.rs) y analyze.py saca medianas y p90.
#
#   pwsh -NoProfile -File series.ps1 -Runs 10 -Out final.jsonl -New <target\release> -Base <target del antes\release>
#
# Variantes: wt-orig / wt-block (Windows Terminal con el perfil original / con el bloque etherm-perf),
# etherm-base (Etherm sin estos cambios, el de origin/etherm), etherm-off (con estos cambios, perfil
# original), etherm (con estos cambios y el bloque), spare (etherm --resident ya esperando).
param([int]$Runs = 10, [string]$Out, [string]$New, [string]$Base)

$off = "$env:LOCALAPPDATA\etherm-perf\off"
$bench = "$New\examples\startbench.exe"
$prompt = "prompt=$([char]0x276F) "
Remove-Item Env:NO_COLOR, Env:TERM, Env:ETHERM_NO_SPARE -ErrorAction SilentlyContinue

function Etherm($name, $exe, [string[]]$extra) {
    & $bench --name $name --runs 1 --key --show noact --env ETHERM_TEST=1 --watch $prompt --class EthermWindow --out $Out @extra -- $exe | Out-Null
}
function Wt($name) {
    & $bench --name $name --runs 1 --key --class CASCADIA_HOSTING_WINDOW_CLASS --out $Out -- wt.exe -w new | Out-Null
}

# El repuesto (y los que se lanzan solos despues) con el entorno de prueba.
Remove-Item $off -ErrorAction SilentlyContinue
$env:ETHERM_TEST = '1'
Start-Process "$New\etherm.exe" -ArgumentList '--resident' | Out-Null
Remove-Item Env:ETHERM_TEST
Start-Sleep -Seconds 6

for ($i = 1; $i -le $Runs; $i++) {
    New-Item -ItemType File -Force $off | Out-Null
    Wt 'wt-orig'
    Etherm 'etherm-base' "$Base\etherm.exe" @()
    Etherm 'etherm-off' "$New\etherm.exe" @('--env', 'ETHERM_NO_SPARE=1')
    Remove-Item $off
    Wt 'wt-block'
    Etherm 'etherm' "$New\etherm.exe" @('--env', 'ETHERM_NO_SPARE=1')
    Etherm 'spare' "$New\etherm.exe" @('--reuse')
    # Que el repuesto nuevo abra su shell con el bloque.
    Start-Sleep -Seconds 4
    Write-Host "vuelta $i"
}

# Cierra el repuesto que quedo.
& "$New\etherm.exe" --resident=off
