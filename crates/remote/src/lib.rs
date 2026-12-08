//! Website sign-in and room-scoped shot tracker publishing.
mod auth;
mod gateway;

use std::{
    collections::{BTreeSet, HashSet},
    env,
    fs::File,
    io::Read,
    path::Path,
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use reqwest::{
    blocking::{
        multipart::{Form, Part},
        Client, RequestBuilder, Response,
    },
    redirect::Policy,
    Method, Url,
};
use serde::Serialize;
use serde_json::{json, Value};

fn string<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    object[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("A non-empty {key} is required"))
}

fn json_response(response: Response) -> Result<Value> {
    let status = response.status();
    let mut bytes = Vec::new();
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "Server response was too large"
    );
    let parsed = serde_json::from_slice::<Value>(&bytes);
    if !status.is_success() {
        let value = parsed.unwrap_or(Value::Null);
        let message = value
            .pointer("/error/message")
            .or(value.get("error_description"))
            .or(value.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Request failed");
        if status.as_u16() == 405 {
            bail!("The server does not support this operation (HTTP 405). For replacement, update the server to support guarded overwrites.");
        }
        bail!("HTTP {}: {}", status.as_u16(), message);
    }
    parsed.context("Server did not return JSON")
}

fn origin(raw: &str) -> Result<Url> {
    let origin = Url::parse(raw)?;
    let local = matches!(origin.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    ensure!(
        (origin.scheme() == "https" || (origin.scheme() == "http" && local))
            && origin.host_str().is_some()
            && origin.path() == "/"
            && origin.username().is_empty()
            && origin.password().is_none()
            && origin.query().is_none()
            && origin.fragment().is_none(),
        "RR_SERVER_URL must be an HTTPS origin or an HTTP loopback origin"
    );
    Ok(origin)
}

struct Api {
    origin: Url,
    http: Client,
    token: String,
}

struct Target<'a> {
    room: &'a str,
    shot: &'a str,
    task: &'a str,
    version: u64,
    sequence: Option<&'a str>,
}

impl<'a> Target<'a> {
    fn parse(args: &'a Value) -> Result<Self> {
        let metadata = &args["metadata"];
        let version = metadata["version"]
            .as_u64()
            .context("version must be a nonnegative integer")?;
        ensure!(
            version <= i32::MAX as u64,
            "version exceeds the shot tracker limit"
        );
        Ok(Self {
            room: string(args, "room")?,
            shot: string(metadata, "shot")?,
            task: string(metadata, "task")?,
            version,
            sequence: metadata["sequence_id"].as_str().filter(|x| !x.is_empty()),
        })
    }
}

#[derive(Serialize)]
struct Preflight {
    status: &'static str,
    shot_id: Option<String>,
    task_id: Option<String>,
    expected_version_id: Option<String>,
    available_tasks: Vec<String>,
}

impl Api {
    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder> {
        Ok(self
            .http
            .request(method, self.origin.join(path)?)
            .bearer_auth(&self.token))
    }

    fn tracker(&self, method: Method, endpoint: &str, room: &str) -> Result<RequestBuilder> {
        Ok(self
            .request(method, &format!("/api/v1/shot-tracker/{endpoint}"))?
            .query(&[("roomId", room)]))
    }

    fn rooms(&self) -> Result<Value> {
        let mut rooms = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut query = self
                .request(Method::GET, "/api/v1/remote-rooms")?
                .query(&[("workspace", "all"), ("limit", "200")]);
            if let Some(cursor) = &cursor {
                query = query.query(&[("cursor", cursor)]);
            }
            let page = json_response(query.send()?)?;
            for room in page["data"].as_array().context("Invalid room list")? {
                if room.pointer("/surfaces/shotTracker/enabled") == Some(&Value::Bool(false))
                    || room.pointer("/surfaces/mediaBrowser/enabled") == Some(&Value::Bool(false))
                    || room.pointer("/backingResources/shotTrackerConfigId") == Some(&Value::Null)
                    || room.pointer("/backingResources/reviewRoomId") == Some(&Value::Null)
                {
                    continue;
                }
                rooms.push(json!({"id":string(room,"id")?,"name":string(room,"name")?}));
            }
            if page["hasMore"] != true {
                break;
            }
            let next = string(&page, "cursor")?.to_owned();
            ensure!(
                seen.insert(next.clone()),
                "Server returned a repeated room cursor"
            );
            cursor = Some(next);
        }
        Ok(json!({"rooms":rooms}))
    }

    fn available_tasks(&self, t: &Target) -> Result<Vec<String>> {
        let cfg = json_response(self.tracker(Method::GET, "config", t.room)?.send()?)?;
        let mut names = BTreeSet::from([t.task.to_owned()]);
        if let Some(tasks) = cfg
            .pointer("/data/ayonSettings/taskNames")
            .and_then(Value::as_array)
        {
            for task in tasks {
                if let Some(name) = task["name"].as_str() {
                    names.insert(name.to_owned());
                }
            }
        }
        if names.len() == 1 {
            let sample = json_response(
                self.tracker(Method::GET, "tasks", t.room)?
                    .query(&[("limit", "100")])
                    .send()?,
            )?;
            for task in sample["data"].as_array().context("Invalid task list")? {
                if let Some(name) = task["name"].as_str() {
                    names.insert(name.to_owned());
                }
            }
        }
        Ok(names.into_iter().collect())
    }

    fn preflight(&self, t: &Target) -> Result<Preflight> {
        let mut req = self.tracker(Method::GET, "shots", t.room)?.query(&[
            ("type", "shot"),
            ("name", t.shot),
            ("limit", "2"),
        ]);
        if let Some(seq) = t.sequence {
            req = req.query(&[("sequenceId", seq)]);
        }
        let page = json_response(req.send()?)?;
        let rows = page["data"].as_array().context("Invalid shot list")?;
        ensure!(rows.len()<=1 && page["hasMore"]!=true,
            "This shot name exists in multiple sequences. Set metadata.sequence_id to a sequence ID or root.");
        let mut result = Preflight {
            status: "missing_shot",
            shot_id: None,
            task_id: None,
            expected_version_id: None,
            available_tasks: Vec::new(),
        };
        let Some(shot) = rows.first() else {
            result.available_tasks = self.available_tasks(t)?;
            return Ok(result);
        };
        ensure!(
            string(shot, "name")? == t.shot,
            "Server returned a different shot name"
        );
        result.shot_id = Some(string(shot, "id")?.to_owned());
        let Some(task) = shot["tasks"]
            .as_array()
            .context("Shot response has no tasks")?
            .iter()
            .find(|row| row["name"] == t.task)
        else {
            result.status = "missing_task";
            result.available_tasks = self.available_tasks(t)?;
            return Ok(result);
        };
        let task_id = string(task, "id")?;
        result.task_id = Some(task_id.to_owned());
        let existing = shot["dailies"]
            .as_array()
            .context("Shot response has no daily list")?
            .iter()
            .find(|d| {
                d["taskId"] == task_id
                    && d["version"] == t.version
                    && d["variant"].as_str().unwrap_or("").is_empty()
            });
        result.status = "ready";
        if let Some(daily) = existing {
            result.status = "version_exists";
            result.expected_version_id = Some(string(daily, "reviewMediaId")?.to_owned());
        }
        Ok(result)
    }

    fn task_selection(&self, args: &Value, t: &Target) -> Result<Vec<String>> {
        let tasks = args["tasks"]
            .as_array()
            .context("Confirm the tasks to add")?;
        let mut selected = Vec::new();
        for row in tasks {
            selected.push(
                row.as_str()
                    .filter(|s| !s.trim().is_empty())
                    .context("Each task must have a name")?
                    .to_owned(),
            );
        }
        ensure!(
            selected.iter().any(|name| name == t.task),
            "Include the publish task in the selected tasks"
        );
        Ok(selected)
    }

    fn upload(&self, args: &Value, t: &Target) -> Result<Value> {
        let path = Path::new(string(args, "output")?);
        let file = File::open(path).context("Cannot open the rendered daily")?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() > 0 && meta.len() <= 16 * 1024 * 1024 * 1024,
            "Daily must be a nonempty file of at most 16 GiB"
        );
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid daily filename")?
            .to_owned();
        let mut metadata = args["metadata"].clone();
        string(&metadata, "origin_path")?;
        // The room needs the selected pass. The inventory is for local QC.
        if let Some(fields) = metadata.as_object_mut() {
            fields.remove("exr_passes");
        }
        // The shot tracker promotes this key to the room's Colorspace field.
        // Older saved previews already contain the input used for their encode.
        metadata["colorspace"] = json!(string(&metadata, "input_colorspace")?);
        for (frame, promoted) in [("start_frame", "startFrame"), ("end_frame", "endFrame")] {
            if let Some(value) = metadata[frame].as_i64() {
                metadata[promoted] = json!(value);
            }
        }
        let overwrite = args["overwrite"] == true;
        let expected = args["expected_version_id"].as_str();
        let mut p = self.preflight(t)?;
        if overwrite || expected.is_some() {
            ensure!(
                overwrite
                    && expected.is_some()
                    && p.status == "version_exists"
                    && expected == p.expected_version_id.as_deref(),
                "The version changed or replacement was not confirmed. Inspect this version again"
            );
        }
        match p.status {
            "missing_shot" => {
                ensure!(
                    args["create_shot"] == true,
                    "Confirm creation of the missing shot and select its tasks"
                );
                let tasks = self
                    .task_selection(args, t)?
                    .iter()
                    .map(|name| json!({"name":name}))
                    .collect::<Vec<_>>();
                let mut body = json!({"name":t.shot,"type":"shot","tasks":tasks});
                if let Some(seq) = t.sequence.filter(|s| *s != "root") {
                    body["sequenceId"] = json!(seq);
                }
                let created = json_response(
                    self.tracker(Method::POST, "shots", t.room)?
                        .json(&body)
                        .send()?,
                )?;
                p.shot_id = Some(string(&created["data"], "id")?.to_owned());
            }
            "missing_task" => {
                let selections = self.task_selection(args, t)?;
                ensure!(
                    selections.len() == 1,
                    "Confirm only the missing publish task on an existing shot"
                );
                json_response(
                    self.tracker(Method::POST, "tasks", t.room)?
                        .json(&json!({"shotId":p.shot_id,"name":t.task}))
                        .send()?,
                )?;
            }
            "version_exists" => ensure!(overwrite, "Confirm replacement of the existing version"),
            _ => {}
        }
        let mimetype = if path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case("mov"))
        {
            "video/quicktime"
        } else {
            "video/mp4"
        };
        let part = Part::reader_with_length(file, meta.len())
            .file_name(filename)
            .mime_str(mimetype)?;
        let mut form = Form::new()
            .text("shotId", p.shot_id.context("Missing shot identity")?)
            .text("shotName", t.shot.to_owned())
            .text("type", "shot")
            .text("taskName", t.task.to_owned())
            .text("version", t.version.to_string())
            .text("mediaMetadata", serde_json::to_string(&metadata)?);
        if let Some(seq) = t.sequence {
            form = form.text("sequenceId", seq.to_owned());
        }
        let mut req = self.tracker(
            if overwrite {
                Method::PATCH
            } else {
                Method::POST
            },
            "upload",
            t.room,
        )?;
        if let Some(revision) = expected {
            ensure!(
                revision.len() <= 128
                    && !revision.is_empty()
                    && revision
                        .bytes()
                        .all(|v| v.is_ascii_alphanumeric() || v == b'_' || v == b'-'),
                "Invalid version revision"
            );
            req = req.header("If-Match", format!("\"{revision}\""));
        }
        let reply = json_response(
            req.timeout(Duration::from_secs(3600))
                .multipart(form.part("file", part))
                .send()
                .context("Upload did not return a response. Check the version before retrying")?,
        )?;
        let result = reply
            .get("data")
            .context("Server did not return a publication receipt")?;
        string(&result["daily"], "id")?;
        string(&result["media"], "id")?;
        Ok(result.clone())
    }
}

// MCP and the local API keep this pool alive across calls, including OS trust
// discovery, DNS resolution and TLS sessions.
fn http_client(headers: reqwest::header::HeaderMap) -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(45))
        .redirect(Policy::none())
        .default_headers(headers)
        .user_agent(concat!("remoteroom-publish/", env!("CARGO_PKG_VERSION")))
        .build()
}
static HTTP: std::sync::LazyLock<reqwest::Result<Client>> =
    std::sync::LazyLock::new(|| http_client(reqwest::header::HeaderMap::new()));

fn client_for(origin: &Url, login: bool) -> Result<Client> {
    if let Some(token) = gateway::token(origin, login)? {
        let mut header =
            reqwest::header::HeaderValue::from_str(&format!("CF_Authorization={token}"))?;
        header.set_sensitive(true);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::COOKIE, header);
        return Ok(http_client(headers)?);
    }
    Ok(HTTP
        .as_ref()
        .map_err(|error| anyhow::anyhow!("Cannot initialize HTTPS: {error}"))?
        .clone())
}

/// All remote operations share one request vocabulary across the CLI, UI, HTTP and MCP.
/// Select the deployment with RR_SERVER_URL at process startup.
pub fn run(op: &str, args: &Value) -> Result<Value> {
    let origin = origin(&env::var("RR_SERVER_URL").unwrap_or_else(|_| gateway::CANARY.to_owned()))?;
    let http = client_for(&origin, op == "login")?;
    match op {
        "login" => auth::login(&http, &origin),
        "logout" => auth::logout(&http, &origin),
        "rooms" | "preflight" | "upload" => {
            let token = auth::access(&http, &origin)?;
            let api = Api {
                origin,
                http,
                token,
            };
            match op {
                "rooms" => api.rooms(),
                "preflight" => Ok(serde_json::to_value(api.preflight(&Target::parse(args)?)?)?),
                _ => api.upload(args, &Target::parse(args)?),
            }
        }
        _ => bail!("Unknown remote operation {op}"),
    }
}

#[cfg(test)]
mod tests;
