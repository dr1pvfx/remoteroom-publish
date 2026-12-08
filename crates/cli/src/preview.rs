use crate::engine;
use anyhow::{Context, Result, bail, ensure};
use directories::ProjectDirs;
use fs2::FileExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

fn root() -> Result<PathBuf> {
    let dir = if let Some(p) = std::env::var_os("RR_PREVIEW_DIR") {
        p.into()
    } else {
        ProjectDirs::from("io", "remoteroom", "publish")
            .context("No user cache directory")?
            .cache_dir()
            .join("previews")
    };
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(fs::canonicalize(dir)?)
}

fn dir_for(id: &str) -> Result<PathBuf> {
    let parsed = Uuid::parse_str(id).context("Invalid preview ID")?;
    ensure!(id == parsed.to_string(), "Invalid preview ID");
    Ok(root()?.join(id))
}

fn hash(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub fn prepare(args: &Value) -> Result<Value> {
    let settings = engine::effective(args)?;
    let meta = engine::inspect(args, &settings)?;
    let id = Uuid::new_v4().to_string();
    let dir = dir_for(&id)?;
    let staging = tempfile::Builder::new()
        .prefix(".render-")
        .tempdir_in(dir.parent().unwrap())?;
    let extension = if settings["codec"]
        .as_str()
        .unwrap_or("")
        .starts_with("prores")
    {
        "mov"
    } else {
        "mp4"
    };
    let component = |key: &str| {
        let text = meta[key].as_str().unwrap_or("").trim();
        text.chars()
            .take(80)
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    let name = match (
        component("shot"),
        component("task"),
        meta["version"].as_u64(),
    ) {
        (shot, task, Some(v)) if !shot.is_empty() && !task.is_empty() => {
            format!("{shot}_{task}_v{v:03}.{extension}")
        }
        _ => format!("daily.{extension}"),
    };
    let rendered = staging.path().join(&name);
    let mut info = rr_media::render(
        Path::new(engine::string(args, "input")?),
        &rendered,
        &settings,
        &meta,
    )?;
    if let Some(fields) = info.as_object_mut() {
        fields.remove("output");
    }
    let record = json!({"preview_id":id,"output":dir.join(name),"sha256":hash(&rendered)?,
        "bytes":fs::metadata(&rendered)?.len(),"metadata":info,"settings":settings});
    fs::write(
        staging.path().join("record.json"),
        serde_json::to_vec_pretty(&record)?,
    )?;
    File::create(staging.path().join("lease"))?;
    fs::rename(staging.path(), &dir)?;
    Ok(record)
}

pub fn with_prepared<T>(id: &str, action: impl FnOnce(&Value) -> Result<T>) -> Result<T> {
    let dir = dir_for(id)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("lease"))
        .context("Preview is unavailable")?;
    FileExt::lock_exclusive(&lock)?;
    let record: Value = serde_json::from_slice(&fs::read(dir.join("record.json"))?)?;
    let path = Path::new(engine::string(&record, "output")?);
    ensure!(
        path.parent() == Some(dir.as_path()) && !fs::symlink_metadata(path)?.is_symlink(),
        "Invalid preview record"
    );
    ensure!(
        record["sha256"] == hash(path)?,
        "The daily changed after rendering. Process it again before publishing."
    );
    action(&record)
}

pub fn discard(id: &str) -> Result<Value> {
    let dir = dir_for(id)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("lease"))?;
    FileExt::try_lock_exclusive(&file).context("Preview is in use")?;
    // Rename first so new requests cannot open this preview during cleanup.
    let trash = dir.with_file_name(format!(".discard-{}", Uuid::new_v4()));
    fs::rename(&dir, &trash)?;
    drop(file);
    fs::remove_dir_all(trash)?;
    Ok(json!({"discarded":id}))
}

fn ffmpeg() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let runtime = std::env::var_os("RR_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| exe.parent().unwrap().join("runtime"));
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let candidate = runtime.join("bin").join(name);
    Ok(if candidate.is_file() {
        candidate
    } else {
        PathBuf::from(name)
    })
}

pub fn proxy(id: &str) -> Result<Value> {
    with_prepared(id, |prepared| {
        let source = Path::new(engine::string(prepared, "output")?);
        let proxy = source.with_file_name("compatibility.mp4");
        if !proxy.exists() {
            let tmp = tempfile::Builder::new()
                .suffix(".mp4")
                .tempfile_in(proxy.parent().unwrap())?
                .into_temp_path();
            let hdr = prepared["settings"]["transfer"] != "sdr";
            let resize = "scale=w='min(1280,iw)':h=-2:force_divisible_by=2";
            let vf = if hdr {
                format!(
                    "zscale=t=linear:npl=100,format=gbrpf32le,tonemap=mobius,zscale=p=bt709:t=bt709:m=bt709:r=limited,{resize},format=yuv420p"
                )
            } else {
                format!("{resize},format=yuv420p")
            };
            let result = Command::new(ffmpeg()?)
                .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
                .arg(source)
                .args([
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a:0?",
                    "-vf",
                    &vf,
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-crf",
                    "18",
                    "-c:a",
                    "aac",
                    "-color_primaries",
                    "bt709",
                    "-colorspace",
                    "bt709",
                    "-color_trc",
                    "bt709",
                    "-movflags",
                    "+faststart",
                ])
                .arg(&tmp)
                .output()?;
            if !result.status.success() {
                bail!(
                    "Preview conversion failed: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            tmp.persist(&proxy)?;
        }
        Ok(json!({"output":proxy,"kind":"compatibility","source_sha256":prepared["sha256"]}))
    })
}
