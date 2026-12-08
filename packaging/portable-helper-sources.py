"""Replace the helper source while retaining the exact original native source archives."""
from contextlib import nullcontext
from pathlib import Path
import sys
import tarfile

inbox, dist = map(Path, sys.argv[1:3])
platform = sys.argv[3]
assert platform in {"linux", "windows"}
directory = f"remoteroom-publish-{platform}-x64-sources"
filename = directory + ".tar.gz"
target = dist / filename
with tarfile.open(inbox / filename, "r:gz") as previous, tarfile.open(target, "w:gz", compresslevel=4) as output:
    for member in previous:
        name = member.name.removeprefix("./").rstrip("/")
        if name == f"{directory}/helper" or name.startswith(f"{directory}/helper/"):
            continue
        if name == f"{directory}/portable-relink-{platform}.sh":
            continue
        with previous.extractfile(member) if member.isfile() else nullcontext(None) as data:
            output.addfile(member, data)
    output.add(Path("crates/media/native"), arcname=f"{directory}/helper")
    recipe = Path(f"packaging/portable-relink-{platform}.sh")
    output.add(recipe, arcname=f"{directory}/{recipe.name}")
