"""Recreate the private build inputs from the reviewed MonitoRSS frontend."""

import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parent
IMAGES = ROOT.parents[1] / "deployment/vps/monitorss/compose.images.yml"
MANIFEST = "b0aed2f0501501d274f751d76166c5d5e5b359bfac98d7a8c46fa75ddf9bb8ed"


def read_frontend():
    image, = set(re.findall(
        r"^    image: (ghcr\.io/synzen/monitorss-monolith@sha256:[a-f0-9]{64})$",
        IMAGES.read_text(), re.MULTILINE,
    ))
    archive = subprocess.check_output([
        "docker", "run", "--rm", "--pull=never", "--read-only", "--network", "none",
        "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--entrypoint", "tar",
        image, "-c", "-C", "/usr/src/backend-api/client/dist/assets", ".",
    ], timeout=30)
    files = {}
    with tarfile.open(fileobj=io.BytesIO(archive)) as package:
        for entry in package:
            if entry.isdir() or entry.name.endswith(".map"):
                continue
            name = entry.name.removeprefix("./")
            if (not entry.isfile() or name in files or not re.fullmatch(
                    r"[\w-]+-[\w-]{6,}\.(?:js|css|ico)", name, re.ASCII)):
                raise ValueError("Unexpected frontend archive member")
            files[name] = package.extractfile(entry).read()
    return files


def pack(files):
    # Authenticate the uncompressed files independently of the local gzip implementation.
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in files.items()}
    digest = hashlib.sha256(json.dumps(hashes, sort_keys=True).encode()).hexdigest()
    if len(files) != 22 or digest != MANIFEST:
        raise ValueError("Review the frontend, document CSP and asset manifest together")
    packed = bytearray()
    index = {}
    for name, data in sorted(files.items()):
        compressed = gzip.compress(data, compresslevel=9, mtime=0)
        index["/assets/" + name] = [len(packed), len(compressed), len(data)]
        packed.extend(compressed)
    if len(packed) >= 2 * 1024 * 1024:
        raise ValueError("Frontend exceeds the bundle budget")
    return packed, index


def main():
    packed, index = pack(read_frontend())
    destination = ROOT / "assets"
    destination.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination) as directory:
        work = Path(directory)
        (work / "stock-ui.bin").write_bytes(packed)
        (work / "index.json").write_text(json.dumps(index, indent=2) + "\n")
        for name in ("stock-ui.bin", "index.json"):
            (work / name).replace(destination / name)
    print(f"Verified {len(index)} frontend files, {len(packed)} compressed bytes")


if __name__ == "__main__":
    main()
