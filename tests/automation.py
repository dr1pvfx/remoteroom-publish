"""Exercise the installed CLI, MCP, local HTTP API and the two-step QC contract.

Usage: python3 tests/automation.py /path/to/remoteroom-publish
The adjacent runtime must contain the three packaged media tools.
"""
import hashlib
import json
import os
from pathlib import Path
import secrets
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

cli = Path(sys.argv[1]).resolve()
ffmpeg = cli.parent / "runtime/bin" / ("ffmpeg.exe" if os.name == "nt" else "ffmpeg")
with tempfile.TemporaryDirectory() as work:
    root = Path(work)
    token = secrets.token_hex(32)
    env = dict(os.environ, RR_CONFIG_DIR=str(root/"config"),
               RR_PREVIEW_DIR=str(root/"cache"), RR_LOCAL_API_TOKEN=token)
    for var in ("RR_ACCESS_TOKEN", "RR_RUNTIME_DIR", "RR_DEV_ACCESS_TOKEN_FILE", "DYLD_LIBRARY_PATH", "LD_LIBRARY_PATH"):
        env.pop(var, None)

    def call(op, args, expect=True):
        proc = subprocess.run([cli, "call", op], input=json.dumps(args), capture_output=True, env=env, text=True, timeout=30)
        value = json.loads(proc.stdout)
        assert value["ok"] is expect and (proc.returncode == 0) is expect, value
        return value.get("result") if expect else value["error"]

    src = root/"sq010_sh020_comp_v003.1001.exr"
    subprocess.run([ffmpeg, "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=24",
                    "-frames:v", "3", "-c:v", "exr", "-pix_fmt", "gbrpf32le", "-threads", "1",
                    "-start_number", "1001", str(root/"sq010_sh020_comp_v003.%04d.exr")], env=env, check=True)
    preset = root/"show.pipe"
    defaults = call("settings", {})
    call("configure", {"last_room": "local-test-room", "hdr": {"max_cll": 1000, "max_fall": 400}})
    call("save_pipe", {"path": str(preset), "settings": {"hdr": {}}})
    loaded = call("load_pipe", {"path": str(preset)})
    assert loaded["hdr"] == {} and loaded["last_room"] == "local-test-room"
    assert "last_room" not in json.loads(preset.read_text())["settings"]
    call("configure", {"hdr": {}})
    inspected = call("inspect", {"input": str(src)})
    assert [inspected[k] for k in ("shot","task","version","start_frame","end_frame")] == ["sq010_sh020","comp",3,1001,1003]
    assert inspected["input_colorspace"] == inspected["detected_input_colorspace"] == "ACEScg"
    corrected = call("inspect", {"input": str(src), "metadata": {
        "input_colorspace": "ACES2065-1", "detected_input_colorspace": "incorrect",
        "detected_color_source": "incorrect", "colorspace": "incorrect",
    }})
    assert corrected["input_colorspace"] == corrected["colorspace"] == "ACES2065-1"
    assert corrected["detected_input_colorspace"] == "ACEScg"
    assert corrected["detected_color_source"] == inspected["detected_color_source"]
    assert corrected["color_source"] != corrected["detected_color_source"]
    prepared = call("prepare", {"input": str(src), "metadata": {"task": "lighting"}})
    preview_id = prepared["preview_id"]
    output = Path(prepared["output"])
    assert "lighting_v003" in output.name
    metadata = prepared["metadata"]
    assert metadata["colorspace"] == metadata["detected_input_colorspace"] == "ACEScg"
    assert metadata["output_colorspace"] != metadata["colorspace"]
    assert hashlib.sha256(output.read_bytes()).hexdigest() == prepared["sha256"]
    src.unlink()
    record = call("get_preview", {"preview_id":preview_id})
    assert record["metadata"]["task"] == "lighting" and record["sha256"] == prepared["sha256"]
    data=bytearray(output.read_bytes())
    data[-1] ^= 0x80  # A size check alone cannot detect this edit.
    output.write_bytes(data)
    error = call("publish_prepared", {"preview_id":preview_id,"room":"local-test-room"}, False)
    assert "changed after rendering" in error
    call("discard_preview", {"preview_id":preview_id})
    assert not output.exists()
    assert "Invalid preview ID" in call("get_preview", {"preview_id":"../bad"}, False)
    print("PASS  preset round-trip, sequence inspection, prepared file integrity and discard")

    proc = subprocess.Popen([cli,"mcp"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=env)
    blender = Path(__file__).resolve().parent / "fixtures/blender/bl010_comp_v003.1001.exr"
    try:
        index = 0
        def rpc(method, params=None):
            global index
            index += 1
            proc.stdin.write(json.dumps({"jsonrpc":"2.0","id":index,"method":method,"params":params or {}})+"\n")
            proc.stdin.flush()
            value=json.loads(proc.stdout.readline())
            assert value["id"] == index
            return value["result"]
        assert rpc("initialize",{"protocolVersion":"2025-11-25"})["capabilities"]["tools"] == {}
        names={tool["name"] for tool in rpc("tools/list")["tools"]}
        assert {"open_preview","control_preview","prepare","publish_prepared","settings"} <= names
        result=rpc("tools/call",{"name":"settings","arguments":{}})
        assert result["structuredContent"]["last_room"] == "local-test-room"
        inspected = rpc("tools/call", {"name":"inspect","arguments":{"input":str(blender)}})["structuredContent"]
        alternate = next(p for p in inspected["exr_passes"] if "Alternate.Combined" in p["label"] and p["view"] == "right")
        samples=[]
        for _ in range(100):
            start=time.perf_counter_ns()
            assert rpc("ping") == {}
            samples.append((time.perf_counter_ns()-start)/1000)
        print(f"PASS  MCP handshake, discovery, structured response and 100 persistent pings (median {statistics.median(samples):.0f} µs)")
    finally:
        proc.stdin.close()
        proc.wait(timeout=10)

    api=subprocess.Popen([cli,"serve","--port","0"],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,env=env,text=True)
    try:
        address=api.stderr.readline().strip().split()[-1]
        assert address.startswith("http://127.0.0.1:")
        def http(secret, origin=False, operation="settings", arguments=None):
            headers={"Authorization":"Bearer "+secret,"Content-Type":"application/json"}
            if origin: headers["Origin"]="http://example.test"
            req=urllib.request.Request(address+"/v1/"+operation, data=json.dumps(arguments or {}).encode(),headers=headers)
            try:
                with urllib.request.urlopen(req,timeout=5) as reply:
                    return reply.status,json.load(reply)
            except urllib.error.HTTPError as error:
                return error.code,{}
        assert http("wrong")[0] == 401
        assert http(token, True)[0] == 401
        status,result=http(token)
        assert status == 200 and result["result"]["codec"] == defaults["codec"]
        status,result=http(token, operation="prepare", arguments={
            "input":str(blender),"metadata":{"exr_pass":alternate["id"]}
        })
        assert status == 200, result
        prepared=result["result"]
        assert prepared["metadata"]["exr_pass"] == alternate["id"]
        assert prepared["metadata"]["colorspace"] == inspected["detected_input_colorspace"]
        call("discard_preview", {"preview_id":prepared["preview_id"]})
        print("PASS  authenticated loopback HTTP and browser-origin rejection")
        print("PASS  selected the Blender right-eye beauty through MCP and prepared it through HTTP")
    finally:
        api.terminate()
        api.wait(timeout=10)

