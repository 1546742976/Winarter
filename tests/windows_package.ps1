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
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $client) -or (Test-Path -LiteralPath $server) -or (Get-Service WinarterGuard -ErrorAction SilentlyContinue)) {
    throw 'A clean machine is required'
}
function Invoke-TestInstaller([string]$FileName, [string[]]$Arguments) {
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
    # This executable does not exist. No system programs or network traffic are targeted.
    $request = @{apps=@('C:\WinarterTestFixture\guard-check.exe');down=$Down} | ConvertTo-Json -Compress
    New-ItemProperty -LiteralPath $client -Name Policy -PropertyType String -Value $request -Force | Out-Null
    New-ItemProperty -LiteralPath $client -Name Heartbeat -PropertyType QWord -Value ([Environment]::TickCount64) -Force | Out-Null
}
Invoke-TestInstaller $installer.FullName @('/S', "/D=$folder")
if (!(Test-Path -LiteralPath $source)) { throw 'Executable missing after installation' }
foreach ($engine in 'chromium','firefox','safari') {
    if (!(Test-Path -LiteralPath (Join-Path $folder "extensions\$engine\manifest.json"))) {
        throw "Missing extension $engine"
    }
}
try {
    & ./scripts/install-guard.ps1
    New-Item -Path $client -Force | Out-Null
    Write-TestPolicy $false
    Wait-GuardState '保护待命 · 1'
    Write-TestPolicy $true
    Wait-GuardState '已阻断 1'
    Write-TestPolicy $false
    Wait-GuardState '保护待命 · 1'
    Write-TestPolicy $true
    Wait-GuardState '已阻断 1'
    # Stop sending heartbeats. The service must release filters on its own.
    Wait-GuardState '服务待命'
} finally {
    & ./scripts/remove-guard.ps1
}
if (Get-Service WinarterGuard -ErrorAction SilentlyContinue) { throw 'Service was not removed' }
Invoke-TestInstaller (Join-Path $folder 'uninstall.exe') @('/S')
for ($i=0; $i -lt 40 -and (Test-Path -LiteralPath $source); $i++) { Start-Sleep -Milliseconds 500 }
if (Test-Path -LiteralPath $source) { throw 'Application still installed' }
Write-Host 'NSIS install, extension files, WFP registration, recovery, heartbeat expiry and uninstall passed.'
