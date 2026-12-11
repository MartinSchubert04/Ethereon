# Cuanto cuestan los settings de la shell al abrir (paquete D): N vueltas intercaladas de Etherm con
# una COPIA del perfil del usuario, sin el bloque de Etherm (base), con el bloque y sin opciones
# (block), con opciones de PSReadLine (opts) y con el prompt de Etherm (prompt). Una linea JSON por
# corrida en $Out (examples/startbench.rs; analyze.py saca medianas). Nunca toca el perfil real ni
# ~/.config/etherm: todo en $Work.
#
#   pwsh -NoProfile -File shell-settings.ps1 -Runs 10 -Out shell.jsonl -Bin <target\release> -Work <carpeta temporal>
param([int]$Runs = 10, [string]$Out, [string]$Bin, [string]$Work)

$bench = "$Bin\examples\startbench.exe"
$pwsh = (Get-Command pwsh.exe).Source
Remove-Item Env:NO_COLOR, Env:TERM, Env:TERM_PROGRAM -ErrorAction SilentlyContinue

# Las copias del perfil (con y sin el bloque) y una carpeta de config por variante.
New-Item -ItemType Directory -Force $Work | Out-Null
foreach ($d in 'base', 'block', 'opts', 'prompt') { New-Item -ItemType Directory -Force "$Work\$d" | Out-Null }
Copy-Item "$HOME\Documents\PowerShell\Microsoft.PowerShell_profile.ps1" "$Work\profile.ps1" -Force
Copy-Item "$Work\profile.ps1" "$Work\profile-block.ps1" -Force
$env:ETHERM_TEST = '1'; $env:ETHERM_PROFILE = "$Work\profile-block.ps1"
Start-Process "$Bin\etherm.exe" -ArgumentList '--connect-profile', '--yes' -Wait -WindowStyle Hidden
Remove-Item Env:ETHERM_TEST, Env:ETHERM_PROFILE
@'
[psreadline]
prediction_view = "list"
history_no_duplicates = true
history_ignore = "password|secret"

[psreadline.colors]
command = "#ffaa00"
parameter = "ansi:5"
comment = "dim"

[psreadline.recipes]
history_prefix_search = true
smart_pairs = true
'@ | Set-Content -Encoding utf8NoBOM "$Work\opts\etherm.toml"
@'
[prompt]
engine = "custom"
transient = "❯ "

[prompt.show]
time = false
'@ | Set-Content -Encoding utf8NoBOM "$Work\prompt\etherm.toml"

function Run($name, $prof) {
    & $bench --name $name --runs 1 --show noact --env ETHERM_TEST=1 --env ETHERM_NO_SPARE=1 --env ETHERM_HOTKEY=F24 --env "ETHERM_CONFIG_DIR=$Work\$name" --watch "prompt=$([char]0x276F) " --class EthermWindow --out $Out -- "$Bin\etherm.exe" -- $pwsh -NoLogo -NoExit -NoProfile -File $prof | Out-Null
    if ($LASTEXITCODE -eq 3) { throw 'una ventana de la prueba quedo al frente' }
}
for ($i = 1; $i -le $Runs; $i++) {
    Run 'base' "$Work\profile.ps1"
    Run 'block' "$Work\profile-block.ps1"
    Run 'opts' "$Work\profile-block.ps1"
    Run 'prompt' "$Work\profile-block.ps1"
    Write-Host "vuelta $i"
}
