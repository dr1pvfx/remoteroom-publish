"""Test the assembled runtime with developer tool directories removed from PATH."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

root = Path(sys.argv[1]).resolve()
windows = os.name == "nt"
ext = ".exe" if windows else ""
cli = root / ("remoteroom-publish" + ext)
desktop = root / ("remoteroom-publish-desktop" + ext)
tools = root / "runtime" / "bin"
ffmpeg = tools / ("ffmpeg" + ext)
ffprobe = tools / ("ffprobe" + ext)
assert (tools / ("rr-ocio" + ext)).is_file()
env = os.environ.copy()
env.pop("RR_RUNTIME_DIR", None)
env.pop("LD_LIBRARY_PATH", None)
env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32") if windows else "/usr/bin:/bin"
with tempfile.TemporaryDirectory() as temp:
    tmp = Path(temp)
    env.update(RR_CONFIG_DIR=str(tmp / "config"), RR_PREVIEW_DIR=str(tmp / "cache"))
    def call(*args, parse=False):
        result = subprocess.run(list(map(str, args)), env=env, cwd=tmp, stdout=subprocess.PIPE,
                                check=True, timeout=100)
        return json.loads(result.stdout) if parse else result.stdout

    def enable_webview_diagnostics():
        if not windows:
            return
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = f"--remote-debugging-address=127.0.0.1 --remote-debugging-port={port}"
        return port

    def report_webview(port):
        if port and (node := shutil.which("node")):
            try:
                subprocess.run([node, Path(__file__).with_name("portable-webview-diagnostics.mjs"), str(port)],
                               timeout=8, check=False)
            except subprocess.TimeoutExpired:
                print("WebView2 diagnostic timed out", flush=True)

    gateway = call(tools / ("cloudflared" + ext), "--version").decode().strip()
    assert "cloudflared version" in gateway.lower(), gateway
    print("Verified bundled dev gateway:", gateway, flush=True)
    call(ffmpeg, "-v", "error", "-f", "lavfi", "-i", "color=s=16x16", "-frames:v", "1",
         "-c:v", "libwebp", tmp / "codec-check.webp")
    assert call(ffprobe, "-v", "error", "-print_format", "json", "-show_streams",
                tmp / "codec-check.webp", parse=True)["streams"][0]["codec_name"] == "webp"
    movie = tmp / "seq10_sh010_comp_v001.mp4"
    call(ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=128x72:rate=24",
         "-frames:v", "3", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-color_primaries",
         "bt709", "-colorspace", "bt709", "-color_trc", "bt709", movie)
    print(call(cli, "--version").decode().strip(), flush=True)
    daily = call(cli, "prepare", movie, parse=True)
    output = Path(daily["output"])
    assert hashlib.sha256(output.read_bytes()).hexdigest() == daily["sha256"]
    probe = call(ffprobe, "-v", "error", "-print_format", "json", "-show_streams", "-show_format",
                 output, parse=True)
    stream = next(s for s in probe["streams"] if s["codec_type"] == "video")
    assert (stream["codec_name"], int(stream["nb_frames"])) == ("h264", 3)
    assert os.path.samefile(probe["format"]["tags"]["origin_path"], movie)
    print("Verified three-frame daily, digest and origin_path", flush=True)
    call(cli, "discard-preview", daily["preview_id"])

    sequence = tmp / "seq10_sh010_comp_v002.%04d.exr"
    call(ffmpeg, "-v", "error", "-filter_complex", "testsrc2=size=128x72:rate=24,format=gbrpf32le",
         "-frames:v", "3", "-start_number", "1001", sequence)
    middle = tmp / "seq10_sh010_comp_v002.1002.exr"
    inspected = call(cli, "inspect", middle, parse=True)
    assert (inspected["start_frame"], inspected["end_frame"]) == (1001, 1003)
    assert inspected["detected_input_colorspace"] == inspected["input_colorspace"] == "ACEScg", inspected
    assert inspected["detected_color_source"] == "EXR default (ACEScg)", inspected
    for codec, transfer, profile, expected_trc in [
        ("hevc10", "pq", "Main 10", "smpte2084"), ("hevc10", "hlg", "Main 10", "arib-std-b67"),
        ("prores4444", "pq", "4444", "smpte2084"), ("prores422", "sdr", "Standard", "bt709"),
        ("prores422hq", "hlg", "HQ", "arib-std-b67"), ("prores422lt", "sdr", "LT", "bt709"),
    ]:
        hdr = ["--master-display", "G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50)",
               "--max-cll", "900", "--max-fall", "400"] if transfer == "pq" else []
        override = ["--input-colorspace", "ACES2065-1"] if codec == "hevc10" and transfer == "hlg" else []
        daily = call(cli, "prepare", middle, "--codec", codec, "--transfer", transfer,
                     "--timecode", "01:00:00:00", *hdr, *override, parse=True)
        probe = call(ffprobe, "-v", "error", "-print_format", "json", "-show_streams", "-show_format",
                     daily["output"], parse=True)
        stream = next(s for s in probe["streams"] if s["codec_type"] == "video")
        assert (stream["profile"], stream["color_transfer"], int(stream["nb_frames"])) == (profile, expected_trc, 3)
        assert stream["tags"]["timecode"] == "01:00:00:00"
        tags = probe["format"]["tags"]
        assert os.path.samefile(tags["origin_path"], middle)
        for metadata in (tags, daily["metadata"]):
            selected = override[-1] if override else "ACEScg"
            assert metadata["colorspace"] == metadata["rrcolorspace"] == metadata["input_colorspace"] == selected, metadata
            assert metadata["detected_input_colorspace"] == "ACEScg", metadata
            assert metadata["detected_color_source"] == inspected["detected_color_source"], metadata
            assert metadata["color_source"] == ("manual" if override else inspected["detected_color_source"]), metadata
            assert metadata["output_colorspace"] and metadata["output_colorspace"] != selected, metadata
        assert tags["output_colorspace"] == daily["metadata"]["output_colorspace"]
        if transfer == "pq":
            side_data = {info["side_data_type"] for info in stream["side_data_list"]}
            assert {"Mastering display metadata", "Content light level metadata"} <= side_data
        call(cli, "discard-preview", daily["preview_id"])
        print(f"Verified EXR to {codec} ({transfer}, {profile}), detected ACEScg, selected {selected}, "
              f"output {tags['output_colorspace']}", flush=True)

    diagnostic_port = enable_webview_diagnostics()
    gui = subprocess.Popen([str(desktop)], cwd=tmp, env=env)
    try:
        # First-run browser runtime initialization may take longer on hosted Windows.
        end = time.monotonic() + 55
        while time.monotonic() < end:
            assert gui.poll() is None, "Desktop exited during launch"
            if windows:
                hwnd = ctypes.windll.user32.FindWindowW(None, "remoteroom publish")
                owner = ctypes.c_uint()
                if hwnd:
                    ctypes.windll.user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
                visible = hwnd and owner.value == gui.pid and ctypes.windll.user32.IsWindowVisible(hwnd)
            else:
                visible = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^remoteroom publish$"],
                                         stdout=subprocess.DEVNULL, env=env).returncode == 0
            if visible:
                break
            time.sleep(.25)
        else:
            raise RuntimeError("The installed desktop did not open its window")
        time.sleep(2)
        assert gui.poll() is None
        print("Verified native desktop window", flush=True)
        report_webview(diagnostic_port)
    finally:
        if gui.poll() is None:
            gui.terminate()
            try:
                gui.wait(timeout=5)
            except subprocess.TimeoutExpired:
                gui.kill()
                gui.wait()

    clip = tmp / "seq10_sh010_comp_v003.mp4"
    call(ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=128x72:rate=24",
         "-frames:v", "96", "-c:v", "libx264", "-pix_fmt", "yuv420p",
         "-color_primaries", "bt709", "-colorspace", "bt709", "-color_trc", "bt709", clip)
    receipt = call(cli, "prepare", clip, parse=True)
    preview_id = receipt["preview_id"]
    opened = subprocess.Popen([cli, "open-preview", preview_id], env=env, cwd=tmp, stdout=subprocess.PIPE)
    try:
        raw_window, _ = opened.communicate(timeout=9)
    except subprocess.TimeoutExpired:
        print(f"Waiting for open-preview stdout EOF. CLI exit status: {opened.poll()}", flush=True)
        report_webview(diagnostic_port)
        try:
            raw_window, _ = opened.communicate(timeout=35)
        except subprocess.TimeoutExpired as pending:
            paths = list((Path(env["RR_PREVIEW_DIR"]) / preview_id).glob("window-*.json"))
            print(f"Review descriptors: {len(paths)}, CLI exit status: {opened.poll()}, "
                  f"stdout bytes received: {len(pending.stdout or b'')}", flush=True)
            for path in paths:
                subprocess.run([cli, "control-preview", preview_id, path.stem.removeprefix("window-"), "close"],
                               env=env, cwd=tmp, timeout=10, check=False)
            if opened.poll() is None:
                opened.kill()
            opened.wait(timeout=5)
            raise
    assert opened.returncode == 0, "CLI failed to open the native preview"
    window = json.loads(raw_window)
    print("Verified open-preview exits and closes its captured stdout while the GUI stays open", flush=True)
    def control(action, *args):
        return call(cli, "control-preview", preview_id, window["window_id"], action, *args, parse=True)
    def await_state(predicate, label, timeout=16):
        deadline = time.monotonic() + timeout
        last = None
        while time.monotonic() < deadline:
            try:
                last = control("status")
            except subprocess.CalledProcessError:
                time.sleep(.25)
                continue
            if predicate(last):
                return last
            time.sleep(.2)
        report_webview(diagnostic_port)
        raise AssertionError(f"Native player did not {label}. Last state: {last}")

    try:
        initial = await_state(lambda s: s["ready"] and (s["duration"] or 0) >= 3.9, "load four seconds of video")
        assert initial["kind"] == "original", initial
        started = control("play")
        assert not started["paused"], started
        moving = await_state(lambda s: not s["paused"] and s["current_time"] > .12, "advance decoded video")
        stopped = control("pause")
        assert stopped["paused"] and stopped["current_time"] >= moving["current_time"] - .02, stopped
        time.sleep(.25)
        paused = control("status")
        assert abs(paused["current_time"] - stopped["current_time"]) < .08, paused
        sought = control("seek", "--seconds", "0.04")
        assert sought["ready"] and sought["paused"] and abs(sought["current_time"] - .04) < .04, sought
        print("Verified native playback", json.dumps({"initial":initial, "playing":moving, "paused":paused,
                                                    "seek":sought}, sort_keys=True), flush=True)
    finally:
        try:
            control("close")
        except subprocess.CalledProcessError:
            if windows:
                subprocess.run(["taskkill.exe", "/T", "/PID", str(window["pid"]), "/F"], env=env, check=False)
            else:
                import signal
                try:
                    os.kill(window["pid"], signal.SIGTERM)
                except ProcessLookupError:
                    pass
            raise
    # The window releases its preview descriptor as it closes.
    descriptor = Path(env["RR_PREVIEW_DIR"]) / preview_id / f"window-{window['window_id']}.json"
    deadline = time.monotonic() + 8
    while descriptor.exists() and time.monotonic() < deadline:
        time.sleep(.08)
    assert not descriptor.exists(), "Desktop review window did not close"
    call(cli, "discard-preview", preview_id)

    blender_test = Path(__file__).resolve().parents[1] / "tests" / "blender_exrs.py"
    subprocess.run([sys.executable, blender_test, cli], env=env, cwd=tmp, check=True, timeout=240)
