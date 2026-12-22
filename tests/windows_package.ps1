# Runs only on a clean, disposable GitHub-hosted Windows runner.
$ErrorActionPreference = 'Stop'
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
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $client) -or (Test-Path -LiteralPath $server) -or (Get-Service WinarterGuard -ErrorAction SilentlyContinue)) {
    throw 'A clean machine is required'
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
function Write-TestPolicy([bool]$Down) {
    # Only our disposable copy is protected. System curl is an independent control.
    $request = @{apps=@($probe);down=$Down} | ConvertTo-Json -Compress
    New-ItemProperty -LiteralPath $client -Name Policy -PropertyType String -Value $request -Force | Out-Null
    New-ItemProperty -LiteralPath $client -Name Heartbeat -PropertyType QWord -Value ([Environment]::TickCount64) -Force | Out-Null
}
function Test-GitHubConnection([string]$ProbePath, [bool]$Expected) {
    $proc = Start-Process -FilePath $ProbePath -ArgumentList @(
        '--disable','--head','--silent','--output','NUL','--ipv4','--connect-timeout','4','--max-time','6',
        'https://github.com/'
    ) -Wait -PassThru -WindowStyle Hidden
    if ($Expected -and $proc.ExitCode -ne 0) { throw "Connectivity control failed ($($proc.ExitCode))" }
    if (!$Expected -and $proc.ExitCode -notin 7,28) { throw "Expected a blocked connection, got $($proc.ExitCode)" }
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
# The real installer must not create the connector, even on first install.
if (Test-Path -LiteralPath $mcp) { throw 'Clean MCP data directory required' }
Invoke-TestInstaller $installer.FullName @('/S', "/D=$folder")
if (Test-Path -LiteralPath $mcp) { throw 'MCP was preinstalled' }
Invoke-TestInstaller $source @('--install-mcp')
Test-McpImage (Get-FileHash -LiteralPath $source).Hash
Invoke-TestInstaller $source @('--remove-mcp')
Invoke-TestInstaller $source @('--sync-mcp')
if ((Test-Path -LiteralPath $connector) -or (Test-Path -LiteralPath $receipt)) { throw 'Update reinstalled MCP' }
Remove-TestApp
Write-Host 'Fresh install skipped MCP. Explicit install, handshake, removal and opt-out passed.'

# Check a connector installed through the actual opt-in flow in 0.1.5.
$optIn = Join-Path $env:RUNNER_TEMP 'winarter-0.1.5-setup.exe'
Invoke-WebRequest -Uri 'https://github.com/1546742976/Winarter/releases/download/v0.1.5/Winarter-0.1.5-windows-x64.exe' -OutFile $optIn -MaximumRetryCount 3
if ((Get-FileHash -LiteralPath $optIn).Hash -ne '5467C6033B7D41560E73A7C3436B02680C37218288208CE456ED0C313E24ACA4') { throw 'Unexpected 0.1.5 installer' }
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
$legacy = Join-Path $env:RUNNER_TEMP 'winarter-0.1.4-setup.exe'
Invoke-WebRequest -Uri 'https://github.com/1546742976/Winarter/releases/download/v0.1.4/Winarter-0.1.4-windows-x64.exe' -OutFile $legacy -MaximumRetryCount 3
if ((Get-FileHash -LiteralPath $legacy).Hash -ne '96D4801A99BCE5E1A3B86C8C9021821A9AA67238A5627FD72509AD0AEC46BD52') { throw 'Unexpected legacy installer' }
Invoke-TestInstaller $legacy @('/S', "/D=$folder")
if ((Get-Item -LiteralPath $source).VersionInfo.ProductVersion -ne '0.1.4') { throw 'Unexpected legacy application' }
$legacyDigest = (Get-FileHash -LiteralPath $source).Hash
New-Item -Path $mcp -ItemType Directory -Force | Out-Null
Copy-Item -LiteralPath $source -Destination $connector
@{ schema=1; version='0.1.4'; sha256=$legacyDigest } | ConvertTo-Json -Compress | Set-Content -LiteralPath $receipt -Encoding utf8NoBOM
$guardImage = Join-Path $env:ProgramFiles 'WinarterGuard\WinarterGuard.exe'
Copy-Item -LiteralPath $reference -Destination $probe
Test-GitHubConnection $probe $true
try {
    & ./scripts/install-guard.ps1
    $before = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    if ($before.State -ne 'Running' -or (Get-FileHash -LiteralPath $guardImage).Hash -ne $legacyDigest) { throw 'Old guard not running' }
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
    New-Item -Path $client -Force | Out-Null
    Write-TestPolicy $false
    Wait-GuardState '保护待命 · 1'
    Write-TestPolicy $true
    Wait-GuardState '已阻断 1'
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
Write-Host 'NSIS install, extension files, WFP registration, recovery, heartbeat expiry and uninstall passed.'
