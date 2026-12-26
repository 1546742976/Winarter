# Only -CheckPreflightOnly is local. All process, network, registry, service
# and installer operations are restricted to a disposable GitHub runner.
param([switch]$CheckPreflightOnly)
$ErrorActionPreference = 'Stop'
function Assert-SharedPreflight {
    $root = Join-Path $PSScriptRoot '..\src-tauri'
    $config = Get-Content -LiteralPath (Join-Path $root 'tauri.conf.json') -Raw | ConvertFrom-Json
    if ($config.bundle.windows.nsis.installerHooks -ne 'installer.nsh') { throw 'NSIS hook disconnected' }
    $hooks = Get-Content -LiteralPath (Join-Path $root 'installer.nsh') -Raw
    $hooks = ($hooks -split '\r?\n' | ForEach-Object { $_.Trim() } | Where-Object { $_ -and !$_.StartsWith(';') }) -join "`n"
    # The ordinary GUI's reinstall page can invoke an old uninstaller *before*
    # the install section. Force in-place update mode before it reaches there.
    $init = [regex]::Match($hooks, '(?ms)^Function WinarterBeforeReinstall\n(.*?)^FunctionEnd$').Groups[1].Value
    if (!$hooks.Contains('!define MUI_CUSTOMFUNCTION_GUIINIT WinarterBeforeReinstall') -or
        !$init.Contains('StrCpy $UpdateMode 1') -or !$init.Contains('StrCpy $PassiveMode 1') -or
        $init -match 'Exec|--stop-worker') { throw 'GUI can run a legacy uninstaller before the Guard preflight' }
    # Walk the hook's conditional depth. The same packaged helper is required
    # on every path, independent of /S, /P, /UPDATE or ordinary GUI mode.
    $pre = [regex]::Match($hooks, '(?ms)^!macro NSIS_HOOK_PREINSTALL\n(.*?)^!macroend$').Groups[1].Value
    $depth = 0
    $checks = 0
    $extracted = $false
    foreach ($line in ($pre -split '\n')) {
        if ($line -match '^\$\{If(?:Not)?\}') { $depth++ }
        if ($line -eq '${EndIf}') { $depth-- }
        if ($depth -lt 0 -or $line -match '^(?:IfSilent|Abort|Return|Goto|Quit|Call|Exec|nsExec::|!if)|--stop-worker') {
            throw 'Unconditional preflight can be bypassed'
        }
        if ($line -eq 'File "/oname=$PLUGINSDIR\winarter-preflight.exe" "${MAINBINARYSRCPATH}"' -and $depth -eq 0) {
            $extracted = $true
        }
        if ($line -eq '!insertmacro WinarterStop "$PLUGINSDIR\winarter-preflight.exe" "--prepare-upgrade" winarter_install') {
            if (!$extracted -or $depth -ne 0) { throw 'Guard preflight is conditional or uses a legacy executable' }
            $checks++
        }
    }
    $stop = [regex]::Match($hooks, '(?ms)^!macro WinarterStop .+?\n(.*?)^!macroend$').Groups[1].Value
    if ($depth -ne 0 -or $checks -ne 1 -or !$stop.Contains('nsExec::ExecToStack') -or
        !$stop.Contains('${If} $0 != 0') -or $stop -notmatch '(?m)^SetErrorLevel 3\nAbort$' -or
        !$hooks.Contains('!insertmacro WinarterStop "$INSTDIR\winarter.exe" "--prepare-upgrade" winarter_upgrade')) {
        throw 'An unsuccessful preflight must cancel interactive, silent and update installations'
    }
    $post = [regex]::Match($hooks, '(?ms)^!macro NSIS_HOOK_POSTINSTALL\n(.*?)^!macroend$').Groups[1].Value
    if ($post -notmatch '(?m)^nsExec::ExecToStack /TIMEOUT=30000 ."\$INSTDIR\\winarter\.exe" --sync-edge.$' -or
        [regex]::Matches($hooks, '--sync-edge').Count -ne 1) {
        throw 'Installed Edge extension must sync only after all resources are in place'
    }
    Write-Host 'Static NSIS checks passed: shared preflight, failure abort, protected uninstall and Edge update hook.'
}
Assert-SharedPreflight
if ($CheckPreflightOnly) { return }
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'This check is only for a GitHub-hosted Windows runner'
}
$folder = Join-Path $env:RUNNER_TEMP 'WinarterTest'
$source = Join-Path $folder 'winarter.exe'
$mcp = Join-Path $env:LOCALAPPDATA 'Winarter\MCP'
$connector = Join-Path $mcp 'winarter-mcp.exe'
$receipt = Join-Path $mcp 'installed.json'
$owner = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$client = 'HKCU:\Software\Winarter\Guard'
$server = 'HKLM:\Software\Winarter\Guard'
$installer = Get-ChildItem -LiteralPath release -Filter '*-windows-x64.exe'
$reference = Join-Path $env:SystemRoot 'System32\curl.exe'
$probe = Join-Path $env:RUNNER_TEMP 'WinarterGuardProbe.exe'
$guardImage = Join-Path $env:ProgramFiles 'WinarterGuard\WinarterGuard.exe'
$dataDir = Join-Path $env:LOCALAPPDATA 'Winarter'
$stateFile = Join-Path $dataDir 'state.json'
$endpointFile = Join-Path $dataDir 'service.json'
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $client) -or (Test-Path -LiteralPath $server) -or (Get-Service WinarterGuard -ErrorAction SilentlyContinue)) {
    throw 'A clean machine is required'
}
if ((Test-Path -LiteralPath $dataDir) -or (Test-Path -LiteralPath $probe) -or
    (Test-Path -LiteralPath (Join-Path $env:APPDATA 'io.github.clash-verge-rev.clash-verge-rev')) -or
    (Get-Process -Name winarter,winarterguard,winarter-mcp -ErrorAction SilentlyContinue)) {
    throw 'A clean user profile with no existing Winarter or Clash configuration is required'
}
function Get-TestInstaller([string]$Version, [string]$Sha256) {
    $path = Join-Path $env:RUNNER_TEMP "winarter-$Version-setup.exe"
    $url = "https://github.com/1546742976/Winarter/releases/download/v$Version/Winarter-$Version-windows-x64.exe"
    # PowerShell honours Retry-After for HTTP 429. Never execute a download
    # without its pinned checksum, including after a retry.
    Invoke-WebRequest -Uri $url -OutFile $path -TimeoutSec 60 -MaximumRetryCount 4 -RetryIntervalSec 8
    if ((Get-FileHash -LiteralPath $path).Hash -ne $Sha256) { throw "Unexpected $Version installer" }
    return $path
}
function Invoke-TestInstaller([string]$FileName, [string[]]$Arguments) {
    Write-Host ('Testing ' + [IO.Path]::GetFileName($FileName) + ' ' + $Arguments[0])
    $proc = Start-Process -FilePath $FileName -ArgumentList $Arguments -PassThru -WindowStyle Hidden
    if (!$proc.WaitForExit(60000)) { throw 'Installer timeout' }
    if ($proc.ExitCode -ne 0) { throw "Installer returned $($proc.ExitCode)" }
}
function Wait-GuardState([string]$Expected) {
    for ($i = 0; $i -lt 60; $i++) {
        $status = Get-ItemPropertyValue -LiteralPath $server -Name Status -ErrorAction SilentlyContinue
        if ($status -and $status.StartsWith($Expected)) {
            Write-Host "Winarter Guard $status"
            return
        }
        Start-Sleep -Milliseconds 300
    }
    throw "Guard status was '$status', expected '$Expected'"
}
function Write-TestPolicy([bool]$Down, [int]$Revision = 0) {
    # Only our disposable copy is protected. System curl is an independent control.
    $policy = @{apps=@($probe);down=$Down}
    if ($Revision) { $policy.revision = $Revision; $policy.instance = 'package-test' }
    $request = $policy | ConvertTo-Json -Compress
    New-ItemProperty -LiteralPath $client -Name Policy -PropertyType String -Value $request -Force | Out-Null
    New-ItemProperty -LiteralPath $client -Name Heartbeat -PropertyType QWord -Value ([Environment]::TickCount64) -Force | Out-Null
}
function Start-CurlProbe([string]$ProbePath, [string]$Url) {
    Start-Process -FilePath $ProbePath -ArgumentList @(
        '--disable','--noproxy','*','--head','--silent','--output','NUL','--ipv4',
        '--connect-timeout','4','--max-time','6',$Url
    ) -PassThru -WindowStyle Hidden
}
function Assert-ProbeResult([Diagnostics.Process]$Process, [bool]$Expected) {
    try {
        if (!$Process.WaitForExit(8000)) { throw 'Connection probe timeout' }
        if ($Expected -and $Process.ExitCode -ne 0) { throw "Connectivity control failed ($($Process.ExitCode))" }
        if (!$Expected -and $Process.ExitCode -notin 7,28) { throw "Expected a blocked connection, got $($Process.ExitCode)" }
    } finally {
        $Process.Dispose()
    }
}
function Test-GitHubConnection([string]$ProbePath, [bool]$Expected) {
    Assert-ProbeResult (Start-CurlProbe $ProbePath 'https://github.com/') $Expected
}
function Test-GuardTraffic {
    # Same destination, different executables. Start both probes in parallel
    # so an upstream outage cannot be mistaken for successful blocking.
    $denied = Start-CurlProbe $probe 'https://github.com/'
    $control = Start-CurlProbe $reference 'https://github.com/'
    # WFP explicitly exempts loopback. The blocked copy must still reach this
    # actual TCP listener while Internet access for the same copy is denied.
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    try {
        $accept = $listener.AcceptTcpClientAsync()
        $local = Start-CurlProbe $probe "http://127.0.0.1:$($listener.LocalEndpoint.Port)/"
        $peer = $accept.WaitAsync([TimeSpan]::FromSeconds(6)).GetAwaiter().GetResult()
        try {
            $stream = $peer.GetStream()
            $stream.ReadTimeout = 3000
            $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::ASCII)
            if ($reader.ReadLine() -notmatch '^HEAD / HTTP/') { throw 'Expected a loopback request from the blocked probe' }
            while ($reader.ReadLine()) {}
            $response = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 204 No Content`r`nConnection: close`r`n`r`n")
            $stream.Write($response, 0, $response.Length)
        } finally {
            $peer.Dispose()
        }
        Assert-ProbeResult $local $true
    } finally {
        $listener.Stop()
    }
    Assert-ProbeResult $denied $false
    Assert-ProbeResult $control $true
}
function Test-BlockedUpgrade([switch]$Update, [Diagnostics.Process]$Worker) {
    $active = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    $image = (Get-FileHash -LiteralPath $source).Hash
    if (!$Worker) { Write-TestPolicy $true }
    Wait-GuardState '已阻断 1'
    $published = Get-ItemPropertyValue -LiteralPath $client -Name Policy
    $saved = Get-Content -LiteralPath $receipt -Raw
    Test-GuardTraffic
    $arguments = @('/S')
    if ($Update) { $arguments += '/UPDATE' }
    $arguments += "/D=$folder"
    $proc = Start-Process -FilePath $installer.FullName -ArgumentList $arguments -PassThru -WindowStyle Hidden
    $samples = 0
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(60)
        do {
            if ($Worker) {
                if ($Worker.HasExited) { throw 'Installer stopped the protected worker' }
            } else {
                # Synthetic heartbeats only. Never rewrite an unexpectedly cleared policy.
                Set-ItemProperty -LiteralPath $client -Name Heartbeat -Value ([Environment]::TickCount64)
            }
            Test-GuardTraffic
            $samples++
            $ack = Get-ItemProperty -LiteralPath $server
            $request = Get-ItemProperty -LiteralPath $client
            if ($request.Policy -cne $published -or !$ack.Status.StartsWith('已阻断 1') -or
                [Math]::Abs([Environment]::TickCount64 - [long]$request.Heartbeat) -ge 10000 -or
                [Math]::Abs([Environment]::TickCount64 - [long]$ack.Seen) -gt 5500) {
                throw 'Protection changed or expired during the blocked upgrade'
            }
            if ([DateTime]::UtcNow -gt $deadline) { throw 'Blocked upgrade did not abort' }
        } until ($proc.WaitForExit(120))
        if ($proc.ExitCode -ne 3) { throw "Expected the preflight abort code, got $($proc.ExitCode)" }
    } finally {
        $proc.Dispose()
    }
    $stillRunning = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    if (($Worker -and $Worker.HasExited) -or $stillRunning.State -ne 'Running' -or $stillRunning.ProcessId -ne $active.ProcessId -or
        (Get-Content -LiteralPath $receipt -Raw) -cne $saved -or (Get-FileHash -LiteralPath $connector).Hash -ne $image -or
        (Get-FileHash -LiteralPath $source).Hash -ne $image -or
        (Get-FileHash -LiteralPath $guardImage).Hash -ne $image) { throw 'Blocked upgrade modified running components' }
    if (!$Worker) { Set-ItemProperty -LiteralPath $client -Name Heartbeat -Value ([Environment]::TickCount64) }
    Test-GuardTraffic
    Write-Host "Blocked upgrade: update=$Update, real worker=$([bool]$Worker), paired samples=$samples plus before and after"
    if (!$Worker) {
        Write-TestPolicy $false
        Wait-GuardState '保护待命 · 1'
        Test-GitHubConnection $probe $true
    }
}
function Test-McpImage([string]$Digest) {
    $metadata = Get-Content -LiteralPath $receipt -Raw | ConvertFrom-Json
    if ((Get-FileHash -LiteralPath $connector).Hash -ne $Digest -or $metadata.sha256 -ne $Digest -or
        $metadata.version -ne (Get-Item -LiteralPath $source).VersionInfo.ProductVersion) { throw 'Independent connector is out of sync' }
    Invoke-TestInstaller $source @('--check-mcp')
    node scripts/native-check.mjs $connector
    if ($LASTEXITCODE -ne 0) { throw 'Independent MCP connection failed' }
}
function Remove-TestApp {
    Invoke-TestInstaller (Join-Path $folder 'uninstall.exe') @('/S')
    for ($i=0; $i -lt 40 -and (Test-Path -LiteralPath $source); $i++) { Start-Sleep -Milliseconds 500 }
    if (Test-Path -LiteralPath $source) { throw 'Application still installed' }
    if ((Test-Path -LiteralPath $connector) -or (Test-Path -LiteralPath $receipt)) { throw 'Uninstall left MCP active' }
}
function Set-TestProtection([bool]$On) {
    # The only mutable input is our synthetic offline policy. Do not connect
    # to an endpoint that belongs to anything except the test worker.
    $saved = Get-Content -LiteralPath $stateFile -Raw | ConvertFrom-Json
    if ($saved.link.profile -ne $profileId -or $saved.policy.rules.Count -ne 1 -or
        $saved.policy.rules[0].app -ine $probe) { throw 'Unexpected worker profile' }
    $endpoint = Get-Content -LiteralPath $endpointFile -Raw | ConvertFrom-Json
    $listener = Get-NetTCPConnection -State Listen -LocalAddress '127.0.0.1' -LocalPort $endpoint.port
    if ($worker.HasExited -or $listener.OwningProcess -ne $worker.Id) { throw 'Unexpected worker listener' }
    $saved.policy.protect = $On
    $body = @{op='save';rev=$saved.rev;policy=$saved.policy} | ConvertTo-Json -Compress -Depth 12
    $reply = Invoke-RestMethod -NoProxy -TimeoutSec 12 -MaximumRedirection 0 -Method Post -Uri "http://127.0.0.1:$($endpoint.port)/rpc" -Headers @{Authorization="Bearer $($endpoint.token)"} -ContentType 'application/json; charset=utf-8' -Body ([Text.Encoding]::UTF8.GetBytes($body))
    if ($reply.error -or $reply.data.rev -ne ($saved.rev + 1) -or $reply.data.policy.protect -ne $On) {
        throw 'Worker did not apply the test preference'
    }
}
function Wait-TestWorker([Diagnostics.Process]$Process) {
    for ($i=0; $i -lt 100; $i++) {
        if ($Process.HasExited) { throw 'Test worker exited unexpectedly' }
        if (Test-Path -LiteralPath $endpointFile) {
            $endpoint = Get-Content -LiteralPath $endpointFile -Raw | ConvertFrom-Json
            if ($endpoint.port -gt 0 -and $endpoint.token.Length -ge 32) { return }
        }
        Start-Sleep -Milliseconds 150
    }
    throw 'Test worker did not publish an endpoint'
}
# The real installer must not create the connector, even on first install.
if (Test-Path -LiteralPath $mcp) { throw 'Clean MCP data directory required' }
Invoke-TestInstaller $installer.FullName @('/S', "/D=$folder")
if (Test-Path -LiteralPath $mcp) { throw 'MCP was preinstalled' }
foreach ($asset in 'manifest.json','background.js','edge-update.html','edgeBootstrap.js','popup.js') {
    $relative = "extensions\chromium\$asset"
    $built = Get-FileHash -LiteralPath (Join-Path 'src-tauri' $relative)
    $installed = Get-FileHash -LiteralPath (Join-Path $folder $relative)
    if ($built.Hash -ne $installed.Hash) { throw "Stale Edge asset in installer: $asset" }
}
Invoke-TestInstaller $source @('--sync-edge')
Invoke-TestInstaller $source @('--install-mcp')
Test-McpImage (Get-FileHash -LiteralPath $source).Hash
Invoke-TestInstaller $source @('--remove-mcp')
Invoke-TestInstaller $source @('--sync-mcp')
if ((Test-Path -LiteralPath $connector) -or (Test-Path -LiteralPath $receipt)) { throw 'Update reinstalled MCP' }
Remove-TestApp
Write-Host 'Fresh install skipped MCP. Explicit install, handshake, removal and opt-out passed.'

# Check a connector installed through the actual opt-in flow in 0.1.5.
$optIn = Get-TestInstaller '0.1.5' '5467C6033B7D41560E73A7C3436B02680C37218288208CE456ED0C313E24ACA4'
Invoke-TestInstaller $optIn @('/S', "/D=$folder")
if ((Test-Path -LiteralPath $connector) -or (Test-Path -LiteralPath $receipt)) { throw 'Unexpected existing MCP component' }
Invoke-TestInstaller $source @('--install-mcp')
if ((Get-Content -LiteralPath $receipt -Raw | ConvertFrom-Json).version -ne '0.1.5') { throw 'Missing opt-in receipt' }
Invoke-TestInstaller $installer.FullName @('/S', '/UPDATE', "/D=$folder")
Test-McpImage (Get-FileHash -LiteralPath $source).Hash
if (Get-Service WinarterGuard -ErrorAction SilentlyContinue) { throw 'Upgrade installed an unrequested Guard' }
Remove-TestApp
Write-Host 'NSIS preserved the 0.1.5 opt-in, updated the connector and left Guard uninstalled.'

# Also cover the manually migrated 0.1.4 connector with a live session and Guard.
$legacy = Get-TestInstaller '0.1.4' '96D4801A99BCE5E1A3B86C8C9021821A9AA67238A5627FD72509AD0AEC46BD52'
Invoke-TestInstaller $legacy @('/S', "/D=$folder")
if ((Get-Item -LiteralPath $source).VersionInfo.ProductVersion -ne '0.1.4') { throw 'Unexpected legacy application' }
$legacyDigest = (Get-FileHash -LiteralPath $source).Hash
New-Item -Path $mcp -ItemType Directory -Force | Out-Null
Copy-Item -LiteralPath $source -Destination $connector
@{ schema=1; version='0.1.4'; sha256=$legacyDigest } | ConvertTo-Json -Compress | Set-Content -LiteralPath $receipt -Encoding utf8NoBOM
Copy-Item -LiteralPath $reference -Destination $probe
Test-GitHubConnection $probe $true
try {
    & ./scripts/install-guard.ps1
    $before = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    if ($before.State -ne 'Running' -or (Get-FileHash -LiteralPath $guardImage).Hash -ne $legacyDigest) { throw 'Old guard not running' }
    New-Item -Path $client -Force | Out-Null
    Test-BlockedUpgrade -Update
    $start = [Diagnostics.ProcessStartInfo]::new($connector, '--mcp')
    $start.CreateNoWindow = $true
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $session = [Diagnostics.Process]::Start($start)
    try {
        $session.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"upgrade-test","version":"1"}}}')
        $reply = $session.StandardOutput.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(10)).GetAwaiter().GetResult() | ConvertFrom-Json
        if ($reply.result.serverInfo.version -ne '0.1.4') { throw 'Old MCP session not running' }
        $session.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
        Invoke-TestInstaller $installer.FullName @('/S', '/UPDATE', "/D=$folder")
        Test-McpImage (Get-FileHash -LiteralPath $source).Hash
        $session.StandardInput.WriteLine('{"jsonrpc":"2.0","id":2,"method":"ping"}')
        $pong = $session.StandardOutput.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(10)).GetAwaiter().GetResult() | ConvertFrom-Json
        if ($pong.id -ne 2 -or $null -eq $pong.result) { throw 'Existing MCP session interrupted' }
    } finally {
        $session.StandardInput.Close()
        if (!$session.WaitForExit(10000)) { throw 'Test connector did not exit' }
        $session.Dispose()
    }
    Invoke-TestInstaller $source @('--sync-mcp')
    if (Get-ChildItem -LiteralPath $mcp -Filter 'retired-*.old') { throw 'Old connector still on disk' }
    Write-Host 'NSIS updated an active 0.1.4 MCP connector at the same command path without interrupting the old session.'
    $after = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    $newDigest = (Get-FileHash -LiteralPath $source).Hash
    if ($newDigest -eq $legacyDigest -or (Get-FileHash -LiteralPath $guardImage).Hash -ne $newDigest -or
        $after.State -ne 'Running' -or $before.ProcessId -eq $after.ProcessId -or $before.PathName -ne $after.PathName -or
        $before.StartName -ne $after.StartName -or $before.StartMode -ne $after.StartMode) { throw 'Guard upgrade did not preserve the service' }
    Invoke-TestInstaller $source @('--sync-guard')
    if ((Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'").ProcessId -ne $after.ProcessId) { throw 'Identical guard was restarted' }
    Write-Host 'NSIS upgraded the running 0.1.4 Guard, verified hash, owner, startup and no-op reinstall.'
    node scripts/native-check.mjs $source
    if ($LASTEXITCODE -ne 0) { throw 'Installed browser host did not start' }
    foreach ($engine in 'chromium','firefox','safari') {
        if (!(Test-Path -LiteralPath (Join-Path $folder "extensions\$engine\manifest.json"))) {
            throw "Missing extension $engine"
        }
    }
    Test-BlockedUpgrade -Update
    Write-TestPolicy $false 26
    Wait-GuardState '保护待命 · 1'
    Write-TestPolicy $true 27
    Wait-GuardState '已阻断 1'
    $confirmed = (Get-ItemPropertyValue -LiteralPath $server -Name Receipt) | ConvertFrom-Json
    if ($confirmed.owner -ne $owner -or $confirmed.revision -ne 27 -or $confirmed.blocked -ne 1 -or
        $confirmed.eligible -ne 1 -or $confirmed.idle -or !$confirmed.digest) {
        throw 'Guard receipt does not bind the expected account, revision and active target'
    }
    Test-GitHubConnection $probe $false
    Test-GitHubConnection $reference $true
    Write-TestPolicy $false
    Wait-GuardState '保护待命 · 1'
    Test-GitHubConnection $probe $true
    Write-Host 'Only the selected process was blocked and connectivity was restored'
    Write-TestPolicy $true
    Wait-GuardState '已阻断 1'
    # Stop sending heartbeats. The service must release filters on its own.
    Wait-GuardState '服务待命'
    Test-GitHubConnection $probe $true
} finally {
    & ./scripts/remove-guard.ps1
}
if (Get-Service WinarterGuard -ErrorAction SilentlyContinue) { throw 'Service was not removed' }
Invoke-TestInstaller $source @('--sync-guard')
if (Get-Service WinarterGuard -ErrorAction SilentlyContinue) { throw 'Update registered an unrequested guard' }
Remove-TestApp

# The immediate predecessor has no structured receipt and ignores the
# upgrade argument on shutdown. A real legacy worker must never receive a
# shutdown while its protected probe is blocked. No Clash files are needed.
$previous = Get-TestInstaller '0.1.11' 'E734A4BDC5DF4567448718ED57C2AAB56CC177CB4CB3FF0C852758CE6AD810B4'
Invoke-TestInstaller $previous @('/S', "/D=$folder")
if ((Get-Item -LiteralPath $source).VersionInfo.ProductVersion -ne '0.1.11') { throw 'Expected the 0.1.11 application' }
Invoke-TestInstaller $source @('--install-mcp')
if ((Test-Path -LiteralPath $stateFile) -or (Test-Path -LiteralPath $server)) { throw 'Settings from an earlier test leaked into the upgrade fixture' }
$profileId = 'ci-offline-' + [guid]::NewGuid().ToString('N')
$fixture = @{
    rev=41
    policy=@{protect=$true;rules=@(@{id='guard-ci';app=$probe;domain='';action='block'})}
    link=@{profile=$profileId;file='offline.js';original='';installed=''}
}
$worker = $null
try {
    $fixture | ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath $stateFile -Encoding utf8NoBOM
    & ./scripts/install-guard.ps1
    $legacyService = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    $worker = Start-Process -FilePath $source -ArgumentList '--worker' -PassThru -WindowStyle Hidden
    Wait-TestWorker $worker
    Wait-GuardState '已阻断 1'
    $legacyAck = Get-ItemProperty -LiteralPath $server
    if ($legacyAck.Receipt -or !$legacyAck.Seen) { throw 'Expected a legacy Status/Seen receipt' }
    # Exercise both command-line branches without opening an interactive GUI.
    Test-BlockedUpgrade -Worker $worker
    Test-BlockedUpgrade -Worker $worker -Update
    Set-TestProtection $false
    Wait-GuardState '保护待命 · 0'
    Test-GitHubConnection $probe $true
    Invoke-TestInstaller $installer.FullName @('/S', '/UPDATE', "/D=$folder")
    if (!$worker.WaitForExit(5000)) { throw 'Old worker was not released after recovery' }
    $worker.Dispose()
    $worker = $null
    $updated = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    $hash = (Get-FileHash -LiteralPath $source).Hash
    if ($updated.ProcessId -eq $legacyService.ProcessId -or $updated.State -ne 'Running' -or
        $updated.PathName -ne $legacyService.PathName -or (Get-FileHash -LiteralPath $guardImage).Hash -ne $hash) {
        throw '0.1.11 Guard did not upgrade with the desktop'
    }
    Test-McpImage $hash
    $worker = Start-Process -FilePath $source -ArgumentList '--worker' -PassThru -WindowStyle Hidden
    Wait-TestWorker $worker
    Set-TestProtection $true
    Wait-GuardState '已阻断 1'
    $ack = (Get-ItemPropertyValue -LiteralPath $server -Name Receipt) | ConvertFrom-Json
    $raw = Get-ItemPropertyValue -LiteralPath $client -Name Policy
    $stamp = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($raw)))
    if ($ack.owner -ne $owner -or $ack.revision -ne 43 -or $ack.digest -ne $stamp -or
        $ack.eligible -ne 1 -or $ack.blocked -ne 1 -or $ack.idle) { throw 'New Guard receipt did not match the upgraded worker' }
    Test-GuardTraffic
    Set-TestProtection $false
    Wait-GuardState '保护待命 · 0'
    Test-GitHubConnection $probe $true
    Write-Host '0.1.11 live worker upgrade passed: legacy acknowledgement, preserved blocks, recovery and exact current receipt.'
} finally {
    try {
        if ($worker -and !$worker.HasExited) {
            Invoke-TestInstaller $source @('--stop-worker')
            if (!$worker.WaitForExit(10000)) { throw 'Test worker failed to stop' }
        }
    } finally {
        if ($worker) { $worker.Dispose() }
        & ./scripts/remove-guard.ps1
        if (Test-Path -LiteralPath $stateFile) {
            $saved = Get-Content -LiteralPath $stateFile -Raw | ConvertFrom-Json
            if ($saved.link.profile -ne $profileId) { throw 'Test profile unexpectedly changed' }
            Remove-Item -LiteralPath $stateFile
        }
        if (Test-Path -LiteralPath $client) {
            foreach ($field in 'Policy','Heartbeat') {
                Remove-ItemProperty -LiteralPath $client -Name $field -ErrorAction SilentlyContinue
            }
            $fixtureKey = Get-Item -LiteralPath $client
            if ($fixtureKey.ValueCount -eq 0 -and $fixtureKey.SubKeyCount -eq 0) {
                Remove-Item -LiteralPath $client
            }
        }
        if (Test-Path -LiteralPath $endpointFile) {
            $closed = Get-Content -LiteralPath $endpointFile -Raw | ConvertFrom-Json
            if ($closed.port -ne 0 -or $closed.token) { throw 'The disposable endpoint is still active' }
            Remove-Item -LiteralPath $endpointFile
        }
        $fixtureLock = Join-Path $dataDir 'worker.lock'
        if (Test-Path -LiteralPath $fixtureLock) {
            Remove-Item -LiteralPath $fixtureLock
        }
        if (Test-Path -LiteralPath $probe) { Remove-Item -LiteralPath $probe }
    }
}
Remove-TestApp
Write-Host 'NSIS install, extension files, WFP registration, recovery, heartbeat expiry and uninstall passed.'
