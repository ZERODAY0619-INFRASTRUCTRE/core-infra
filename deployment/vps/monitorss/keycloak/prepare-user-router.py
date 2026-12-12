"""Adapt the pinned user-feeds HTTP listener without altering its request handlers."""

import hashlib
from pathlib import Path
import re
import subprocess
import sys

IMAGES = Path(__file__).resolve().parents[1] / "compose.images.yml"
SOURCE = "1140d5e87348c6568bef22ef053bb3fb23448e08af0e4fe9387c49d8b83e8137"


def main():
    image, = set(re.findall(
        r"^    image: (ghcr\.io/synzen/monitorss-user-feeds@sha256:[a-f0-9]{64})$",
        IMAGES.read_text(), re.MULTILINE,
    ))
    source = subprocess.check_output([
        "docker", "run", "--rm", "--pull=never", "--read-only", "--network", "none",
        "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--entrypoint", "cat",
        image, "/usr/src/app/dist/src/http/server.js",
    ], timeout=30)
    listener = b'await app.listen({ port, host: "0.0.0.0" });'
    if hashlib.sha256(source).hexdigest() != SOURCE or source.count(listener) != 1:
        raise ValueError("Review the user-feeds listener for the new upstream image")
    # Only the private API instance uses this module. A numeric port must not open a listener.
    unix = (b'if (typeof port !== "string" || !port.startsWith("/")) '
            b'throw Error("Expected a Unix socket path");\n    await app.listen({ path: port });')
    sys.stdout.buffer.write(source.replace(listener, unix))


if __name__ == "__main__":
    main()
