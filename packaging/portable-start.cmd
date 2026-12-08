@echo off
setlocal
set "webviewkey=Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
for %%K in ("HKLM\SOFTWARE\WOW6432Node\%webviewkey%" "HKCU\SOFTWARE\%webviewkey%" "HKLM\SOFTWARE\%webviewkey%") do (
  reg query "%%~K" /v pv >nul 2>nul && goto launch
)
echo Installing the bundled Microsoft Edge WebView2 Runtime...
start "" /wait "%~dp0runtime\MicrosoftEdgeWebView2RuntimeInstallerX64.exe" /silent /install
if errorlevel 1 (
  echo WebView2 installation failed. Run the signed installer under runtime and try again.
  pause
  exit /b 1
)
:launch
start "" "%~dp0remoteroom-publish-desktop.exe" %*
