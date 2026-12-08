# remoteroom publish

Color-managed dailies from EXR sequences, ProRes movies and MP4s. Drop a render, check the shot and color settings, then play the daily before publishing it to your room.

**Canary environment** — This release signs in to `dev.remoteroom.io`. Your account needs access to its gateway and to a publishing room. The app includes the gateway sign-in helper.

[Download the canary](https://github.com/dr1pvfx/remoteroom-publish/releases/tag/v0.1.0-canary.1) · [Command line and automation](docs/automation.md) · [Color pipeline](crates/media/README.md) · [Build from source](docs/build.md)

![Native macOS publisher showing a processed daily and its shot metadata](docs/desktop/preview.png)

## From render to review

1. Sign in through the website. Select a room with Shot Tracker and Media Browser enabled. The publisher remembers it.
2. Drop a movie or one EXR frame. The inspector finds the sequence, shot, task, version, frame range, resolution, timecode and input color space. For Blender renders, check the selected render layer, pass and stereo view.
3. Check the detected input color space and its source. An EXR with no color information in its header or filename defaults to **ACEScg**. You can override the space before processing.
4. Choose **Process and preview**. Play the encoded daily inside the app. A compatibility preview is available when the system player cannot decode the chosen format.
5. Choose **Publish**. Confirm shot creation and select its tasks when required. Replacing a version requires confirmation of its current media revision.

The publisher uploads the prepared file and checks its SHA-256. The room’s **Colorspace** field shows the input you approved. The daily also carries the original detection, the output color space, and an `origin_path` tag that points back to the render.

## Processing

| Setting | Options |
| --- | --- |
| Output | H.264, 10-bit HEVC, ProRes 4444, 422, 422 HQ or 422 LT |
| Color | Built-in ACES 2.0 Studio or a custom OpenColorIO config |
| Default display | BT.1886 / Rec.709 with the ACES 2.0 SDR view |
| HDR | PQ or HLG, including mastering display and light-level metadata when supplied |
| Naming | Regular expression with named `shot`, `task` and `version` groups |
| Presets | Versioned JSON in a `.pipe` file, including relative OCIO config paths |

The media runtime includes FFmpeg, FFprobe, the native OCIO processor and its libraries. The pinned ACES configuration lives inside OpenColorIO. Custom configurations use the studio’s own LUTs and files. [OpenColorIO Studio configs](https://opencolorio.readthedocs.io/en/latest/configurations/aces_studio.html)

### Review from the command line

```sh
remoteroom-publish prepare 'SQ010_SH020_comp_v003.####.exr' --pipe hvs_v001.pipe
remoteroom-publish open-preview PREVIEW_ID
remoteroom-publish publish-prepared PREVIEW_ID --room ROOM_ID
```

The first command returns a playable file path and a preview ID. Open the preview to review it in the app. The final command uploads that exact daily. For a render farm, `publish` combines processing and upload. [Example preset](examples/hvs_v001.pipe) · [Nuke post-render hook](examples/nuke_after_render.py)

### MCP

```json
{
  "mcpServers": {
    "remoteroom-publish": {
      "command": "/absolute/path/to/remoteroom-publish",
      "args": ["mcp"]
    }
  }
}
```

The Rust process stays open over stdio. Clients can list tools, inspect media, prepare previews, configure presets and publish with the same conflict checks as the desktop. Each tool returns structured JSON. [MCP, HTTP and CLI reference](docs/automation.md)

## Platforms

| Download | Launch |
| --- | --- |
| [macOS 26+ · Apple Silicon](https://github.com/dr1pvfx/remoteroom-publish/releases/download/v0.1.0-canary.1/remoteroom-publish-macos-arm64.zip) | Unzip, move `remoteroom publish.app` to Applications, and open it. Apple notarized the app. |
| [Windows · x64](https://github.com/dr1pvfx/remoteroom-publish/releases/download/v0.1.0-canary.1/remoteroom-publish-windows-x64.zip) | Extract the ZIP and open **Start remoteroom publish.cmd**. The publisher executables are unsigned. Microsoft signs the included offline WebView2 installer. |
| [Ubuntu 24.04 · x64](https://github.com/dr1pvfx/remoteroom-publish/releases/download/v0.1.0-canary.1/remoteroom-publish-linux-x64.deb) | Install the `.deb` with APT, then open **remoteroom publish** in the application launcher. |

The operating system’s display, decoder and HDR configuration affect playback. The compatibility preview is an 8-bit SDR playback copy. The publisher always uploads the original prepared daily. [Platform installation](packaging/portable.md)

## Repository

`crates/media` handles inspection, timing, OCIO and encoding. `crates/remote` handles website authorization and the room API. `crates/cli` serves the CLI, MCP and local HTTP API. `crates/desktop` hosts the native window and playback controls.

This tool is for internal studio workflows. Release packages include notices for their third-party components.

