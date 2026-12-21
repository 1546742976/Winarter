$serviceName = 'WinarterGuard'
$root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'WinarterGuard'
$exe = Join-Path $root 'WinarterGuard.exe'
$s = Get-CimInstance Win32_Service -Filter "Name='WinarterGuard'"
if ($s -and !$s.PathName.StartsWith('"' + $exe + '" --guard S-1-')) { throw 'Unknown service' }
if ($s) {
  Stop-Service -Name $serviceName -ErrorAction Stop
  & "$env:SystemRoot\System32\sc.exe" delete $serviceName | Out-Null
  if ($LASTEXITCODE -ne 0) {throw 'Remove failed'}
}
if ((Test-Path -LiteralPath $root) -and !((Get-Item -LiteralPath $root).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
  if (Test-Path -LiteralPath $exe) {Remove-Item -LiteralPath $exe}
  if (!(Get-ChildItem -LiteralPath $root -Force)) {Remove-Item -LiteralPath $root}
}
if (Test-Path 'HKLM:\Software\Winarter\Guard') {Remove-Item -LiteralPath 'HKLM:\Software\Winarter\Guard'}
