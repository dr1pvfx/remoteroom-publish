use anyhow::{ensure, Result};
use rr_media::{inspect, render};
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn generate(args: &[&str], path: &Path) -> Result<()> {
    let run = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args)
        .arg(path)
        .output()?;
    ensure!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    Ok(())
}
fn probe(path: &Path) -> Result<Value> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    Ok(serde_json::from_slice(&out.stdout)?)
}

#[test]
#[ignore = "requires bundled media tools or rr-ocio, ffmpeg and ffprobe on PATH"]
fn exr_sequence_to_all_codecs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let template = temp.path().join("sq01_sh010_comp_v012.%04d.exr");
    generate(
        &[
            "-filter_complex",
            "testsrc2=size=64x48:rate=24,format=gbrpf32le",
            "-frames:v",
            "3",
            "-start_number",
            "1001",
        ],
        &template,
    )?;
    let input = temp.path().join("sq01_sh010_comp_v012.1002.exr");
    let info = inspect(&input, &json!({}))?;
    assert_eq!(info["start_frame"], 1001);
    assert_eq!(info["end_frame"], 1003);
    assert_eq!(info["shot"], "sq01_sh010");
    assert_eq!(info["task"], "comp");
    assert_eq!(info["version"], 12);
    for (codec, transfer, ext, trc, profile) in [
        ("h264", "sdr", "mp4", "bt709", "High"),
        ("h265", "pq", "mp4", "smpte2084", "Main 10"),
        ("hevc10", "hlg", "mp4", "arib-std-b67", "Main 10"),
        ("prores4444", "pq", "mov", "smpte2084", "4444"),
        ("prores422", "sdr", "mov", "bt709", "Standard"),
        ("prores422hq", "hlg", "mov", "arib-std-b67", "HQ"),
        ("prores422lt", "sdr", "mov", "bt709", "LT"),
    ] {
        let out = temp.path().join(format!("{codec}.{ext}"));
        let hdr = if transfer == "pq" {
            json!({"master_display":"G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50)","max_cll":900,"max_fall":400})
        } else {
            json!({})
        };
        render(
            &input,
            &out,
            &json!({"codec":codec,"transfer":transfer,"hdr":hdr}),
            &json!({"timecode":"01:00:00:00"}),
        )?;
        let verify = probe(&out)?;
        let v = &verify["streams"][0];
        assert_eq!(v["color_transfer"], trc);
        assert_eq!(v["profile"], profile);
        assert_eq!(v["nb_frames"], "3");
        assert_eq!(
            verify["format"]["tags"]["origin_path"],
            input.canonicalize()?.to_str().unwrap()
        );
        assert_eq!(v["tags"]["timecode"], "01:00:00:00");
        if transfer == "pq" {
            let sides = v["side_data_list"].as_array().unwrap();
            assert!(sides
                .iter()
                .any(|d| d["max_content"] == 900 && d["max_average"] == 400));
            assert!(sides
                .iter()
                .any(|d| d["side_data_type"] == "Mastering display metadata"));
        }
    }
    std::fs::remove_file(input)?;
    assert!(inspect(&template, &json!({}))
        .unwrap_err()
        .to_string()
        .contains("Missing EXR frame 1002"));
    Ok(())
}

#[test]
#[ignore = "requires bundled media tools or rr-ocio, ffmpeg and ffprobe on PATH"]
fn movie_audio_range_and_metadata() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("x_grade_v002.mov");
    generate(
        &[
            "-filter_complex","testsrc2=size=96x64:rate=24,setparams=color_trc=bt709:colorspace=bt709:color_primaries=bt709[v];sine=frequency=800:sample_rate=48000[a]",
            "-map","[v]","-map","[a]","-t","1",
            "-c:v",
            "prores_ks",
            "-profile:v",
            "standard",
            "-threads",
            "2",
            "-c:a",
            "pcm_s16le",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-timecode",
            "10:00:00:00",
        ],
        &input,
    )?;
    let m = inspect(&input, &json!({}))?;
    assert_eq!(m["timecode"], "10:00:00:00");
    assert_eq!(m["has_audio"], true);
    assert_eq!(m["color_source"], "video transfer metadata");
    let daily = temp.path().join("daily.mp4");
    render(
        &input,
        &daily,
        &json!({}),
        &json!({"start_frame":4,"end_frame":15,"width":80,"height":48,"shot":"approved"}),
    )?;
    let p = probe(&daily)?;
    assert_eq!(p["streams"][0]["nb_frames"], "12");
    assert_eq!(p["streams"][0]["width"], 80);
    assert_eq!(p["format"]["tags"]["shot"], "approved");
    assert_eq!(p["streams"][0]["tags"]["timecode"], "10:00:00:04");
    assert_eq!(p["streams"][1]["codec_type"], "audio");
    assert!(render(&input, &daily, &json!({}), &m).is_err());
    Ok(())
}

#[test]
#[ignore = "requires bundled media tools or rr-ocio, ffmpeg and ffprobe on PATH"]
fn aces_scene_linear_highlights_match_reference() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let input = temp.path().join("sh_comp_v1.exr");
    exr::prelude::write_rgb_file(&input, 96, 32, |x, _| {
        let k = [0.18_f32, 1.0, 4.0][x / 32];
        (k, k, k)
    })?;
    // Reference values measured with OpenImageIO oiiotool --ociodisplay and
    // the ACES 2.0 Studio v4 config. The third patch exceeds scene-linear 1.
    for (transfer, expected) in [
        ("sdr", [0.383116, 0.721974, 0.905089]),
        ("pq", [0.329837, 0.514472, 0.639800]),
        ("hlg", [0.296898, 0.640864, 0.839605]),
    ] {
        let daily = temp.path().join(format!("{transfer}.mov"));
        let mut settings =
            json!({"input_colorspace":"ACEScg","transfer":transfer,"codec":"prores422hq"});
        if transfer == "sdr" {
            settings["output_colorspace"] = json!("Rec.1886 Rec.709 - Display");
        }
        render(&input, &daily, &settings, &json!({}))?;
        let raw = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&daily)
            .args([
                "-frames:v",
                "1",
                "-pix_fmt",
                "yuv422p10le",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        ensure!(
            raw.status.success(),
            "{}",
            String::from_utf8_lossy(&raw.stderr)
        );
        for (i, predicted) in expected.iter().enumerate() {
            let index = (96 * 16 + 32 * i + 16) * 2;
            let y = u16::from_le_bytes(raw.stdout[index..index + 2].try_into()?);
            let actual = (y as f64 - 64.0) / 876.0;
            assert!(
                (actual - predicted).abs() < 0.008,
                "{transfer} patch {i} expected {predicted}, got {actual}"
            );
        }
    }
    let linear = temp.path().join("linear.mov");
    render(
        &input,
        &linear,
        &json!({"input_colorspace":"ACEScg","output_colorspace":"ACEScg","codec":"prores4444"}),
        &json!({}),
    )?;
    assert_eq!(probe(&linear)?["streams"][0]["color_transfer"], "linear");
    Ok(())
}
