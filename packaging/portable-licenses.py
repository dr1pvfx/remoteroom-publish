"""Collect notices for the resolved Rust dependency graph and this release."""
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

output = Path(sys.argv[1])
output.mkdir(parents=True, exist_ok=True)
target = sys.argv[2]
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", target]
))
index = []
for package in metadata["packages"]:
    if package["source"] is None:
        continue
    root = Path(package["manifest_path"]).parent
    dest = output / "rust" / (package["name"] + "-" + package["version"])
    notice_files = [f for f in root.iterdir()
                    if f.is_file() and re.match(r"^(licen[cs]e|copying|notice|copyright|unlicense)", f.name, re.I)]
    if package.get("license_file"):
        notice_files.append(root / package["license_file"])
    for f in set(notice_files):
        dest.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(f, dest / f.name)
    index.append({"name": package["name"], "version": package["version"], "license": package["license"],
                  "repository": package["repository"], "notices": sorted({f.name for f in notice_files})})

(output / "rust-packages.json").write_text(json.dumps(index, indent=2) + "\n")
for item in Path(".").glob("LICENSE*"):
    if item.is_file():
        shutil.copyfile(item, output / item.name)
