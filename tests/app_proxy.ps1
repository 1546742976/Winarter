# Offline, user-data-free regression tests. Do not change real apps, services, startup or proxy settings.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\scripts\app-proxy.ps1') -Mode Library
function Assert-ProxyTest([bool]$Success,[string]$Description) {
    if (!$Success) { throw "FAILED: $Description" }
}
$root=Join-Path ([IO.Path]::GetTempPath()) ('winarter-app-test-'+[guid]::NewGuid().ToString('N'))
$directory=$vergeDir=$root
[void][IO.Directory]::CreateDirectory($root)
try {
    $rules = @(
        @{id='1';app='Chat.exe';action='direct'},
        @{id='2';app='C:\Tools\chat.exe';action='proxy'},
        @{id='3';app='C:\Tools\mail.exe';action='named';disabled=$true},
        @{id='4';app='C:\Tools\mail.exe';action='named'},
        @{id='5';app='C:\Tools\mail.exe';action='proxy'},
        @{id='6';app='';domain='a.test';action='proxy'},
        @{id='7';app='browser.exe';domain='a.test';action='proxy'},
        @{id='8';app='C:\Tools\test.exe';action='block'},
        @{id='9';app='C:\Tools\other.exe';action='follow'},
        @{id='10';app='C:\first\game.exe';action='direct'},
        @{id='11';app='game.exe';action='proxy'}
    )
    Assert-ProxyTest (((Get-WinarterRules $rules).id -join ',') -ceq '4,11') 'app precedence, site scope and disabled rules'
    $pf=[pscustomobject]@{apps=@('mail.exe','game.exe');excludes=@('game.exe')}
    $procs=@{
        1=@{Id=1;ProcessName='mail';Path='C:\TOOLS\Mail.exe'}
        2=@{Id=2;ProcessName='game';Path='C:\first\GAME.exe'}
        3=@{Id=3;ProcessName='game';Path='C:\second\game.exe'}
        4=@{Id=4;ProcessName='verge-mihomo'}
        5=@{Id=5;ProcessName='other'}
    }
    $sockets=@(
        @{OwningProcess=1;RemoteAddress='127.0.0.1';RemotePort=7897},
        @{OwningProcess=1;RemoteAddress='::ffff:127.0.0.1';RemotePort=7897},
        @{OwningProcess=1;RemoteAddress='127.0.0.1';RemotePort=9999},
        @{OwningProcess=1;RemoteAddress='192.168.1.2';RemotePort=443},
        @{OwningProcess=1;RemoteAddress='198.18.10.1';RemotePort=443},
        @{OwningProcess=1;RemoteAddress='fd00::2';RemotePort=443},
        @{OwningProcess=1;RemoteAddress='203.0.113.2';RemotePort=443},
        @{OwningProcess=2;RemoteAddress='127.0.0.1';RemotePort=7897},
        @{OwningProcess=3;RemoteAddress='2001:db8::1';RemotePort=443}
    )
    $rows=@(Get-WinarterSamples $rules $procs $sockets $pf 7897 $true)
    Assert-ProxyTest ($rows.Count -eq 2 -and $rows[0].processes -eq 1 -and $rows[0].local -eq 2 -and $rows[0].external -eq 1 -and $rows[0].pf) 'per-path TCP counts'
    Assert-ProxyTest ($rows[1].processes -eq 1 -and $rows[1].local -eq 0 -and $rows[1].external -eq 1 -and !$rows[1].pf) 'path exception, IPv6 and exclusions'
    Assert-ProxyTest (!(Get-WinarterSamples $rules $procs $sockets $pf 7897 $false)[0].local) 'unverified port is not credited'
    Assert-ProxyTest ((Get-WinarterSamples $rules $procs $sockets $pf 7897 $true 9999)[0].local -eq 3) 'new Winarter listener and legacy core sessions'
    $gateway=@{LocalAddress='127.0.0.1';LocalPort=9999;OwningProcess=15}
    Assert-ProxyTest ((Get-WinarterGateway @($gateway) 15 9999) -eq 9999) 'verified worker port'
    Assert-ProxyTest ((Get-WinarterGateway @($gateway) 16 9999) -eq 0) 'another process cannot claim the worker port'
    $listener=@{OwningProcess=4;LocalAddress='127.0.0.1';LocalPort=7897}
    Assert-ProxyTest ((Test-WinarterCore @($listener) $procs 7897) -eq 'owned') 'core owner'
    $listener.OwningProcess=5
    Assert-ProxyTest ((Test-WinarterCore @($listener) $procs 7897) -eq 'foreign') 'foreign listener'
    Assert-ProxyTest ((Test-WinarterCore @($listener) $procs 7898) -eq 'offline') 'changed port'
    Assert-ProxyTest ((Get-VergePort) -eq 0) 'no default when config missing'
    $runtime=Join-Path $root 'clash-verge.yaml'
    [IO.File]::WriteAllText((Join-Path $root 'verge.yaml'),'verge_mixed_port: 7897')
    Assert-ProxyTest ((Get-VergePort) -eq 7897) 'Verge fallback'
    [IO.File]::WriteAllText($runtime,"  mixed-port: 1234" + [Environment]::NewLine + 'mixed-port: 10623')
    Assert-ProxyTest ((Get-VergePort) -eq 10623) 'runtime wins and port length changes'
    [IO.File]::WriteAllText($runtime,'mixed-port: 0')
    Assert-ProxyTest ((Get-VergePort) -eq 0) 'disabled mixed port'
    foreach($entry in @('\\server\share\app.exe','C:\Apps\..\test.exe','C:\Apps\client.cmd','C:\Windows\winarter.exe','test.exe','C:\foo.exe:bar.exe')) {
        Assert-ProxyTest (!(Test-WinarterPath $entry)) 'reject invalid launch path'
    }
    $rows[0].known=$true
    $state=[pscustomobject]@{rows=$rows;port=7897;status='ready';rev=1;linked=$true;applied=$true;paused=$false}
    $plan=Get-ProxyProfile $state
    Assert-ProxyTest ($plan.rules.Count -eq 1 -and $plan.rules[0] -eq '4' -and $plan.environment.Count -eq 5 -and !$plan.environment.NO_PROXY) 'process-only launch config'
    $state | Add-Member -NotePropertyName bypassPort -NotePropertyValue 9999
    Assert-ProxyTest ((Get-ProxyProfile $state).environment.HTTPS_PROXY -eq 'http://127.0.0.1:9999') 'launch routes site exceptions before proxy'
    $check=@{state=$state;rules=@(Get-WinarterRules $rules)}
    Save-WinarterProfile $check
    Export-WinarterPF $check
    $pfFile=Read-WinarterData (Join-Path $directory 'proxifyre-rule.json')
    Assert-ProxyTest ($pfFile.appNames.Count -eq 1 -and !$pfFile.includeChildren -and $pfFile.socks5ProxyEndpoint -eq '127.0.0.1:7897') 'bounded ProxiFyre export'
    $state.port=27340
    $state.bypassPort=0
    $state | Add-Member -NotePropertyName bypassRequested -NotePropertyValue $true
    $pendingPlan=Get-ProxyProfile $state
    Assert-ProxyTest (!$pendingPlan.rules.Count -and !$pendingPlan.environment.Count) 'requested gateway cannot silently use the mixed port'
    $state.bypassPort=9999
    $state | Add-Member -NotePropertyName tun -NotePropertyValue $true
    Assert-ProxyTest (!(Get-ProxyProfile $state).rules.Count) 'TUN pauses gateway-dependent launch'
    $state.tun=$false
    Assert-ProxyTest ((Get-ProxyProfile $state).environment.HTTP_PROXY -eq 'http://127.0.0.1:9999') 'verified gateway resumes launch'
    $state.bypassRequested=$false
    $state.bypassPort=0
    Save-WinarterProfile $check
    $file=Join-Path $directory 'profiles.json'
    Assert-ProxyTest ((Read-WinarterData $file).environment.HTTPS_PROXY -eq 'http://127.0.0.1:27340') 'atomic port refresh'
    Assert-ProxyTest ([IO.File]::ReadAllText($file) -notmatch 'mail.exe|203\.0\.113|a\.test') 'profiles have no traffic, targets or application paths'
    $state.paused=$true
    Assert-ProxyTest (!(Get-ProxyProfile $state).rules.Count) 'manual pause'
    $state.paused=$false;$state.applied=$false
    Assert-ProxyTest (!(Get-ProxyProfile $state).rules.Count) 'unlinked rules'
    $state.applied=$true;$state.status='foreign'
    Save-WinarterProfile $check
    Assert-ProxyTest (!(Read-WinarterData $file).rules.Count) 'fail closed on foreign listener'
    $handle=[IO.File]::Open((Join-Path $directory 'watch.lock'),'OpenOrCreate','ReadWrite','None')
    try { Assert-ProxyTest (Test-WinarterWatch) 'one watcher per user' } finally { $handle.Dispose() }
    Assert-ProxyTest (!(Test-WinarterWatch)) 'watch releases lock'
    # Use a real hidden watcher in a temporary copy. Only the diagnostics
    # are synthetic. No startup registry or production data is used.
    & {
        $fixture = Join-Path $root 'app-proxy.ps1'
        $runner = Join-Path $root 'watch-test.ps1'
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot '..\scripts\app-proxy.ps1') -Destination $fixture
        $tempHome = $root
        . $fixture -Mode Library
        $root=$directory=$tempHome
        $installed=$fixture
        $watchKey='InvalidTestDrive:\do-not-modify-startup'
        $watchArgs='-NoProfile -NonInteractive -WindowStyle Hidden -File "' + $runner + '"'
        $beat=Join-Path $directory 'status.json'
        $controller=Join-Path $directory 'control.lock'
        $body=@'
. (Join-Path $PSScriptRoot 'app-proxy.ps1') -Mode Library
$root=$directory=$PSScriptRoot
$installed=Join-Path $directory 'app-proxy.ps1'
function Get-WinarterCheck {
    @{state=@{status='offline';rev=19;timestamp=[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()}}
}
Start-WinarterWatch
'@
        [IO.File]::WriteAllText($runner,$body,$utf)
        try {
            Write-WinarterData $beat @{rev=19;status='ready';watchPid=-1}
            $beforeModules = $env:PSModulePath
            Invoke-WinarterWatchAction 'Start'
            Assert-ProxyTest ($env:PSModulePath -ceq $beforeModules) 'launcher keeps the caller module path'
            $first=Read-WinarterData $beat
            Assert-ProxyTest ((Test-WinarterWatch) -and $first.watchPid -gt 0 -and $first.status -eq 'offline') 'start verified even with Clash offline'
            Invoke-WinarterWatchAction 'Start'
            Assert-ProxyTest ((Read-WinarterData $beat).watchPid -eq $first.watchPid) 'start is idempotent'
            $busy=[IO.File]::Open($controller,'Open','ReadWrite','None')
            $rejected=$false
            try { Invoke-WinarterWatchAction 'Restart' } catch [IO.IOException] { $rejected=$true } finally { $busy.Dispose() }
            Assert-ProxyTest ($rejected -and (Test-WinarterWatch) -and (Read-WinarterData $beat).watchPid -eq $first.watchPid) 'concurrent command cannot stop the running watch'
            Invoke-WinarterWatchAction 'Restart'
            $second=Read-WinarterData $beat
            Assert-ProxyTest ((Test-WinarterWatch) -and $second.watchPid -gt 0 -and $second.watchPid -ne $first.watchPid) 'restart confirms a new process'
            Invoke-WinarterWatchAction 'Stop'
            Assert-ProxyTest (!(Test-WinarterWatch)) 'watch stops cooperatively'
            Invoke-WinarterWatchAction 'Restart'
            Assert-ProxyTest ((Test-WinarterWatch) -and (Read-WinarterData $beat).watchPid -ne $second.watchPid) 'restart recovers after an unexpected stop'
            Write-Host 'Isolated watcher start, duplicate prevention, restart and recovery passed.'
        } finally {
            Stop-WinarterWatch
        }
    }
    Write-Host 'Winarter proxy precedence, ownership, live configuration, pause, privacy and lock checks passed.'
} finally {
    foreach ($name in @('watch.lock','clash-verge.yaml','verge.yaml','profiles.json','proxifyre-rule.json','app-proxy.ps1','watch-test.ps1','control.lock','status.json')) {
        $file = Join-Path $directory $name
        if ([IO.File]::Exists($file)) { [IO.File]::Delete($file) }
    }
    [IO.Directory]::Delete($root, $false)
}
