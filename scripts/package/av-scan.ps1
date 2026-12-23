# What Windows Defender, with today's signatures, says about files and folders. For a GitHub runner.
# Nothing is excluded: with -DisableRemediation Defender ignores exclusions, and it only reports.
#
# Usage: av-scan.ps1 -Path <file or folder>[, ...]
# A find is a warning, not an error: it needs a person (is it a false alarm, or a bad file upstream?).
param([Parameter(Mandatory = $true)][string[]]$Path)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'for a GitHub runner only' }

$mp = Get-ChildItem "$env:ProgramData\Microsoft\Windows Defender\Platform\*\MpCmdRun.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
if (-not $mp) { $mp = "$env:ProgramFiles\Windows Defender\MpCmdRun.exe" }
function Defender { & $mp @args 2>&1 | ForEach-Object { "$_".Trim() } | Where-Object { $_ } }
Defender -SignatureUpdate | Out-Host
$s = Get-MpComputerStatus
Write-Host "Defender $($s.AMProductVersion), engine $($s.AMEngineVersion), signatures $($s.AntivirusSignatureVersion) of $($s.AntivirusSignatureLastUpdated)"

function Scan($p) {
    $out = Defender -Scan -ScanType 3 -File $p -DisableRemediation
    $script:said = $LASTEXITCODE
    $out | ForEach-Object { Write-Host "      $_" }
}

# First the test file every antivirus knows (in pieces here, or this script would be one): a scanner
# that misses it proves nothing.
$known = Join-Path $env:RUNNER_TEMP 'known.com'
[IO.File]::WriteAllText($known, 'X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STAND' + 'ARD-ANTIVIRUS-TEST-FILE!$H+H*')
Write-Host '=== the test file'
Scan $known
if ($said -ne 2) { throw "Defender does not find the EICAR test file (exit code $said)" }
Remove-Item $known -Force -ErrorAction SilentlyContinue

$found = 0
foreach ($p in $Path) {
    $p = (Resolve-Path $p).Path
    Write-Host "=== $p"
    Scan $p
    switch ($said) {
        0 { Write-Host "clean: $p" }
        2 { Write-Host "::warning::Windows Defender reports $p"; $found++ }
        default { throw "the scan of $p failed (exit code $said)" }
    }
}
Write-Host "`nDefender: $found of $($Path.Count) reported"
exit 0
