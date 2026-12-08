//! Shared inspection and rendering for the desktop app and automation.
mod exr_pass;
mod hdr;
mod input;
mod input_color;
mod probe;
mod render;
mod timecode;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub use probe::{inspect, inspect_with_input_override};
pub use render::render;
pub const DEFAULT_OCIO: &str = "ocio://studio-config-v4.0.0_aces-v2.0_ocio-v2.5";
pub const DEFAULT_PATTERN: &str =
    r"(?i)^(?P<shot>.+?)[._-](?P<task>[^._-]+)[._-]v(?P<version>[0-9]+)(?:$|[._-])";

fn setting<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}
fn config(v: &Value) -> &str {
    setting(v, "ocio").unwrap_or(DEFAULT_OCIO)
}
fn tool(name: &str) -> PathBuf {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    if let Some(dir) = std::env::var_os("RR_RUNTIME_DIR") {
        return PathBuf::from(dir).join("bin").join(exe);
    }
    if let Ok(path) = std::env::current_exe() {
        if let Some(dir) = path.parent() {
            let runtime = dir.join("runtime/bin");
            if runtime.is_dir() {
                return runtime.join(exe);
            }
        }
    }
    PathBuf::from(exe)
}
fn command_json(cmd: &mut Command, what: &str) -> Result<Value> {
    let out = cmd
        .output()
        .with_context(|| format!("Could not start {what}"))?;
    ensure!(
        out.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    serde_json::from_slice(&out.stdout).with_context(|| format!("Invalid JSON from {what}"))
}
fn catalog(settings: &Value, path: Option<&Path>) -> Result<Value> {
    let mut cmd = Command::new(tool("rr-ocio"));
    cmd.args(["catalog", config(settings)]);
    if let Some(path) = path {
        cmd.arg(path);
    }
    let mut data = command_json(&mut cmd, "OpenColorIO")?;
    if config(settings) == DEFAULT_OCIO {
        let display = match setting(settings, "transfer").unwrap_or("sdr") {
            "pq" => "Rec.2100-PQ - Display",
            "hlg" => "Rec.2100-HLG - Display",
            "sdr" => "Rec.1886 Rec.709 - Display",
            value => anyhow::bail!("Unknown transfer {value}"),
        };
        data["default_display"] = json!(display);
        data["default_view"] = json!(if display.contains("2100") {
            "ACES 2.0 - HDR 1000 nits (P3 D65)"
        } else {
            "ACES 2.0 - SDR 100 nits (Rec.709)"
        });
    }
    Ok(data)
}
pub fn colors(settings: &Value) -> Result<Value> {
    catalog(settings, None)
}
