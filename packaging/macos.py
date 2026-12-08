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
import sys
import tempfile

parser = argparse.ArgumentParser()
for name in ("binaries", "ffmpeg", "ocio_helper", "output"):
    parser.add_argument("--" + name.replace("_", "-"), type=Path, required=True)
parser.add_argument("--xz-library", type=Path, help="liblzma built for the target macOS deployment floor")
parser.add_argument("--sign-identity", default="-", help="Developer ID Application identity, or - for ad hoc")
parser.add_argument("--codec-sources", type=Path, required=True, help="Verified codec source archives")
args = parser.parse_args()
identity=args.sign_identity
def sign(path):
    flags=[] if identity=="-" else ["--timestamp","--options","runtime"]
    subprocess.run(["codesign","--force","--sign",identity,*flags,str(path)],check=True)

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
subprocess.run([sys.executable,str(Path(__file__).with_name("gateway.py")),str(bin_dir),str(licenses)],check=True)
seen = set()
formulas = set()

def relocate(path, original=None):
    original=(original or path).resolve()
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
        if ref.startswith("@loader_path/"):
            src=original.parent / ref.removeprefix("@loader_path/")
        if ref.startswith("@rpath/"):
            leaf=ref.removeprefix("@rpath/")
            load_commands=subprocess.check_output(["otool","-l",str(original)],text=True)
            search=re.findall(r"cmd LC_RPATH\s+cmdsize \d+\s+path (.*?) \(offset",load_commands)
            candidates=[Path(r.replace("@loader_path",str(original.parent)))/leaf for r in search]+[original.parent/leaf]
            src=next((x for x in candidates if x.is_file()),src)
        if not src.is_absolute() or not src.is_file():
            raise SystemExit(f"Unresolved dependency {path.name}: {ref}")
        target = lib / src.name
        if not target.exists():
            replacement=args.xz_library if src.name=="liblzma.5.dylib" and args.xz_library else src
            install(replacement, target)
            parts = src.resolve().parts
            if "Cellar" in parts:
                formulas.add(Path(*parts[:parts.index("Cellar")+3]))
        fixes += ["-change", ref, "@loader_path/" + os.path.relpath(target, path.parent)]
        relocate(target,src)
    if fixes:
        subprocess.run(["install_name_tool", *fixes, str(path)], check=True)
    sign(path)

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
if args.xz_library:
    xz=args.codec_sources/"xz-5.8.4.tar.gz"
    if hashlib.sha256(xz.read_bytes()).hexdigest()!="0014c7886930454fe8bd4228665b51af55eeae560ea135c9c4cd33f55b2591d9":
        raise SystemExit("Incorrect xz source")
    shutil.copy(xz,licenses/"ffmpeg")
    shutil.copy(Path(__file__).with_name("macos-sources.sh"),licenses/"ffmpeg")
for name, checksum in (
    ("x264-b35605a.tar.gz", "cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9"),
    ("x265_4.2.tar.gz", "40b1ea0453e0309f0eba934e0ddf533f8f6295966679e8894e8f1c1c8d5e1210"),
):
    source_file=args.codec_sources/name
    if hashlib.sha256(source_file.read_bytes()).hexdigest()!=checksum:
        raise SystemExit("Incorrect corresponding source: "+name)
    shutil.copy(source_file,licenses/"ffmpeg")
subprocess.run(["python3",str(Path(__file__).with_name("portable-licenses.py")),str(licenses),"aarch64-apple-darwin"],check=True)
versions=[]
for binary in seen:
    info=subprocess.check_output(["xcrun","vtool","-show-build",str(binary)],text=True)
    versions.extend(tuple(map(int,v.split("."))) for v in re.findall(r"^\s*minos ([0-9.]+)",info,re.M))
plist["LSMinimumSystemVersion"]=".".join(map(str,max(versions)))
print("Minimum macOS version:",plist["LSMinimumSystemVersion"],flush=True)
icon=Path(__file__).parent / "icon.png"
with tempfile.TemporaryDirectory() as work:
    iconset=Path(work)/"Publisher.iconset"
    iconset.mkdir()
    for size in (16,32,128,256,512):
        for factor in (1,2):
            name="icon_%sx%s%s.png"%(size,size,"@2x" if factor==2 else "")
            subprocess.run(["sips","-s","format","png","-z",str(size*factor),str(size*factor),str(icon),"--out",str(iconset/name)],check=True,stdout=subprocess.DEVNULL)
    subprocess.run(["iconutil","-c","icns",str(iconset),"-o",str(contents/"Resources"/"Publisher.icns")],check=True)
plist["CFBundleIconFile"]="Publisher.icns"
(contents/"Info.plist").write_bytes(plistlib.dumps(plist))
sign(app)
subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
archive = out / "remoteroom-publish-macos-arm64.zip"
subprocess.run(["ditto","-c","-k","--keepParent",str(app),str(archive)],check=True)
print(archive, hashlib.sha256(archive.read_bytes()).hexdigest())

