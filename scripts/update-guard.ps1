# Also embedded in the Windows executable. The installer calls --sync-guard.
# This code only upgrades the existing service. It never registers a service,
# changes its identity/start type, or installs a missing guard.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Source,
    [Parameter(Mandatory)][string]$Version,
    [string]$Owner,
    [string]$ExpectedHash,
    [switch]$CheckOnly,
    [switch]$Prompt,
    [switch]$Required
)
$ErrorActionPreference = 'Stop'
$serviceName = 'WinarterGuard'
$guardRoot = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'WinarterGuard'
$guardFile = Join-Path $guardRoot 'WinarterGuard.exe'
$statusKey = 'HKLM:\SOFTWARE\Winarter\Guard'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if (!$Owner) { $Owner = $identity.User.Value }
if ($Owner -notmatch '^S-1-\d+(?:-\d+)+$' -or ($Prompt -and $Owner -ne $identity.User.Value)) {
    throw 'Invalid guard owner'
}
function Get-WinarterGuardRegistration {
    $s = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
    if (!$s) { return }
    if ($s.PathName -ne ('"' + $guardFile + '" --guard ' + $Owner) -or
        $s.StartName -ne 'LocalSystem' -or $s.ServiceType -ne 'Own Process') {
        throw 'Unexpected guard identity or installation path'
    }
    foreach ($p in @($guardRoot, $guardFile)) {
        if ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Guard path contains a link'
        }
    }
    return $s
}
function Assert-WinarterImage([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    $v = $item.VersionInfo
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $v.ProductName -ne 'Winarter' -or $v.FileDescription -ne 'Winarter' -or
        $v.ProductVersion -notmatch '^\d+\.\d+\.\d+$') {
        throw 'Unexpected Winarter image'
    }
    return $v.ProductVersion
}
function Get-GuardFileHash([string]$Path) {
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}
function Stop-GuardForUpgrade {
    $svc = Get-Service -Name $serviceName
    if ($svc.Status -ne 'Stopped') {
        if ($svc.Status -ne 'StopPending') { Stop-Service -Name $serviceName -ErrorAction Stop }
        $svc.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(15))
    }
}
function Start-GuardAndVerify {
    $prior = (Get-ItemProperty -LiteralPath $statusKey -Name Seen -ErrorAction SilentlyContinue).Seen
    $svc = Get-Service -Name $serviceName
    if ($svc.Status -ne 'Running') { Start-Service -Name $serviceName -ErrorAction Stop }
    $svc.WaitForStatus('Running', [TimeSpan]::FromSeconds(15))
    for ($i = 0; $i -lt 60; $i++) {
        $ack = Get-ItemProperty -LiteralPath $statusKey -ErrorAction SilentlyContinue
        $svc.Refresh()
        if ($svc.Status -eq 'Running' -and $ack.Seen -and $ack.Seen -ne $prior) { return }
        Start-Sleep -Milliseconds 200
    }
    throw 'No fresh guard heartbeat after update'
}
$service = Get-WinarterGuardRegistration
if (!$service) {
    if ($Required) { throw 'Guard is not installed' }
    return
}
if ($Source -notmatch '^[A-Za-z]:\\' -or [IO.Path]::GetFileName($Source) -ine 'winarter.exe') {
    throw 'Expected the local Winarter installation'
}
# Keep the source open, denying rename or writes across the consent prompt.
$inputStream = [IO.File]::Open($Source, 'Open', 'Read', 'Read')
try {
    if ((Assert-WinarterImage $Source) -ne $Version) { throw 'Unexpected application version' }
    $digest = (Get-FileHash -InputStream $inputStream -Algorithm SHA256).Hash
    if ($ExpectedHash -and $digest -ne $ExpectedHash) { throw 'Candidate hash mismatch' }
    $oldVersion = Assert-WinarterImage $guardFile
    $oldHash = Get-GuardFileHash $guardFile
    if ($oldHash -eq $digest) { return }
    if ([version]$oldVersion -gt [version]$Version) { throw 'Refusing guard downgrade' }
    if ($service.State -notin 'Running','Stopped') { throw 'Guard is already changing state' }
    if ($CheckOnly) {
        Write-Output "Guard $oldVersion -> $Version. Registration and image checks passed."
        return
    }
    if (![Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        if (!$Prompt) { throw 'Administrator approval required' }
        $proc = Start-Process -FilePath $Source -ArgumentList @('--sync-guard-admin',$Owner,$digest) -Verb RunAs -WindowStyle Hidden -Wait -PassThru
        if ($proc.ExitCode -ne 0 -or (Get-GuardFileHash $guardFile) -ne $digest) {
            throw 'The installed guard could not be updated'
        }
        return
    }
    $lockPath = Join-Path $guardRoot 'upgrade.lock'
    $lock = [IO.FileStream]::new($lockPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None, 4096, [IO.FileOptions]::DeleteOnClose)
    $nonce = [guid]::NewGuid().ToString('N')
    $stage = Join-Path $guardRoot ("next-$nonce.exe")
    $backup = Join-Path $guardRoot ("previous-$nonce.exe")
    try {
        $dest = [IO.File]::Open($stage, 'CreateNew', 'Write', 'None')
        try { $inputStream.Position = 0; $inputStream.CopyTo($dest); $dest.Flush($true) }
        finally { $dest.Dispose() }
        if ((Get-GuardFileHash $stage) -ne $digest -or (Assert-WinarterImage $stage) -ne $Version) {
            throw 'Staged guard did not pass verification'
        }
        $latest = Get-WinarterGuardRegistration
        if (!$latest -or $latest.State -ne $service.State -or $latest.ProcessId -ne $service.ProcessId -or
            (Get-GuardFileHash $guardFile) -ne $oldHash) { throw 'Service changed during update' }
        $wasRunning = $latest.State -eq 'Running'
        $ack = Get-ItemProperty -LiteralPath $statusKey -ErrorAction SilentlyContinue
        # A live block must never be silently dropped for a file update.
        if ($wasRunning -and $ack.Status -and $ack.Status.StartsWith([string][char]0x5DF2 + [char]0x963B)) {
            throw 'Active blocks. Retry after connectivity has recovered.'
        }
        try {
            if ($wasRunning) { Stop-GuardForUpgrade }
            [IO.File]::Replace($stage, $guardFile, $backup)
            if ((Get-GuardFileHash $guardFile) -ne $digest) { throw 'Guard hash mismatch' }
            if ($wasRunning) { Start-GuardAndVerify }
            $verified = Get-WinarterGuardRegistration
            if ($verified.State -ne $service.State -or $verified.StartMode -ne $service.StartMode) {
                throw 'Service state mismatch'
            }
        } catch {
            $failure = $_
            if ((Test-Path -LiteralPath $backup) -and (Get-GuardFileHash $backup) -eq $oldHash) {
                Stop-GuardForUpgrade
                if ([IO.File]::Exists($guardFile)) {
                    [IO.File]::Replace($backup, $guardFile, $stage)
                } else {
                    [IO.File]::Move($backup, $guardFile)
                }
            }
            if ($wasRunning -and (Get-GuardFileHash $guardFile) -eq $oldHash) { Start-GuardAndVerify }
            throw $failure
        }
        if ([IO.File]::Exists($backup)) { [IO.File]::Delete($backup) }
    } finally {
        $lock.Dispose()
        if ([IO.File]::Exists($stage)) { [IO.File]::Delete($stage) }
    }
} finally { $inputStream.Dispose() }
