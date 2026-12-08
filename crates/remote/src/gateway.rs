//! Browser sign-in to the protected canary environment.
use anyhow::{ensure, Context, Result};
use reqwest::Url;
use std::{
    env,
    fs::File,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
};

pub const CANARY: &str = "https://dev.remoteroom.io";

/// Cloudflare owns the edge credential cache. The application stores only its OAuth session.
pub fn token(origin: &Url, login: bool) -> Result<Option<String>> {
    if let Some(path) = env::var_os("RR_DEV_ACCESS_TOKEN_FILE") {
        ensure!(
            origin.as_str() == "https://dev.remoteroom.io/",
            "The dev Access grant requires the dev server"
        );
        let mut data = String::new();
        File::open(path)?.take(32769).read_to_string(&mut data)?;
        return checked(&data).map(Some);
    }
    if origin.as_str() != "https://dev.remoteroom.io/" {
        return Ok(None);
    }
    if !login && env::var_os("RR_ACCESS_TOKEN").is_none() && !super::auth::has_session(origin)? {
        return Ok(None);
    }
    let exe = std::env::current_exe()?;
    let name = format!("cloudflared{}", std::env::consts::EXE_SUFFIX);
    let packaged = exe.with_file_name("runtime").join("bin").join(&name);
    let executable = if packaged.is_file() {
        packaged
    } else {
        PathBuf::from(name)
    };
    let verb = if login { "login" } else { "token" };
    let output = Command::new(executable)
        .args(["access", verb, "--app", CANARY])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("Could not start the embedded dev sign-in helper")?;
    ensure!(
        output.status.success(),
        "Dev gateway access expired or was declined. Sign in through the website again."
    );
    checked(std::str::from_utf8(&output.stdout)?).map(Some)
}

fn checked(value: &str) -> Result<String> {
    let s = value.trim();
    ensure!(
        !s.is_empty()
            && s.len() <= 32768
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
        "No valid dev gateway grant is available. Sign in through the website."
    );
    Ok(s.to_owned())
}
