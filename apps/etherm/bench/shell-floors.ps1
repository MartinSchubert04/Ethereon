# Pisos de la shell (docs/etherm-perf.md): crear un proceso de consola y PowerShell sin perfil, de
# CreateProcess a que termina, intercalados. Sin ventana (CREATE_NO_WINDOW).
#   pwsh -NoProfile -File shell-floors.ps1 -Runs 10
param([int]$Runs = 10)
$f = [Diagnostics.Stopwatch]::Frequency
$res = @{ 'cmd /c exit' = @(); 'pwsh -NoProfile -c exit' = @(); 'pwsh -NoProfile -c exit (no EcoQoS)' = @() }
Add-Type -Namespace B -Name P -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)] public struct S { public uint V; public uint C; public uint St; }
[DllImport("kernel32.dll")] public static extern bool SetProcessInformation(IntPtr h, int c, ref S s, uint n);
'@
function Run($file, $arg, [switch]$Fast) {
    $psi = [Diagnostics.ProcessStartInfo]::new($file, $arg)
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $t0 = [Diagnostics.Stopwatch]::GetTimestamp()
    $p = [Diagnostics.Process]::Start($psi)
    if ($Fast) { $s = [B.P+S]@{ V = 1; C = 4; St = 0 }; [void][B.P]::SetProcessInformation($p.Handle, 4, [ref]$s, 12) }
    $p.WaitForExit()
    ([Diagnostics.Stopwatch]::GetTimestamp() - $t0) * 1000 / $f
}
$pwsh = (Get-Command pwsh.exe).Source
for ($i = 0; $i -lt $Runs; $i++) {
    $res['cmd /c exit'] += Run "$env:SystemRoot\System32\cmd.exe" '/c exit'
    $res['pwsh -NoProfile -c exit'] += Run $pwsh '-NoLogo -NoProfile -c exit'
    $res['pwsh -NoProfile -c exit (no EcoQoS)'] += Run $pwsh '-NoLogo -NoProfile -c exit' -Fast
    Start-Sleep -Milliseconds 300
}
foreach ($k in $res.Keys) {
    $v = $res[$k] | Sort-Object
    $med = if ($v.Count % 2) { $v[[int][math]::Floor($v.Count / 2)] } else { ($v[$v.Count / 2 - 1] + $v[$v.Count / 2]) / 2 }
    $p90 = $v[[math]::Ceiling(0.9 * $v.Count) - 1]
    '{0,-36} median {1,6:N0}  p90 {2,6:N0}  (n={3})' -f $k, $med, $p90, $v.Count
}
