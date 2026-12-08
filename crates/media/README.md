# Media engine

The desktop, CLI and automation adapters share `inspect`, `render` and `colors`. The OCIO CPU processor operates on floating-point RGB frames. The Rust OpenEXR reader decodes selected EXR channels. FFmpeg decodes movies, converts YUV, and encodes the daily. The pipeline streams between processes and writes one temporary movie beside the requested output. It verifies frame count, transfer characteristics, primaries, matrix and source path before publishing the local file.

### Color

The default Studio config is `ocio://studio-config-v4.0.0_aces-v2.0_ocio-v2.5`. It ships inside OpenColorIO. The default SDR output uses the Rec.1886 Rec.709 display and its ACES 2.0 SDR 100-nit view. HLG and PQ select the matching Rec.2100 display and ACES 2.0 HDR 1000-nit P3-D65 view. For a custom config, the engine starts with its active default display and view. Supply `display` and `view` to change them. Set `output_colorspace` to select a display by name or request a direct transform into another named OCIO space. Display names use their selected viewing transform. [OpenColorIO Studio configuration](https://opencolorio.readthedocs.io/en/latest/configurations/aces_studio.html)

An EXR with no color evidence defaults to **ACEScg**, including when a custom config has a different scene-linear role. Inspection checks specific studio path rules, embedded color-space attributes, whole color names or aliases in the filename, ACES image-container flags and EXR chromaticities. A rule that matches every file of the same extension supplies no EXR color evidence. For example, `sh010_comp_v003.lin_ap0.1001.exr` resolves to ACES2065-1 in the bundled config; `sh010_comp_v003.1001.exr` defaults to ACEScg. An unavailable color space appears with a warning. Choose an available input before rendering.

`detected_input_colorspace` and `detected_color_source` record the inference. `input_colorspace` and `color_source` record the effective selection, including manual overrides. The prepared metadata and movie tags both contain these fields. `colorspace` and `rrcolorspace` carry the effective input for the room's color metadata. `output_colorspace` identifies the daily's encoded pixels. Reimporting a published daily uses its output color space.

Movie inspection also reads standard transfer metadata for SDR, PQ and HLG. A mastered movie in the same display and default view passes through. For a different view, the engine inverts the input display's default view before applying the destination view. A camera log movie needs its camera input color space.

HEVC and ProRes support 10-bit HDR. `transfer` accepts `sdr`, `pq` and `hlg`. Each generated movie carries primaries, transfer and matrix tags. Set `hdr.primaries` to `bt2020`, `bt709` or `smpte432` when a custom view requires it. Set `hdr.matrix` to `bt709` or `bt2020nc`. Optional mastering and measured light levels use this shape.

```json
{
  "transfer": "pq",
  "hdr": {
    "master_display": "G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50)",
    "max_cll": 900,
    "max_fall": 400
  }
}
```

The example describes a 1000-nit mastering display. Chromaticity coordinates use increments of 0.00002. Luminance uses increments of 0.0001 cd/m². Enter measured MaxCLL and MaxFALL together in cd/m². These values go into the movie sample entry and the HEVC bitstream. Leave them empty when unavailable.

### Sources and outputs

Select an EXR frame, a sequence pattern such as `shot_comp_v003.%04d.exr` or `shot_comp_v003.####.exr`, or a MOV/MP4 file. The engine verifies contiguous frame numbers. Movies use their video rate. EXRs use the configured FPS, their header FPS, or 24, in that order. The source path points to the selected frame or movie. The sequence pattern in the inspection result identifies the complete sequence.

The filename expression uses named `shot`, `task` and `version` groups. Example for `sq010_sh020_comp_v003.1001.exr`:

```text
(?i)^(?P<shot>.+?)[._-](?P<task>[^._-]+)[._-]v(?P<version>[0-9]+)(?:$|[._-])
```

| Codec | Container | Encoded samples |
| --- | --- | --- |
| h264 | MP4 | 8-bit 4:2:0 |
| h265 or hevc10 | MP4 | 10-bit 4:2:0 |
| prores4444 | MOV | 4:4:4 with alpha |
| prores422, prores422hq, prores422lt | MOV | 10-bit 4:2:2 |

ProRes 4444 preserves alpha. The engine converts associated EXR RGB to straight RGB for this output. Use `alpha_association: "straight"` for straight-alpha source material. Subsampled codecs pad odd dimensions to their nearest compatible size. The output preserves the first audio stream and the source timecode when available. Edit both frame numbers to relabel an entire range. Set a smaller range within the source bounds to trim video and audio. Source timecode advances with a trim. An explicit timecode overrides it. Variable-frame-rate movies produce constant-frame-rate dailies at their average rate.

### EXR parts, layers and views

Inspection reads the EXR headers. It lists each RGB(A) pass, XYZ vector and scalar channel in `exr_passes`. Each item identifies its named part, layer, view, channel names, sample types, alpha, data window and display window. Blender interleaved layers, multipart files and stereo views use the same controls. Blender’s `colorInteropID=lin_rec709_scene` selects Linear Rec.709 (sRGB) in the bundled OCIO config.

A plain RGB image opens directly. Blender files open on `ViewLayer.Combined` when available. Named Combined or beauty passes take priority over other color passes. Stereo files prefer the left eye. An ambiguous file returns the available passes and an `exr_pass_warning`. Choose a pass before rendering. To select a pass from a script, copy its exact `id` to `settings.exr_pass` or the per-shot `metadata.exr_pass` override.

XYZ previews map X, Y and Z to R, G and B. Scalar previews copy their native value to all three components. Data previews use the OCIO data role. The display transform and output codec determine the visible range. The engine does not normalize depth or remap signed normals. The daily and upload metadata record `exr_pass` and `exr_selected_pass`, including the channels and view.

The reader places each frame’s data window on its display canvas and clips overscan. Crop bounds can move within a sequence. The selected ID, channel names and sample types, display window, color metadata, frame rate and pixel aspect must remain compatible. The reader processes one frame at a time and decompresses blocks only for the selected part. Flat half, float and unsigned integer samples enter the transform as 32-bit floats. Use ZIP or PIZ for HTJ2K material. Flatten deep EXRs and upsample subsampled parts before publishing.

For an existing HTJ2K file, OpenImageIO can convert all parts to ZIP. This preserves the channel values and views.

```sh
oiiotool -a input.exr --compression zip -o output.exr
```

### Build and verification

```sh
cmake -S crates/media/native -B build/ocio -DCMAKE_BUILD_TYPE=Release
cmake --build build/ocio --config Release
cmake --install build/ocio --prefix build/runtime --config Release
```

Use OCIO 2.5 or later. Place FFmpeg, FFprobe, rr-ocio and their platform dependencies in the runtime. FFmpeg needs zscale, libx264, libx265 and prores_ks. Fixture generation also uses its EXR encoder. Packaged tools load from `runtime/bin` beside the executable. Developers can use `RR_RUNTIME_DIR` or put all three tools on PATH.

Run the media integration tests with all three binaries on PATH.

```sh
cargo test -p rr-media -- --include-ignored --test-threads=1
```

The tests render real EXRs and ProRes media. They measure three ACES reference patches in SDR, PQ and HLG, including scene-linear 4.0. They reopen the movie to verify mastering data, light levels, codec profile, audio, timecode and source path.
