$serviceName = 'WinarterGuard'
$root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'WinarterGuard'
$exe = Join-Path $root 'WinarterGuard.exe'
if ($owner -notmatch '^S-1-[\d-]+$') { throw 'Invalid owner' }
if (Get-Service -Name $serviceName -ErrorAction SilentlyContinue) { throw 'Already installed' }
if (Test-Path -LiteralPath $root) { throw 'Directory exists' }
New-Item -Path $root -ItemType Directory -ErrorAction Stop | Out-Null
Copy-Item -LiteralPath $source -Destination $exe -ErrorAction Stop
New-Service -Name $serviceName -BinaryPathName ('"' + $exe + '" --guard ' + $owner) -DisplayName 'Winarter Guard' -StartupType Automatic | Out-Null
Start-Service -Name $serviceName
