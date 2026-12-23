# The real thing, on a GitHub runner only (.github/workflows/flow.yml): installs the flow service,
# runs its strategies, takes the client away in every way, and removes it. It loads a kernel driver
# and makes a local user: never run it on a PC somebody uses.
#
# Usage: flow-check.ps1 -Flow <flow.exe, the installer's example> -Stage <folder of the package's files> -Pkg <folder of the zip>
param(
    [Parameter(Mandatory = $true)][string]$Flow,
    [Parameter(Mandatory = $true)][string]$Stage,
    [Parameter(Mandatory = $true)][string]$Pkg
)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'for a GitHub runner only' }

$root = Join-Path $env:ProgramFiles 'PhoeCord Flow'
$bin = Join-Path $root 'bin'
$sc = "$env:SystemRoot\System32\sc.exe"
$failed = 0

function Say($t) { Write-Host "`n=== $t" }
function Check($what, [bool]$ok) {
    if ($ok) { Write-Host "ok    $what" } else { Write-Host "::error::FAILED $what"; $script:failed++ }
}
function Flow-Tool($what) {
    & $Flow $what | Out-Host
    return $LASTEXITCODE
}
function Winws { @(Get-Process winws2 -ErrorAction SilentlyContinue).Count }
# The driver as the service manager sees it: gone, or not running.
function Driver {
    $q = (& $sc query WinDivert) -join ' '
    return $q -match 'RUNNING|PENDING'
}
function Wait-Gone($seconds) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    while (((Winws) -or (Driver)) -and $t.Elapsed.TotalSeconds -lt $seconds) { Start-Sleep -Milliseconds 100 }
    Write-Host ("      after {0:n1} s: winws2 {1}, driver {2}" -f $t.Elapsed.TotalSeconds, (Winws), (Driver))
    return -not ((Winws) -or (Driver))
}
function Service-State { ((& $sc query PhoeCordFlow) -join ' ') -replace '.*STATE\s*:\s*\d+\s+(\w+).*', '$1' }
function Start-Flow {
    $t = [Diagnostics.Stopwatch]::StartNew()
    while ((Service-State) -ne 'RUNNING' -and $t.Elapsed.TotalSeconds -lt 20) {
        & $sc start PhoeCordFlow | Out-Null
        Start-Sleep -Milliseconds 300
    }
}
class Client {
    [IO.Pipes.NamedPipeClientStream]$pipe
    [IO.StreamReader]$in
    Client() {
        $this.pipe = [IO.Pipes.NamedPipeClientStream]::new('.', 'PhoeCordFlow', 'InOut')
        $this.pipe.Connect(15000)
        $this.in = [IO.StreamReader]::new($this.pipe)
    }
    [object] Ask([string]$json) {
        $b = [Text.Encoding]::UTF8.GetBytes($json + "`n")
        $this.pipe.Write($b, 0, $b.Length)
        return $this.in.ReadLine() | ConvertFrom-Json
    }
    [object] Start([string]$name) { return $this.Ask((@{ do = 'start'; strategy = $name } | ConvertTo-Json -Compress)) }
    [void] Close() { $this.pipe.Dispose() }
}
# The strategies change only what PhoeCord's and Discord's programs send: a curl of that name.
$asPhoecord = Join-Path $env:RUNNER_TEMP 'phoecord.exe'
Copy-Item "$env:SystemRoot\System32\curl.exe" $asPhoecord
function Web($curl, $url) {
    $code = & $curl -s -o NUL -m 15 -w '%{http_code}' $url
    return $code
}

# What PhoeCord's proxy does when Flow runs: TCP timestamps for its own socket (TCP_TIMESTAMPS, 10).
# Windows has them off, and half of the strategies need them (docs/BYPASS-FLOW.md).
$python = (Get-Command python).Source
$probe = Join-Path (Split-Path $python) 'phoecord.exe'
Copy-Item $python $probe
$script = Join-Path $env:RUNNER_TEMP 'probe.py'
@'
import socket, ssl, sys
host, path = sys.argv[1:]
try:
    s = socket.socket()
    s.settimeout(10)
    s.setsockopt(socket.IPPROTO_TCP, 10, 1)
    s.connect((host, 443))
    t = ssl.create_default_context().wrap_socket(s, server_hostname=host)
    t.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: flow-check\r\nConnection: close\r\n\r\n".encode())
    print(t.recv(64).split()[1].decode())
except Exception as e:
    print("000")
'@ | Set-Content $script
function Web-Timestamps($host_, $path) { & $probe -I $script $host_ $path }

# With Defender watching ("Defender watches" in the workflow): what it did to us, if anything.
$since = Get-Date
$watching = (Get-MpComputerStatus).RealTimeProtectionEnabled
function Defender-Finds {
    @(Get-WinEvent -FilterHashtable @{ LogName = 'Microsoft-Windows-Windows Defender/Operational'; Id = 1006, 1007, 1015, 1116, 1117, 1121; StartTime = $since } -ErrorAction SilentlyContinue |
        Where-Object Message -notmatch 'EICAR_Test_File')
}

Say 'before'
Check 'Defender watches' $watching
Check 'the probe with timestamps works' ((Web-Timestamps 'discord.com' '/api/v10/gateway') -eq '200')
Check 'nothing installed' ((Flow-Tool 'status') -eq 0 -and -not (Test-Path $root))
Check 'discord.com answers without Flow' ((Web $asPhoecord 'https://discord.com/api/v10/gateway') -eq '200')
Check 'no driver' (-not (Driver))

Say 'install'
$sum = & $Flow size; Write-Host "      package_size(): $sum"
Check 'the size is known before' ([long]$sum -eq (Get-Item (Join-Path $Pkg '*.zip')).Length)
Check 'install' ((Flow-Tool 'install') -eq 0)
& icacls $root | Out-Host
& icacls "$bin\winws2.exe" | Out-Host
$qc = (& $sc qc PhoeCordFlow) -join "`n"; Write-Host $qc
Check 'started on demand, never at boot' ($qc -match 'DEMAND_START')
Check 'runs as SYSTEM from the protected folder' ($qc -match 'LocalSystem' -and $qc -match [regex]::Escape("`"$bin\phoecord-flow.exe`" service"))
$sd = (& $sc sdshow PhoeCordFlow) -join ''; Write-Host $sd
Check 'the signed-in user may start and query, no more' ($sd -match '\(A;;LCRP;;;IU\)' -and ($sd -replace 'S:\(.*') -notmatch ';;;(WD|AU|BU)\)')
Check 'nothing runs yet' ((Service-State) -eq 'STOPPED' -and -not (Winws) -and -not (Driver))

Say 'a user without rights'
$pw = 'Fl0w-' + [guid]::NewGuid().ToString('N').Substring(0, 12)
$sec = ConvertTo-SecureString $pw -AsPlainText -Force
New-LocalUser flowuser -Password $sec | Out-Null
Add-LocalGroupMember Users flowuser -ErrorAction SilentlyContinue
$cred = [pscredential]::new("$env:COMPUTERNAME\flowuser", $sec)
$share = Join-Path $env:PUBLIC 'flowtest'; New-Item -ItemType Directory $share | Out-Null
& icacls $share /grant 'Users:(OI)(CI)M' | Out-Null
@'
param($bin, $out)
$r = [ordered]@{}
$r.admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')
$r.interactive = (whoami /groups) -join ' ' -match 'S-1-5-4\b'
foreach ($f in "$bin\evil.dll", "$bin\winws2.exe", "$bin\..\evil.txt") {
    try { [IO.File]::OpenWrite($f).Dispose(); $r["write $(Split-Path $f -Leaf)"] = 'WRITTEN' } catch { $r["write $(Split-Path $f -Leaf)"] = 'denied' }
}
sc.exe config PhoeCordFlow binPath= "C:\evil.exe" | Out-Null; $r.config = $LASTEXITCODE
sc.exe delete PhoeCordFlow | Out-Null; $r.delete = $LASTEXITCODE
sc.exe start PhoeCordFlow | Out-Null; $r.start = $LASTEXITCODE
try {
    $p = [IO.Pipes.NamedPipeClientStream]::new('.', 'PhoeCordFlow', 'InOut'); $p.Connect(10000)
    $b = [Text.Encoding]::UTF8.GetBytes("{`"do`":`"start`",`"strategy`":`"TR1`"}`n"); $p.Write($b, 0, $b.Length)
    $r.pipe = [IO.StreamReader]::new($p).ReadLine()
    sc.exe stop PhoeCordFlow | Out-Null; $r.stop = $LASTEXITCODE
    $p.Dispose()
} catch { $r.pipe = "$_" }
$r | ConvertTo-Json | Set-Content $out
'@ | Set-Content "$share\user.ps1"
Start-Process powershell -Credential $cred -WorkingDirectory $share -Wait -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "$share\user.ps1", "`"$bin`"", "$share\out.json"
if (Test-Path "$share\out.json") {
    $u = Get-Content "$share\out.json" -Raw; Write-Host $u; $u = $u | ConvertFrom-Json
    Check 'the user is no administrator' (-not $u.admin)
    Check 'the user cannot write into the folder' ($u.'write evil.dll' -eq 'denied' -and $u.'write winws2.exe' -eq 'denied' -and $u.'write evil.txt' -eq 'denied')
    Check 'the user cannot change or delete the service' ($u.config -eq 5 -and $u.delete -eq 5)
    Check 'the user can start it' ($u.start -eq 0)
    Check 'the user can use it over the pipe' (($u.pipe | ConvertFrom-Json).running -eq 'TR1')
    Check 'the user cannot stop the service' ($u.stop -eq 5)
} else { Check 'the user test ran' $false }
Check 'gone after the user left' (Wait-Gone 15)

Say 'the pipe takes names only'
Start-Flow
$c = [Client]::new()
$r = $c.Ask('{"do":"status"}')
$names = $r.strategies
Write-Host "strategies: $($names -join ', ')"
Check 'the strategies are told' ($r.ok -and $names.Count -gt 20)
foreach ($bad in '{"do":"start","strategy":"x"}', '{"do":"start","strategy":"ALT\" --wf-raw=true"}', '{"do":"run"}', 'junk') {
    $r = $c.Ask($bad)
    Check "refused: $bad ($($r.error))" (-not $r.ok -and -not (Winws))
}

Say 'every strategy'
foreach ($n in $names) {
    $r = $c.Start($n)
    $d = Web-Timestamps 'discord.com' '/api/v10/gateway'
    $m = Web-Timestamps 'cdn.discordapp.com' '/embed/avatars/0.png'
    $plain = Web $asPhoecord 'https://discord.com/api/v10/gateway'
    $o = Web 'curl.exe' 'https://www.cloudflare.com/cdn-cgi/trace'
    Write-Host ("      {0,-20} discord.com {1}  cdn {2}  without timestamps {3}  another program to Cloudflare {4}" -f $n, $d, $m, $plain, $o)
    Check "$n runs$(if ($r.error) { ': ' + $r.error })" ($r.ok -and $r.running -eq $n -and (Winws) -eq 1 -and (Driver))
    Check "$n leaves another program alone" ($o -eq '200')
    # A strategy may not suit this network: told, and only counted below.
    if ($d -eq '200') { $good++ }
}
Write-Host "      discord.com answers with $good of $($names.Count) strategies on this network"
Check 'discord.com answers with most of them' ($good -ge $names.Count * 0.8)
$w = Get-Process winws2
Check 'winws2 is the one in the protected folder' ($w.Path -eq "$bin\winws2.exe")
& $sc qc WinDivert | Out-Host

Say 'stop'
$r = $c.Ask('{"do":"stop"}')
Check 'stop' ($r.ok -and -not $r.running)
Check 'winws2 and the driver are gone' (Wait-Gone 10)
Check 'still answers' ($c.Ask('{"do":"status"}').ok)

Say 'the connection closes'
Check 'runs again' ($c.Start('TR1').ok -and (Winws) -eq 1)
$c.Close()
Check 'winws2 and the driver are gone' (Wait-Gone 10)

Say 'the client is killed'
$client = "`$p=[IO.Pipes.NamedPipeClientStream]::new('.','PhoeCordFlow','InOut');`$p.Connect(9000);" +
    "`$b=[Text.Encoding]::UTF8.GetBytes('{`"do`":`"start`",`"strategy`":`"ALT11`"}'+[char]10);`$p.Write(`$b,0,`$b.Length);Start-Sleep 600"
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($client))
Start-Flow
$p = Start-Process powershell -PassThru -ArgumentList '-NoProfile', '-EncodedCommand', $enc
$t = 0; while (-not (Winws) -and $t++ -lt 150) { Start-Sleep -Milliseconds 100 }; Start-Sleep 2
Check 'runs for it' ((Winws) -eq 1 -and (Driver))
Stop-Process $p -Force
Check 'winws2 and the driver are gone' (Wait-Gone 10)
Check 'discord.com answers' ((Web $asPhoecord 'https://discord.com/api/v10/gateway') -eq '200')

Say 'the service is killed'
Start-Flow
$c = [Client]::new(); Check 'runs' $c.Start('ALT').ok
Stop-Process -Name phoecord-flow -Force; Start-Sleep 1
Check 'winws2 went with it' (-not (Winws))
Write-Host "      the driver, with nobody to unload it: $(Driver)"
Start-Flow; Start-Sleep 1
Check 'the next start unloads it' (Wait-Gone 10)

Say 'somebody else''s tool'
$other = Join-Path $env:RUNNER_TEMP 'goodbyedpi.exe'; Copy-Item "$env:SystemRoot\System32\ping.exe" $other
$o = Start-Process $other -ArgumentList '-t', '127.0.0.1' -PassThru -WindowStyle Hidden
$c = [Client]::new(); $r = $c.Start('ALT')
Check "refused: $($r.error)" (-not $r.ok -and $r.error -like 'other-tool*' -and -not (Winws) -and -not (Driver))
Stop-Process $o -Force; $o.WaitForExit()
Check 'and works after it is gone' $c.Start('ALT').ok
$c.Close(); $null = Wait-Gone 10

Say 'a changed file'
$f = "$bin\stun2.bin"; $keep = [IO.File]::ReadAllBytes($f); [IO.File]::WriteAllBytes($f, $keep + [byte]1)
Start-Flow; $c = [Client]::new(); $r = $c.Start('ALT')
Check "refused: $($r.error)" (-not $r.ok -and $r.error -like 'files:*stun2.bin*' -and -not (Winws))
$c.Close(); [IO.File]::WriteAllBytes($f, $keep)

Say 'an antivirus takes a file'
$f = "$bin\winws2.exe"; $keep = [IO.File]::ReadAllBytes($f); Remove-Item $f
$said = (& $Flow status) -join ' '; Write-Host "      $said"
Check 'the missing file is told' ($said -like '*missing: winws2.exe*')
Start-Flow; $c = [Client]::new(); $r = $c.Start('ALT')
Check "refused: $($r.error)" (-not $r.ok -and $r.error -like 'files: winws2.exe*antivirus*')
$c.Close(); [IO.File]::WriteAllBytes($f, $keep)
# Defender itself: its test file (in pieces, see av-scan.ps1) in the place of one of ours.
$before = @(Defender-Finds).Count
Check 'Defender found nothing of Flow so far' ($before -eq 0)
Defender-Finds | ForEach-Object { Write-Host "      $($_.Id) $($_.Message)" }
$f = "$bin\stun2.bin"; $keep = [IO.File]::ReadAllBytes($f)
try { [IO.File]::WriteAllText($f, 'X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STAND' + 'ARD-ANTIVIRUS-TEST-FILE!$H+H*') } catch { Write-Host "      $_" }
Start-Flow; $c = [Client]::new(); $r = $c.Start('ALT')
Check "refused: $($r.error)" (-not $r.ok -and $r.error -like 'files: stun2.bin*antivirus*')
$c.Close()

Say 'installing repairs it'
Check 'install' ((Flow-Tool 'install') -eq 0)
Start-Flow; $c = [Client]::new(); Check 'runs' $c.Start('ALT').ok; $c.Close(); $null = Wait-Gone 10

Say 'install over a running one'
Start-Flow; $c = [Client]::new(); Check 'runs' $c.Start('GENERAL').ok
Check 'installs' ((Flow-Tool 'install') -eq 0)
$c.Close()
Check 'the old one is gone' (Wait-Gone 10)
Start-Flow; $c = [Client]::new(); Check 'the new one runs' $c.Start('GENERAL').ok

Say 'uninstall while it runs'
Check 'uninstall' ((Flow-Tool 'uninstall') -eq 0)
$c.Close()
function Nothing-Left {
    & $sc query PhoeCordFlow | Out-Null
    return $LASTEXITCODE -eq 1060 -and -not (Test-Path $root) -and -not (Winws) -and -not (Driver)
}
Check 'no service, driver or folder' (Nothing-Left)
Get-ChildItem "$env:SystemRoot\Temp\phoecord-flow-*.old" -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "      until the next restart: $_"; & icacls $_ | Out-Host }
Check 'again: nothing to do' ((Flow-Tool 'uninstall') -eq 0)

Say 'half of it installed'
Check 'install' ((Flow-Tool 'install') -eq 0)
Remove-Item "$bin\phoecord-flow.exe"
Check 'uninstall without its own program' ((Flow-Tool 'uninstall') -eq 0)
Check 'nothing left' (Nothing-Left)
Check 'install' ((Flow-Tool 'install') -eq 0)
& $sc delete PhoeCordFlow | Out-Null
Check 'uninstall without the service' ((Flow-Tool 'uninstall') -eq 0)
Check 'nothing left' (Nothing-Left)

Say 'what winws2 changes, from its own log'
$json = Get-Content (Join-Path $PSScriptRoot '..\..\packaging\flow\flow.json') -Raw | ConvertFrom-Json
$args1 = @($json.common) + @(($json.strategies | Where-Object name -eq 'ALT11').args) + '--debug=1'
$log = Join-Path $env:RUNNER_TEMP 'winws2.log'
$w = Start-Process "$Stage\winws2.exe" -ArgumentList $args1 -WorkingDirectory $Stage -PassThru -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$log.err"
Start-Sleep 5
$null = Web $asPhoecord 'https://discord.com/api/v10/gateway'
$null = Web 'curl.exe' 'https://discord.com/api/v10/gateway'
$null = Web $asPhoecord 'https://www.cloudflare.com/cdn-cgi/trace'
$null = Web $asPhoecord 'https://www.bing.com/'
# Discord's voice discovery packet, and the same size of something else, to Discord's own network.
$udp = [Net.Sockets.UdpClient]::new()
$d = [byte[]]::new(74); $d[1] = 1; $d[3] = 70; $d[7] = 9
$null = $udp.Send($d, 74, '66.22.200.1', 50001)
$x = [byte[]]::new(74); $x[0] = 128; $x[3] = 71
$null = $udp.Send($x, 74, '66.22.200.1', 50001)
Start-Sleep 2
Stop-Process $w -Force
Start-Sleep 1; & $sc stop WinDivert | Out-Null
$text = Get-Content $log
Write-Host "$($text.Count) lines"
$text | Select-String "applist 'discord' check|desync profile|hostname|discord_ip_discovery|lua desync|fake" | Select-Object -First 90 | ForEach-Object { Write-Host "      $_" }
$bing = [Net.Dns]::GetHostAddresses('www.bing.com') | ForEach-Object { $_.ToString() }
$seen = $text | Select-String ($bing | ForEach-Object { [regex]::Escape($_) })
Check 'a site outside the networks never reached winws2' (-not $seen)
$udpSeen = @($text | Select-String '^packet: .*outbound' | Select-String 'len=102').Count
Write-Host "      voice-sized packets captured: $udpSeen (sent: 1 discovery, 1 other)"
Check 'only the discovery packet was captured' ($udpSeen -eq 1)

Say 'Defender, after all of it'
$finds = Defender-Finds
$finds | ForEach-Object { Write-Host "      $($_.Id) $($_.Message)" }
Check 'Defender watched and found nothing of Flow' ((Get-MpComputerStatus).RealTimeProtectionEnabled -and @($finds).Count -eq 0)

if ($failed) { throw "$failed checks failed" }
Write-Host "`nall checks passed"
