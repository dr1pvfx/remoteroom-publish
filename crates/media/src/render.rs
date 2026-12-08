use crate::{
    config,
    hdr::Hdr,
    input::resolve,
    probe::{ffprobe, inspect_source, rate},
    setting, tool, DEFAULT_OCIO,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
};
use tempfile::{tempfile, Builder};

struct Process {
    child: Child,
    log: File,
}
impl Process {
    fn spawn(mut cmd: Command) -> Result<Self> {
        let log = tempfile()?;
        let child = cmd
            .stderr(Stdio::from(log.try_clone()?))
            .spawn()
            .with_context(|| format!("Cannot launch {:?}", cmd.get_program()))?;
        Ok(Self { child, log })
    }
    fn wait(&mut self) -> Result<(ExitStatus, String)> {
        let status = self.child.wait()?;
        let len = self.log.metadata()?.len();
        self.log.seek(SeekFrom::Start(len.saturating_sub(8192)))?;
        let mut bytes = Vec::new();
        self.log.read_to_end(&mut bytes)?;
        Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Codec {
    encoder: &'static str,
    profile: &'static str,
    pixel: &'static str,
    alpha: bool,
    prores: bool,
}
impl Codec {
    fn parse(name: &str) -> Result<Self> {
        let (encoder, profile, pixel, alpha) = match name {
            "h264" | "h.264" => ("libx264", "high", "yuv420p", false),
            "h265" | "hevc10" | "hevc" => ("libx265", "main10", "yuv420p10le", false),
            "prores444" | "prores4444" => ("prores_ks", "4444", "yuva444p10le", true),
            "prores422" => ("prores_ks", "standard", "yuv422p10le", false),
            "prores422hq" => ("prores_ks", "hq", "yuv422p10le", false),
            "prores422lt" => ("prores_ks", "lt", "yuv422p10le", false),
            _ => bail!("Unknown daily codec {name}"),
        };
        Ok(Self {
            encoder,
            profile,
            pixel,
            alpha,
            prores: encoder == "prores_ks",
        })
    }
}

fn dimension(v: &Value, key: &str) -> Result<u32> {
    let n = v[key].as_u64().context(format!("Invalid {key}"))?;
    ensure!((1..=32768).contains(&n), "{key} must be 1–32768 pixels");
    Ok(n as u32)
}
fn input_matrix(m: &Value) -> &str {
    match setting(m, "color_matrix") {
        Some("bt2020nc") => "2020_ncl",
        Some("bt2020c") => "2020_cl",
        Some("bt470bg") => "470bg",
        Some("smpte170m") => "170m",
        Some("smpte240m") => "240m",
        Some("fcc") => "fcc",
        Some("gbr" | "rgb") => "gbr",
        Some("bt709") => "709",
        _ if matches!(
            setting(m, "color_transfer"),
            Some("smpte2084" | "arib-std-b67")
        ) =>
        {
            "2020_ncl"
        }
        _ => "709",
    }
}

pub fn render(input: &Path, output: &Path, settings: &Value, metadata: &Value) -> Result<Value> {
    let s = resolve(input)?;
    ensure!(
        !output.exists(),
        "Output already exists: {}",
        output.display()
    );
    let mut inspection_settings = settings.clone();
    if let Some(id) = setting(metadata, "exr_pass") {
        inspection_settings["exr_pass"] = json!(id);
    }
    let (original, catalog) = inspect_source(
        &s,
        &inspection_settings,
        setting(metadata, "input_colorspace"),
    )?;
    if let Some(warning) = setting(&original, "exr_pass_warning") {
        bail!("{warning}")
    }
    if let Some(warning) = setting(&original, "color_warning") {
        bail!("{warning}");
    }
    let mut m = original.clone();
    for key in [
        "shot",
        "task",
        "version",
        "timecode",
        "start_frame",
        "end_frame",
        "width",
        "height",
        "fps",
    ] {
        if let Some(v) = metadata.get(key).filter(|v| !v.is_null()) {
            m[key] = v.clone();
        }
    }
    let source_width = dimension(&original, "width")?;
    let source_height = dimension(&original, "height")?;
    let width = dimension(&m, "width")?;
    let height = dimension(&m, "height")?;
    let start = m["start_frame"]
        .as_i64()
        .context("Start frame must be an integer")?;
    let end = m["end_frame"]
        .as_i64()
        .context("End frame must be an integer")?;
    let count = end
        .checked_sub(start)
        .and_then(|n| n.checked_add(1))
        .context("Invalid frame range")?;
    let total = original["frame_count"].as_i64().unwrap();
    ensure!(
        count > 0 && count <= total,
        "Frame range must contain between 1 and {total} frames"
    );
    let offset = if count == total {
        0
    } else {
        let offset = start
            .checked_sub(original["start_frame"].as_i64().unwrap())
            .context("Frame range overflow")?;
        ensure!(
            offset >= 0 && offset <= total - count,
            "Trim must be inside the source range"
        );
        offset
    };
    if let Some(timecode) = setting(&m, "timecode") {
        let shift = if m["timecode"] == original["timecode"] {
            offset
        } else {
            0
        };
        let rate = rate(setting(&m, "fps").context("Missing FPS")?)?;
        m["timecode"] = json!(crate::timecode::shifted(timecode, shift, rate)?);
    }
    let fps = setting(&m, "fps").context("Expected an FPS string")?;
    let out_rate = rate(fps)?;
    let src_rate = rate(setting(&original, "fps").unwrap())?;
    let codec = Codec::parse(setting(settings, "codec").unwrap_or("h264"))?;
    let container = if codec.prores { "mov" } else { "mp4" };
    let suffix = output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    ensure!(
        suffix.eq_ignore_ascii_case(container),
        "This codec requires a .{container} output"
    );
    let requested = setting(settings, "output_colorspace").unwrap_or("");
    let output_display = catalog["displays"]
        .as_array()
        .and_then(|displays| displays.iter().find(|d| d["name"] == requested))
        .and_then(|d| setting(d, "name"));
    let display = output_display
        .or_else(|| setting(settings, "display"))
        .or_else(|| setting(&catalog, "default_display"))
        .context("Config has no default display")?;
    let target = if output_display.is_some() {
        ""
    } else {
        requested
    };
    let listed = catalog["displays"]
        .as_array()
        .and_then(|a| a.iter().find(|d| d["name"] == display));
    let view = setting(settings, "view")
        .or_else(|| {
            if catalog["default_display"] == display {
                setting(&catalog, "default_view")
            } else {
                None
            }
        })
        .or_else(|| {
            (config(settings) == DEFAULT_OCIO
                && matches!(display, "Rec.2100-PQ - Display" | "Rec.2100-HLG - Display"))
            .then_some("ACES 2.0 - HDR 1000 nits (P3 D65)")
        })
        .or_else(|| listed?["views"].as_array()?.first()?.as_str())
        .unwrap_or("");
    let source = setting(&m, "input_colorspace").context("Set an input color space")?;
    let encoded = if target.is_empty() { display } else { target };
    let label = encoded.to_ascii_lowercase();
    let detected = if label.contains("pq") || label.contains("st2084") {
        Some("pq")
    } else if label.contains("hlg") {
        Some("hlg")
    } else if label.contains("1886")
        || label.contains("srgb")
        || label.contains("gamma")
        || label.contains("rec.709")
    {
        Some("sdr")
    } else {
        None
    };
    let configured = setting(settings, "transfer");
    ensure!(
        !(detected.is_some() && configured.is_some() && detected != configured),
        "Output transfer conflicts with OCIO destination {encoded}"
    );
    let transfer = detected.or(configured).unwrap_or("sdr");
    ensure!(
        matches!(transfer, "sdr" | "pq" | "hlg"),
        "Invalid output transfer"
    );
    ensure!(
        codec.encoder != "libx264" || transfer == "sdr",
        "Select 10-bit HEVC or ProRes for HDR"
    );
    let hdr = Hdr::parse(&settings["hdr"])?;
    ensure!(
        transfer != "sdr" || hdr.encoder.is_empty(),
        "Mastering metadata requires HDR output"
    );
    let (mut primaries, mut trc, mut matrix, mut zmatrix) = match transfer {
        "pq" => ("bt2020", "smpte2084", "bt2020nc", "2020_ncl"),
        "hlg" => ("bt2020", "arib-std-b67", "bt2020nc", "2020_ncl"),
        _ => (
            "bt709",
            if label.contains("srgb") {
                "iec61966-2-1"
            } else {
                "bt709"
            },
            "bt709",
            "709",
        ),
    };
    if !target.is_empty() {
        let encoding = catalog["encodings"][target].as_str().unwrap_or("");
        if matches!(encoding, "scene-linear" | "log") {
            ensure!(
                transfer == "sdr",
                "A scene-linear or log color space cannot carry a PQ or HLG signal"
            );
            trc = if encoding == "scene-linear" {
                "linear"
            } else {
                "unknown"
            };
            if !label.contains("709") && !label.contains("srgb") {
                primaries = "unknown";
            }
        }
        if label.contains("2020") {
            primaries = "bt2020";
            matrix = "bt2020nc";
            zmatrix = "2020_ncl";
        }
    }
    if label.contains("p3") {
        primaries = "smpte432";
        if transfer == "sdr" {
            matrix = "bt709";
            zmatrix = "709";
        }
    }
    if let Some(p) = setting(&settings["hdr"], "primaries") {
        ensure!(
            matches!(p, "bt2020" | "bt709" | "smpte432"),
            "Invalid HDR primaries"
        );
        primaries = p;
    }
    if let Some(p) = setting(&settings["hdr"], "matrix") {
        zmatrix = match p {
            "bt709" => "709",
            "bt2020nc" => "2020_ncl",
            _ => bail!("Invalid HDR matrix"),
        };
        matrix = p;
    }
    let w = if !codec.alpha && width % 2 != 0 {
        width + 1
    } else {
        width
    };
    let h = if !codec.prores && height % 2 != 0 {
        height + 1
    } else {
        height
    };
    let alpha = codec.alpha;
    let raw = if alpha { "gbrapf32le" } else { "gbrpf32le" };
    let mut decoder = Command::new(tool("ffmpeg"));
    decoder.args([
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-threads",
        "2",
        "-filter_threads",
        "2",
    ]);
    decoder.arg("-i").arg(&s.first);
    let mut decode_filters = Vec::new();
    if !s.exr && (offset != 0 || count != total) {
        decode_filters.push(format!(
            "trim=start_frame={offset}:end_frame={}",
            offset + count
        ));
    }
    let fmt = setting(&original, "source_format").unwrap_or("");
    if !s.exr && !fmt.starts_with("gbr") && !fmt.starts_with("rgb") {
        let range = if original["color_range"] == "pc" || fmt.starts_with("yuvj") {
            "full"
        } else {
            "limited"
        };
        decode_filters.push(format!("zscale=matrixin={}:matrix=gbr:rangein={range}:range=full:transferin=linear:transfer=linear",input_matrix(&original)));
    }
    decode_filters.push(format!("format={raw}"));
    decoder.args([
        "-map",
        &format!("0:{}", original["video_stream_index"]),
        "-vf",
        &decode_filters.join(","),
        "-frames:v",
        &count.to_string(),
        "-fps_mode",
        "passthrough",
        "-f",
        "rawvideo",
        "-pix_fmt",
        raw,
        "pipe:1",
    ]);
    decoder.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut decoder = if s.exr {
        None
    } else {
        Some(Process::spawn(decoder)?)
    };
    let mut transform = Command::new(tool("rr-ocio"));
    let association = setting(settings, "alpha_association").unwrap_or(if s.exr {
        "associated"
    } else {
        "straight"
    });
    ensure!(
        matches!(association, "straight" | "associated"),
        "Invalid alpha association"
    );
    transform.args([
        "stream",
        config(settings),
        source,
        display,
        view,
        target,
        &source_width.to_string(),
        &source_height.to_string(),
        if alpha { "4" } else { "3" },
        association,
    ]);
    transform
        .stdin(match decoder.as_mut() {
            Some(d) => Stdio::from(d.child.stdout.take().unwrap()),
            None => Stdio::piped(),
        })
        .stdout(Stdio::piped());
    let mut transform = Process::spawn(transform)?;
    let exr_worker = if s.exr {
        let sequence = crate::exr_pass::Sequence::new(
            &s.first,
            &original["exr_selected_pass"],
            alpha,
            association == "straight",
        )?;
        let frames = s.frames[offset as usize..(offset + count) as usize].to_vec();
        let mut pipe = transform
            .child
            .stdin
            .take()
            .context("Missing OCIO input pipe")?;
        Some(
            std::thread::Builder::new()
                .name("exr-reader".into())
                .spawn(move || -> Result<()> {
                    for frame in &frames {
                        sequence.write_frame(frame, &mut pipe)?;
                    }
                    Ok(())
                })?,
        )
    } else {
        None
    };
    let dir = output
        .parent()
        .filter(|v| !v.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = Builder::new()
        .prefix(".rr-render-")
        .suffix(&format!(".{container}"))
        .tempfile_in(dir)?;
    let mut enc = Command::new(tool("ffmpeg"));
    enc.args([
        "-nostdin",
        "-y",
        "-v",
        "error",
        "-xerror",
        "-threads",
        "2",
        "-filter_threads",
        "2",
        "-f",
        "rawvideo",
        "-pixel_format",
        raw,
        "-video_size",
        &format!("{source_width}x{source_height}"),
        "-framerate",
        fps,
        "-i",
        "pipe:0",
    ]);
    if original["has_audio"] == true {
        enc.arg("-i").arg(&s.first);
    }
    let mut vf=vec![format!("zscale=w={width}:h={height}:matrixin=gbr:matrix={zmatrix}:rangein=full:range=limited:transferin=linear:transfer=linear:dither=ordered")];
    if w != width || h != height {
        // Pad before chroma subsampling to preserve the rightmost source pixels.
        vf.clear();
        if width != source_width || height != source_height {
            vf.push(format!("zscale=w={width}:h={height}"));
        }
        vf.push(format!("pad={w}:{h}:0:0"));
        vf.push(format!("zscale=matrixin=gbr:matrix={zmatrix}:rangein=full:range=limited:transferin=linear:transfer=linear:dither=ordered"));
    }
    vf.push(format!("format={}", codec.pixel));
    if let Some(sar) = setting(&original, "sample_aspect_ratio") {
        if sar != "N/A"
            && sar != "0:1"
            && sar.split_once(':').is_some_and(|(x, y)| {
                x.parse::<u32>().ok().is_some_and(|v| v > 0)
                    && y.parse::<u32>().ok().is_some_and(|v| v > 0)
            })
        {
            vf.push(format!("setsar={}", sar.replace(':', "/")));
        }
    }
    vf.push(format!(
        "setparams=range=limited:color_primaries={primaries}:color_trc={trc}:colorspace={matrix}"
    ));
    enc.args([
        "-map",
        "0:v:0",
        "-vf",
        &vf.join(","),
        "-c:v",
        codec.encoder,
        "-profile:v",
        codec.profile,
        "-pix_fmt",
        codec.pixel,
        "-threads",
        "2",
        "-color_range",
        "tv",
        "-color_primaries",
        primaries,
        "-color_trc",
        trc,
        "-colorspace",
        matrix,
    ]);
    if !codec.prores {
        enc.args(["-preset", "fast", "-crf", "18"]);
    }
    if codec.encoder == "libx265" {
        let mut params = vec![
            "log-level=error".to_owned(),
            "pools=2".into(),
            "frame-threads=2".into(),
        ];
        params.extend(hdr.encoder.clone());
        enc.args(["-tag:v", "hvc1", "-x265-params", &params.join(":")]);
    }
    if original["has_audio"] == true {
        let tempo = out_rate / src_rate;
        ensure!(
            (0.5..=100.0).contains(&tempo),
            "Requested audio speed is outside the supported range"
        );
        let af = format!(
            "atrim=start={:.9}:duration={:.9},asetpts=PTS-STARTPTS,atempo={tempo:.12}",
            offset as f64 / src_rate,
            count as f64 / src_rate
        );
        enc.args([
            "-map",
            "1:a:0?",
            "-af",
            &af,
            "-c:a",
            if codec.prores { "pcm_s24le" } else { "aac" },
        ]);
        if !codec.prores {
            enc.args(["-b:a", "256k"]);
        }
    }
    if let Some(tc) = setting(&m, "timecode") {
        enc.args(["-timecode", tc]);
    }
    let strings = |v: &Value| {
        v.as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string())
    };
    enc.args([
        "-map_metadata",
        "-1",
        "-movflags",
        "+use_metadata_tags+write_colr",
    ]);
    for key in [
        "shot",
        "task",
        "version",
        "origin_path",
        "start_frame",
        "end_frame",
        "input_colorspace",
        "detected_input_colorspace",
        "detected_color_source",
        "color_source",
        "colorspace",
        "rrcolorspace",
        "fps",
    ] {
        enc.args(["-metadata", &format!("{key}={}", strings(&m[key]))]);
    }
    for key in [
        "exr_pass",
        "exr_part",
        "exr_layer",
        "exr_view",
        "exr_channels",
        "exr_selected_pass",
    ] {
        if let Some(value) = m.get(key) {
            enc.args(["-metadata", &format!("{key}={}", strings(value))]);
        }
    }
    for (key, value) in [("output_colorspace", encoded), ("ocio_view", view)] {
        enc.args(["-metadata", &format!("{key}={value}")]);
    }
    enc.arg("-f")
        .arg(container)
        .arg(tmp.path())
        .stdin(Stdio::from(transform.child.stdout.take().unwrap()))
        .stdout(Stdio::null());
    let mut encoder = Process::spawn(enc)?;
    // A consumer that fails closes its input. The producer receives EPIPE.
    let (enc_status, enc_log) = encoder.wait()?;
    let (transform_status, transform_log) = transform.wait()?;
    if let Some(task) = exr_worker {
        task.join()
            .map_err(|_| anyhow::anyhow!("EXR decoder terminated unexpectedly"))??;
    }
    let (decoded, dec_log) = match decoder.as_mut() {
        Some(decoder) => {
            let (status, log) = decoder.wait()?;
            (status.success(), log)
        }
        None => (true, String::new()),
    };
    ensure!(
        enc_status.success() && transform_status.success() && decoded,
        "Render failed. Decode: {dec_log} OCIO: {transform_log} Encode: {enc_log}"
    );
    hdr.write_container(tmp.path())?;
    let verified = ffprobe(tmp.path())?;
    let video = &verified["streams"][0];
    ensure!(
        setting(video, "nb_frames").and_then(|v| v.parse::<i64>().ok()) == Some(count),
        "Encoded frame count differs from requested range"
    );
    ensure!(
        verified["format"]["tags"]["origin_path"] == m["origin_path"],
        "Encoded file lost its origin path"
    );
    ensure!(
        (video["color_transfer"] == trc || (trc == "unknown" && video["color_transfer"].is_null()))
            && (video["color_primaries"] == primaries
                || (primaries == "unknown" && video["color_primaries"].is_null()))
            && video["color_space"] == matrix,
        "Encoder did not preserve the requested color tags"
    );
    for key in [
        "detected_input_colorspace",
        "input_colorspace",
        "color_source",
        "detected_color_source",
        "colorspace",
        "rrcolorspace",
    ] {
        ensure!(
            verified["format"]["tags"][key] == m[key],
            "Encoded file lost color metadata {key}"
        );
    }
    ensure!(
        verified["format"]["tags"]["output_colorspace"] == encoded,
        "Encoded file lost its output color space"
    );
    if s.exr {
        ensure!(
            verified["format"]["tags"]["exr_pass"] == m["exr_pass"],
            "Encoded file lost its selected EXR pass"
        );
        let embedded: Value = serde_json::from_str(
            verified["format"]["tags"]["exr_selected_pass"]
                .as_str()
                .context("Encoded file lost its EXR channel provenance")?,
        )?;
        ensure!(
            embedded == m["exr_selected_pass"],
            "Encoded file changed its EXR channel provenance"
        );
    }
    tmp.persist_noclobber(output).map_err(|e| e.error)?;
    m["width"] = json!(w);
    m["height"] = json!(h);
    m["frame_count"] = json!(count);
    m["output"] = json!(output);
    m["output_colorspace"] = json!(encoded);
    m["display"] = json!(display);
    m["view"] = json!(view);
    m["transfer"] = json!(transfer);
    m["ocio"] = json!(setting(settings, "ocio").unwrap_or(DEFAULT_OCIO));
    Ok(m)
}
