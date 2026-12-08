"use strict";
const $ = id => document.getElementById(id);
const codecs = {
  h264: "H.264", hevc10: "H.265 · 10-bit", prores4444: "ProRes 4444",
  prores422: "ProRes 422", prores422hq: "ProRes 422 HQ", prores422lt: "ProRes 422 LT"
};
const signals = {sdr: "SDR · BT.1886 / Rec.709", pq: "HDR · PQ", hlg: "HDR · HLG"};
const preferences = $("settings-form").elements;
const pending = new Map();
const nativeBridge = window.ipc || window.chrome?.webview;
let next = 0;
let closeRequested = false;
let closeBlocked = false;
let state = {settings:{}, rooms:[], authenticated:false, busy:false, source:"", media:null,
             colors:null, preview:null, playable:false, compatibility:false, draft:{}};
function call(op, args = {}) {
  return new Promise((resolve,reject) => {
    const id = ++next;
    pending.set(id, {resolve,reject});
    try { nativeBridge.postMessage(JSON.stringify({id,op,args})); }
    catch (error) { pending.delete(id); reject(error); }
  });
}
window.desktopReply = (id, reply) => {
  const request = pending.get(id);
  if (!request) return;
  pending.delete(id);
  if (reply.ok) request.resolve(reply.result);
  else request.reject(new Error(reply.error));
};
function notify(message, type = "") {
  $("status").textContent = message;
  document.body.dataset.state = type;
}
function buttons() {
  const {busy, media, authenticated, preview, playable} = state;
  for (const id of ["open-settings","edit-output","auth","drop","replace","refresh","discard","proxy"]) {
    $(id).disabled = busy;
  }
  $("refresh").disabled = busy || !authenticated;
  $("room").disabled = busy || !state.rooms.length;
  $("metadata-fields").disabled = busy || !media;
  $("prepare").disabled = busy || !media || !!preview || needsPass(media);
  $("publish").disabled = busy || !preview || !playable || !$("room").value;
  $("auth").textContent = authenticated ? "Sign out" : "Sign in";
}
function idleMessage() {
  if (state.preview) {
    return $("room").value ? "Review the prepared daily before publishing." : "Choose a room to publish this preview.";
  }
  if (needsPass(state.media)) return "Choose an EXR pass to process the daily.";
  if (state.media) return "Check the metadata, then process the daily.";
  return state.authenticated ? "Choose a source movie or one EXR frame." : "Sign in to choose a room. You can preview media offline.";
}
async function run(message, operation, finishBeforeClose = false) {
  if (state.busy) return;
  state.busy = true; closeBlocked = finishBeforeClose;
  buttons(); notify(message,"busy");
  try { const result = await operation(); if (result !== false) notify(result || idleMessage(), result ? "ok" : ""); }
  catch (error) { notify(error.message || String(error), "error"); }
  finally {
    state.busy = false; closeBlocked = false; buttons();
    if (closeRequested) await window.desktopClose();
  }
}
window.desktopClose = async () => {
  if (state.busy && closeBlocked) {
    closeRequested = true;
    if ($("confirm-dialog").open) $("confirm-dialog").close();
    notify("Closing when the current operation finishes…","busy");
    return;
  }
  closeRequested = false;
  try { await forgetPreview(); }
  catch (error) { notify(error.message,"error"); }
  call("shutdown_ready").catch(error => notify(error.message,"error"));
};
function option(list, value, text = value) { list.add(new Option(text,value)); }
function base(path) { return path.split(/[\\/]/).pop(); }
function summary() {
  const s = state.settings;
  $("format").textContent = codecs[s.codec === "h265" ? "hevc10" : s.codec] || "H.264";
  const rendered = state.preview?.metadata;
  const resolved = rendered && [rendered.output_colorspace,
    rendered.output_colorspace === rendered.display && rendered.view].filter(Boolean).join(" / ");
  $("output-transform").textContent = resolved || s.output_colorspace || [s.display,s.view].filter(Boolean).join(" / ") ||
    (s.ocio && !s.ocio.startsWith("ocio://") ? "First configured display and view" : "ACES 2.0 display transform");
  $("signal").textContent = signals[s.transfer || "sdr"];
}
function updateRooms(rooms) {
  state.rooms = rooms; const select = $("room"); const selected = select.value || state.settings.last_room;
  select.replaceChildren(); option(select, "", rooms.length ? "Choose a room" : "No available rooms");
  for (const room of rooms) option(select, room.id, room.name);
  if (rooms.some(r => r.id === selected)) select.value = selected;
  if (!select.value && rooms.length === 1) select.value = rooms[0].id;
}
async function fetchRooms() {
  const data = await call("rooms"); updateRooms(data.rooms || []); state.authenticated = true;
}
$("auth").onclick = () => run(state.authenticated ? "Signing out…" : "Complete sign-in in your browser…", async () => {
  if (state.authenticated) {
    await call("logout"); state.authenticated = false; updateRooms([]); return "Signed out.";
  }
  await call("login"); await fetchRooms(); return idleMessage();
});
$("refresh").onclick = () => run("Refreshing rooms…", fetchRooms);
$("room").onchange = () => run("Saving room…", async () => {
  await call("configure",{last_room:$("room").value});
  state.settings.last_room = $("room").value;
});
function clearPlayer() {
  document.body.classList.remove("reviewing"); $("source-heading").textContent = "Source media";
  $("source-inspection").open = true;
  state.preview = null; state.playable = false; state.compatibility = false;
  $("player").hidden = true; $("proxy").hidden = true; $("video").pause();
  $("video").removeAttribute("src"); $("video").load(); summary(); buttons();
}
async function forgetPreview(discard = false) {
  const id = state.preview?.preview_id;
  if (!id) return;
  const op = state.externalPreview && !discard ? "detach_preview" : "discard_preview";
  clearPlayer(); await call(op,{preview_id:id});
}
function showColorEvidence(info) {
  $("color-evidence").hidden = false;
  $("color-warning").textContent = info.color_warning || "";
  $("color-warning").hidden = !info.color_warning;
  // Older saved previews only recorded the source of the effective value.
  const legacyDetection = !info.detected_input_colorspace && info.color_source &&
    !/manual|override|user/i.test(info.color_source);
  const detected = info.detected_input_colorspace || (legacyDetection ? info.input_colorspace : "");
  const evidence = info.detected_color_source || (legacyDetection ? info.color_source : "");
  $("detected-color").textContent = detected || "Unrecorded";
  $("detected-from").textContent = evidence || "Unrecorded";
  const edited = $("input-color").value.trim() !== info.input_colorspace;
  const selection = edited ? "Manual edit" : info.color_source;
  $("selected-by").textContent = selection || "";
  $("selection-row").hidden = !selection || (!edited && selection === evidence);
}
function needsPass(info) {
  return !!info && !info.exr_pass && (!!info.exr_pass_warning || info.exr_passes?.length > 1);
}
function showPass(info) {
  const selector=$("exr-pass");
  const passes=Array.isArray(info.exr_passes) ? info.exr_passes : [];
  const selected=passes.find(p=>p.id === info.exr_pass);
  const meaningful=passes.length>1 || !!selected?.layer || !!selected?.view || !!info.exr_pass_warning;
  $("pass-section").hidden=!meaningful;
  selector.replaceChildren(); selector.required=meaningful && passes.length>1;
  selector.disabled=passes.length<=1 && !!selected;
  if (!info.exr_pass) option(selector,"","Choose a pass");
  for (const pass of passes) option(selector,pass.id,pass.label || pass.id);
  selector.value=info.exr_pass || "";
  const channels=Array.isArray(selected?.channels) ? selected.channels : [];
  $("pass-channels").textContent=channels.length ? "Channels · "+channels.map(c=>c.split(".").pop()).join(", ") : "";
  $("pass-channels").hidden=!channels.length;
  $("pass-warning").textContent=info.exr_pass_warning || "";
  $("pass-warning").hidden=!info.exr_pass_warning;
}
$("exr-pass").onchange=()=>{
  const previous=state.media;
  if (!previous) return;
  const pass=$("exr-pass").value;
  if (!pass || pass===previous.exr_pass) { $("exr-pass").value=previous.exr_pass || ""; return; }
  const fields=$("metadata").elements;
  const keep={};
  for (const key of ["shot","task","version","start_frame","end_frame","timecode","fps"]) keep[key]=fields[key].value;
  const chosen=fields.input_colorspace.value.trim();
  const manual=chosen && (chosen!==previous.input_colorspace || /manual|override/i.test(previous.color_source || ""));
  run("Inspecting EXR pass…",async ()=>{
    await forgetPreview();
    try {
      const changes={exr_pass:pass};
      if (manual) changes.input_colorspace=chosen;
      const info=await call("inspect",{input:state.source,settings:state.settings,metadata:changes});
      showInput(state.source,info);
      for (const [key,value] of Object.entries(keep)) fields[key].value=value;
    } catch (error) {
      showPass(previous); throw error;
    }
  });
};
function showInput(path, info) {
  state.source = path; state.media = info;
  for (const control of $("metadata-fields").querySelectorAll("input")) {
    control.value = info[control.name] ?? "";
  }
  $("source-name").textContent = base(path);
  const details = [info.source_codec, info.width && info.height ? info.width + " × " + info.height : "",
    info.frame_count ? info.frame_count + (info.frame_count === 1 ? " frame" : " frames") : ""];
  $("source-info").textContent = details.filter(Boolean).join(" · ");
  $("drop").classList.add("loaded"); $("replace").hidden = false;
  $("file-icon").setAttribute("href","#i-film"); $("source-inspection").hidden = false; $("source-inspection").open = true;
  $("origin").textContent = info.origin_path || path;
  showColorEvidence(info); showPass(info);
}
async function inspect(path) {
  if (!path) return;
  const info = await call("inspect",{input:path,settings:state.settings});
  await forgetPreview();
  showInput(path,info);
}
function pick() { return run("Choosing source…", async () => inspect(await call("choose_input"))); }
$("drop").onclick = pick; $("replace").onclick = pick;
window.desktopHover = active => $("drop").classList.toggle("dragging", active && !state.busy);
window.desktopDrop = paths => {
  window.desktopHover(false);
  if (state.busy || $("settings-dialog").open || $("confirm-dialog").open) return;
  if (!paths.length) return;
  const group = p => p.replace(/\d+(?=\.exr$)/i, a => "#".repeat(a.length));
  if (paths.length > 1 && (!/\d+\.exr$/i.test(paths[0]) || paths.some(p => group(p) !== group(paths[0])))) {
    notify("Drop one movie or frames from one EXR sequence.", "error"); return;
  }
  run("Inspecting source…", () => inspect(paths[0]));
};
function getMetadata() {
  if (!$("metadata").reportValidity()) throw new Error("Complete the highlighted metadata field.");
  const result = {...state.media};
  if ($("exr-pass").value) result.exr_pass=$("exr-pass").value;
  for (const field of $("metadata-fields").querySelectorAll("input")) {
    const value = field.value.trim();
    if (field.type === "number") {
      if (!value) delete result[field.name];
      else result[field.name] = Number(value);
    } else result[field.name] = value;
  }
  if (result.end_frame < result.start_frame) throw new Error("The last frame must follow the first frame.");
  return result;
}
$("metadata").oninput = event => {
  if (event.target === $("exr-pass")) return;
  if (event.target.name === "input_colorspace" && state.media) showColorEvidence(state.media);
  if (state.preview) {
    forgetPreview().catch(e => notify(e.message,"error"));
    notify("Metadata changed. Process the daily again.");
  }
};
function options(id, values) {
  const list = $(id); list.replaceChildren();
  for (const value of values || []) { const item = document.createElement("option"); item.value = value; list.append(item); }
}
function applyViews() {
  const c = state.colors || {};
  const name = preferences.display.value || c.default_display;
  options("views", c.displays?.find(d => d.name === name)?.views);
}
async function colors() {
  const config = preferences.ocio.value.trim();
  const data = await call("colors",{settings:{...state.draft, ocio:config}});
  if (!$("settings-dialog").open || config !== preferences.ocio.value.trim()) return;
  state.colors = data;
  options("spaces",data.spaces); options("displays",data.displays.map(d => d.name)); applyViews();
}
const settingKeys = ["filename_pattern","ocio","codec","fps","transfer","input_colorspace","display","view","output_colorspace"];
function editSettings(s) {
  state.draft = {...s};
  for (const name of settingKeys) preferences[name].value = s[name] ?? "";
  preferences.codec.value = s.codec === "h265" ? "hevc10" : s.codec || "h264";
  preferences.transfer.value = s.transfer || "sdr";
  for (const name of ["primaries","matrix","master_display","max_cll","max_fall"]) preferences[name].value = s.hdr?.[name] ?? "";
  refreshHDR();
}
function readSettings() {
  const s = {...state.draft};
  for (const name of settingKeys) s[name] = preferences[name].value.trim();
  const hdr = {...s.hdr};
  for (const name of ["primaries","matrix","master_display","max_cll","max_fall"]) {
    const raw = preferences[name].value.trim();
    if (raw) hdr[name] = ["max_cll","max_fall"].includes(name) ? Number(raw) : raw;
    else delete hdr[name];
  }
  if (s.transfer !== "sdr" && ((hdr.max_cll === undefined) !== (hdr.max_fall === undefined) || hdr.max_fall > hdr.max_cll)) {
    throw new Error("Enter both MaxCLL and MaxFALL. MaxFALL must be less than or equal to MaxCLL.");
  }
  s.hdr = s.transfer === "sdr" ? {} : hdr;
  if (state.settings.last_room) s.last_room = state.settings.last_room;
  return s;
}
function refreshHDR() {
  const hdr = preferences.transfer.value !== "sdr";
  $("hdr-section").hidden = !hdr; preferences.codec.querySelector('option[value="h264"]').disabled = hdr;
  if (hdr && preferences.codec.value === "h264") {
    preferences.codec.value = "hevc10";
    $("settings-msg").textContent = "HDR output uses 10-bit HEVC or ProRes.";
  }
}
preferences.transfer.onchange = refreshHDR; preferences.display.oninput = applyViews;
function theme(value) { document.documentElement.dataset.theme = value; }
let appearance = "system";
try { appearance = localStorage.getItem("appearance") || "system"; } catch {}
theme(appearance);
async function settingsAction(button, fn) {
  button.disabled = true;
  try { await fn(); } catch(e) { $("settings-msg").textContent = e.message; }
  finally { button.disabled = false; }
}
function openSettings() {
  editSettings(state.settings); preferences.appearance.value = appearance; $("settings-msg").textContent = "";
  $("settings-dialog").showModal(); colors().catch(e => $("settings-msg").textContent = e.message);
}
$("open-settings").onclick = openSettings; $("edit-output").onclick = openSettings;
$("settings-close").onclick = () => $("settings-dialog").close();
$("refresh-colors").onclick = e => settingsAction(e.currentTarget,async () => {
  await colors(); $("settings-msg").textContent = "Color spaces loaded.";
});
$("choose-ocio").onclick = e => settingsAction(e.currentTarget, async () => {
  const path = await call("choose_config");
  if (path) { preferences.ocio.value = path; preferences.display.value = ""; preferences.view.value = ""; await colors(); }
});
$("load").onclick = e => settingsAction(e.currentTarget, async () => {
  const path = await call("choose_preset"); if (!path) return;
  editSettings(await call("load_pipe",{path}));
  $("settings-msg").textContent = base(path) + " loaded. Save to apply."; await colors();
});
$("export").onclick = e => settingsAction(e.currentTarget, async () => {
  if (!$("settings-form").reportValidity()) return;
  const path = await call("choose_save");
  if (path) { await call("save_pipe",{path,settings:readSettings()}); $("settings-msg").textContent = "Preset exported."; }
});
$("settings-form").onsubmit = e => {
  e.preventDefault(); const previous = state.settings;
  settingsAction(e.submitter, async () => {
    const s = readSettings();
    state.settings = await call("configure",s);
    appearance = preferences.appearance.value; theme(appearance);
    try { localStorage.setItem("appearance",appearance); } catch {}
    summary(); $("settings-dialog").close();
    await run("Applying settings…",async () => {
      if (!state.source || (settingKeys.every(k => (previous[k] || "") === (state.settings[k] || "")) &&
          ["primaries","matrix","master_display","max_cll","max_fall"].every(k => previous.hdr?.[k] === state.settings.hdr?.[k]))) return "Settings saved.";
      await forgetPreview();
      if (["ocio","filename_pattern","input_colorspace","fps"].some(k => previous[k] !== state.settings[k])) {
        await inspect(state.source); return "Settings saved. Check the updated metadata.";
      }
      return "Settings saved. Process the daily to preview this output.";
    });
  });
};
function showPlayer(prepared, external = false) {
  if (prepared.metadata) {
    state.media = prepared.metadata;
    $("input-color").value = prepared.metadata.input_colorspace || "";
    showColorEvidence(prepared.metadata); showPass(prepared.metadata);
  }
  state.externalPreview = external;
  document.body.classList.add("reviewing"); $("source-heading").textContent = "Daily preview";
  $("source-inspection").open = false;
  state.preview = prepared; state.compatibility = false; state.playable = false; summary();
  $("player-type").textContent = "Prepared daily"; $("proxy").hidden = false;
  $("player").hidden = false; $("video").src = prepared.playback_url; $("video").load();
}
$("prepare").onclick = () => {
  // Read before the operation locks the form.
  let values;
  try { values = getMetadata(); } catch(e) { notify(e.message,"error"); return; }
  run("Processing the daily…",async () => {
    const result = await call("prepare",{input:state.source,metadata:values,settings:state.settings});
    showPlayer(result); return false;
  },true);
};
$("video").onloadeddata = () => {
  if (!state.preview) return;
  state.playable = true; buttons(); notify(idleMessage(),"ok");
};
$("video").onerror = () => {
  if (!state.preview || !$("video").hasAttribute("src")) return;
  state.playable = false; buttons();
  notify(state.compatibility ? "Compatibility playback failed. Check this system’s H.264 playback support."
    : "This system could not play the daily. Choose the compatibility preview.", "error");
};
$("proxy").onclick = () => run("Preparing 8-bit SDR compatibility playback…", async () => {
  const proxy = await call("preview_proxy",{preview_id:state.preview.preview_id});
  state.compatibility = true; state.playable = false; $("proxy").hidden = true;
  $("player-type").textContent = "8-bit SDR compatibility preview · original daily will publish";
  $("video").src = proxy.playback_url; $("video").load(); return false;
},true);
$("discard").onclick = () => run("Discarding the prepared daily…", async () => {
  await forgetPreview(true); return "Preview discarded. Edit the settings or process another daily.";
});
function confirmation(check, info, roomName) {
  const dialog = $("confirm-dialog"), choices = $("task-choices");
  choices.querySelectorAll("label").forEach(item => item.remove()); choices.hidden = true;
  const create = check.status === "missing_shot", conflict = check.status === "version_exists";
  const revision = check.expected_version_id;
  if (conflict && !revision) throw new Error("The server did not identify this version. Refresh and retry.");
  if (create) {
    $("confirm-title").textContent = "Create shot “" + info.shot + "”?";
    $("confirm-copy").textContent = "Choose the tasks to add in " + roomName + ". The publish task is required.";
    choices.hidden = false;
    for (const name of new Set([info.task,...(check.available_tasks || [])])) {
      const label = document.createElement("label"), box = document.createElement("input");
      box.type = "checkbox"; box.value = name; box.checked = name === info.task; box.disabled = box.checked;
      label.append(box,document.createTextNode(name)); choices.append(label);
    }
    $("accept-confirm").textContent = "Create and publish";
  } else if (conflict) {
    $("confirm-title").textContent = "Overwrite published version?";
    $("confirm-copy").textContent = roomName + " already has " + info.shot + " / " + info.task + " v" + info.version + ". Replace that version with this daily?";
    $("accept-confirm").textContent = "Overwrite and publish";
  } else {
    $("confirm-title").textContent = "Create task “" + info.task + "”?";
    $("confirm-copy").textContent = "Add this task to " + info.shot + " in " + roomName + " and publish the prepared daily.";
    $("accept-confirm").textContent = "Create and publish";
  }
  dialog.returnValue = ""; dialog.showModal(); $("cancel-confirm").focus();
  return new Promise(resolve => {
    dialog.onclose = () => {
      if (dialog.returnValue !== "confirm") return resolve(null);
      if (create) return resolve({create_shot:true,tasks:[...choices.querySelectorAll("input:checked")].map(b => b.value)});
      if (conflict) return resolve({overwrite:true,expected_version_id:revision});
      resolve({tasks:[info.task]});
    };
  });
}
$("cancel-confirm").onclick = () => $("confirm-dialog").close();
$("confirm-form").onsubmit = e => { e.preventDefault(); $("confirm-dialog").close("confirm"); };
$("publish").onclick = () => run("Checking shot and version…", async () => {
  const info = state.preview.metadata, room = $("room").value, roomName = $("room").selectedOptions[0].textContent;
  const check = await call("preflight",{room,metadata:info});
  if (closeRequested) return "Publish canceled.";
  let consent = {};
  if (check.status !== "ready") {
    if (!["missing_shot","missing_task","version_exists"].includes(check.status)) throw new Error("Unexpected publish check. Refresh the room and retry.");
    consent = await confirmation(check,info,roomName);
    if (!consent) return "Publish canceled. The preview is available.";
  }
  notify("Uploading the prepared daily…","busy");
  await call("publish_prepared",{preview_id:state.preview.preview_id,room,...consent});
  const message = info.shot + " / " + info.task + " v" + info.version + " published to " + roomName + ".";
  try { await forgetPreview(); } catch { clearPlayer(); return message + " The local preview could not be removed."; }
  return message;
},true);
window.desktopControl = async (serial, expectedId, command) => {
  const video=$("video");
  let reply;
  try {
    if (state.preview?.preview_id !== expectedId) throw new Error("This preview is not open in the window.");
    switch(command.action) {
      case "play": await video.play(); break;
      case "pause": video.pause(); break;
      case "seek": {
        if (!Number.isFinite(video.duration)) throw new Error("Wait for the video to load before seeking.");
        if (command.seconds > video.duration) throw new Error("Seek position exceeds the duration.");
        if (Math.abs(video.currentTime-command.seconds) > 0.001) {
          await new Promise((resolve,reject)=>{
            const finish=()=>{clearTimeout(timer);video.removeEventListener("seeked",finish);resolve();};
            const timer=setTimeout(()=>{video.removeEventListener("seeked",finish);reject(new Error("Seek timed out."));},5000);
            video.addEventListener("seeked",finish);video.currentTime=command.seconds;
          });
        }
        break;
      }
      case "status": break;
      case "close": if (state.busy && closeBlocked) throw new Error("The publisher is busy."); break;
      default: throw new Error("Unknown playback action.");
    }
    reply={ok:true,result:{current_time:video.currentTime,duration:Number.isFinite(video.duration)?video.duration:null,
      paused:video.paused,ready:state.playable,kind:state.compatibility?"compatibility":"original"}};
  } catch(e) { reply={ok:false,error:e.message}; }
  nativeBridge.postMessage(JSON.stringify({id:0,op:"control_reply",args:{serial,reply}}));
  if (reply.ok && command.action==="close") setTimeout(window.desktopClose,80);
};
for (const [value,name] of Object.entries(codecs)) option(preferences.codec,value,name);
run("Starting publish engine…", async () => {
  state.settings = await call("settings"); summary();
  const launch = await call("launch_input");
  if (launch?.preview_id) {
    const prepared=await call("get_preview",{preview_id:launch.preview_id});
    state.settings={...prepared.settings,last_room:state.settings.last_room || ""};
    summary(); showInput(prepared.input || prepared.metadata.origin_path,prepared.metadata); showPlayer(prepared,true);
  } else if (launch?.input) await inspect(launch.input);
  try { await fetchRooms(); } catch (error) {
    if (!/sign.?in|log.?in|session|credential|auth|token|keychain/i.test(error.message)) throw error;
  }
});
