# remoteroom publish

1. Share media inspection, settings, rendering and publishing across desktop, CLI, local API and MCP.
2. Inspect EXR sequences and movie streams. Show the detected input color and its source. Use ACEScg for untagged EXRs without filename evidence. Publish the selected input as the room's Colorspace field.
   Read Blender interleaved and multipart EXRs. Select the beauty pass by default and expose render layers, other passes, and stereo views. Verify the selected pixels with Blender fixtures.
3. Render through OpenColorIO with its built-in ACES 2.0 config or a studio config. Support SDR, PQ and HLG.
4. Process the daily once. Play it inside the app, capture artist approval, and publish those same encoded bytes.
5. Use browser OAuth and room-scoped publishing. Confirm new shots, their tasks, and replacement of a particular version.
6. Validate a self-contained macOS canary with real media and an isolated publishing test. Build Linux and Windows artifacts after the Mac gate.
7. Document presets, automation, Nuke and packaging. Release publicly after end-to-end verification and a credential review.
