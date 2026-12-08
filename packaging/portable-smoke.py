"""Test the assembled runtime with developer tool directories removed from PATH."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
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
    finally:
        if gui.poll() is None:
            gui.terminate()
            try:
                gui.wait(timeout=5)
            except subprocess.TimeoutExpired:
                gui.kill()
                gui.wait()
