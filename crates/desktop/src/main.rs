#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod control;
mod playback;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use serde::Deserialize;
use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{DragDropEvent, NewWindowResponse, WebViewBuilder};

#[derive(Deserialize)]
struct Request {
    id: u64,
    op: String,
    #[serde(default)]
    args: Value,
}

enum Message {
    Request(Request),
    Control {
        serial: u64,
        preview_id: String,
        action: control::Action,
    },
    Reply(u64, Value),
    Hover(bool),
    Drop(Vec<PathBuf>),
}

fn rpc(op: &str, args: &Value, playback: &playback::Playback) -> Result<Value, String> {
    match op {
        "settings" | "configure" | "load_pipe" | "save_pipe" | "login" | "logout" | "rooms"
        | "colors" | "inspect" | "preflight" | "prepare" | "get_preview" | "publish_prepared"
        | "discard_preview" | "preview_proxy" => {}
        _ => return Err(format!("Unknown operation {op}")),
    }
    let mut cli = std::env::current_exe().map_err(|e| e.to_string())?;
    cli.set_file_name(format!(
        "remoteroom-publish{}",
        std::env::consts::EXE_SUFFIX
    ));
    let mut command = Command::new(cli);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .args(["call", op])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start the bundled publish engine. {e}"))?;
    let payload = serde_json::to_vec(args).map_err(|e| e.to_string())?;
    let write = child
        .stdin
        .take()
        .ok_or("Cannot open the engine input")?
        .write_all(&payload);
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    write.map_err(|e| e.to_string())?;
    let reply: Value = serde_json::from_slice(&output.stdout).map_err(|_| {
        format!(
            "The publish engine stopped without a response ({}).",
            output.status
        )
    })?;
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(reply
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The publish engine could not complete this operation.")
            .to_owned());
    }
    let mut result = reply["result"].clone();
    if matches!(op, "prepare" | "get_preview" | "preview_proxy") {
        let id = result["preview_id"]
            .as_str()
            .or(args["preview_id"].as_str())
            .ok_or("The engine returned an invalid preview ID.")?;
        let path = Path::new(
            result["output"]
                .as_str()
                .ok_or("The preview has no output file.")?,
        );
        if op != "preview_proxy" {
            playback.controller.attach(id, path, &playback.origin)?;
        }
        result["playback_url"] = json!(playback.register(id, path)?);
    } else if op == "discard_preview" {
        if let Some(id) = args["preview_id"].as_str() {
            playback.forget(id);
        }
    }
    Ok(result)
}

fn choose(op: &str) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new();
    match op {
        "choose_input" => dialog
            .add_filter("EXR, QuickTime and MPEG-4", &["exr", "mov", "mp4", "m4v"])
            .add_filter("All files", &["*"])
            .set_title("Choose a movie or one EXR frame")
            .pick_file(),
        "choose_config" => dialog
            .add_filter("OpenColorIO configuration", &["ocio"])
            .set_title("Choose an OpenColorIO configuration")
            .pick_file(),
        "choose_preset" => dialog.add_filter("Pipeline preset", &["pipe"]).pick_file(),
        "choose_save" => dialog
            .add_filter("Pipeline preset", &["pipe"])
            .set_file_name("publish_v001.pipe")
            .save_file(),
        _ => None,
    }
}

fn reply(result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => json!({"ok":true,"result":value}),
        Err(error) => json!({"ok":false,"error":error}),
    }
}

fn startup() -> Result<(Value, uuid::Uuid), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut source = None;
    let mut preview = None;
    let mut window = None;
    while let Some(arg) = args.next() {
        if arg == "--preview-id" || arg == "--window-id" {
            let raw = args
                .next()
                .and_then(|s| s.into_string().ok())
                .ok_or("Expected a UUID")?;
            let parsed = uuid::Uuid::parse_str(&raw)?;
            if arg == "--preview-id" {
                preview = Some(parsed);
            } else {
                window = Some(parsed);
            }
        } else if source.is_none() {
            source = Some(PathBuf::from(arg));
        } else {
            return Err("Expected one media path or --preview-id UUID".into());
        }
    }
    if source.is_some() && preview.is_some() {
        return Err("Use a media path or a prepared preview ID".into());
    }
    Ok((
        json!({"input":source,"preview_id":preview.map(|id|id.to_string())}),
        window.unwrap_or_else(uuid::Uuid::new_v4),
    ))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (initial, window_id) = startup()?;
    let events = EventLoopBuilder::<Message>::with_user_event().build();
    let proxy = events.create_proxy();
    let ipc_proxy = proxy.clone();
    let drag_proxy = proxy.clone();
    let window = WindowBuilder::new()
        .with_title("remoteroom publish")
        .with_inner_size(LogicalSize::new(1090.0, 770.0))
        .with_min_inner_size(LogicalSize::new(640.0, 500.0))
        .build(&events)?;
    let playback = playback::Playback::start(control::Control::new(window_id, proxy.clone()))?;
    let html = include_str!("../ui/index.html")
        .replace("PLAYBACK_ORIGIN", &playback.origin)
        .replace("/* EMBED_STYLES */", include_str!("../ui/style.css"))
        .replace("/* EMBED_SCRIPT */", include_str!("../ui/app.js"));
    let builder = WebViewBuilder::new()
        .with_html(html)
        .with_navigation_handler(|url| url == "about:blank")
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_drag_drop_handler(move |event| {
            let message = match event {
                DragDropEvent::Enter { .. } => Message::Hover(true),
                DragDropEvent::Leave => Message::Hover(false),
                DragDropEvent::Drop { paths, .. } => Message::Drop(paths),
                _ => return true,
            };
            let _ = drag_proxy.send_event(message);
            true
        })
        .with_ipc_handler(move |req| {
            if req.body().len() <= 256 * 1024 {
                if let Ok(request) = serde_json::from_str::<Request>(req.body()) {
                    let _ = ipc_proxy.send_event(Message::Request(request));
                }
            }
        });
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let web = builder.build(&window)?;
    #[cfg(target_os = "linux")]
    let web = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(
            window
                .default_vbox()
                .ok_or("Cannot attach the desktop view")?,
        )?
    };
    let mut initialized = false;
    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Message::Control {
                serial,
                preview_id,
                action,
            }) => {
                let _ = web.evaluate_script(&format!(
                    "window.desktopControl({serial},{},{})",
                    json!(preview_id),
                    json!(action)
                ));
            }
            Event::UserEvent(Message::Request(req)) if req.op == "control_reply" => {
                playback.controller.respond(&req.args);
            }
            Event::UserEvent(Message::Request(req)) if req.op == "detach_preview" => {
                if let Some(id) = req.args["preview_id"].as_str() {
                    playback.forget(id);
                }
                let _ = proxy.send_event(Message::Reply(req.id, reply(Ok(Value::Null))));
            }
            Event::UserEvent(Message::Request(req)) if req.op == "shutdown_ready" => {
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Message::Request(req)) if req.op == "launch_input" => {
                initialized = true;
                let _ = proxy.send_event(Message::Reply(req.id, reply(Ok(initial.clone()))));
            }
            Event::UserEvent(Message::Request(req))
                if matches!(
                    req.op.as_str(),
                    "choose_input" | "choose_config" | "choose_preset" | "choose_save"
                ) =>
            {
                let _ = proxy.send_event(Message::Reply(req.id, reply(Ok(json!(choose(&req.op))))));
            }
            Event::UserEvent(Message::Request(req)) => {
                let sender = proxy.clone();
                let player = playback.clone();
                thread::spawn(move || {
                    let _ = sender.send_event(Message::Reply(
                        req.id,
                        reply(rpc(&req.op, &req.args, &player)),
                    ));
                });
            }
            Event::UserEvent(Message::Reply(id, body)) => {
                let _ = web.evaluate_script(&format!("window.desktopReply({id},{body})"));
            }
            Event::UserEvent(Message::Drop(paths)) => {
                let _ = web.evaluate_script(&format!("window.desktopDrop({})", json!(paths)));
            }
            Event::UserEvent(Message::Hover(active)) => {
                let _ = web.evaluate_script(&format!("window.desktopHover({active})"));
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if initialized {
                    let _ = web.evaluate_script("window.desktopClose()");
                } else {
                    *flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    })
}
