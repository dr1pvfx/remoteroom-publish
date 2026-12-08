//! Serve the embedded desktop page and engine-prepared media. Byte ranges let
//! WebKit and WebView2 seek without loading the complete daily into memory.
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::thread;

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use uuid::Uuid;

#[derive(Clone)]
pub struct Playback {
    pub controller: crate::control::Control,
    pub origin: String,
    page_path: String,
    page: Arc<String>,
    files: Arc<RwLock<HashMap<String, (String, PathBuf)>>>,
}

impl Playback {
    pub fn start(controller: crate::control::Control) -> io::Result<Self> {
        let server = Arc::new(Server::http("127.0.0.1:0").map_err(io::Error::other)?);
        let host = server.server_addr().to_string();
        let origin = format!("http://{host}");
        let page = include_str!("../ui/index.html")
            .replace("PLAYBACK_ORIGIN", &origin)
            .replace("/* EMBED_STYLES */", include_str!("../ui/style.css"))
            .replace("/* EMBED_SCRIPT */", include_str!("../ui/app.js"));
        let playback = Self {
            controller,
            origin,
            page_path: format!("/desktop/{}", Uuid::new_v4()),
            page: Arc::new(page),
            files: Default::default(),
        };
        for _ in 0..4 {
            let server = server.clone();
            let player = playback.clone();
            let host = host.clone();
            thread::spawn(move || {
                for request in server.incoming_requests() {
                    let _ = player.serve(&host, request);
                }
            });
        }
        Ok(playback)
    }

    pub fn page_url(&self) -> String {
        format!("{}{}", self.origin, self.page_path)
    }

    pub fn register(&self, id: &str, path: &Path) -> Result<String, String> {
        if !path.is_absolute() || !path.is_file() || id.is_empty() {
            return Err("The engine did not return a readable preview file.".into());
        }
        let route = format!("/{}", Uuid::new_v4());
        self.files
            .write()
            .map_err(|_| "The preview registry is unavailable")?
            .insert(route.clone(), (id.to_owned(), path.to_owned()));
        Ok(format!("{}{route}", self.origin))
    }

    pub fn forget(&self, id: &str) {
        self.controller.detach(id);
        if let Ok(mut files) = self.files.write() {
            files.retain(|_, (key, _)| key != id);
        }
    }

    fn serve(&self, host: &str, request: Request) -> io::Result<()> {
        let header = |name| {
            request
                .headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .map(|h| h.value.as_str())
        };
        if header("Host") != Some(host) {
            return request.respond(Response::empty(404));
        }
        if request.url() == "/control" {
            return self.controller.serve(request);
        }
        if !matches!(request.method(), Method::Get | Method::Head) {
            return request.respond(Response::empty(404));
        }
        if request.url() == self.page_path {
            return request.respond(
                Response::from_string(self.page.as_str())
                    .with_header(value("Content-Type", "text/html; charset=utf-8"))
                    .with_header(value("Cache-Control", "no-store"))
                    .with_header(value("Referrer-Policy", "no-referrer"))
                    .with_header(value("X-Frame-Options", "DENY"))
                    .with_header(value("X-Content-Type-Options", "nosniff")),
            );
        }
        let path = self
            .files
            .read()
            .ok()
            .and_then(|files| files.get(request.url()).map(|(_, p)| p.clone()));
        let Some((path, mut file)) = path.and_then(|p| File::open(&p).ok().map(|f| (p, f))) else {
            return request.respond(Response::empty(404));
        };
        let len = file.metadata()?.len();
        let interval = match byte_range(header("Range"), len) {
            Ok(interval) => interval,
            Err(()) => {
                return request.respond(
                    Response::empty(416)
                        .with_header(value("Content-Range", &format!("bytes */{len}"))),
                )
            }
        };
        let (start, count, status) =
            interval.map_or((0, len, 200), |(start, end)| (start, end - start + 1, 206));
        file.seek(SeekFrom::Start(start))?;
        let mime = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mov"))
        {
            "video/quicktime"
        } else {
            "video/mp4"
        };
        let mut headers = vec![
            value("Content-Type", mime),
            value("Accept-Ranges", "bytes"),
            value("Cache-Control", "no-store"),
            value("X-Content-Type-Options", "nosniff"),
        ];
        if let Some((start, end)) = interval {
            headers.push(value(
                "Content-Range",
                &format!("bytes {start}-{end}/{len}"),
            ));
        }
        let size = usize::try_from(count).map_err(io::Error::other)?;
        let response = Response::new(
            StatusCode(status),
            headers,
            file.take(count),
            Some(size),
            None,
        );
        request.respond(response.with_chunked_threshold(usize::MAX))
    }
}

fn value(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("ASCII HTTP header")
}

fn byte_range(raw: Option<&str>, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(raw) = raw else { return Ok(None) };
    let (a, b) = raw
        .strip_prefix("bytes=")
        .and_then(|v| v.split_once('-'))
        .ok_or(())?;
    if size == 0 {
        return Err(());
    }
    let last = size - 1;
    let (start, end) = if a.is_empty() {
        let suffix: u64 = b.parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        (size.saturating_sub(suffix), last)
    } else {
        let start = a.parse::<u64>().map_err(|_| ())?;
        let end = if b.is_empty() {
            last
        } else {
            b.parse::<u64>().map_err(|_| ())?.min(last)
        };
        (start, end)
    };
    (start <= end).then_some(Some((start, end))).ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seek_ranges() {
        assert_eq!(byte_range(None, 4), Ok(None));
        assert_eq!(byte_range(Some("bytes=0-1"), 4), Ok(Some((0, 1))));
        assert_eq!(byte_range(Some("bytes=2-"), 4), Ok(Some((2, 3))));
        assert_eq!(byte_range(Some("bytes=-2"), 4), Ok(Some((2, 3))));
        assert!(byte_range(Some("bytes=4-9"), 4).is_err());
        assert!(byte_range(Some("bytes=1-2,3-4"), 5).is_err());
        assert!(byte_range(Some("bytes=0-0"), 0).is_err());
    }
}
