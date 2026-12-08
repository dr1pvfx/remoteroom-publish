use anyhow::Result;
use exr::{meta::attribute::Chromaticities, prelude::*};
use rr_media::{inspect, inspect_with_input_override, render};
use serde_json::{json, Value};
use std::{path::Path, process::Command};

fn exr(path: &Path, color: Option<&str>, primaries: Option<Chromaticities>) -> Result<()> {
    let mut attrs = LayerAttributes::default();
    if let Some(color) = color {
        attrs.other.insert(
            Text::from("ocio:ColorSpace"),
            AttributeValue::Text(Text::from(color)),
        );
    }
    let layer = Layer::new(
        (32, 32),
        attrs,
        Encoding::SMALL_FAST_LOSSLESS,
        SpecificChannels::rgb(|_| (0.18_f32, 0.18_f32, 0.18_f32)),
    );
    let mut image = Image::from_layer(layer);
    image.attributes.chromaticities = primaries;
    image.write().to_file(path)?;
    Ok(())
}

#[test]
#[ignore = "uses the publisher media runtime"]
fn detected_and_effective_inputs_survive_encode_and_reinspection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let untagged = dir.path().join("sh010_comp_v001.1001.exr");
    exr(&untagged, None, None)?;
    let normal = inspect(&untagged, &json!({}))?;
    assert_eq!(normal["detected_input_colorspace"], "ACEScg");
    assert_eq!(normal["color_source"], "EXR default (ACEScg)");
    let named = dir.path().join("shot_comp_v001.LIN_AP0_SCENE.1001.exr");
    std::fs::copy(&untagged, &named)?;
    let inferred = inspect(&named, &json!({}))?;
    assert_eq!(inferred["input_colorspace"], "ACES2065-1");
    assert_eq!(inferred["detected_color_source"], "filename");
    let echoed = inspect_with_input_override(&named, &json!({}), Some("lin_ap0"))?;
    assert_eq!(echoed["input_colorspace"], "ACES2065-1");
    assert_eq!(echoed["color_source"], "filename");
    let choice = inspect_with_input_override(
        &named,
        &json!({"input_colorspace":"ACEScct"}),
        Some("lin_ap1"),
    )?;
    assert_eq!(choice["detected_input_colorspace"], "ACES2065-1");
    assert_eq!(choice["input_colorspace"], "ACEScg");
    assert_eq!(choice["color_source"], "manual");
    let incidental = dir.path().join("showNotACES2065-1Color_comp_v001.exr");
    std::fs::copy(&untagged, &incidental)?;
    assert_eq!(
        inspect(&incidental, &json!({}))?["input_colorspace"],
        "ACEScg"
    );
    let attributed = dir.path().join("plate_comp_v001.exr");
    exr(&attributed, Some("ACES - ACEScct"), None)?;
    let overridden = inspect(&attributed, &json!({"input_colorspace":"lin_ap1"}))?;
    assert_eq!(overridden["detected_input_colorspace"], "ACEScct");
    assert_eq!(overridden["detected_color_source"], "embedded color space");
    assert_eq!(overridden["input_colorspace"], "ACEScg");
    assert_eq!(overridden["color_source"], "manual");
    let gamut = dir.path().join("chromaticities.exr");
    exr(
        &gamut,
        None,
        Some(Chromaticities {
            red: Vec2(0.7347, 0.2653),
            green: Vec2(0., 1.),
            blue: Vec2(0.0001, -0.077),
            white: Vec2(0.32168, 0.33767),
        }),
    )?;
    let measured = inspect(&gamut, &json!({}))?;
    assert_eq!(measured["detected_input_colorspace"], "ACES2065-1");
    assert_eq!(measured["detected_color_source"], "EXR chromaticities");
    let movie = dir.path().join("publisher_ACES2065-1.mp4");
    let m = render(
        &attributed,
        &movie,
        &json!({}),
        &json!({"input_colorspace":"ACEScg"}),
    )?;
    let probed = Command::new("ffprobe")
        .args(["-v", "error", "-show_format", "-of", "json"])
        .arg(&movie)
        .output()?;
    let file: Value = serde_json::from_slice(&probed.stdout)?;
    for (field, expected) in [
        ("detected_input_colorspace", "ACEScct"),
        ("detected_color_source", "embedded color space"),
        ("input_colorspace", "ACEScg"),
        ("color_source", "manual"),
        ("colorspace", "ACEScg"),
        ("rrcolorspace", "ACEScg"),
        ("output_colorspace", "Rec.1886 Rec.709 - Display"),
    ] {
        assert_eq!(m[field], expected, "prepared {field}");
        assert_eq!(file["format"]["tags"][field], expected, "movie {field}");
    }
    let again = inspect(&movie, &json!({}))?;
    assert_eq!(again["detected_input_colorspace"], m["output_colorspace"]);
    assert_eq!(again["color_source"], "published output color space");
    Ok(())
}

const CUSTOM: &str = r#"ocio_profile_version: 2
roles: {scene_linear: Alternate Linear, default: Alternate Linear}
file_rules:
  - !<Rule> {name: plate rule, colorspace: Studio Camera, pattern: "*inputplates*", extension: exr}
  - !<Rule> {name: EXR, colorspace: Alternate Linear, pattern: "*", extension: exr}
  - !<Rule> {name: Default, colorspace: Alternate Linear}
displays:
  Monitor:
    - !<View> {name: View, colorspace: Alternate Linear}
colorspaces:
  - !<ColorSpace> {name: Alternate Linear, bitdepth: 32f, isdata: false}
  - !<ColorSpace> {name: Studio Camera, aliases: [new_cam], bitdepth: 32f, isdata: false}
  - !<ColorSpace> {name: ACEScg, bitdepth: 32f, isdata: false}
"#;

#[test]
#[ignore = "uses the publisher media runtime"]
fn studio_aliases_specific_rules_and_missing_fallback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.ocio");
    std::fs::write(&path, CUSTOM)?;
    let settings = json!({"ocio":path});
    let blank = dir.path().join("blank.exr");
    exr(&blank, None, None)?;
    assert_eq!(inspect(&blank, &settings)?["input_colorspace"], "ACEScg");
    for (filename, evidence) in [
        ("shot.NEW-CAM.exr", "filename"),
        ("shot_inputplates.exr", "OCIO file rule"),
    ] {
        let p = dir.path().join(filename);
        std::fs::copy(&blank, &p)?;
        let info = inspect(&p, &settings)?;
        assert_eq!(info["input_colorspace"], "Studio Camera");
        assert_eq!(info["color_source"], evidence);
    }
    std::fs::write(
        &path,
        CUSTOM.replace(
            "  - !<ColorSpace> {name: ACEScg, bitdepth: 32f, isdata: false}\n",
            "",
        ),
    )?;
    let missing = inspect(&blank, &settings)?;
    assert_eq!(missing["detected_input_colorspace"], "ACEScg");
    assert!(missing["color_warning"]
        .as_str()
        .unwrap()
        .contains("unavailable"));
    let out = dir.path().join("custom.mp4");
    let error = render(&blank, &out, &settings, &json!({})).unwrap_err();
    assert!(error.to_string().contains("ACEScg"));
    assert!(!out.exists());
    let corrected = render(
        &blank,
        &out,
        &settings,
        &json!({"input_colorspace":"new_cam"}),
    )?;
    assert_eq!(corrected["input_colorspace"], "Studio Camera");
    assert_eq!(corrected["color_source"], "manual");
    assert_eq!(corrected["detected_input_colorspace"], "ACEScg");
    assert!(corrected.get("color_warning").is_none());
    Ok(())
}
