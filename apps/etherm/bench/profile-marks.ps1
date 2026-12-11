# Carga el perfil de PowerShell del usuario con marcas de tiempo entre sus partes, para desarmar
# cuanto tarda cada una (docs/etherm-perf.md). Se usa en lugar del perfil:
#   pwsh -NoLogo -NoProfile -NoExit -Command ". '<ruta>\profile-marks.ps1'"   (dot-source: queda en el ambito global)
# Cada marca es una linea `<QPC> <nombre>` en $env:BENCH_MARKS (Stopwatch.GetTimestamp es el QPC).
# El perfil no se toca: se lee, se le insertan las marcas en memoria y se ejecuta en el ambito global.

function global:Write-BenchMark([string]$name) {
    if ($env:BENCH_MARKS) { [IO.File]::AppendAllText($env:BENCH_MARKS, "$([Diagnostics.Stopwatch]::GetTimestamp()) $name`n") }
}
Write-BenchMark 'ps-script-start'

$src = Get-Content $PROFILE.CurrentUserCurrentHost -Raw
$marks = @(
    @{ re = '(?m)^\$athanor = Set-ShellTheme';  before = 'ps-encoding-done';   after = 'ps-theme-done' }
    @{ re = '(?m)^\s*oh-my-posh init pwsh[^\r\n]*'; before = 'ps-omp-init-start'; after = 'ps-omp-init-done' }
    @{ re = '(?m)^\$null = Register-EngineEvent'; before = 'ps-greeting-fns' }
    @{ re = '(?m)^# --- Saludo inicial ---';   before = 'ps-keyhandlers-done' }
    @{ re = '(?m)^# --- Ir al escritorio';     before = 'ps-greeting-done' }
)
foreach ($m in $marks) {
    $src = [regex]::Replace($src, $m.re, {
        param($x)
        $out = "Write-BenchMark '$($m.before)'; " + $x.Value
        if ($m.after) { $out += "`nWrite-BenchMark '$($m.after)'" }
        $out
    }, 1)
}
. ([scriptblock]::Create($src))
Write-BenchMark 'ps-profile-done'

# Primera llamada al prompt: cuando empieza y cuando termina de armar el texto (oh-my-posh).
$global:__benchPrompt = $function:prompt
function global:prompt {
    if (-not $global:__benchPrompted) { Write-BenchMark 'ps-prompt-start' }
    $p = & $global:__benchPrompt
    if (-not $global:__benchPrompted) { $global:__benchPrompted = $true; Write-BenchMark 'ps-prompt-done' }
    $p
}
