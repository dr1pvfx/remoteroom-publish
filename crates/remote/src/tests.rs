use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

struct Step {
    method: &'static str,
    path: &'static str,
    contains: Vec<&'static str>,
    status: u16,
    body: Value,
}

fn server(steps: Vec<Step>) -> (Api, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let worker = thread::spawn(move || {
        for expected in steps {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let line = first.split_whitespace().collect::<Vec<_>>();
            assert_eq!(line[0], expected.method);
            assert_eq!(line[1].split('?').next().unwrap(), expected.path);
            let mut request = first.clone();
            let mut len = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some(size) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                    len = size.trim().parse::<usize>().unwrap();
                }
                request.push_str(&header);
            }
            let mut bytes = vec![0; len];
            reader.read_exact(&mut bytes).unwrap();
            request.push_str(&String::from_utf8_lossy(&bytes));
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer test-only"));
            for part in expected.contains {
                assert!(
                    request.contains(part),
                    "Missing required request field {part:?}"
                );
            }
            let data = expected.body.to_string();
            write!(socket,"HTTP/1.1 {} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",expected.status,data.len(),data).unwrap();
        }
    });
    let api = Api {
        origin: url,
        http: Client::new(),
        token: "test-only".to_owned(),
    };
    (api, worker)
}

fn step(method: &'static str, path: &'static str, body: Value) -> Step {
    Step {
        method,
        path,
        body,
        status: 200,
        contains: vec![],
    }
}
const SHOTS: &str = "/api/v1/shot-tracker/shots";
const UPLOAD: &str = "/api/v1/shot-tracker/upload";
fn exists(id: &str) -> Step {
    step(
        "GET",
        SHOTS,
        json!({"data":[{"id":"s","name":"sh010","tasks":[{"name":"comp","id":"t"}],
        "dailies":[{"id":"stable","reviewMediaId":id,"version":3,"taskId":"t","variant":""}]}]}),
    )
}
fn receipt() -> Value {
    json!({"data":{"daily":{"id":"daily","version":3},"media":{"id":"new"}}})
}
fn args() -> Value {
    // The test executable is not transmitted. Use our small source file as known fixture bytes.
    json!({"room":"r","metadata":{"origin_path":"/plates/shot.exr","shot":"sh010","task":"comp","version":3,
        "input_colorspace":"ACEScg","output_colorspace":"Rec.1886 Rec.709 - Display","start_frame":1001,"end_frame":1012},
        "output":Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")})
}

#[test]
fn confirmation_binds_exact_media_revision_and_source_metadata() {
    let mut upload = step("PATCH", UPLOAD, receipt());
    upload.contains = vec![
        "roomId=r",
        "if-match: \"old\"",
        "origin_path",
        "/plates/shot.exr",
        "\"colorspace\":\"ACEScg\"",
        "\"output_colorspace\":\"Rec.1886 Rec.709 - Display\"",
        "\"startFrame\":1001",
        "\"endFrame\":1012",
        "name=\"file\"",
        "name=\"shotId\"",
    ];
    let (api, server) = server(vec![exists("old"), upload]);
    let mut request = args();
    request["metadata"]["colorspace"] = json!("stale label");
    request["expected_version_id"] = json!("old");
    request["overwrite"] = json!(true);
    let done = api
        .upload(&request, &Target::parse(&request).unwrap())
        .unwrap();
    assert_eq!(done["media"]["id"], "new");
    server.join().unwrap();
}

#[test]
fn refuses_unconfirmed_and_stale_replacement_before_upload() {
    for confirmed in [false, true] {
        let (api, worker) = server(vec![exists("other")]);
        let mut a = args();
        if confirmed {
            a["overwrite"] = json!(true);
            a["expected_version_id"] = json!("old");
        }
        assert!(api.upload(&a, &Target::parse(&a).unwrap()).is_err());
        worker.join().unwrap();
    }
}

#[test]
fn missing_shot_and_selected_tasks_created_together() {
    let mut create = step("POST", SHOTS, json!({"data":{"id":"s"}}));
    create.contains = vec!["\"tasks\":[{\"name\":\"comp\"},{\"name\":\"lighting\"}]"];
    let mut lookup = step("GET", SHOTS, json!({"data":[]}));
    lookup.contains = vec!["name=sh010", "roomId=r"];
    let cfg = step(
        "GET",
        "/api/v1/shot-tracker/config",
        json!({"data":{"ayonSettings":{"taskNames":[{"name":"lighting"},{"name":"comp"}]}}}),
    );
    let mut upload = step("POST", UPLOAD, receipt());
    upload.contains = vec!["\"colorspace\":\"ACEScg\""];
    let (api, worker) = server(vec![lookup, cfg, create, upload]);
    let mut a = args();
    a["create_shot"] = json!(true);
    a["tasks"] = json!(["comp", "lighting"]);
    assert_eq!(
        api.upload(&a, &Target::parse(&a).unwrap()).unwrap()["daily"]["id"],
        "daily"
    );
    worker.join().unwrap();
}

#[test]
fn room_pages_respect_tracker_eligibility() {
    let route = "/api/v1/remote-rooms";
    let p1 = step(
        "GET",
        route,
        json!({"data":[{"id":"r","name":"Room A"},{"id":"x","name":"Disabled","surfaces":{"shotTracker":{"enabled":false}}},{"id":"no-media","name":"No media","surfaces":{"mediaBrowser":{"enabled":false}}}],"hasMore":true,"cursor":"x"}),
    );
    let mut p2 = step(
        "GET",
        route,
        json!({"data":[{"id":"s","name":"Room B"}],"hasMore":false}),
    );
    p2.contains = vec!["cursor=x"];
    let (api, worker) = server(vec![p1, p2]);
    assert_eq!(
        api.rooms().unwrap()["rooms"],
        json!([{"id":"r","name":"Room A"},{"id":"s","name":"Room B"}])
    );
    worker.join().unwrap();
}

#[test]
fn rejects_plain_http_and_paths_with_credentials() {
    for raw in [
        "http://studio.invalid",
        "https://user@example.com",
        "https://example.com/api/v1",
        "https://example.com?next=x",
    ] {
        assert!(origin(raw).is_err());
    }
    assert!(origin("http://127.0.0.1:2211").is_ok());
}

#[test]
fn concurrent_replacement_response_is_returned_without_an_unconditional_retry() {
    let mut stale = step(
        "PATCH",
        UPLOAD,
        json!({"error":{"code":"precondition_failed","message":"The version changed"}}),
    );
    stale.status = 412;
    let (api, worker) = server(vec![exists("approved"), stale]);
    let mut request = args();
    request["expected_version_id"] = json!("approved");
    request["overwrite"] = json!(true);
    let err = api
        .upload(&request, &Target::parse(&request).unwrap())
        .unwrap_err();
    assert!(err.to_string().contains("HTTP 412"));
    worker.join().unwrap();
}
