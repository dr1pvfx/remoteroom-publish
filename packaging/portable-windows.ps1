$ErrorActionPreference = 'Stop'
$app = Join-Path $env:RUNNER_TEMP 'remoteroom-publish-windows-x64'
python packaging/portable-licenses.py "$app/licenses" x86_64-pc-windows-msvc
if ($LASTEXITCODE -ne 0) { throw 'License inventory failed' }
$installer = Join-Path $app 'runtime/MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
curl.exe --fail --location --retry 3 'https://go.microsoft.com/fwlink/p/?LinkId=2124701' --output $installer
if ($LASTEXITCODE -ne 0) { throw 'Offline WebView2 download failed' }
$signature = Get-AuthenticodeSignature $installer
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation(,|$)') {
    throw 'Offline runtime does not have a valid Microsoft signature'
}
$notes = Join-Path $app 'licenses/WebView2.txt'
"Microsoft Edge WebView2 Evergreen Runtime; Microsoft Corporation. The original signed offline installer contains the runtime terms. https://developer.microsoft.com/microsoft-edge/webview2/" | Out-File $notes -Encoding utf8
$zip = Join-Path (Join-Path $PWD 'dist') 'remoteroom-publish-windows-x64.zip'
Compress-Archive -Path $app -DestinationPath $zip -CompressionLevel Optimal
$installed = Join-Path $env:RUNNER_TEMP 'Clean install test'
Expand-Archive $zip -DestinationPath $installed
python packaging/portable-smoke.py (Join-Path $installed 'remoteroom-publish-windows-x64')
if ($LASTEXITCODE -ne 0) { throw 'Installed Windows smoke failed' }
Get-ChildItem dist -File | Where-Object Name -ne 'SHA256SUMS' | Sort-Object Name | ForEach-Object {
    "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant())  $($_.Name)"
} | Set-Content dist/SHA256SUMS -Encoding ascii
