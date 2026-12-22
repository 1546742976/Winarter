# Runs only on a clean, disposable GitHub-hosted Windows runner.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'This check is only for a GitHub-hosted Windows runner'
}
$folder = Join-Path $env:RUNNER_TEMP 'WinarterTest'
$source = Join-Path $folder 'winarter.exe'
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
# Exercise a real upgrade from the last installer that left Guard behind.
$legacy = Join-Path $env:RUNNER_TEMP 'winarter-0.1.1-setup.exe'
$legacyDigest = '5B11DCB3BB14ED113315A502EE86B25A0894C42E98A3584E0AFD3D8B39B9B870'
Invoke-WebRequest -Uri 'https://github.com/1546742976/Winarter/releases/download/v0.1.1/Winarter-0.1.1-windows-x64.exe' -OutFile $legacy -MaximumRetryCount 3
if ((Get-FileHash -LiteralPath $legacy).Hash -ne '57DCD26E2EAAD3C3A322765CA542CB5364F555943A128B49443BF502B1D16CBF') { throw 'Unexpected legacy installer' }
Invoke-TestInstaller $legacy @('/S', "/D=$folder")
if ((Get-FileHash -LiteralPath $source).Hash -ne $legacyDigest) { throw 'Unexpected legacy application' }
$guardImage = Join-Path $env:ProgramFiles 'WinarterGuard\WinarterGuard.exe'
Copy-Item -LiteralPath $reference -Destination $probe
Test-GitHubConnection $probe $true
try {
    & ./scripts/install-guard.ps1
    $before = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    if ($before.State -ne 'Running' -or (Get-FileHash -LiteralPath $guardImage).Hash -ne $legacyDigest) { throw 'Old guard not running' }
    Invoke-TestInstaller $installer.FullName @('/S', '/UPDATE', "/D=$folder")
    $after = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    $newDigest = (Get-FileHash -LiteralPath $source).Hash
    if ($newDigest -eq $legacyDigest -or (Get-FileHash -LiteralPath $guardImage).Hash -ne $newDigest -or
        $after.State -ne 'Running' -or $before.ProcessId -eq $after.ProcessId -or $before.PathName -ne $after.PathName -or
        $before.StartName -ne $after.StartName -or $before.StartMode -ne $after.StartMode) { throw 'Guard upgrade did not preserve the service' }
    Invoke-TestInstaller $source @('--sync-guard')
    if ((Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'").ProcessId -ne $after.ProcessId) { throw 'Identical guard was restarted' }
    Write-Host 'NSIS upgraded the running 0.1.1 Guard, verified hash, owner, startup and no-op reinstall.'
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
Invoke-TestInstaller (Join-Path $folder 'uninstall.exe') @('/S')
for ($i=0; $i -lt 40 -and (Test-Path -LiteralPath $source); $i++) { Start-Sleep -Milliseconds 500 }
if (Test-Path -LiteralPath $source) { throw 'Application still installed' }
Write-Host 'NSIS install, extension files, WFP registration, recovery, heartbeat expiry and uninstall passed.'
