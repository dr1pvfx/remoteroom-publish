"""Verify the installed publisher against four layouts saved by Blender Cycles."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def verify(cli, profile):
    env = dict(os.environ, RR_CONFIG_DIR=str(profile / "config"), RR_PREVIEW_DIR=str(profile / "cache"))
    env.pop("RR_RUNTIME_DIR", None)
    runtime = cli.parent / "runtime" / "bin"
    suffix = ".exe" if os.name == "nt" else ""
    ffmpeg, ffprobe = (runtime / (name + suffix) for name in ("ffmpeg", "ffprobe"))
    sources = Path(__file__).parent / "fixtures" / "blender"

    def command(*args):
        return subprocess.check_output(args, env=env, timeout=100)

    def call(*args):
        return json.loads(command(cli, *args))

    for version, stereo in ((1, False), (2, False), (3, True), (4, True)):
        src = sources / f"bl010_comp_v{version:03}.1001.exr"
        info = call("inspect", src)
        passes = info["exr_passes"]
        assert len(passes) == (16 if stereo else 8), (src.name, passes)
        assert info["frame_count"] == 2 and info["detected_input_colorspace"] == "Linear Rec.709 (sRGB)", info

        def find_pass(layer, name, eye=""):
            matches = [p for p in passes if layer.lower() in p["label"].lower()
                       and name.lower() in p["label"].lower()
                       and (not eye or p.get("view") == eye)]
            assert len(matches) == 1, (src.name, layer, name, eye, passes)
            return matches[0]

        eye = "left" if stereo else ""
        red = find_pass("ViewLayer", "Combined", eye)
        green = find_pass("Alternate", "Combined", eye)
        assert info["exr_pass"] == red["id"], (src.name, info["exr_pass"], red)
        find_pass("ViewLayer", "Normal", eye)
        find_pass("ViewLayer", "Depth", eye)
        checks = [(red, 0), (green, 1)]
        if stereo:
            checks.append((find_pass("ViewLayer", "Combined", "right"), 0))
        red_eyes = []
        for selected, dominant in checks:
            result = call("prepare", src, "--exr-pass", selected["id"], "--codec", "prores4444")
            try:
                m = result["metadata"]
                assert m["exr_pass"] == selected["id"] and m["input_colorspace"] == info["input_colorspace"], m
                tags = json.loads(command(ffprobe, "-v", "error", "-show_format", "-of", "json", result["output"]))["format"]["tags"]
                assert tags["exr_pass"] == selected["id"] and tags["rrcolorspace"] == m["input_colorspace"], tags
                data = command(ffmpeg, "-v", "error", "-i", result["output"], "-map", "0:v:0",
                               "-f", "rawvideo", "-pix_fmt", "rgba", "-")
                size = 96 * 64 * 4
                assert len(data) == 2 * size and data[:size] != data[size:], src.name
                for offset in (0, size):
                    i = offset + 4 * (32 * 96 + 48)
                    pixel = data[i:i+4]
                    assert pixel[dominant] > pixel[1-dominant] + 30, (src.name, selected, list(pixel))
                    assert pixel[3] > 245 and data[offset + 3] < 10, (src.name, selected, "alpha")
                if stereo and dominant == 0:
                    red_eyes.append(data)
            finally:
                call("discard-preview", result["preview_id"])
        if stereo:
            assert red_eyes[0] != red_eyes[1], "Both stereo selections decoded the same eye"
        print(f"Verified {src.name}: {len(passes)} passes, beauty selection, color, alpha and frame order.", flush=True)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        verify(Path(sys.argv[1]).resolve(), Path(work))
