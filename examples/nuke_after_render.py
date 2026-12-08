"""Run from Nuke's Script Editor to register a callback for the selected Write node.

Set RR_PUBLISH_ROOM to a room ID. Set RR_PUBLISH_CLI if the CLI is outside PATH.
Sign in with the CLI once using the same operating system account as Nuke.
"""
import os
import subprocess

import nuke


def register(write_node, preset=None):
    if write_node.Class() != "Write":
        raise ValueError("Select a Write node")
    room = os.environ["RR_PUBLISH_ROOM"]
    binary = os.environ.get("RR_PUBLISH_CLI", "remoteroom-publish")
    target = write_node.fullName()

    def after_render():
        node = nuke.thisNode()
        if node.fullName() != target:
            return
        # Keep the frame token. The publisher resolves %04d and #### sequences.
        path = nuke.filename(node)
        cmd = [binary, "publish", path, "--room", room]
        if preset:
            cmd.extend(["--pipe", os.fspath(preset)])
        result = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if result.returncode:
            raise RuntimeError(result.stderr.strip() or "remoteroom publish failed")
        nuke.tprint(result.stdout.strip())

    nuke.addAfterRender(after_render, nodeClass="Write")
    return after_render

