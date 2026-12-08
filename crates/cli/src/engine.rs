use crate::{preview, settings};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("Missing {key}"))
}

pub fn effective(args: &Value) -> Result<Value> {
    let mut resolved = settings::stored(None)?;
    if let Some(preset) = args["pipe"].as_str() {
        let mut imported = settings::load_pipe(Path::new(preset))?;
        imported.as_object_mut().unwrap().remove("last_room");
        resolved = settings::merge(&resolved, &imported)?;
        resolved["hdr"] = imported["hdr"].clone();
    }
    if let Some(extra) = args.get("settings") {
        resolved = settings::merge(&resolved, extra)?;
        if let Some(hdr) = extra.get("hdr") {
            resolved["hdr"] = hdr.clone();
        }
    }
    if let Some(pass) = args.pointer("/metadata/exr_pass").and_then(Value::as_str) {
        resolved["exr_pass"] = json!(pass);
    }
    settings::validate(&resolved)?;
    Ok(resolved)
}

pub fn inspect(args: &Value, settings: &Value) -> Result<Value> {
    let path = Path::new(string(args, "input")?);
    let overrides = &args["metadata"];
    let selected_color = overrides["input_colorspace"].as_str();
    let mut metadata = rr_media::inspect_with_input_override(path, settings, selected_color)?;
    if let Some(fields) = overrides.as_object() {
        for (key, value) in fields {
            // Derive the selected EXR pass, effective color and all provenance
            // from the media. Only the artist's editable fields carry forward.
            if key.starts_with("exr_")
                || matches!(
                    key.as_str(),
                    "origin_path"
                        | "detected_input_colorspace"
                        | "detected_color_source"
                        | "color_source"
                        | "color_warning"
                        | "colorspace"
                        | "rrcolorspace"
                        | "input_colorspace"
                )
            {
                continue;
            }
            metadata[key] = value.clone();
        }
    } else {
        ensure!(overrides.is_null(), "Expected a metadata object");
    }
    Ok(metadata)
}

fn check_preflight(args: &Value) -> Result<Value> {
    let check = rr_remote::run("preflight", args)?;
    let task = args["metadata"]["task"].as_str().unwrap_or("");
    let has_task = args["tasks"]
        .as_array()
        .is_some_and(|v| v.iter().any(|t| t.as_str() == Some(task)));
    match check["status"].as_str() {
        Some("ready") => (),
        Some("missing_shot") if args["create_shot"] == true && has_task => (),
        Some("missing_task") if has_task => (),
        Some("version_exists")
            if args["overwrite"] == true
                && check["expected_version_id"].is_string()
                && args["expected_version_id"] == check["expected_version_id"] => {}
        _ => bail!(
            "Publish requires a decision. {}",
            serde_json::to_string(&check)?
        ),
    }
    Ok(check)
}

fn with_room(args: &Value) -> Result<Value> {
    let mut args = args.clone();
    if args["room"].as_str().unwrap_or("").is_empty() {
        args["room"] = settings::stored(None)?["last_room"].clone();
    }
    string(&args, "room").context("Select a room first")?;
    Ok(args)
}

pub fn run(op: &str, args: &Value) -> Result<Value> {
    ensure!(args.is_object(), "Arguments must be an object");
    match op {
        "settings" => settings::stored(None),
        "configure" => settings::stored(Some(args)),
        "load_pipe" => settings::load_pipe(Path::new(string(args, "path")?)),
        "save_pipe" => settings::save_pipe(Path::new(string(args, "path")?), &effective(args)?),
        "colors" => rr_media::colors(&effective(args)?),
        "inspect" => inspect(args, &effective(args)?),
        "render" => {
            let settings = effective(args)?;
            let meta = inspect(args, &settings)?;
            let output = Path::new(string(args, "output")?);
            ensure!(!output.exists(), "Output already exists");
            rr_media::render(Path::new(string(args, "input")?), output, &settings, &meta)
        }
        "prepare" => preview::prepare(args),
        "get_preview" => {
            preview::with_prepared(string(args, "preview_id")?, false, |v| Ok(v.clone()))
        }
        "control_preview" => preview::control_review(args),
        "open_preview" => preview::open_review(string(args, "preview_id")?),
        "preview_proxy" => preview::proxy(string(args, "preview_id")?),
        "discard_preview" => preview::discard(string(args, "preview_id")?),
        "login" | "logout" | "rooms" => rr_remote::run(op, args),
        "preflight" => {
            let mut request = with_room(args)?;
            if let Some(id) = args["preview_id"].as_str() {
                return preview::with_prepared(id, false, |prepared| {
                    request["metadata"] = prepared["metadata"].clone();
                    rr_remote::run(op, &request)
                });
            }
            if args["input"].is_string() {
                request["metadata"] = inspect(args, &effective(args)?)?;
            }
            rr_remote::run(op, &request)
        }
        "publish_prepared" => {
            preview::with_upload_file(string(args, "preview_id")?, |prepared, staged| {
                let mut request = with_room(args)?;
                request["metadata"] = prepared["metadata"].clone();
                request["output"] = json!(staged);
                let receipt = rr_remote::run("upload", &request)?;
                let _ = settings::stored(Some(&json!({"last_room":request["room"]})));
                Ok(
                    json!({"receipt":receipt,"sha256":prepared["sha256"],"preview_id":prepared["preview_id"]}),
                )
            })
        }
        "publish" => {
            let settings = effective(args)?;
            let mut request = with_room(args)?;
            request["metadata"] = inspect(args, &settings)?;
            check_preflight(&request)?;
            let prepared = preview::prepare(&request)?;
            request["preview_id"] = prepared["preview_id"].clone();
            match run("publish_prepared", &request) {
                Ok(result) => {
                    let _ = preview::discard(string(&prepared, "preview_id")?);
                    Ok(result)
                }
                Err(e) => bail!(
                    "{e:#}. Retry publish_prepared with preview_id {}",
                    prepared["preview_id"]
                ),
            }
        }
        _ => bail!("Unknown operation {op}"),
    }
}
