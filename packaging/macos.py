"""Build a relocatable Apple Silicon canary from the verified native binaries."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess

parser = argparse.ArgumentParser()
for name in ("binaries", "ffmpeg", "ocio_helper", "output"):
    parser.add_argument("--" + name.replace("_", "-"), type=Path, required=True)
args = parser.parse_args()
out = args.output.resolve()
out.mkdir(parents=True, exist_ok=True)
app = out / "remoteroom publish.app"
if app.exists():
    raise SystemExit("Package staging directory already exists")
contents = app / "Contents"
mac = contents / "MacOS"
runtime = mac / "runtime"
bin_dir = runtime / "bin"
lib = runtime / "lib"
licenses = contents / "Resources" / "licenses"
for path in (bin_dir, lib, licenses):
    path.mkdir(parents=True, exist_ok=True)
plist = dict(CFBundleExecutable="remoteroom-publish-desktop", CFBundleIdentifier="io.remoteroom.publish",
             CFBundlePackageType="APPL", CFBundleDisplayName="remoteroom publish", CFBundleShortVersionString="0.1.0",
             CFBundleVersion="1", LSMinimumSystemVersion="13.0", NSHighResolutionCapable=True)
(contents / "Info.plist").write_bytes(plistlib.dumps(plist))
def install(src, dst):
    shutil.copy2(src, dst)
    dst.chmod(0o755)
for name in ("remoteroom-publish", "remoteroom-publish-desktop"):
    install(args.binaries / name, mac / name)
for name in ("ffmpeg", "ffprobe"):
    install(args.ffmpeg / "bin" / name, bin_dir / name)
install(args.ocio_helper, bin_dir / "rr-ocio")
seen = set()
formulas = set()

def relocate(path):
    if path in seen:
        return
    seen.add(path)
    refs = subprocess.check_output(["otool", "-L", str(path)], text=True).splitlines()[1:]
    is_lib = path.parent == lib
    fixes = ["-id", "@rpath/" + path.name] if is_lib else []
    for line in refs[1 if is_lib else 0:]:
        ref = line.strip().split(" (compatibility")[0]
        if ref.startswith(("/usr/lib/", "/System/Library/")):
            continue
        src = Path(ref)
        if not src.is_absolute() or not src.is_file():
            raise SystemExit(f"Unresolved dependency {path.name}: {ref}")
        target = lib / src.name
        if not target.exists():
            install(src, target)
            parts = src.resolve().parts
            if "Cellar" in parts:
                formulas.add(Path(*parts[:parts.index("Cellar")+3]))
        fixes += ["-change", ref, "@loader_path/" + os.path.relpath(target, path.parent)]
        relocate(target)
    if fixes:
        subprocess.run(["install_name_tool", *fixes, str(path)], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", str(path)], check=True)

for path in (*bin_dir.iterdir(), *[mac / name for name in ("remoteroom-publish", "remoteroom-publish-desktop")]):
    relocate(path)
for formula in sorted(formulas):
    dest = licenses / formula.parent.name
    dest.mkdir(exist_ok=True)
    for file in formula.iterdir():
        if file.is_file() and re.match("COPYING|LICEN[CS]E|NOTICE|PATENTS|sbom.spdx.json", file.name, re.I):
            shutil.copy(file, dest)
    for recipe in (formula / ".brew").glob("*.rb"):
        shutil.copy(recipe, dest)
source = args.ffmpeg / "share/source"
if source.is_dir():
    shutil.copytree(source, licenses / "ffmpeg")
else:
    raise SystemExit("FFmpeg corresponding source and license files are required")
shutil.copy(Path(__file__).parent / "build-ffmpeg.sh", licenses / "ffmpeg")
subprocess.run(["codesign", "--force", "--sign", "-", str(app)], check=True)
subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
archive = out / "remoteroom-publish-macos-arm64.zip"
subprocess.run(["ditto","-c","-k","--keepParent",str(app),str(archive)],check=True)
print(archive, hashlib.sha256(archive.read_bytes()).hexdigest())

