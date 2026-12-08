use anyhow::{ensure, Context, Result};
use exr::prelude::*;
use rr_media::{inspect, render};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn rgba_frames(path: &Path) -> Result<Vec<u8>> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-f", "rawvideo", "-pix_fmt", "rgba", "-threads", "1", "pipe:1",
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}
fn pass<'a>(info: &'a Value, layer: &str, view: &str) -> Result<&'a Value> {
    info["exr_passes"]
        .as_array()
        .context("missing EXR inventory")?
        .iter()
        .find(|p| p["layer"] == layer && p["view"] == view)
        .context("missing EXR pass")
}

#[test]
#[ignore = "uses the publisher media runtime"]
fn blender_layers_and_views_render_distinct_pixels() -> Result<()> {
    let fixtures = std::env::var_os("RR_BLENDER_EXR_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/blender")
        });
    let dir = tempfile::tempdir()?;
    for (version, view, n) in [(1, "", 8), (2, "", 8), (3, "left", 16), (4, "left", 16)] {
        let path = fixtures.join(format!("bl010_comp_v{version:03}.1001.exr"));
        let info = inspect(&path, &json!({}))?;
        let primary = pass(&info, "ViewLayer.Combined", view)?;
        assert_eq!(info["exr_passes"].as_array().unwrap().len(), n);
        assert_eq!(info["exr_pass"], primary["id"]);
        assert_eq!(primary["has_alpha"], true);
        assert_eq!(info["input_colorspace"], "Linear Rec.709 (sRGB)");
        let second_view = if view.is_empty() { "" } else { "right" };
        let alt = pass(&info, "Alternate.Combined", second_view)?;
        for (i, p) in [primary, alt].iter().enumerate() {
            let movie = dir.path().join(format!("{version}-{i}.mov"));
            let m = render(
                &path,
                &movie,
                &json!({"codec":"prores4444"}),
                &json!({"exr_pass":p["id"]}),
            )?;
            assert_eq!(m["exr_selected_pass"], **p);
            let video = rgba_frames(&movie)?;
            assert_eq!(video.len(), 96 * 64 * 4 * 2);
            let sums = video.chunks_exact(4).fold([0u64; 3], |mut v, px| {
                for c in 0..3 {
                    v[c] += u64::from(px[c])
                }
                v
            });
            assert!(
                sums[i] > sums[1 - i] * 2,
                "unexpected RGB sums {sums:?} for {}",
                p["label"]
            );
            let ff = Command::new("ffprobe")
                .args(["-v", "error", "-show_format", "-of", "json"])
                .arg(&movie)
                .output()?;
            let metadata: Value = serde_json::from_slice(&ff.stdout)?;
            assert_eq!(metadata["format"]["tags"]["exr_pass"], p["id"]);
            let stored: Value = serde_json::from_str(
                metadata["format"]["tags"]["exr_selected_pass"]
                    .as_str()
                    .unwrap(),
            )?;
            assert_eq!(stored, **p);
        }
        let depth = pass(&info, "ViewLayer.Depth", second_view)?;
        let normal = pass(&info, "ViewLayer.Normal", view)?;
        for p in [depth, normal] {
            let choice = inspect(&path, &json!({"exr_pass":p["id"]}))?;
            assert_eq!(choice["input_colorspace"], "Raw");
            assert_eq!(choice["has_alpha"], false);
            assert_eq!(choice["exr_pass"], p["id"]);
        }
    }
    Ok(())
}

fn multipart(path: &Path, layer_name: &str, position: Vec2<i32>, color: &str) -> Result<()> {
    let mut cut = LayerAttributes::named(layer_name);
    cut.layer_position = position;
    cut.other.insert(
        Text::from("colorInteropID"),
        AttributeValue::Text(Text::from(color)),
    );
    let red = Layer::new(
        (8, 8),
        cut,
        Encoding::FAST_LOSSLESS,
        SpecificChannels::rgba(|_| (0.35_f32, 0f32, 0f32, 0.5f32)),
    );
    let data = Layer::new(
        (16, 16),
        LayerAttributes::named("Normal"),
        Encoding::SMALL_FAST_LOSSLESS,
        AnyChannels::sort(
            ["X", "Y", "Z"]
                .into_iter()
                .zip([0.75, 0.125, 0.25])
                .map(|(key, value)| {
                    AnyChannel::new(key, FlatSamples::F16(vec![f16::from_f32(value); 256]))
                })
                .collect(),
        ),
    );
    let depth = Layer::new(
        (16, 16),
        LayerAttributes::named("Depth"),
        Encoding::FAST_LOSSLESS,
        AnyChannels::sort(
            [AnyChannel::new("Z", FlatSamples::F32(vec![0.4f32; 256]))]
                .into_iter()
                .collect(),
        ),
    );
    let attrs = ImageAttributes::new(IntegerBounds::new((-4, -8), (16, 16)));
    Image::empty(attrs)
        .with_layer(data)
        .with_layer(depth)
        .with_layer(red)
        .write()
        .to_file(path)?;
    Ok(())
}

#[test]
#[ignore = "uses the publisher media runtime"]
fn multipart_crop_data_preview_and_incompatible_sequences() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let first = dir.path().join("crop_comp_v001.1001.exr");
    let second = dir.path().join("crop_comp_v001.1002.exr");
    multipart(&first, "Beauty", Vec2(0, -4), "lin_rec709_scene")?;
    multipart(&second, "Beauty", Vec2(-4, -8), "lin_rec709_scene")?;
    let base = inspect(&first, &json!({}))?;
    assert_eq!(base["exr_selected_pass"]["part"], "Beauty");
    assert_eq!(base["input_colorspace"], "Linear Rec.709 (sRGB)");
    let mut ranges = vec![];
    for (part, expect) in [
        ("Beauty", [179, 0, 0, 128]),
        ("Normal", [191, 32, 64, 255]),
        ("Depth", [102, 102, 102, 255]),
    ] {
        let p = base["exr_passes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["part"] == part)
            .unwrap();
        let movie = dir.path().join(format!("{part}.mov"));
        let settings = json!({"codec":"prores4444","output_colorspace":"Raw","exr_pass":p["id"]});
        let m = render(&first, &movie, &settings, &json!({}))?;
        assert_eq!(m["width"], 16);
        let pixels = rgba_frames(&movie)?;
        let point = |frame: usize, x: usize, y: usize| -> &[u8] {
            let a = (frame * 256 + y * 16 + x) * 4;
            &pixels[a..a + 4]
        };
        let sample = if part == "Beauty" {
            point(0, 8, 8)
        } else {
            point(0, 8, 12)
        };
        for (v, wanted) in sample.iter().zip(expect) {
            assert!(
                (i32::from(*v) - wanted).abs() < 9,
                "{part} {sample:?} vs {expect:?}"
            );
        }
        if part == "Beauty" {
            assert_eq!(point(0, 1, 1)[3], 0);
            assert!((120..=135).contains(&point(1, 1, 1)[3]));
        }
        ranges.push(settings);
    }
    multipart(&second, "Renamed", Vec2(0, -4), "lin_rec709_scene")?;
    let out = dir.path().join("missing.mov");
    let error = render(&first, &out, &ranges[0], &json!({})).unwrap_err();
    assert!(format!("{error:#}").contains("does not exist"), "{error:#}");
    assert!(!out.exists());
    multipart(&second, "Beauty", Vec2(0, -4), "lin_ap1_scene")?;
    let error = render(&first, &out, &ranges[0], &json!({})).unwrap_err();
    assert!(format!("{error:#}").contains("changed color"), "{error:#}");
    assert!(!out.exists());
    let isolated = dir.path().join("unselected.exr");
    multipart(&isolated, "Unknown", Vec2(0, -4), "data")?;
    let ambiguous = inspect(&isolated, &json!({}))?;
    assert!(ambiguous["exr_pass"].is_null());
    assert!(ambiguous["exr_pass_warning"].is_string());
    assert!(render(&isolated, &out, &json!({"codec":"prores4444"}), &json!({})).is_err());
    assert!(!out.exists());
    Ok(())
}
