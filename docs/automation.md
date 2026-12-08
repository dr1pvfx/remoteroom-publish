# Automation

## Sign in and select a room

On macOS, move the app to Applications and run this in the terminal session you will use.

```sh
export PATH="/Applications/remoteroom publish.app/Contents/MacOS:$PATH"
```

On Windows, use `.\remoteroom-publish.exe` in PowerShell from the extracted folder. On Ubuntu, APT installs `remoteroom-publish` on your PATH.

```sh
remoteroom-publish login
remoteroom-publish rooms
remoteroom-publish configure --last-room ROOM_ID
```

On dev, the included Cloudflare Access helper opens the studio gateway before website consent. It reads the existing gateway grant on subsequent requests. An automated dev worker may point `RR_DEV_ACCESS_TOKEN_FILE` at its provisioned dev gateway grant. The publisher accepts this file only for the exact dev origin.

Website OAuth uses a public client, a random loopback port and PKCE. Refresh tokens live in the operating system’s credential store. On Linux, interactive sessions need a Secret Service provider. Headless workers can receive a scoped bearer token through `RR_ACCESS_TOKEN`.

## Inspect and override

```sh
remoteroom-publish inspect SQ010_SH020_comp_v003.1001.exr
remoteroom-publish colors --ocio /studio/color/config.ocio
remoteroom-publish prepare SQ010_SH020_comp_v003.1001.exr \
  --shot SQ010_SH020 --task comp --version 3 \
  --fps 24000/1001 --start-frame 1001 --end-frame 1080 \
  --timecode 01:00:00:00 --codec hevc10 --transfer pq
```

Frame rates accept decimals or rational values. For EXR sequences, quote patterns containing hashes. On a movie, keep detected settings or explicitly select an input space. `--inputcolorspace` and `--outputcolorspace` are aliases for the hyphenated color-space options. The CLI also accepts `-outputcolorspace=NAME` and `--ocio=PATH`.

The inspector returns `detected_input_colorspace` and `detected_color_source`. An untagged EXR with no filename match defaults to `ACEScg`. Set `--input-colorspace` to change the interpretation. The room stores the approved input in `colorspace`, and the prepared daily records its encoded display or working space in `output_colorspace`.

### Select a Blender render pass

Drop any frame into the desktop app. The pass menu lists the render layers, passes and views found in that file. Choose the combination you want, then use **Process and preview**. Each daily represents one selected pass and view. [OpenEXR multi-view conventions](https://openexr.com/en/latest/MultiViewOpenEXR.html)

![A green cube in the Alternate.Combined right-eye preview, with RGBA channels and embedded Linear Rec.709 input.](desktop/blender-pass.png)

```sh
remoteroom-publish inspect bl010_comp_v001.1001.exr | jq -r '.exr_passes[] | [.id, .label] | @tsv'
remoteroom-publish prepare bl010_comp_v001.1001.exr --exr-pass "$PASS_ID"
```

Set `PASS_ID` to the ID beside the desired label. In an MCP or HTTP request, use `metadata.exr_pass` for one source. A show preset can set `settings.exr_pass` for a recurring layer layout. The prepared daily and room record retain the selected pass.

Blender can store `colorInteropID` separately on each part. A beauty pass tagged `lin_rec709_scene` shows **Linear Rec.709 (sRGB)** with the bundled ACES config. An untagged EXR with no filename match shows **ACEScg**.

Use `--display` and `--view` for a display transform. A named `--output-colorspace` selects a color-space transform or a display name recognized by the config. Consult the list from `colors`. Supply `--master-display`, `--max-cll`, `--max-fall`, `--hdr-primaries` and `--hdr-matrix` when the mastering information is known. A custom config needs signal tags that match its transform.

## Publish the reviewed file

```sh
remoteroom-publish preflight --room ROOM_ID --preview-id PREVIEW_ID
remoteroom-publish publish-prepared PREVIEW_ID --room ROOM_ID
```

| Preflight result | Action |
| --- | --- |
| `ready` | Publish the prepared daily. |
| `missing_shot` | Confirm with `--create-shot --add-task comp --add-task lighting`. Include the daily’s task. |
| `missing_task` | Confirm with `--add-task comp`. |
| `version_exists` | Review the conflict. Pass `--overwrite --expected-version-id MEDIA_REVISION` to replace that exact revision. |

If another publisher changes the version after preflight, repeat the check and review the new revision. For duplicate shot names, supply `metadata.sequence_id` through the JSON interface.

The workstation keeps CLI previews until `discard-preview PREVIEW_ID`. A render farm can use `publish INPUT --room ROOM_ID --pipe hvs_v001.pipe` for a single operation. Confirm creation and replacement explicitly in automation. If a transfer fails after preparation, the CLI reports the preview ID for a retry.

## Presets

```sh
remoteroom-publish configure --pipe examples/hvs_v001.pipe
remoteroom-publish save-pipe show_v002.pipe --codec prores422hq
remoteroom-publish render sample_comp_v001.mov --pipe show_v002.pipe --output review.mov
```

`.pipe` files use schema version 1. Import resolves a relative OCIO path against the preset directory. Flags override the preset for that operation. Presets omit workstation room IDs and credentials. [Example preset](../examples/hvs_v001.pipe)

## Local API and MCP

Use `remoteroom-publish tools` for the complete operation catalog and JSON schemas. All three automation interfaces use the same operation names.

| Interface | Invocation |
| --- | --- |
| Single JSON request | `remoteroom-publish call OPERATION` reads one JSON object from standard input. |
| MCP | `remoteroom-publish mcp` serves newline-delimited JSON-RPC over stdio. |
| HTTP | `remoteroom-publish serve --port 7419` serves authenticated requests on IPv4 loopback. |

```sh
export RR_LOCAL_API_TOKEN="$(openssl rand -hex 32)"
remoteroom-publish serve --port 7419
```

Provide the same secret to your local automation through its environment.

```sh
curl --fail-with-body --silent --show-error \
  -H "Authorization: Bearer $RR_LOCAL_API_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"input":"/show/SQ010_SH020_comp_v003.1001.exr","settings":{"codec":"h264"}}' \
  http://127.0.0.1:7419/v1/prepare
```

A successful call returns `{"ok":true,"result":{...}}`. Errors include an `error` string and an unsuccessful exit or HTTP status. MCP returns `structuredContent` for success and `isError` on tool failure. The persistent MCP server can answer pings during a render.

For custom automation, call `inspect`, edit `metadata`, then call `prepare`. Call `open_preview` with its `preview_id` to open the encoded file in the desktop app. The result includes a `window_id`. Use `control_preview` with both IDs for play, pause, seek and status. Seek accepts a time in seconds. Call `preflight`, collect any required decision, and finish with `publish_prepared`. A missing approval or stale revision stops the upload.

## Nuke

Set `RR_PUBLISH_ROOM` to the room ID. Set `RR_PUBLISH_CLI` to the installed binary path when it is outside Nuke’s PATH. Sign in as the operating-system user that runs the render. Add the example directory to your Nuke plug-in path.

On macOS, the CLI path is `/Applications/remoteroom publish.app/Contents/MacOS/remoteroom-publish`. On Windows, select `remoteroom-publish.exe` from the extracted folder.

```python
import nuke_after_render
remove_me = nuke_after_render.register(nuke.selectedNode(), "/show/pipeline/hvs_v001.pipe")
# To unregister this callback:
# nuke.removeAfterRender(remove_me, nodeClass="Write")
```

Register the callback once per Write node. Each render publishes its daily to an existing shot and task. It stops for missing shots, missing tasks, or occupied versions. For interactive QC, drop the rendered sequence in the desktop app and choose **Process and preview**. [Post-render example](../examples/nuke_after_render.py)

## Workstation variables

| Variable | Purpose |
| --- | --- |
| `RR_SERVER_URL` | Select the website origin. The canary defaults to `https://dev.remoteroom.io`. |
| `RR_CONFIG_DIR` | Set a separate workstation profile and credential namespace. |
| `RR_PREVIEW_DIR` | Store prepared media on a suitable local volume. Use a dedicated directory. |
| `RR_RUNTIME_DIR` | Select a development runtime containing the required tools in `bin/`. |
| `RR_NO_BROWSER` | Print the authorization link to stderr for use with another browser on the same machine. |
| `RR_LOCAL_API_TOKEN` | Authenticate local HTTP clients. |
| `RR_ACCESS_TOKEN` | Supply a scoped bearer token to a headless worker. |

The server must register the `remoteroom-publish` public client and support conditional replacement. The app uses website consent and the signed-in user’s room permissions. [Remote API contract](../crates/remote/README.md)

