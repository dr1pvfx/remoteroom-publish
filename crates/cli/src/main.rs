mod catalog;
mod engine;
mod preview;
mod settings;
mod transports;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use std::io::Read;

#[derive(Parser)]
#[command(
    version,
    about = "Process, review and publish color-managed dailies to remoteroom.",
    after_help = "Run <command> --help for options. Use prepare and publish-prepared to review the exact encoded daily."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Inspect sequence or movie metadata.
    Inspect(Media),
    /// Render to the local QC cache and return a preview ID.
    Prepare(Media),
    /// Write a processed daily to a new file.
    Render {
        #[command(flatten)]
        media: Media,
        #[arg(long, short)]
        output: String,
    },
    /// Publish an input directly from a render hook.
    Publish {
        #[command(flatten)]
        media: Media,
        #[command(flatten)]
        consent: Consent,
    },
    /// Upload the exact approved output without encoding again.
    PublishPrepared {
        preview_id: String,
        #[command(flatten)]
        consent: Consent,
    },
    /// Check shot, task and version status without publishing.
    Preflight {
        #[arg(long)]
        room: Option<String>,
        #[arg(long)]
        preview_id: Option<String>,
        #[arg(long)]
        input: Option<String>,
        #[command(flatten)]
        meta: Meta,
    },
    /// Open an existing prepared daily in the native review window.
    OpenPreview { preview_id: String },
    /// Play, pause, seek, close or read status from an open review window.
    ControlPreview {
        preview_id: String,
        window_id: String,
        action: String,
        #[arg(long)]
        seconds: Option<f64>,
    },
    /// Read a prepared file’s location, fingerprint and metadata.
    GetPreview { preview_id: String },
    /// Make a compatibility playback copy of a prepared daily.
    PreviewProxy { preview_id: String },
    /// Delete local QC files.
    DiscardPreview { preview_id: String },
    /// List input spaces and displays/views in a config.
    Colors {
        #[command(flatten)]
        options: Options,
    },
    /// Read workstation settings.
    Settings,
    /// Change workstation settings.
    Configure {
        #[command(flatten)]
        options: Options,
        #[arg(long)]
        last_room: Option<String>,
    },
    /// Read a .pipe preset.
    LoadPipe { path: String },
    /// Export settings to a .pipe preset.
    SavePipe {
        path: String,
        #[command(flatten)]
        options: Options,
    },
    /// Authorize through the website.
    Login,
    /// Clear the workstation login.
    Logout,
    /// List available rooms.
    Rooms,
    /// Accept a single JSON argument object on stdin. Emits a JSON envelope.
    Call { operation: String },
    /// Start a persistent MCP server on stdin/stdout.
    Mcp,
    /// Start the authenticated local HTTP API.
    Serve {
        #[arg(long, default_value_t = 7419)]
        port: u16,
    },
    /// Print machine-readable operation schemas.
    Tools,
}
#[derive(Args, Default)]
struct Options {
    /// Pipeline preset. Explicit flags win.
    #[arg(long)]
    pipe: Option<String>,
    /// OCIO config file or builtin config URI.
    #[arg(long)]
    ocio: Option<String>,
    /// h264, hevc10, prores4444, prores422, prores422hq, prores422lt.
    #[arg(long)]
    codec: Option<String>,
    #[arg(long, visible_alias = "inputcolorspace")]
    input_colorspace: Option<String>,
    /// EXR part, pass and view ID shown by inspect.
    #[arg(long)]
    exr_pass: Option<String>,
    #[arg(long, visible_alias = "outputcolorspace")]
    output_colorspace: Option<String>,
    #[arg(long)]
    display: Option<String>,
    #[arg(long)]
    view: Option<String>,
    #[arg(long)]
    transfer: Option<String>,
    #[arg(long)]
    fps: Option<String>,
    #[arg(long)]
    filename_pattern: Option<String>,
    /// Mastering display metadata in x265 G(...)B(...)R(...)WP(...)L(...) syntax.
    #[arg(long)]
    master_display: Option<String>,
    #[arg(long)]
    hdr_primaries: Option<String>,
    #[arg(long)]
    hdr_matrix: Option<String>,
    #[arg(long)]
    alpha_association: Option<String>,
    #[arg(long)]
    max_cll: Option<u16>,
    #[arg(long)]
    max_fall: Option<u16>,
}
#[derive(Args, Default)]
struct Meta {
    #[arg(long)]
    shot: Option<String>,
    #[arg(long)]
    task: Option<String>,
    #[arg(long)]
    version: Option<u32>,
    #[arg(long)]
    start_frame: Option<i64>,
    #[arg(long)]
    end_frame: Option<i64>,
    #[arg(long)]
    width: Option<u32>,
    #[arg(long)]
    height: Option<u32>,
    #[arg(long)]
    timecode: Option<String>,
}
#[derive(Args)]
struct Media {
    input: String,
    #[command(flatten)]
    options: Options,
    #[command(flatten)]
    meta: Meta,
}
#[derive(Args)]
struct Consent {
    #[arg(long)]
    room: Option<String>,
    /// Consent to creation of a missing shot.
    #[arg(long)]
    create_shot: bool,
    /// Task to add. Repeat the flag or separate names with commas.
    #[arg(long = "add-task", value_delimiter = ',')]
    tasks: Vec<String>,
    /// Consent to replacing the exact revision supplied below.
    #[arg(long)]
    overwrite: bool,
    #[arg(long)]
    expected_version_id: Option<String>,
}

fn present(mut value: Value) -> Value {
    value.as_object_mut().unwrap().retain(|_, v| !v.is_null());
    value
}
impl Options {
    fn args(&self) -> Value {
        let hdr = present(
            json!({"master_display":self.master_display,"primaries":self.hdr_primaries,"matrix":self.hdr_matrix,"max_cll":self.max_cll,"max_fall":self.max_fall}),
        );
        let mut settings = present(
            json!({"ocio":self.ocio,"codec":self.codec,"exr_pass":self.exr_pass,"input_colorspace":self.input_colorspace,"output_colorspace":self.output_colorspace,
            "display":self.display,"view":self.view,"alpha_association":self.alpha_association,"transfer":self.transfer,"fps":self.fps,"filename_pattern":self.filename_pattern}),
        );
        if hdr != json!({}) {
            settings["hdr"] = hdr;
        }
        present(json!({"settings":settings,"pipe":self.pipe}))
    }
}
impl Meta {
    fn value(&self) -> Value {
        present(
            json!({"shot":self.shot,"task":self.task,"version":self.version,"start_frame":self.start_frame,"end_frame":self.end_frame,
        "width":self.width,"height":self.height,"timecode":self.timecode}),
        )
    }
}
impl Media {
    fn args(&self) -> Value {
        let mut args = self.options.args();
        args["input"] = json!(self.input);
        args["metadata"] = self.meta.value();
        args
    }
}
impl Consent {
    fn value(&self) -> Value {
        present(
            json!({"room":self.room,"create_shot":self.create_shot,"tasks":self.tasks,"overwrite":self.overwrite,"expected_version_id":self.expected_version_id}),
        )
    }
}

fn main() {
    if let Err(e) = execute() {
        eprintln!("{e:#}");
        std::process::exit(1);
    }
}
fn execute() -> Result<()> {
    let cli = Cli::parse_from(std::env::args_os().map(|arg| {
        if let Some(s) = arg.to_str() {
            for key in ["ocio", "outputcolorspace", "inputcolorspace"] {
                if s == format!("-{key}") || s.starts_with(&format!("-{key}=")) {
                    return format!("-{s}").into();
                }
            }
        }
        arg
    }));
    let (op, args) = match cli.command {
        Command::Mcp => return transports::mcp(),
        Command::Serve { port } => return transports::serve(port),
        Command::Tools => {
            println!("{}", serde_json::to_string_pretty(&catalog::tools())?);
            return Ok(());
        }
        Command::Call { operation } => {
            let mut raw = Vec::new();
            std::io::stdin().take(1_048_577).read_to_end(&mut raw)?;
            let result = (|| {
                if raw.len() > 1_048_576 {
                    bail!("Arguments exceed 1 MiB");
                }
                let args =
                    serde_json::from_slice(&raw).context("Expected JSON arguments on stdin")?;
                engine::run(&operation, &args)
            })();
            let ok = result.is_ok();
            println!("{}", transports::envelope(result));
            if !ok {
                std::process::exit(1);
            }
            return Ok(());
        }
        Command::Settings => ("settings", json!({})),
        Command::Rooms => ("rooms", json!({})),
        Command::Login => ("login", json!({})),
        Command::Logout => ("logout", json!({})),
        Command::Inspect(m) => ("inspect", m.args()),
        Command::Prepare(m) => ("prepare", m.args()),
        Command::Render { media, output } => {
            let mut a = media.args();
            a["output"] = json!(output);
            ("render", a)
        }
        Command::Publish { media, consent } => {
            ("publish", settings::merge(&media.args(), &consent.value())?)
        }
        Command::PublishPrepared {
            preview_id,
            consent,
        } => {
            let mut a = consent.value();
            a["preview_id"] = json!(preview_id);
            ("publish_prepared", a)
        }
        Command::Preflight {
            room,
            preview_id,
            input,
            meta,
        } => (
            "preflight",
            present(
                json!({"room":room,"preview_id":preview_id,"input":input,"metadata":meta.value()}),
            ),
        ),
        Command::ControlPreview {
            preview_id,
            window_id,
            action,
            seconds,
        } => (
            "control_preview",
            present(
                json!({"preview_id":preview_id,"window_id":window_id,"action":action,"seconds":seconds}),
            ),
        ),
        Command::OpenPreview { preview_id } => ("open_preview", json!({"preview_id":preview_id})),
        Command::GetPreview { preview_id } => ("get_preview", json!({"preview_id":preview_id})),
        Command::PreviewProxy { preview_id } => ("preview_proxy", json!({"preview_id":preview_id})),
        Command::DiscardPreview { preview_id } => {
            ("discard_preview", json!({"preview_id":preview_id}))
        }
        Command::Colors { options } => ("colors", options.args()),
        Command::Configure { options, last_room } => {
            let args = options.args();
            let mut settings = if options.pipe.is_some() {
                engine::effective(&args)?
            } else {
                args["settings"].clone()
            };
            if let Some(room) = last_room {
                settings["last_room"] = json!(room);
            }
            ("configure", settings)
        }
        Command::LoadPipe { path } => ("load_pipe", json!({"path":path})),
        Command::SavePipe { path, options } => {
            let mut args = options.args();
            args["path"] = json!(path);
            ("save_pipe", args)
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&engine::run(op, &args)?)?
    );
    Ok(())
}
