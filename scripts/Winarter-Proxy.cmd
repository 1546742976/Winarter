@echo off
setlocal
set "tool=%LOCALAPPDATA%\Winarter\AppProxy\app-proxy.ps1"
if not exist "%tool%" (
    echo Open Winarter and check Application Proxy in Protection first.
    pause
    exit /b 1
)
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -File "%tool%" -Mode Menu
if errorlevel 1 pause
