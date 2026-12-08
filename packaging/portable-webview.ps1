param([Parameter(Mandatory)][string]$installer)
$ErrorActionPreference = 'Stop'
$signature = Get-AuthenticodeSignature $installer
if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation(,|$)') {
    throw 'Offline runtime does not have a valid Microsoft signature'
}
$webViewKey = 'Microsoft/EdgeUpdate/Clients/{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$installedRuntime = @("HKLM:/SOFTWARE/WOW6432Node/$webViewKey", "HKCU:/SOFTWARE/$webViewKey", "HKLM:/SOFTWARE/$webViewKey") |
    Where-Object { (Get-ItemPropertyValue $_ pv -ErrorAction SilentlyContinue) -match '^[1-9]' }
if (-not $installedRuntime) {
    $setup = Start-Process $installer -ArgumentList '/silent', '/install' -Wait -PassThru
    if ($setup.ExitCode -notin 0,3010) { throw "WebView2 install failed ($($setup.ExitCode))" }
}
