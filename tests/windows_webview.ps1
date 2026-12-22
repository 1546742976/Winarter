# Set up the real WebView2 runtime only on the disposable Windows test image.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'This check is only for a GitHub-hosted Windows runner'
}
function Get-WinarterTestRuntime {
    $key = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($parent in 'HKLM:\SOFTWARE\WOW6432Node', 'HKCU:\SOFTWARE', 'HKLM:\SOFTWARE') {
        $version = Get-ItemPropertyValue -LiteralPath (Join-Path $parent $key) -Name pv -ErrorAction SilentlyContinue
        if ($version -and $version -ne '0.0.0.0') { return $version }
    }
}
if (!(Get-WinarterTestRuntime)) {
    $bootstrapper = Join-Path $env:RUNNER_TEMP 'MicrosoftEdgeWebview2Setup.exe'
    Invoke-WebRequest -Uri 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $bootstrapper
    $sign = Get-AuthenticodeSignature -LiteralPath $bootstrapper
    if ($sign.Status -ne 'Valid' -or $sign.SignerCertificate.Subject -notmatch '^CN=Microsoft Corporation,') {
        throw 'Invalid Microsoft WebView2 setup signature'
    }
    Write-Host 'Installing Microsoft WebView2 on the hosted runner'
    $setup = Start-Process -FilePath $bootstrapper -ArgumentList '/silent','/install' -WindowStyle Hidden -PassThru
    if (!$setup.WaitForExit(180000)) { throw 'WebView2 install timeout' }
    if (!(Get-WinarterTestRuntime)) { throw "WebView2 setup failed ($($setup.ExitCode))" }
}
Write-Host "Testing WebView2 $(Get-WinarterTestRuntime)"
$env:WINARTER_EMBEDDED_TEST = '1'
python tests/webview_smoke.py
if ($LASTEXITCODE -ne 0) { throw 'WebView2 integration failed' }
