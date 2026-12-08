//! Window-scoped playback commands for authenticated local automation.
use crate::Message;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tao::event_loop::EventLoopProxy;
use tiny_http::{Header, Method, Request, Response};
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Play,
    Pause,
    Seek { seconds: f64 },
    Status,
    Close,
}

struct Binding {
    preview_id: String,
    token: String,
    descriptor: PathBuf,
}

#[derive(Clone)]
pub struct Control {
    window_id: Uuid,
    bound: Arc<Mutex<Option<Binding>>>,
    pending: Arc<Mutex<HashMap<u64, mpsc::SyncSender<Value>>>>,
    serial: Arc<AtomicU64>,
    proxy: EventLoopProxy<Message>,
}

impl Control {
    pub fn new(window_id: Uuid, proxy: EventLoopProxy<Message>) -> Self {
        Self {
            window_id,
            proxy,
            bound: Default::default(),
            pending: Default::default(),
            serial: Default::default(),
        }
    }

    pub fn attach(&self, id: &str, path: &Path, origin: &str) -> Result<(), String> {
        let directory = path.parent().ok_or("Invalid preview output")?;
        if directory.file_name().and_then(|v| v.to_str()) != Some(id)
            || Uuid::parse_str(id).is_err()
        {
            return Err("Invalid preview directory".into());
        }
        let mut bound = self
            .bound
            .lock()
            .map_err(|_| "Cannot open the local player controller")?;
        if bound.as_ref().is_some_and(|b| b.preview_id == id) {
            return Ok(());
        }
        let descriptor = directory.join(format!("window-{}.json", self.window_id));
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let record = json!({"origin":origin, "preview_id":id, "window_id":self.window_id.to_string(), "token":token});
        let file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
        serde_json::to_writer(file.as_file(), &record).map_err(|e| e.to_string())?;
        file.persist_noclobber(&descriptor)
            .map_err(|e| format!("Cannot register this playback window: {}", e.error))?;
        if let Some(old) = bound.replace(Binding {
            preview_id: id.into(),
            descriptor,
            token,
        }) {
            let _ = fs::remove_file(old.descriptor);
        }
        Ok(())
    }

    pub fn detach(&self, id: &str) {
        if let Ok(mut bound) = self.bound.lock() {
            if bound.as_ref().is_some_and(|b| b.preview_id == id) {
                if let Some(old) = bound.take() {
                    let _ = fs::remove_file(old.descriptor);
                }
            }
        }
    }

    pub fn respond(&self, args: &Value) {
        let Some(id) = args.get("serial").and_then(Value::as_u64) else {
            return;
        };
        if let Ok(mut pending) = self.pending.lock() {
            if let Some(sender) = pending.remove(&id) {
                let _ = sender.send(args["reply"].clone());
            }
        }
    }

    pub fn serve(&self, mut request: Request) -> io::Result<()> {
        let headers = request.headers();
        let credential = headers
            .iter()
            .find(|h| h.field.equiv("Authorization"))
            .and_then(|h| h.value.as_str().strip_prefix("Bearer "));
        let origin_present = headers.iter().any(|h| h.field.equiv("Origin"));
        let authorized = self.bound.lock().ok().and_then(|guard| {
            let b = guard.as_ref()?;
            let token = credential?;
            if !bool::from(token.as_bytes().ct_eq(b.token.as_bytes())) {
                return None;
            }
            Some(b.preview_id.clone())
        });
        if request.method() != &Method::Post || origin_present || authorized.is_none() {
            return request.respond(Response::empty(403));
        }
        let preview_id = authorized.unwrap();
        if !request
            .body_length()
            .is_some_and(|n| (1..=1024).contains(&n))
        {
            return request.respond(Response::empty(413));
        }
        let action: Action = match serde_json::from_reader(request.as_reader()) {
            Ok(Action::Seek { seconds }) if !seconds.is_finite() || seconds < 0. => {
                return request.respond(Response::empty(400))
            }
            Ok(action) => action,
            Err(_) => return request.respond(Response::empty(400)),
        };
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending
            .lock()
            .map_err(|_| io::Error::other("Control unavailable"))?
            .insert(serial, sender);
        let delivery = self.proxy.send_event(Message::Control {
            serial,
            preview_id,
            action,
        });
        let response = if delivery.is_ok() {
            receiver
                .recv_timeout(Duration::from_secs(8))
                .unwrap_or_else(|_| json!({"ok":false,"error":"Player response timed out"}))
        } else {
            json!({"ok":false,"error":"The playback window has closed"})
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&serial);
        }
        request.respond(
            Response::from_string(response.to_string())
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
                .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap()),
        )
    }
}
