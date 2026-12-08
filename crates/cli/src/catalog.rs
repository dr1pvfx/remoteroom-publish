use serde_json::{Value, json};

pub static OPS: &[(&str, &str, &[&str], &[&str])] = &[
    (
        "inspect",
        "Read filename, sequence, timing, image and color metadata.",
        &["input"],
        &["pipe", "settings", "metadata"],
    ),
    (
        "prepare",
        "Process a daily for QC. Returns its path, SHA-256 and reusable preview ID.",
        &["input"],
        &["pipe", "settings", "metadata"],
    ),
    (
        "publish_prepared",
        "Upload the exact daily identified by the approved preview ID.",
        &["preview_id", "room"],
        &["create_shot", "tasks", "overwrite", "expected_version_id"],
    ),
    (
        "preflight",
        "Check the room for a shot, task and version before publishing.",
        &["room"],
        &["metadata", "input", "preview_id", "pipe", "settings"],
    ),
    (
        "publish",
        "Inspect, render and publish in one unattended operation. Use prepare for interactive QC.",
        &["input", "room"],
        &[
            "pipe",
            "settings",
            "metadata",
            "create_shot",
            "tasks",
            "overwrite",
            "expected_version_id",
        ],
    ),
    (
        "render",
        "Write a local daily to a new output file.",
        &["input", "output"],
        &["pipe", "settings", "metadata"],
    ),
    (
        "control_preview",
        "Control playback in a review window: play, pause, seek, status or close.",
        &["preview_id", "window_id", "action"],
        &["seconds"],
    ),
    (
        "get_preview",
        "Read a prepared daily, its metadata and its recorded SHA-256.",
        &["preview_id"],
        &[],
    ),
    (
        "open_preview",
        "Open a prepared file in the native desktop review window.",
        &["preview_id"],
        &[],
    ),
    (
        "preview_proxy",
        "Create an SDR H.264 playback copy for webviews with limited codec support.",
        &["preview_id"],
        &[],
    ),
    (
        "discard_preview",
        "Remove a prepared daily and its compatibility playback copy.",
        &["preview_id"],
        &[],
    ),
    (
        "rooms",
        "List rooms accessible to the signed-in user.",
        &[],
        &[],
    ),
    (
        "login",
        "Open website sign-in and wait for the local OAuth callback.",
        &[],
        &[],
    ),
    ("logout", "Remove the stored login.", &[], &[]),
    (
        "colors",
        "List color spaces and display/view pairs in an OCIO config.",
        &[],
        &["pipe", "settings"],
    ),
    (
        "settings",
        "Read effective local settings and last room.",
        &[],
        &[],
    ),
    (
        "configure",
        "Change the workstation's saved settings.",
        &[],
        &[],
    ),
    (
        "load_pipe",
        "Read a versioned pipeline preset.",
        &["path"],
        &[],
    ),
    (
        "save_pipe",
        "Save effective settings to a .pipe file.",
        &["path"],
        &["settings"],
    ),
];

pub fn settings_properties() -> Value {
    json!({"filename_pattern":{"type":"string","description":"Regex with named shot, task and version groups."},
        "ocio":{"type":"string","description":"OCIO config file or builtin ocio:// URI."},
        "codec":{"type":"string","enum":["h264","hevc10","h265","prores4444","prores422","prores422hq","prores422lt"]},
        "exr_pass":{"type":"string","description":"An EXR pass ID from inspect, including its part and view."},
        "alpha_association":{"type":"string","enum":["","straight","associated"]},"input_colorspace":{"type":"string"},"output_colorspace":{"type":"string"},"display":{"type":"string"},"view":{"type":"string"},
        "transfer":{"type":"string","enum":["sdr","pq","hlg"]},"last_room":{"type":"string"},
        "hdr":{"type":"object","properties":{"primaries":{"type":"string","enum":["bt709","bt2020","smpte432"]},"matrix":{"type":"string","enum":["bt709","bt2020nc"]},"master_display":{"type":"string"},"max_cll":{"type":"integer"},"max_fall":{"type":"integer"}},"additionalProperties":false},
        "fps":{"type":"string","description":"Frame rate, e.g. 24000/1001."}})
}

fn field(name: &str) -> Value {
    match name {
        "seconds" => json!({"type":"number","minimum":0}),
        "action" => json!({"type":"string","enum":["play","pause","seek","status","close"]}),
        "settings" => {
            json!({"type":"object","properties":settings_properties(),"additionalProperties":false})
        }
        "metadata" => {
            json!({"type":"object","description":"Per-shot overrides. Supports shot, task, version, start_frame, end_frame, timecode, input_colorspace, exr_pass, width and height."})
        }
        "create_shot" | "overwrite" => json!({"type":"boolean","default":false}),
        "tasks" => {
            json!({"type":"array","items":{"type":"string"},"description":"Explicit task selection for shot/task creation."})
        }
        "expected_version_id" => {
            json!({"type":"string","description":"Exact existing media revision returned by preflight."})
        }
        _ => json!({"type":"string"}),
    }
}

pub fn tools() -> Vec<Value> {
    OPS.iter().map(|(op,desc,required,optional)|{
        let mut props=if *op=="configure"{settings_properties()}else{json!({})};
        for key in required.iter().chain(optional.iter()){props[*key]=field(key);}
        let mut tool=json!({"name":op,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}});
        if matches!(*op,"inspect"|"preflight"|"rooms"|"colors"|"settings"|"load_pipe"){
            tool["annotations"]=json!({"readOnlyHint":true});
        }
        tool
    }).collect()
}
