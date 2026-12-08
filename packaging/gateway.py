"""Stage the pinned Cloudflare Access client used by this dev canary."""
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile

version = "2026.12.0"
packages = {
    ("Darwin","arm64"): ("cloudflared-darwin-arm64.tgz","898c3fbb9660b56c1badc03e9cb978e9c503c206dc9ce611126da681de726d60"),
    ("Linux","x86_64"): ("cloudflared-linux-amd64","55a73f40dfac9bee4a3bde83d8e8ff9364ba35816c4921adca949dc4fb9ba3ef"),
    ("Windows","amd64"): ("cloudflared-windows-amd64.exe","d0e5ea55d46d0d28e5b55029f5a960b08751594634eb75e43652aeeb0082bcba"),
}
system = platform.system()
machine = platform.machine().lower()
asset, digest = packages[(system,machine)]
bin_dir, notices = map(Path,sys.argv[1:])
bin_dir.mkdir(parents=True,exist_ok=True)
notices = notices/"cloudflared"
notices.mkdir(parents=True,exist_ok=True)

def download(url,dest,want):
    subprocess.run(["curl.exe" if system=="Windows" else "curl","--fail","--location","--silent","--show-error","--retry","3","--output",str(dest),url],check=True)
    with dest.open("rb") as f:
        h=hashlib.sha256()
        for part in iter(lambda: f.read(1024*1024),b""):
            h.update(part)
    if h.hexdigest()!=want:
        raise SystemExit("Incorrect digest for "+dest.name)

binary=bin_dir/("cloudflared.exe" if system=="Windows" else "cloudflared")
with tempfile.TemporaryDirectory(dir=os.environ.get("RR_PACKAGING_TEMP")) as work:
    archive=Path(work)/asset
    download(f"https://github.com/cloudflare/cloudflared/releases/download/{version}/{asset}",archive,digest)
    if asset.endswith(".tgz"):
        with tarfile.open(archive) as tar:
            members=[member for member in tar.getmembers() if member.isfile() and Path(member.name).name=="cloudflared"]
            if len(members)!=1:
                raise SystemExit("Missing cloudflared executable in distribution")
            with tar.extractfile(members[0]) as src, binary.open("wb") as target:
                shutil.copyfileobj(src,target)
    else:
        shutil.copyfile(archive,binary)
binary.chmod(0o755)
download(f"https://raw.githubusercontent.com/cloudflare/cloudflared/{version}/LICENSE",notices/"LICENSE",
         "58d1e17ffe5109a7ae296caafcadfdbe6a7d176f0bc4ab01e12a689b0499d8bd")
(notices/"SOURCE.txt").write_text(f"Cloudflare cloudflared {version}\nhttps://github.com/cloudflare/cloudflared/tree/{version}\nUpstream binary SHA-256: {digest}\n")
subprocess.run([str(binary.resolve()),"--version"],check=True)

