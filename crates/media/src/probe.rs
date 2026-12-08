use crate::{
    catalog, command_json,
    input::{resolve, Source},
    setting, tool, DEFAULT_PATTERN,
};
use anyhow::{ensure, Context, Result};
use exr::{
    math::Vec2,
    meta::{attribute::AttributeValue, MetaData},
};
use regex::Regex;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

pub(crate) fn rate(value: &str) -> Result<f64> {
    let (a, b) = value.split_once('/').unwrap_or((value, "1"));
    let n = a.parse::<f64>()? / b.parse::<f64>()?;
    ensure!(
        n.is_finite() && n > 0.0 && n <= 1000.0,
        "Invalid frame rate {value}"
    );
    Ok(n)
}
fn exr_header(path: &Path) -> Result<Value> {
    let meta = MetaData::read_from_file(path, false).context("Cannot read OpenEXR header")?;
    let header = meta.headers.first().context("EXR has no part")?;
    ensure!(!header.deep, "Deep EXR requires a flat render");
    let a = &header.shared_attributes;
    let layer = &header.own_attributes;
    let mut extra = json!({});
    if let Some((n, d)) = layer.frames_per_second {
        extra["fps"] = json!(format!("{n}/{d}"));
    }
    if let Some(tc) = &a.time_code {
        extra["timecode"] = json!(format!(
            "{:02}:{:02}:{:02}{}{:02}",
            tc.hours,
            tc.minutes,
            tc.seconds,
            if tc.drop_frame { ';' } else { ':' },
            tc.frame
        ));
    }
    if let Some(c) = &a.chromaticities {
        let v = [c.red, c.green, c.blue, c.white];
        for (space, refs) in [
            (
                "ACEScg",
                [
                    [0.713, 0.293],
                    [0.165, 0.830],
                    [0.128, 0.044],
                    [0.32168, 0.33767],
                ],
            ),
            (
                "ACES2065-1",
                [
                    [0.7347, 0.2653],
                    [0.0, 1.0],
                    [0.0001, -0.077],
                    [0.32168, 0.33767],
                ],
            ),
            (
                "Linear Rec.709 (sRGB)",
                [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], [0.3127, 0.3290]],
            ),
            (
                "Linear Rec.2020",
                [
                    [0.708, 0.292],
                    [0.170, 0.797],
                    [0.131, 0.046],
                    [0.3127, 0.3290],
                ],
            ),
        ] {
            if v.iter()
                .zip(refs)
                .all(|(Vec2(x, y), [rx, ry])| (x - rx).abs() < 0.001 && (y - ry).abs() < 0.001)
            {
                extra["chromaticity_space"] = json!(space);
                break;
            }
        }
    }
    let mut tags = json!({});
    for (name, value) in layer.other.iter().chain(a.other.iter()) {
        let key = name.to_string().to_ascii_lowercase();
        if key == "acesimagecontainerflag" && matches!(value, AttributeValue::I32(1)) {
            extra["aces_container_space"] = json!("ACES2065-1");
        }
        let k = match key.as_str() {
            "shot" | "shotname" => "shot",
            "task" | "taskname" => "task",
            "version" => "version",
            _ => {
                if let AttributeValue::Text(v) = value {
                    tags[key] = json!(v.to_string());
                }
                continue;
            }
        };
        match value {
            AttributeValue::Text(v) => extra[k] = json!(v.to_string()),
            AttributeValue::I32(v) => extra[k] = json!(v),
            _ => {}
        }
    }
    if let Some(value) = tag(
        &tags,
        &[
            "ocio:colorspace",
            "ocio:color_space",
            "oiio:colorspace",
            "colorspace",
            "color_space",
            "inputcolorspace",
            "input_colorspace",
            "nuke/input/colorspace",
            "acescolorspace",
        ],
    ) {
        extra["color_space"] = json!(value);
    }
    Ok(extra)
}

pub(crate) fn ffprobe(path: &Path) -> Result<Value> {
    command_json(
        Command::new(tool("ffprobe"))
            .args([
                "-v",
                "error",
                "-show_streams",
                "-show_format",
                "-of",
                "json",
            ])
            .arg(path),
        "FFprobe",
    )
}
fn numeric(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}

use crate::input_color::{self, tag};

pub fn inspect(input: &Path, settings: &Value) -> Result<Value> {
    inspect_with_input_override(input, settings, None)
}

/// Inspect once using both the pipeline settings and an optional per-shot input.
pub fn inspect_with_input_override(
    input: &Path,
    settings: &Value,
    input_override: Option<&str>,
) -> Result<Value> {
    Ok(inspect_source(&resolve(input)?, settings, input_override)?.0)
}

pub(crate) fn inspect_source(
    s: &Source,
    settings: &Value,
    input_override: Option<&str>,
) -> Result<(Value, Value)> {
    let p = ffprobe(&s.first)?;
    let v = p["streams"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|v| v["codec_type"] == "video" && v["disposition"]["attached_pic"] != 1)
        })
        .context("Input has no video stream")?;
    let available = catalog(settings, Some(&s.first))?;
    let extra = if s.exr {
        exr_header(&s.first)?
    } else {
        json!({})
    };
    let tags = &p["format"]["tags"];
    let stream_tags = &v["tags"];
    let fps = if s.exr {
        setting(settings, "fps")
            .or_else(|| setting(&extra, "fps"))
            .unwrap_or("24")
    } else {
        setting(v, "avg_frame_rate")
            .filter(|s| rate(s).is_ok())
            .or_else(|| setting(v, "r_frame_rate"))
            .context("Movie frame rate is unavailable")?
    };
    rate(fps)?;
    let count = if s.exr {
        s.last_frame - s.first_frame + 1
    } else if let Some(count) = numeric(&v["nb_frames"]) {
        count
    } else {
        let counts = command_json(
            Command::new(tool("ffprobe"))
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    &v["index"].to_string(),
                    "-count_frames",
                    "-show_entries",
                    "stream=nb_read_frames",
                    "-of",
                    "json",
                ])
                .arg(&s.first),
            "FFprobe frame count",
        )?;
        numeric(&counts["streams"][0]["nb_read_frames"])
            .context("Cannot determine movie frame count")?
    };
    ensure!(count > 0, "Input has no frames");
    let start = if s.exr {
        s.first_frame
    } else {
        tag(tags, &["start_frame", "startFrame"])
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    let timecode = setting(&extra, "timecode")
        .or_else(|| tag(stream_tags, &["timecode"]))
        .or_else(|| tag(tags, &["timecode"]))
        .or_else(|| {
            p["streams"]
                .as_array()?
                .iter()
                .find_map(|s| tag(&s["tags"], &["timecode"]))
        })
        .unwrap_or("");
    let pattern = Regex::new(setting(settings, "filename_pattern").unwrap_or(DEFAULT_PATTERN))
        .context("Invalid filename pattern")?;
    for field in ["shot", "task", "version"] {
        ensure!(
            pattern.capture_names().flatten().any(|n| n == field),
            "Filename pattern requires a named {field} group"
        );
    }
    let captured = pattern.captures(&s.stem);
    let from_name = |field: &str| captured.as_ref()?.name(field).map(|m| m.as_str());
    let shot = from_name("shot")
        .or_else(|| setting(&extra, "shot"))
        .or_else(|| tag(tags, &["shot", "shotname"]))
        .unwrap_or(&s.stem);
    let task = from_name("task")
        .or_else(|| setting(&extra, "task"))
        .or_else(|| tag(tags, &["task", "taskname"]))
        .unwrap_or("");
    let version = from_name("version")
        .or_else(|| setting(&extra, "version"))
        .or_else(|| tag(tags, &["version"]))
        .and_then(|v| v.trim_start_matches(['v', 'V']).parse::<i64>().ok())
        .or_else(|| numeric(&extra["version"]))
        .unwrap_or(1);
    ensure!(
        available["aliases"].is_object(),
        "The OCIO runtime is outdated. Install the matching publisher runtime."
    );
    let (detected, detected_source) =
        input_color::detected(&available, s.exr, &s.stem, &extra, v, tags);
    let preset = setting(settings, "input_colorspace");
    let base = preset.unwrap_or(detected);
    let base = input_color::resolve(&available, base).unwrap_or(base);
    let requested = input_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(base);
    let canonical = input_color::resolve(&available, requested);
    let color = canonical.unwrap_or(requested);
    let color_source = if preset.is_some() || !color.eq_ignore_ascii_case(base) {
        "manual"
    } else {
        detected_source
    };
    let rotation = v["side_data_list"]
        .as_array()
        .and_then(|a| a.iter().find_map(|s| s["rotation"].as_i64()))
        .unwrap_or(0)
        .rem_euclid(360);
    ensure!(
        rotation % 90 == 0,
        "Render a movie with an orthogonal display rotation"
    );
    let rotated = rotation == 90 || rotation == 270;
    let (width, height) = if rotated {
        (&v["height"], &v["width"])
    } else {
        (&v["width"], &v["height"])
    };
    let mut aspect = setting(v, "sample_aspect_ratio")
        .unwrap_or("1:1")
        .to_owned();
    if rotated {
        if let Some((x, y)) = aspect.split_once(':') {
            aspect = format!("{y}:{x}");
        }
    }
    let mut m = json!({
        "shot":shot,"task":task,"version":version,"origin_path":s.original,"sequence_pattern":s.pattern,
        "start_frame":start,"end_frame":start.checked_add(count-1).context("Frame range overflow")?,"frame_count":count,"fps":fps,"timecode":timecode,
        "detected_input_colorspace":detected,"detected_color_source":detected_source,
        "input_colorspace":color,"color_source":color_source,"colorspace":color,"rrcolorspace":color,"width":width,"height":height,"rotation":rotation,"sample_aspect_ratio":aspect,
        "source_codec":v["codec_name"],"source_format":v["pix_fmt"],"color_transfer":v["color_transfer"],"color_matrix":v["color_space"],
        "color_range":v["color_range"],"color_primaries":v["color_primaries"],"video_stream_index":v["index"],
        "has_audio":p["streams"].as_array().is_some_and(|a|a.iter().any(|s|s["codec_type"]=="audio"))
    });
    if canonical.is_none() {
        m["color_warning"]=json!(format!("Input color space '{color}' is unavailable in this OCIO config. Select a configured input space before rendering."));
    }
    if let Some(layer) = p["format"].get("duration") {
        m["duration_seconds"] = layer
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .map_or(Value::Null, |f| json!(f))
    }
    Ok((m, available))
}
