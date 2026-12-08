$ErrorActionPreference = 'Stop'
$app = Join-Path $env:RUNNER_TEMP 'remoteroom-publish-windows-x64'
if ($env:RR_REUSE_NATIVE -eq 'yes') {
    $inbox = Join-Path $env:RUNNER_TEMP 'native-input'
    foreach ($line in Get-Content "$inbox/SHA256SUMS") {
        if ($line -notmatch '^([a-fA-F0-9]{64})  (remoteroom-publish-windows-x64[^/\\]*)$') { throw 'Invalid earlier digest file' }
        if ((Get-FileHash (Join-Path $inbox $Matches[2])).Hash -ne $Matches[1]) { throw 'Earlier artifact hash mismatch' }
    }
    $earlierRoot = Join-Path $env:RUNNER_TEMP 'earlier-canary'
    Expand-Archive "$inbox/remoteroom-publish-windows-x64.zip" -DestinationPath $earlierRoot
    $earlier = Join-Path $earlierRoot 'remoteroom-publish-windows-x64'
    New-Item "$app/licenses" -ItemType Directory -Force | Out-Null
    Copy-Item "$earlier/runtime" $app -Recurse
    Copy-Item "$earlier/licenses/native" "$app/licenses" -Recurse
    Copy-Item "$earlier/licenses/SOURCE.txt" "$app/licenses"
    Copy-Item packaging/portable-start.cmd "$app/Start remoteroom publish.cmd"
    Copy-Item target/x86_64-pc-windows-msvc/release/remoteroom-publish.exe $app
    Copy-Item target/x86_64-pc-windows-msvc/release/remoteroom-publish-desktop.exe $app
    New-Item dist -ItemType Directory -Force | Out-Null
    Copy-Item "$inbox/remoteroom-publish-windows-x64-sources.tar.gz" dist
}
python packaging/portable-licenses.py "$app/licenses" x86_64-pc-windows-msvc
if ($LASTEXITCODE -ne 0) { throw 'License inventory failed' }
$installer = Join-Path $app 'runtime/MicrosoftEdgeWebView2RuntimeInstallerX64.exe'
if (-not (Test-Path $installer)) {
    curl.exe --fail --location --retry 3 'https://go.microsoft.com/fwlink/p/?LinkId=2124701' --output $installer
    if ($LASTEXITCODE -ne 0) { throw 'Offline WebView2 download failed' }
}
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
$webViewKey = 'Microsoft/EdgeUpdate/Clients/{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$installedRuntime = @("HKLM:/SOFTWARE/WOW6432Node/$webViewKey", "HKCU:/SOFTWARE/$webViewKey", "HKLM:/SOFTWARE/$webViewKey") |
    Where-Object { (Get-ItemPropertyValue $_ pv -ErrorAction SilentlyContinue) -match '^[1-9]' }
if (-not $installedRuntime) {
    $setup = Start-Process $installer -ArgumentList '/silent', '/install' -Wait -PassThru
    if ($setup.ExitCode -notin 0,3010) { throw "WebView2 install failed ($($setup.ExitCode))" }
}
python packaging/portable-smoke.py (Join-Path $installed 'remoteroom-publish-windows-x64')
if ($LASTEXITCODE -ne 0) { throw 'Installed Windows smoke failed' }
Get-ChildItem dist -File | Where-Object Name -ne 'SHA256SUMS' | Sort-Object Name | ForEach-Object {
    "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant())  $($_.Name)"
} | Set-Content dist/SHA256SUMS -Encoding ascii
