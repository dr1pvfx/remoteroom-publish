use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use fs2::FileExt;
use keyring::Entry;
use rand::{rngs::OsRng, RngCore};
use reqwest::{blocking::Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SCOPE: &str = "remoteroom:read remoteroom:write offline_access";
const CALLBACK: &str = "/oauth/callback";

#[derive(Serialize, Deserialize)]
struct Session {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
}

fn private_dir() -> Result<PathBuf> {
    let path = env::var_os("RR_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|p| p.join("remoteroom-publish")))
        .context("Cannot locate the user configuration directory")?;
    fs::create_dir_all(&path)?;
    Ok(path.canonicalize()?)
}

fn credentials(origin: &Url) -> Result<Entry> {
    let namespace = format!(
        "{}\n{}",
        origin.origin().ascii_serialization(),
        private_dir()?.display()
    );
    let account = URL_SAFE_NO_PAD.encode(Sha256::digest(namespace));
    Ok(Entry::new("io.remoteroom.publish.oauth", &account)?)
}

fn lock() -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(private_dir()?.join("oauth.lock"))?;
    file.lock_exclusive()?;
    Ok(file)
}

fn nonce() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn access_response(
    value: Value,
    client_id: String,
    previous_refresh: Option<String>,
) -> Result<Session> {
    let access_token = super::string(&value, "access_token")?.to_owned();
    ensure!(
        value["token_type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer")),
        "Invalid OAuth token type"
    );
    let refresh_token = value["refresh_token"]
        .as_str()
        .map(str::to_owned)
        .or(previous_refresh)
        .filter(|s| !s.is_empty())
        .context("Offline authorization was not granted")?;
    let lifetime = value["expires_in"]
        .as_u64()
        .context("Missing OAuth token lifetime")?;
    Ok(Session {
        client_id,
        access_token,
        refresh_token,
        expires_at: now()?.saturating_add(lifetime),
    })
}

fn load(store: &Entry) -> Result<Session> {
    let raw = match store.get_password() {
        Ok(value) => value,
        Err(keyring::Error::NoEntry) => bail!("Sign in to remoteroom before selecting a room"),
        Err(e) => return Err(e).context("Cannot read the OS credential store"),
    };
    serde_json::from_str(&raw).context("Invalid stored session. Sign in again")
}

pub fn access(client: &Client, origin: &Url) -> Result<String> {
    if let Ok(value) = env::var("RR_ACCESS_TOKEN") {
        ensure!(!value.trim().is_empty(), "Empty RR_ACCESS_TOKEN");
        return Ok(value);
    }
    let _guard = lock()?;
    let store = credentials(origin)?;
    let session = load(&store)?;
    if session.expires_at > now()?.saturating_add(60) {
        return Ok(session.access_token);
    }
    let resource = origin.join("/api/v1")?;
    let value = super::json_response(
        client
            .post(origin.join("/api/oauth/token")?)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", session.client_id.as_str()),
                ("refresh_token", session.refresh_token.as_str()),
                ("resource", resource.as_str()),
            ])
            .send()?,
    )?;
    let fresh = access_response(value, session.client_id, Some(session.refresh_token))?;
    store.set_password(&serde_json::to_string(&fresh)?)?;
    Ok(fresh.access_token)
}

fn callback_code(request_line: &str, redirect: &Url, state: &str) -> Result<Option<String>> {
    let mut parts = request_line.split_whitespace();
    if parts.next() != Some("GET") {
        return Ok(None);
    }
    let Some(target) = parts.next() else {
        return Ok(None);
    };
    if !target.starts_with("/oauth/callback?") {
        return Ok(None);
    }
    let url = redirect.join(target)?;
    if url.path() != CALLBACK || url.origin() != redirect.origin() {
        return Ok(None);
    }
    let params = url.query_pairs().collect::<Vec<_>>();
    let values = |k: &str| {
        params
            .iter()
            .filter(|(key, _)| key == k)
            .map(|(_, v)| v.as_ref())
            .collect::<Vec<_>>()
    };
    if values("state") != [state] {
        return Ok(None);
    }
    if !values("error").is_empty() {
        bail!("The website declined authorization");
    }
    let codes = values("code");
    ensure!(
        codes.len() == 1 && !codes[0].is_empty(),
        "The website did not return an authorization code"
    );
    Ok(Some(codes[0].to_owned()))
}

pub fn login(client: &Client, origin: &Url) -> Result<Value> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let redirect = Url::parse(&format!("http://{}{CALLBACK}", listener.local_addr()?))?;
    let registration = super::json_response(
        client
            .post(origin.join("/api/oauth/register")?)
            .json(&json!({
                "client_name":"remoteroom publish", "redirect_uris":[redirect.as_str()],
                "grant_types":["authorization_code","refresh_token"], "response_types":["code"],
                "token_endpoint_auth_method":"none", "scope":SCOPE
            }))
            .send()?,
    )?;
    let client_id = super::string(&registration, "client_id")?;
    let state = nonce();
    let verifier = nonce();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let resource = origin.join("/api/v1")?;
    let mut consent = origin.join("/api/oauth/authorize")?;
    consent.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect.as_str()),
        ("scope", SCOPE),
        ("state", &state),
        ("resource", resource.as_str()),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    if env::var_os("RR_NO_BROWSER").is_some() {
        eprintln!("Open this URL to sign in:\n{consent}");
    } else {
        open::that(consent.as_str())
            .context("Cannot open the web browser. Set RR_NO_BROWSER=1 to print the sign-in URL")?;
    }
    let deadline = Instant::now() + Duration::from_secs(300);
    let code = loop {
        ensure!(
            Instant::now() < deadline,
            "Sign-in expired. Start login again"
        );
        let (mut stream, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut line = String::new();
        if BufReader::new((&stream).take(8192))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let result = callback_code(&line, &redirect, &state);
        let (status, msg) = match &result {
            Ok(Some(_)) => (
                "200 OK",
                "Authorization received. Return to remoteroom publish.",
            ),
            Ok(None) => ("400 Bad Request", "Invalid callback."),
            Err(_) => (
                "400 Bad Request",
                "Authorization declined. Return to remoteroom publish.",
            ),
        };
        let _ = write!(stream, "HTTP/1.1 {status}\r\nCache-Control: no-store\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}",msg.len());
        if let Some(code) = result? {
            break code;
        }
    };
    let value = super::json_response(
        client
            .post(origin.join("/api/oauth/token")?)
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", client_id),
                ("code", &code),
                ("redirect_uri", redirect.as_str()),
                ("resource", resource.as_str()),
                ("code_verifier", &verifier),
            ])
            .send()?,
    )?;
    let session = access_response(value, client_id.to_owned(), None)?;
    let _guard = lock()?;
    credentials(origin)?
        .set_password(&serde_json::to_string(&session)?)
        .context("Cannot save the sign-in in the OS credential store")?;
    Ok(json!({"signed_in":true}))
}

pub fn logout(client: &Client, origin: &Url) -> Result<Value> {
    let _guard = lock()?;
    let store = credentials(origin)?;
    let raw = match store.get_password() {
        Err(keyring::Error::NoEntry) => return Ok(json!({"signed_in":false})),
        other => other?,
    };
    let session: Session = serde_json::from_str(&raw)?;
    let response = client
        .post(origin.join("/api/oauth/revoke")?)
        .form(&[
            ("client_id", session.client_id.as_str()),
            ("token", session.refresh_token.as_str()),
            ("token_type_hint", "refresh_token"),
        ])
        .send()?;
    if !response.status().is_success() {
        return Err(anyhow!(
            "Sign-out failed (HTTP {}). Retry to revoke this login.",
            response.status()
        ));
    }
    store.delete_credential()?;
    Ok(json!({"signed_in":false}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_callback_state_path_method_and_uniqueness() {
        let redirect = Url::parse("http://127.0.0.1:1234/oauth/callback").unwrap();
        for line in [
            "GET /oauth/callback?code=x&state=y HTTP/1.1",
            "GET /other?state=s&code=x HTTP/1.1",
            "POST /oauth/callback?state=s&code=x HTTP/1.1",
            "GET /oauth/callback?code=x&state=s&state=x HTTP/1.1",
        ] {
            assert!(callback_code(line, &redirect, "s").unwrap().is_none());
        }
        assert_eq!(
            callback_code(
                "GET /oauth/callback?state=s&code=ok HTTP/1.1",
                &redirect,
                "s"
            )
            .unwrap()
            .as_deref(),
            Some("ok")
        );
        assert!(callback_code(
            "GET /oauth/callback?state=s&error=access_denied HTTP/1.1",
            &redirect,
            "s"
        )
        .is_err());
    }
}
