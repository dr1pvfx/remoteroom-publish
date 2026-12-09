#[cfg(windows)]
#[path = "windows_review.rs"]
mod windows_review;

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
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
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
    if let Some(seq) = meta.get("sequence_id") {
        info["sequence_id"] = seq.clone();
    }
    if let Some(fields) = info.as_object_mut() {
        fields.remove("output");
    }
    let record = json!({"preview_id":id,"output":dir.join(name),"sha256":hash(&rendered)?,
        "bytes":fs::metadata(&rendered)?.len(),"input":meta["origin_path"],"metadata":info,"settings":settings});
    fs::write(
        staging.path().join("record.json"),
        serde_json::to_vec_pretty(&record)?,
    )?;
    File::create(staging.path().join("lease"))?;
    fs::rename(staging.path(), &dir)?;
    Ok(record)
}

pub fn with_prepared<T>(
    id: &str,
    checksum: bool,
    action: impl FnOnce(&Value) -> Result<T>,
) -> Result<T> {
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
        record["bytes"].as_u64() == Some(fs::metadata(path)?.len())
            && (!checksum || record["sha256"] == hash(path)?),
        "The daily changed after rendering. Process it again before publishing."
    );
    action(&record)
}

/// Snapshot the file before upload so a viewer or filesystem tool cannot replace
/// a validated path between its digest check and the HTTP client's open call.
pub fn with_upload_file<T>(id: &str, action: impl FnOnce(&Value, &Path) -> Result<T>) -> Result<T> {
    with_prepared(id, false, |record| {
        let source = Path::new(engine::string(record, "output")?);
        let stage = tempfile::Builder::new()
            .prefix(".upload-")
            .tempdir_in(source.parent().context("Missing preview directory")?)?;
        let path = stage
            .path()
            .join(source.file_name().context("Missing daily filename")?);
        fs::copy(source, &path).context("Could not stage the reviewed daily for upload")?;
        ensure!(
            record["sha256"] == hash(&path)?,
            "The daily changed after rendering. Process it again before publishing."
        );
        action(record, &path)
    })
}

pub fn discard(id: &str) -> Result<Value> {
    let dir = dir_for(id)?;
    remove_preview(&dir)?;
    Ok(json!({"discarded":id}))
}

fn remove_preview(dir: &Path) -> Result<()> {
    let record = dir.join("record.json");
    match OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("lease"))
    {
        Ok(lease) => {
            FileExt::try_lock_exclusive(&lease).context("Preview is in use")?;
            // Every reader opens this manifest under the same lease. Retire it
            // before releasing the lock, so queued requests cannot start work.
            ignore_missing(fs::remove_file(record))?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && !record.try_exists()? => (),
        Err(e) => return Err(e.into()),
    }
    // Windows requires child handles to close before deleting the directory.
    // A retry can finish an interrupted cleanup after the manifest is gone.
    ignore_missing(fs::remove_dir_all(dir)).context("Could not finish removing the preview")
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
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
    with_prepared(id, true, |prepared| {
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

fn window_file(preview_id: &str, window_id: &str) -> Result<PathBuf> {
    let parsed = Uuid::parse_str(window_id).context("Invalid review window ID")?;
    ensure!(window_id == parsed.to_string(), "Invalid review window ID");
    Ok(dir_for(preview_id)?.join(format!("window-{window_id}.json")))
}

pub fn open_review(id: &str) -> Result<Value> {
    let window = Uuid::new_v4().to_string();
    let descriptor = window_file(id, &window)?;
    let mut child = with_prepared(id, false, |_| {
        let gui = std::env::current_exe()?.with_file_name(format!(
            "remoteroom-publish-desktop{}",
            std::env::consts::EXE_SUFFIX
        ));
        #[cfg(windows)]
        let result = windows_review::spawn(&gui, id, &window);
        #[cfg(not(windows))]
        let result = Command::new(gui)
            .args(["--preview-id", id, "--window-id", &window])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        result.context("Could not start the desktop review window")
    })?;
    let pid = child.id();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if descriptor.is_file() {
            break;
        }
        if let Some(status) = child.try_wait()? {
            bail!("Desktop closed before opening the preview ({status})");
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Desktop did not finish opening the preview");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Unix parents reap their children. On Windows, dropping the process handle suffices.
    #[cfg(not(windows))]
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(json!({"preview_id":id,"window_id":window,"pid":pid}))
}

pub fn control_review(args: &Value) -> Result<Value> {
    let id = engine::string(args, "preview_id")?;
    let window = engine::string(args, "window_id")?;
    let path = window_file(id, window)?;
    ensure!(
        fs::symlink_metadata(&path)
            .context("Review window is closed")?
            .file_type()
            .is_file(),
        "Invalid review window descriptor"
    );
    let file = File::open(&path)?;
    ensure!(
        file.metadata()?.len() < 8192,
        "Invalid review window descriptor"
    );
    let descriptor: Value = serde_json::from_reader(file)?;
    ensure!(
        descriptor["preview_id"] == id && descriptor["window_id"] == window,
        "Review window changed"
    );
    let url = reqwest::Url::parse(engine::string(&descriptor, "origin")?)?;
    ensure!(
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "Invalid local window address"
    );
    let action = engine::string(args, "action")?;
    ensure!(
        matches!(action, "play" | "pause" | "seek" | "status" | "close"),
        "Unknown playback action"
    );
    if action == "seek" {
        ensure!(
            args["seconds"]
                .as_f64()
                .is_some_and(|s| s.is_finite() && s >= 0.0),
            "Seek requires a nonnegative time in seconds"
        );
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
        .build()?;
    let value: Value = client
        .post(url.join("/control")?)
        .bearer_auth(engine::string(&descriptor, "token")?)
        .json(&if action == "seek" {
            json!({"action":action,"seconds":args["seconds"]})
        } else {
            json!({"action":action})
        })
        .send()?
        .json()?;
    ensure!(
        value["ok"] == true,
        "{}",
        value["error"]
            .as_str()
            .unwrap_or("Window rejected the playback command")
    );
    Ok(value["result"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discard_preserves_active_work_and_can_resume_after_retirement() -> Result<()> {
        let root = tempfile::tempdir()?;
        let preview = root.path().join("prepared");
        fs::create_dir(&preview)?;
        let record = preview.join("record.json");
        fs::write(&record, b"{}")?;
        let lease = File::create(preview.join("lease"))?;
        FileExt::lock_exclusive(&lease)?;
        assert!(remove_preview(&preview).is_err());
        assert!(record.is_file());
        drop(lease);
        remove_preview(&preview)?;
        assert!(!preview.exists());
        remove_preview(&preview)?;
        fs::create_dir(&preview)?;
        fs::write(preview.join("daily.mp4"), b"retired")?;
        remove_preview(&preview)?;
        assert!(!preview.exists());
        Ok(())
    }
}
