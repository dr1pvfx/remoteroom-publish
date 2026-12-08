# Linux and Windows canaries

The desktop and CLI use the same embedded FFmpeg, FFprobe, OpenColorIO helper and ACES configuration. You can move the Windows folder as a unit. The Linux package installs both applications under `/opt/remoteroom-publish`.

## Windows x64

1. Extract the application ZIP to a writable local folder.
2. Open **Start remoteroom publish.cmd**. On a new machine it runs the bundled Microsoft WebView2 installer.
3. For automation, call `remoteroom-publish.exe` from the extracted folder.

The ZIP includes the original signed Microsoft Evergreen standalone x64 installer. A first launch can install WebView2 offline. The browser sign-in and publishing steps require internet access.

## Ubuntu 24.04 x64

Install the Debian package with APT so it can resolve the native GTK, WebKit and GStreamer dependencies.

```sh
sudo apt install ./remoteroom-publish-linux-x64.deb
remoteroom-publish --version
remoteroom-publish-desktop
```

Open **remoteroom publish** in the application launcher for subsequent sessions. The installed `remoteroom-publish` command is available to shell scripts and render hooks. A desktop session needs a Secret Service provider for persistent sign-in.

## Verify the download

Download the application and its corresponding `SHA256SUMS` from the same release. The matching source archive contains native source packages and build recipes. The application includes third-party notices under `licenses/`.

```powershell
Get-FileHash .\remoteroom-publish-windows-x64.zip -Algorithm SHA256
```

```sh
sha256sum --check SHA256SUMS --ignore-missing
```

## Rebuild

The **Portable builds** workflow targets Ubuntu 24.04 and Windows Server 2022. Both jobs build the desktop and CLI from `Cargo.lock`. Each job packages the native runtime and tests the final install or extracted ZIP.

The smoke test encodes WebP, prepares a three-frame H.264 daily, reads its embedded source path, compares its digest, and launches the native desktop window. Windows executes the packaged binaries with the system DLL path. Linux resolves the bundled media libraries with relative ELF runpaths.
