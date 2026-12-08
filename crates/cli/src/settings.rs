use anyhow::{Context, Result, bail, ensure};
use directories::ProjectDirs;
use fs2::FileExt;
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const STUDIO: &str = "ocio://studio-config-v4.0.0_aces-v2.0_ocio-v2.5";
pub const PATTERN: &str =
    r"(?i)^(?P<shot>.+?)[_.-](?P<task>[^_.-]+)[_.-]v(?P<version>\d+)(?:[_.-]\d+)?$";

pub fn defaults() -> Value {
    json!({"filename_pattern":PATTERN,"ocio":STUDIO,"codec":"h264","display":"","view":"","alpha_association":"",
        "output_colorspace":"","input_colorspace":"","exr_pass":"","transfer":"sdr","fps":"","hdr":{},"last_room":""})
}

fn config_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("RR_CONFIG_DIR") {
        return Ok(path.into());
    }
    Ok(ProjectDirs::from("io", "remoteroom", "publish")
        .context("No user settings directory")?
        .config_dir()
        .into())
}

pub fn merge(base: &Value, extra: &Value) -> Result<Value> {
    let mut out = base.clone();
    for (key, value) in extra.as_object().context("Expected a JSON object")? {
        if key == "hdr" && value.is_object() && out[key].is_object() {
            out[key] = merge(&out[key], value)?;
        } else {
            out[key] = value.clone();
        }
    }
    Ok(out)
}

pub fn validate(settings: &Value) -> Result<()> {
    for (key, v) in settings.as_object().context("Settings must be an object")? {
        ensure!(defaults().get(key).is_some(), "Unknown setting: {key}");
        if key != "hdr" {
            ensure!(v.is_string(), "{key} must be a string");
        }
    }
    let re = regex::Regex::new(
        settings["filename_pattern"]
            .as_str()
            .context("Missing filename pattern")?,
    )?;
    for name in ["shot", "task", "version"] {
        ensure!(
            re.capture_names().flatten().any(|n| n == name),
            "Filename pattern needs a named {name} group"
        );
    }
    ensure!(
        matches!(
            settings["codec"].as_str(),
            Some(
                "h264"
                    | "h265"
                    | "hevc10"
                    | "prores4444"
                    | "prores422"
                    | "prores422hq"
                    | "prores422lt"
            )
        ),
        "Unsupported codec"
    );
    ensure!(
        matches!(settings["transfer"].as_str(), Some("sdr" | "pq" | "hlg")),
        "Unsupported transfer"
    );
    let hdr = settings["hdr"]
        .as_object()
        .context("hdr must be an object")?;
    for (key, val) in hdr {
        match key.as_str() {
            "primaries" => ensure!(
                matches!(val.as_str(), Some("bt709" | "bt2020" | "smpte432")),
                "Invalid primaries"
            ),
            "matrix" => ensure!(
                matches!(val.as_str(), Some("bt709" | "bt2020nc")),
                "Invalid color matrix"
            ),
            "master_display" => ensure!(val.is_string(), "master_display must be a string"),
            "max_cll" | "max_fall" => ensure!(
                val.as_u64().is_some_and(|n| n <= 65535),
                "{key} must be an integer from 0 to 65535"
            ),
            _ => bail!("Unknown HDR setting: {key}"),
        }
    }
    Ok(())
}

pub fn load_pipe(path: &Path) -> Result<Value> {
    ensure!(
        path.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("pipe")),
        "Select a .pipe file"
    );
    ensure!(
        fs::metadata(path)?.len() <= 1_048_576,
        "Preset is too large"
    );
    let doc: Value = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(
        doc["schema_version"] == 1,
        "Unsupported .pipe schema_version"
    );
    let mut settings = merge(&defaults(), &doc["settings"])?;
    if let Some(ocio) = settings["ocio"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.starts_with("ocio://") && Path::new(s).is_relative())
    {
        settings["ocio"] = json!(
            fs::canonicalize(path)?
                .parent()
                .context("Missing preset directory")?
                .join(ocio)
        );
    }
    validate(&settings)?;
    // Room selection belongs to the workstation. Loading a preset keeps that selection.
    settings["last_room"] = stored(None)?["last_room"].clone();
    Ok(settings)
}

fn atomic_json(path: &Path, value: &Value) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut f, value)?;
    f.write_all(b"\n")?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}

pub fn save_pipe(path: &Path, settings: &Value) -> Result<Value> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pipe")),
        "Presets must end in .pipe"
    );
    validate(settings)?;
    let mut portable = settings.clone();
    portable.as_object_mut().unwrap().remove("last_room");
    atomic_json(path, &json!({"schema_version":1,"settings":portable}))?;
    Ok(json!({"path":path}))
}

pub fn stored(changes: Option<&Value>) -> Result<Value> {
    let dir = config_dir()?;
    fs::create_dir_all(&dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("settings.lock"))?;
    FileExt::lock_exclusive(&lock)?;
    let path = dir.join("settings.json");
    let mut settings = defaults();
    match File::open(&path) {
        Ok(f) => {
            settings = merge(
                &settings,
                &serde_json::from_reader(f).context("Invalid stored settings")?,
            )?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    if let Some(changes) = changes {
        settings = merge(&settings, changes)?;
        // The submitted HDR object is a complete replacement when saving settings.
        if let Some(hdr) = changes.get("hdr") {
            settings["hdr"] = hdr.clone();
        }
        validate(&settings)?;
        atomic_json(&path, &settings)?;
    }
    Ok(settings)
}
