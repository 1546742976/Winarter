# Winarter application proxy monitor. Compatible with Windows PowerShell 5.1.
# Only a user-requested Launch passes variables to an application. Check, Watch
# and Configure never change WinINET, user/system variables or third-party services.
[CmdletBinding()]
param(
    [ValidateSet('Status','Check','Configure','Start','Restart','Enable','Disable','Watch','Launch','Menu','Export','Stop','Library')]
    [string]$Mode = 'Status',
    [string]$Id,
    [long]$Revision = -1,
    [switch]$Json
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Winarter'
$directory = Join-Path $root 'AppProxy'
$vergeDir = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'io.github.clash-verge-rev.clash-verge-rev'
$pfRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'ProxiFyre'
$psExe = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
$installed = Join-Path $directory 'app-proxy.ps1'
$watchKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$watchName = 'WinarterAppProxy'
$watchArgs = '-NoProfile -NonInteractive -WindowStyle Hidden -File "' + $installed + '" -Mode Watch'
$watchCmd = '"' + $psExe + '" ' + $watchArgs
$variables = @('HTTP_PROXY','HTTPS_PROXY','ALL_PROXY','WS_PROXY','WSS_PROXY')
$deny = @('winarter.exe','winarterguard.exe','clash-verge.exe','verge-mihomo.exe','verge-mihomo-alpha.exe','mihomo.exe','proxifyre.exe','proxifyreui.exe','tailscaled.exe')
$utf = [Text.UTF8Encoding]::new($false)
function Read-WinarterData([string]$Path, [int]$Limit = 33554432) {
    if (![IO.File]::Exists($Path)) { return }
    if ([IO.FileInfo]::new($Path).Length -gt $Limit) { throw 'File too large' }
    [IO.File]::ReadAllText($Path, $utf) | ConvertFrom-Json
}
function Write-WinarterData([string]$Path, $Data) {
    $content = ConvertTo-Json -InputObject $Data -Depth 10 -Compress
    if ([IO.File]::Exists($Path) -and [IO.File]::ReadAllText($Path, $utf) -ceq $content) { return }
    $tmp = $Path + '.' + [guid]::NewGuid().ToString('N') + '.tmp'
    try {
        [IO.File]::WriteAllText($tmp, $content, $utf)
        if ([IO.File]::Exists($Path)) {
            $old = $tmp + '.old'
            try { [IO.File]::Replace($tmp, $Path, $old) }
            finally { if ([IO.File]::Exists($old)) { [IO.File]::Delete($old) } }
        } else { [IO.File]::Move($tmp, $Path) }
    } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
}
function Get-WinarterRules($Rules) {
    # App-only precedence follows the effective order in state.json. Earlier
    # name rules also cover later paths. A path exception never widens to all
    # executables with the same name.
    $seen = @{}
    foreach ($r in $Rules) {
        if ($r.disabled -or $r.domain -or !$r.app) { continue }
        $path = $r.app.Replace('/','\')
        $name = ($path -split '\\')[-1]
        if ($seen[$name] -or $seen[$path]) { continue }
        $seen[$path] = $true
        if ($r.action -in 'proxy','named') { $r }
    }
}
function Test-WinarterPath([string]$Path) {
    if ($Path -notmatch '^[a-z]:\\[^:*?"<>|/\x00-\x1f]+\.exe$' -or
        $Path -match '\\(\.{1,2})?\\|[. ]\\' -or [IO.Path]::GetFileName($Path) -in $deny) { return $false }
    try {
        if ([IO.DriveInfo]::new($Path.Substring(0,3)).DriveType -ne 'Fixed' -or
            [IO.Path]::GetFullPath($Path) -ne $Path -or ![IO.File]::Exists($Path)) { return $false }
        return !([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::ReparsePoint)
    } catch { return $false }
}
function Get-VergeSetting([string]$File, [string]$Key) {
    $path = Join-Path $vergeDir $File
    if (![IO.File]::Exists($path)) { return }
    $share = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
    $stream = [IO.File]::Open($path,'Open','Read',$share)
    $reader = [IO.StreamReader]::new($stream,$utf)
    try {
        while ($null -ne ($line = $reader.ReadLine())) {
            if ($line -match ('^' + [regex]::Escape($Key) + ':\s*(\d{1,5}|true|false)\s*(?:#.*)?$')) {
                return $Matches[1]
            }
        }
    } finally { $reader.Dispose() }
}
function Get-VergePort {
    foreach ($v in @(@('clash-verge.yaml','mixed-port'),@('verge.yaml','verge_mixed_port'),@('config.yaml','mixed-port'))) {
        $port = Get-VergeSetting $v[0] $v[1]
        if ($null -ne $port) {
            if ($port -match '^\d+$' -and [int]$port -gt 0 -and [int]$port -le 65535) { return [int]$port }
            return 0
        }
    }
    return 0
}
function Test-WinarterCore($Listeners, $Processes, [int]$Port) {
    if ($Port -lt 1 -or $Port -gt 65535) { return 'missing' }
    $found = $false
    foreach ($socket in $Listeners) {
        if ($socket.LocalPort -ne $Port -or $socket.LocalAddress -notin '127.0.0.1','0.0.0.0','::','::ffff:127.0.0.1') { continue }
        $owner = $Processes[[int]$socket.OwningProcess]
        if (!$owner -or $owner.ProcessName -notin 'verge-mihomo','verge-mihomo-alpha') { return 'foreign' }
        $found = $true
    }
    if ($found) { return 'owned' }
    return 'offline'
}
function Test-WinarterSocks([int]$Port) {
    # Local SOCKS5 negotiation only. No destinations or credentials are sent.
    $socket = [Net.Sockets.TcpClient]::new()
    try {
        $pending = $socket.ConnectAsync('127.0.0.1',$Port)
        if (!$pending.Wait(850)) { return $false }
        $stream = $socket.GetStream()
        $stream.ReadTimeout = 850
        $stream.WriteTimeout = 850
        $stream.Write([byte[]](5,1,0),0,3)
        return ($stream.ReadByte() -eq 5 -and $stream.ReadByte() -eq 0)
    } catch { return $false }
    finally { $socket.Dispose() }
}
function Get-WinarterGateway($Listeners, [int]$Worker, [int]$Port) {
    if ($Port -lt 1 -or $Port -gt 65535 -or $Worker -lt 1) { return 0 }
    $match = @($Listeners | Where-Object { $_.LocalAddress -eq '127.0.0.1' -and $_.LocalPort -eq $Port })
    if ($match.Count -eq 1 -and $match[0].OwningProcess -eq $Worker) { return $Port }
    return 0
}
function Get-WinarterLink($Listeners, $Processes, [switch]$Interactive) {
    $ep = Read-WinarterData (Join-Path $root 'service.json') 4096
    if (!$ep -or $ep.port -lt 1 -or $ep.port -gt 65535 -or $ep.token.Length -lt 32) { return }
    $server = @($Listeners | Where-Object { $_.LocalAddress -eq '127.0.0.1' -and $_.LocalPort -eq $ep.port })
    if ($server.Count -ne 1 -or $Processes[[int]$server[0].OwningProcess].ProcessName -ne 'winarter') { return }
    $ops = @('proxyState')
    # Only older clients need this compatibility call, on explicit launch.
    # Never poll 'state' from the watcher: that would simulate an open window.
    if ($Interactive) { $ops += 'state' }
    $ops += 'ping'
    foreach ($op in $ops) {
        try {
            $request = [Net.HttpWebRequest]::Create('http://127.0.0.1:' + [int]$ep.port + '/rpc')
            $request.Proxy = $null
            $request.AllowAutoRedirect = $false
            $request.Method = 'POST'
            $request.Timeout = 2400
            $request.ReadWriteTimeout = 2400
            $request.ContentType = 'application/json'
            $request.Headers['Authorization'] = 'Bearer ' + $ep.token
            $payload = $utf.GetBytes('{"op":"' + $op + '"}')
            $request.ContentLength = $payload.Length
            $s = $request.GetRequestStream()
            try { $s.Write($payload,0,$payload.Length) } finally { $s.Dispose() }
            $response = $request.GetResponse()
            try {
                $reader = [IO.StreamReader]::new($response.GetResponseStream(),$utf)
                $reply = $reader.ReadToEnd() | ConvertFrom-Json
            } finally { $response.Dispose() }
            if ($op -eq 'ping' -and $reply.data -eq $true) { return [pscustomobject]@{compatibility=$true} }
            if ($reply.data -and $null -ne $reply.data.applied) {
                $result = $reply.data | Select-Object online,linked,applied,processOff,rev,mixedPort,tun,bypassPort,bypassRequested
                $result.bypassPort = Get-WinarterGateway $Listeners $server[0].OwningProcess $result.bypassPort
                return $result
            }
        } catch { continue }
    }
}
function Get-WinarterSockets {
    # Avoid a WMI enumeration on every tick. These are the two OWNER_PID
    # layouts from tcpmib.h. Only TCP LISTEN and ESTABLISHED are needed.
    if (!('WinarterLocalTcp' -as [type])) {
        try {
            Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Net;
using System.Runtime.InteropServices;
public class WinarterLocalTcp {
    public int OwningProcess, LocalPort, RemotePort;
    public string State, LocalAddress, RemoteAddress;
    [DllImport("iphlpapi.dll", ExactSpelling=true)]
    static extern uint GetExtendedTcpTable([Out] byte[] table, ref int size,
        bool ordered, int family, int kind, int reserved);
    static string Address(byte[] data, int offset, int size) {
        var buffer = new byte[size];
        Buffer.BlockCopy(data, offset, buffer, 0, size);
        return new IPAddress(buffer).ToString();
    }
    static int Port(byte[] data,int index) { return data[index] * 256 + data[index+1]; }
    public static List<WinarterLocalTcp> Snapshot() {
        var result = new List<WinarterLocalTcp>();
        foreach (int family in new[]{2,23}) {
            bool ipv4 = family == 2;
            int size = 0, stride = ipv4 ? 24 : 56;
            GetExtendedTcpTable(null,ref size,false,family,5,0);
            if (size < 4 || size > 32000000) throw new InvalidOperationException();
            size += 4096;
            byte[] buf = new byte[size];
            if (GetExtendedTcpTable(buf,ref size,false,family,5,0)!=0) throw new InvalidOperationException();
            int count = BitConverter.ToInt32(buf,0);
            if (count<0 || count>(buf.Length-4)/stride) throw new InvalidOperationException();
            for (int i = 0; i<count; i++) {
                int pos = 4+i*stride, state = BitConverter.ToInt32(buf,pos+(ipv4?0:48));
                if (state!=2 && state!=5) continue;
                result.Add(new WinarterLocalTcp {
                    State = state==2 ? "Listen":"Established",
                    OwningProcess = BitConverter.ToInt32(buf,pos+stride-4),
                    LocalAddress = Address(buf,pos+(ipv4?4:0),ipv4?4:16),
                    LocalPort = Port(buf,pos+(ipv4?8:20)),
                    RemoteAddress = Address(buf,pos+(ipv4?12:24),ipv4?4:16),
                    RemotePort = Port(buf,pos+(ipv4?16:44))
                });
            }
        }
        return result;
    }
}
"@
        } catch { return Get-NetTCPConnection -State Listen,Established -ErrorAction Stop }
    }
    try { [WinarterLocalTcp]::Snapshot() }
    catch { Get-NetTCPConnection -State Listen,Established -ErrorAction Stop }
}
function Get-WinarterPF([int]$Port) {
    $pf = Get-Service -Name ProxiFyreService -ErrorAction SilentlyContinue
    $driver = Get-Service -Name NDISRD -ErrorAction SilentlyContinue
    $cfg = $null
    try { $cfg = Read-WinarterData (Join-Path $pfRoot 'app-config.json') 2097152 } catch {}
    $apps = @()
    foreach ($rule in $cfg.proxies) {
        if ($rule.enabled -ne $false -and $rule.socks5ProxyEndpoint -eq "127.0.0.1:$Port") {
            $apps += @($rule.appNames)
        }
    }
    [pscustomobject]@{
        installed = [bool]$pf
        running = ($pf.Status -eq 'Running')
        driver = ($driver.Status -eq 'Running')
        apps = $apps
        excludes = @($cfg.excludes)
    }
}
function Test-ExternalAddress([string]$Address) {
    $ip = $null
    if (![Net.IPAddress]::TryParse($Address,[ref]$ip)) { return $false }
    if ($ip.IsIPv4MappedToIPv6) { $ip = $ip.MapToIPv4() }
    if ([Net.IPAddress]::IsLoopback($ip) -or $ip.IsIPv6LinkLocal -or $ip.IsIPv6Multicast -or $ip.IsIPv6SiteLocal) { return $false }
    $bytes = $ip.GetAddressBytes()
    if ($bytes.Length -eq 16) { return (($bytes[0] -band 254) -ne 252 -and !$ip.Equals([Net.IPAddress]::IPv6Any)) }
    # Private, link local, CGNAT and common fake-IP ranges are not bypass evidence.
    return !($bytes[0] -in 0,10,127 -or $bytes[0] -ge 224 -or
        ($bytes[0] -eq 172 -and $bytes[1] -ge 16 -and $bytes[1] -le 31) -or
        ($bytes[0] -eq 192 -and $bytes[1] -eq 168) -or ($bytes[0] -eq 169 -and $bytes[1] -eq 254) -or
        ($bytes[0] -eq 100 -and $bytes[1] -ge 64 -and $bytes[1] -le 127) -or
        ($bytes[0] -eq 198 -and $bytes[1] -in 18,19))
}
function Get-WinarterSamples($Rules, $Processes, $Connections, $PF, [int]$Port, [bool]$Verified, [int]$BypassPort=0) {
    $byPath = @{}
    $byName = @{}
    $names = @{}
    foreach ($r in $Rules) {
        if (!$r.app -or $r.disabled -or $r.domain) { continue }
        $p = $r.app.Replace('/','\')
        $name = ($p -split '\\')[-1]
        $names[$name] = $true
        if ($byName[$name] -or $byPath[$p]) { continue }
        if ($p -eq $name) { $byName[$name] = $r.id } else { $byPath[$p] = $r.id }
    }
    $samples = @{}
    foreach ($r in (Get-WinarterRules $Rules)) {
        $p = $r.app.Replace('/','\')
        $name = ($p -split '\\')[-1]
        $exclude = ($name -in $PF.excludes -or $p -in $PF.excludes -or $name -in $deny)
        $samples[$r.id] = [pscustomobject]@{
            id=$r.id; processes=0; local=0; external=0; known=[bool](Test-WinarterPath $p)
            pf=(!$exclude -and ($p -in $PF.apps -or $name -in $PF.apps)); excluded=$exclude
        }
    }
    $pidMap = @{}
    foreach ($proc in $Processes.Values) {
        $base = $proc.ProcessName + '.exe'
        if (!$names[$base]) { continue }
        $path = $proc.Path
        $ruleId = $null
        if ($path -and $byPath[$path]) { $ruleId = $byPath[$path] }
        elseif ($byName[$base]) { $ruleId = $byName[$base] }
        if (!$ruleId -or !$samples[$ruleId]) { continue }
        $pidMap[[int]$proc.Id] = $ruleId
        $samples[$ruleId].processes++
    }
    foreach ($c in $Connections) {
        $ruleId = $pidMap[[int]$c.OwningProcess]
        if (!$ruleId) { continue }
        if ($c.RemoteAddress -in '127.0.0.1','::ffff:127.0.0.1','::1') {
            if ($Verified -and ($c.RemotePort -eq $Port -or ($BypassPort -gt 0 -and $c.RemotePort -eq $BypassPort))) { $samples[$ruleId].local++ }
        } elseif (Test-ExternalAddress $c.RemoteAddress) { $samples[$ruleId].external++ }
    }
    foreach ($r in (Get-WinarterRules $Rules)) { $samples[$r.id] }
}
function Get-WinarterStartup {
    (Get-ItemProperty -LiteralPath $watchKey -Name $watchName -ErrorAction SilentlyContinue).$watchName
}
function Get-WinarterCheck([switch]$Interactive) {
    $db = Read-WinarterData (Join-Path $root 'state.json')
    if ($null -eq $db) { $db = @{policy=@{rules=@()};rev=0;link=$null} }
    if (!$db.policy -or $null -eq $db.rev) { throw 'Invalid Winarter state' }
    $processes = @{}
    $session = [Diagnostics.Process]::GetCurrentProcess().SessionId
    foreach ($proc in (Get-Process)) {
        if ($proc.SessionId -eq $session -or $proc.ProcessName -in 'verge-mihomo','verge-mihomo-alpha') {
            $processes[$proc.Id] = $proc
        }
    }
    $sockets = @(Get-WinarterSockets)
    $listeners = @($sockets | Where-Object { $_.State -eq 'Listen' })
    $core = Get-WinarterLink $listeners $processes -Interactive:$Interactive
    $port = if ($core.online -and $null -ne $core.mixedPort) { [int]$core.mixedPort } else { Get-VergePort }
    $tun = if ($core.online -and $null -ne $core.tun) { $core.tun } else { (Get-VergeSetting 'verge.yaml' 'enable_tun_mode') -eq 'true' }
    $status = Test-WinarterCore $listeners $processes $port
    if ($status -eq 'owned') {
        if (Test-WinarterSocks $port) { $status = 'ready' } else { $status = 'handshake' }
    }
    $pf = Get-WinarterPF $port
    $system = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings' -ErrorAction SilentlyContinue
    $bypassPort = [int]$core.bypassPort
    $bypassRequested = [bool]($db.policy.bypassClash -or $core.bypassRequested)
    if ($bypassRequested -and $tun) { $bypassPort = 0 }
    $endpoints = @("127.0.0.1:$port")
    if ($bypassPort -gt 0) { $endpoints += "127.0.0.1:$bypassPort" }
    $urls = @($endpoints | ForEach-Object { "http://$_" })
    $envCount = 0
    foreach ($key in $variables) {
        if ([Environment]::GetEnvironmentVariable($key,'User') -in $urls) { $envCount++ }
    }
    # Optional local compatibility with a pre-existing proxy pause switch.
    # The adapter reads one value, never imports or executes external scripts.
    $pauseKey = (Read-WinarterData (Join-Path $directory 'compat.json') 4096).pauseKey
    $paused = $false
    if ($pauseKey -match '^[a-zA-Z0-9_-]{1,64}$') {
        $pause = Get-ItemProperty -LiteralPath ("HKCU:\Software\" + $pauseKey) -Name 'PausedProxyVariables' -ErrorAction SilentlyContinue
        $paused = @($pause.PausedProxyVariables -split ',' | Where-Object { $_ -in $variables }).Count -gt 0
    }
    $applied = $null
    if (!$core) { $applied = $false }
    elseif (!$core.compatibility) { $applied = [bool]($core.linked -and $core.online -and $core.applied -and !$core.processOff -and $db.rev -eq $core.rev) }
    $rows = @(Get-WinarterSamples $db.policy.rules $processes ($sockets | Where-Object { $_.State -eq 'Established' }) $pf $port ($status -eq 'ready') $bypassPort)
    $heartbeat = $null
    try { $heartbeat = Read-WinarterData (Join-Path $directory 'status.json') 4096 } catch {}
    $clock = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $state = [pscustomobject]@{
        rev=[long]$db.rev; port=$port; bypassPort=$bypassPort; status=$status; tun=$tun; system=($system.ProxyEnable -eq 1 -and $system.ProxyServer -in $endpoints)
        bypassRequested=$bypassRequested
        envCount=$envCount; paused=$paused; linked=[bool]$db.link; applied=$applied
        pfInstalled=$pf.installed; pfRunning=$pf.running; pfDriver=$pf.driver
        rows=$rows; autostart=((Get-WinarterStartup) -eq $watchCmd)
        watching=(Test-WinarterWatch); timestamp=$clock
        healthy=($heartbeat -and $heartbeat.rev -eq $db.rev -and $heartbeat.status -ne 'unavailable' -and [math]::Abs($clock-$heartbeat.timestamp) -lt 30)
    }
    [pscustomobject]@{ state=$state; rules=@(Get-WinarterRules $db.policy.rules) }
}
function Get-ProxyEnvironment([int]$Port) {
    $envs = [ordered]@{}
    foreach ($key in $variables) { $envs[$key] = "http://127.0.0.1:$Port" }
    return $envs
}
function Get-ProxyProfile($State) {
    $ready = $State.status -eq 'ready' -and !$State.paused -and $State.linked -and $State.applied -ne $false
    # A missing or unverified gateway is not permission to revert to the core.
    if ($State.bypassRequested -and ($State.bypassPort -le 0 -or $State.tun)) { $ready = $false }
    $ids = @()
    $envs = @{}
    if ($ready) {
        $ids = @($State.rows | Where-Object { $_.known } | ForEach-Object { $_.id })
        $endpoint = if ($State.bypassPort -gt 0) { $State.bypassPort } else { $State.port }
        $envs = Get-ProxyEnvironment $endpoint
    }
    # Never persist browser data, process names, remote addresses or service tokens.
    [pscustomobject]@{rev=$State.rev; rules=$ids; environment=$envs}
}
function Save-WinarterProfile($Check) {
    Write-WinarterData (Join-Path $directory 'profiles.json') (Get-ProxyProfile $Check.state)
}
function Initialize-WinarterDirectory {
    foreach ($d in @($root,$directory)) {
        if (![IO.Directory]::Exists($d)) { [void][IO.Directory]::CreateDirectory($d) }
        if ([IO.File]::GetAttributes($d) -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected link in Winarter data path' }
    }
}
function Test-WinarterWatch {
    $path = Join-Path $directory 'watch.lock'
    if (![IO.File]::Exists($path)) { return $false }
    try {
        $test = [IO.File]::Open($path,'Open','ReadWrite','None')
        $test.Dispose()
        return $false
    } catch [IO.IOException] { return $true }
}
function Stop-WinarterWatch {
    $flag = Join-Path $directory 'watch.enabled'
    if ([IO.File]::Exists($flag)) { [IO.File]::Delete($flag) }
    for ($i=0; $i -lt 120; $i++) {
        if (!(Test-WinarterWatch)) { return }
        Start-Sleep -Milliseconds 125
    }
    throw 'Watch is busy. Retry shortly.'
}
function Start-WinarterWatchProcess {
    # A PowerShell 7 parent can hide Windows PowerShell's Get-FileHash.
    # Pass only the system module directory to this 5.1 child.
    $previous = $env:PSModulePath
    try {
        $env:PSModulePath = Join-Path ([IO.Path]::GetDirectoryName($psExe)) 'Modules'
        Start-Process -FilePath $psExe -ArgumentList $watchArgs -WindowStyle Hidden -PassThru
    } finally { $env:PSModulePath = $previous }
}
function Start-WinarterWatch {
    if ($PSCommandPath -ne $installed) { throw 'Unexpected monitor path' }
    $flag = Join-Path $directory 'watch.enabled'
    $lockFile = Join-Path $directory 'watch.lock'
    $resultFile = Join-Path $directory 'status.json'
    try { $lock = [IO.File]::Open($lockFile,'OpenOrCreate','ReadWrite','None') }
    catch [IO.IOException] { return }
    try {
        $digest = (Get-FileHash -LiteralPath $installed).Hash
        while ([IO.File]::Exists($flag)) {
            try {
                $check = Get-WinarterCheck
                Save-WinarterProfile $check
                Write-WinarterData $resultFile @{rev=$check.state.rev;status=$check.state.status;timestamp=$check.state.timestamp;watchPid=$PID}
            } catch {
                Write-WinarterData (Join-Path $directory 'profiles.json') @{rev=-1;rules=@();environment=@{}}
                Write-WinarterData $resultFile @{status='unavailable';timestamp=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds();rev=-1;watchPid=$PID}
            }
            for ($i=0; $i -lt 16 -and [IO.File]::Exists($flag); $i++) { Start-Sleep -Milliseconds 500 }
            if ([IO.File]::Exists($flag) -and (Get-FileHash -LiteralPath $installed).Hash -ne $digest) {
                $lock.Dispose()
                Start-WinarterWatchProcess | Out-Null
                return
            }
        }
    } finally { $lock.Dispose() }
}
function Enable-WinarterWatch([switch]$AtLogon, [switch]$Restart) {
    if ($AtLogon) {
        $current = Get-WinarterStartup
        if ($current -and $current -ne $watchCmd) { throw 'Unexpected startup entry. Left unchanged.' }
    }
    if ($Restart) { Stop-WinarterWatch }
    if ($PSCommandPath -ne $installed) {
        if ((Test-WinarterWatch) -and (Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath $PSCommandPath).Hash) { Stop-WinarterWatch }
        [IO.File]::Copy($PSCommandPath, $installed, $true)
    }
    if ($AtLogon) {
        if (!(Test-Path -LiteralPath $watchKey)) { New-Item -Path $watchKey -Force | Out-Null }
        New-ItemProperty -LiteralPath $watchKey -Name $watchName -PropertyType String -Value $watchCmd -Force | Out-Null
    }
    [IO.File]::WriteAllText((Join-Path $directory 'watch.enabled'), '1', $utf)
    if (!(Test-WinarterWatch)) {
        # A stale heartbeat or another process holding the lock is not proof
        # that the newly launched watcher completed its first check.
        $statusPath = Join-Path $directory 'status.json'
        if ([IO.File]::Exists($statusPath)) { [IO.File]::Delete($statusPath) }
        $started = Start-WinarterWatchProcess
        try {
            for ($i=0; $i -lt 150; $i++) {
                if ($started.HasExited) { break }
                # Do not compete for watch.lock while the new process starts.
                $heartbeat = Read-WinarterData $statusPath 4096
                if ($heartbeat.watchPid -eq $started.Id -and (Test-WinarterWatch)) { return }
                Start-Sleep -Milliseconds 100
            }
            throw 'Application monitor startup was not confirmed.'
        } finally { $started.Dispose() }
    }
}
function Disable-WinarterWatch {
    if ((Get-WinarterStartup) -eq $watchCmd) {
        Remove-ItemProperty -LiteralPath $watchKey -Name $watchName
    }
    Stop-WinarterWatch
    foreach ($name in @('status.json','profiles.json')) {
        $item = Join-Path $directory $name
        if ([IO.File]::Exists($item)) { [IO.File]::Delete($item) }
    }
}
function Invoke-WinarterWatchAction([string]$Action) {
    # The watcher holds watch.lock for its lifetime. Hold a separate lock
    # across stop + start so two windows cannot interleave their requests.
    $gate = [IO.File]::Open((Join-Path $directory 'control.lock'),'OpenOrCreate','ReadWrite','None')
    try {
        switch ($Action) {
            'Start' { Enable-WinarterWatch }
            'Restart' { Enable-WinarterWatch -Restart }
            'Enable' { Enable-WinarterWatch -AtLogon }
            'Disable' { Disable-WinarterWatch }
            'Stop' { Stop-WinarterWatch }
            default { throw 'Unknown monitor command.' }
        }
    } finally { $gate.Dispose() }
}
function Start-WinarterApplication([string]$RuleId,[long]$Rev,[string]$ExpectedPath) {
    $check = Get-WinarterCheck -Interactive
    $state = $check.state
    $r = @($check.rules | Where-Object { $_.id -ceq $RuleId })
    if ($Rev -ne $state.rev -or $r.Count -ne 1 -or $ExpectedPath -ine $r[0].app) { throw '规则已变化，请重新检测。' }
    $app = $r[0].app
    if (!(Test-WinarterPath $app)) { throw '请用完整的本机程序路径设置代理，不能启动代理组件。' }
    if ($state.applied -ne $true -or !$state.linked -or $state.status -ne 'ready' -or $state.paused) { throw '未确认代理可用或用户已暂停，未启动程序。' }
    if ($state.bypassRequested -and $state.bypassPort -le 0) { throw '独立直连入口尚未就绪，请检查 TUN 和入口状态，未启动程序。' }
    $row = $state.rows | Where-Object { $_.id -ceq $RuleId }
    if ($row.processes -gt 0) { throw '程序已经运行。请先自行退出，再使用代理启动。' }
    if ([Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw '请以普通用户身份启动应用。'
    }
    Save-WinarterProfile $check
    $plan = Get-ProxyProfile $state
    if ($RuleId -cnotin $plan.rules) { throw '该应用不符合代理启动条件。' }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.UseShellExecute = $false
    $info.FileName = $app
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($app)
    $info.EnvironmentVariables.Remove('WINARTER_APP_CONFIRM')
    foreach ($entry in $plan.environment.GetEnumerator()) { $info.EnvironmentVariables[$entry.Key] = $entry.Value }
    $launched = [Diagnostics.Process]::Start($info)
    if (!$launched) { throw '未能启动应用。' }
    $launched.Dispose()
}
function Export-WinarterPF($Check) {
    $state = $Check.state
    if ($state.status -ne 'ready' -or !$state.linked -or $state.paused -or $state.applied -eq $false) { throw '代理未就绪，未生成配置。' }
    $paths = @()
    foreach ($r in $Check.rules) {
        $row = $state.rows | Where-Object { $_.id -ceq $r.id }
        if ($row.known -and !$row.excluded) { $paths += $r.app }
    }
    if (!$paths.Count) { throw '没有可导出的完整应用路径。' }
    # Single proxy rule for review and import. Never overwrite app-config.json.
    $draft = [ordered]@{
        id=[guid]::NewGuid().ToString(); enabled=$true; appNames=$paths; includeChildren=$false
        socks5ProxyEndpoint="127.0.0.1:$($state.port)"; socks5Transport='TCP'
        supportedProtocols=@('TCP'); supportedAddressFamilies=@('IPv4','IPv6')
    }
    Write-WinarterData (Join-Path $directory 'proxifyre-rule.json') $draft
}
function Show-WinarterCheck($Check) {
    $state = $Check.state
    $label = @{ready='已通过进程归属和 SOCKS5 检查';foreign='端口被其他进程占用';missing='未找到混合端口';handshake='握手失败';offline='未监听'}
    Write-Host ("Clash  127.0.0.1:{0}  {1}" -f $state.port,$label[$state.status])
    Write-Host ("系统代理匹配 {0} · 用户代理变量 {1}/5 · TUN {2} · ProxiFyre 运行 {3} · 驱动 {4}" -f $state.system,$state.envCount,$state.tun,$state.pfRunning,$state.pfDriver)
    Write-Host ("守护运行 {0} · 登录自启 {1} · 规则版本 {2} · 代理应用 {3}" -f $state.watching,$state.autostart,$state.rev,$state.rows.Count)
    if ($state.paused) { Write-Host '原专用代理已手动暂停，代理启动已禁用。' }
    if ($state.applied -eq $false -or !$state.linked) { Write-Host '未确认规则生效，已暂停生成代理启动配置。' }
    $n=0
    foreach ($r in $Check.rules) {
        $n++
        $row = $state.rows | Where-Object { $_.id -ceq $r.id }
        $result = if (!$row.processes) { '未运行' } elseif ($row.local) { '已连接本机代理' } elseif ($row.external) { '检测到外部连接' } else { '等待流量' }
        Write-Host ("{0,2}. {1}  {2}  本机代理 {3}  外部 TCP {4}" -f $n,[IO.Path]::GetFileName($r.app),$result,$row.local,$row.external)
    }
    Write-Host '外部连接也可能由 TUN 接管。最终出口以 Winarter 的实际连接为准。'
}
if ($Mode -eq 'Library') { return }
if ($Json) { [Console]::OutputEncoding = $utf }
if ($Mode -notin 'Status','Check') { Initialize-WinarterDirectory }
if ($Mode -eq 'Watch') { Start-WinarterWatch; return }
if ($Mode -eq 'Stop') { Invoke-WinarterWatchAction $Mode; return }
if ($Mode -eq 'Launch') {
    Start-WinarterApplication $Id $Revision $env:WINARTER_APP_CONFIRM
    if ($Json) { Write-Output '{"started":true}' }
    return
}
if ($Mode -eq 'Menu') {
    do {
        $check = Get-WinarterCheck -Interactive
        Show-WinarterCheck $check
        $choice = Read-Host '输入应用序号代理启动，C 更新配置，E 开启守护，D 停止并取消自启，P 导出 ProxiFyre 规则，R 刷新，Q 退出'
        try {
            if ($choice -match '^\d{1,4}$' -and [int]$choice -ge 1 -and [int]$choice -le $check.rules.Count) {
                $target = $check.rules[([int]$choice - 1)]
                Write-Host ('将仅为本次启动及其子进程设置代理变量。部分程序会忽略这些变量。' + $target.app)
                if ((Read-Host '确认启动请输入 Y') -eq 'Y') { Start-WinarterApplication $target.id $check.state.rev $target.app }
            } elseif ($choice -eq 'C') { Save-WinarterProfile $check }
            elseif ($choice -eq 'E') { Invoke-WinarterWatchAction 'Enable' }
            elseif ($choice -eq 'D') { Invoke-WinarterWatchAction 'Disable' }
            elseif ($choice -eq 'P') { Export-WinarterPF $check; Write-Host "已导出到 $directory\proxifyre-rule.json" }
        } catch { Write-Warning $_.Exception.Message }
    } while ($choice -ne 'Q')
    return
}
if ($Mode -eq 'Disable') {
    Invoke-WinarterWatchAction $Mode
    if ($Json) { Write-Output '{"watching":false,"autostart":false}'; return }
}
if ($Mode -in 'Start','Restart','Enable') { Invoke-WinarterWatchAction $Mode }
$check = Get-WinarterCheck -Interactive:($Mode -in 'Configure','Export','Start','Restart','Enable')
if ($Mode -in 'Configure','Enable') { Save-WinarterProfile $check }
if ($Mode -eq 'Export') { Export-WinarterPF $check }
if ($Json) { $check.state | ConvertTo-Json -Depth 6 -Compress } else { Show-WinarterCheck $check }
