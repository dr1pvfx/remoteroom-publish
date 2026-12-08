use anyhow::{bail, ensure, Context, Result};
use regex::Regex;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub struct Source {
    pub first: PathBuf,
    pub original: PathBuf,
    pub pattern: Option<String>,
    pub first_frame: i64,
    pub last_frame: i64,
    pub exr: bool,
    pub stem: String,
}

fn name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .context("Input filename must be valid Unicode")
}

fn sample(input: &Path) -> Result<PathBuf> {
    if input.is_file() {
        return Ok(input.to_owned());
    }
    let dir = input
        .parent()
        .filter(|v| !v.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = name(input)?;
    let token = Regex::new(r"(#+|%0([1-9][0-9]?)d|%d)(\.[eE][xX][rR])$")?;
    let cap = token
        .captures(file)
        .context("Select a movie, an EXR frame, or an EXR sequence pattern")?;
    let marker = cap.get(1).unwrap();
    let width: usize = if marker.as_str().starts_with('#') {
        marker.len()
    } else {
        cap.get(2)
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(1)
    };
    ensure!(width <= 18, "EXR frame padding exceeds 18 digits");
    let matches = Regex::new(&format!(
        "^{}[0-9]{{{},}}{}$",
        regex::escape(&file[..marker.start()]),
        width,
        regex::escape(&cap[3])
    ))?;
    fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && name(p).is_ok_and(|s| matches.is_match(s)))
        .min()
        .context("The EXR pattern matches no files")
}

pub fn resolve(input: &Path) -> Result<Source> {
    let path = sample(input)?.canonicalize().context("Cannot open input")?;
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ensure!(
        matches!(ext.as_str(), "exr" | "mov" | "mp4" | "m4v"),
        "Supported inputs are EXR, MOV and MP4"
    );
    let stem = path
        .file_stem()
        .and_then(|v| v.to_str())
        .context("Invalid source filename")?
        .to_owned();
    let mut source = Source {
        first: path.clone(),
        original: path.clone(),
        pattern: None,
        first_frame: 0,
        last_frame: 0,
        exr: ext == "exr",
        stem,
    };
    if !source.exr {
        return Ok(source);
    }
    // A delimiter distinguishes a frame suffix from a version such as comp_v001.exr.
    let seq = Regex::new(r"(?i)^(.*[._-]|)([0-9]+)(\.exr)$")?;
    let Some(c) = seq.captures(name(&path)?) else {
        return Ok(source);
    };
    let prefix = &c[1];
    let padding = c[2].len();
    ensure!(padding <= 18, "EXR frame padding exceeds 18 digits");
    let suffix = &c[3];
    let dir = path.parent().context("Missing parent directory")?;
    let mut frames = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let filename = entry.file_name();
        let Some(digits) = filename
            .to_str()
            .and_then(|s| s.strip_prefix(prefix))
            .and_then(|s| s.strip_suffix(suffix))
        else {
            continue;
        };
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(n) = digits.parse::<i64>() else {
            continue;
        };
        if format!("{:0padding$}", n) != digits || !entry.path().is_file() {
            continue;
        }
        frames.insert(n);
    }
    let first = *frames.first().context("Empty EXR sequence")?;
    let last = *frames.last().unwrap();
    ensure!(
        last <= i32::MAX as i64,
        "Frame number exceeds FFmpeg's supported range"
    );
    let mut wanted = first;
    for n in frames {
        if n != wanted {
            bail!("Missing EXR frame {wanted}");
        }
        wanted += 1;
    }
    source.first = dir.join(format!("{prefix}{first:0padding$}{suffix}"));
    source.pattern = Some(format!(
        "{}%0{padding}d{suffix}",
        dir.join(prefix).to_string_lossy().replace('%', "%%")
    ));
    // Path::join("") retains a separator on supported platforms.
    source.first_frame = first;
    source.last_frame = last;
    source.stem = prefix.trim_end_matches(['.', '_', '-']).to_owned();
    Ok(source)
}
