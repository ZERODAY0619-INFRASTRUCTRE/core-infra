"""Check the final production Compose model before replacing PCPM containers."""
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
OVERLAYS = (Path("/etc/netguard/cpm-verified-managers.compose.json"),
            Path("/etc/tomori-container-names/cpm.json"))


def check_native_sni(services, approved, image_id):
    web = services["pcpm-web"]
    tag = approved["pcpm-web"]["container_name"].removeprefix("cpm-pcpm-web-")
    if (web["image"] != "localhost/tomori/ingressi:" + tag
            or web["container_name"] != approved["pcpm-web"]["container_name"]
            or image_id != approved["pcpm-web"]["image"]):
        raise ValueError("PCPM manager differs from the approved native SNI image")
    expected, = approved["pcpm-caddy"]["volumes"]
    mounts = [v for v in services["pcpm-caddy"]["volumes"] if v["target"] == expected["target"]]
    if len(mounts) != 1 or mounts[0]["type"] != "bind" or mounts[0]["source"] != expected["source"]:
        raise ValueError("Missing Vaultwarden native socket directory")
    if not mounts[0].get("read_only") or mounts[0].get("bind", {}).get("create_host_path"):
        raise ValueError("Unsafe Vaultwarden native socket mount")


def main():
    approved = json.loads(Path("/opt/vaultwarden/config/pcpm-native.json").read_bytes())["services"]
    files = [ROOT / "compose.yaml", ROOT / "compose.release.yaml",
             *(path for path in OVERLAYS if path.is_file())]
    docker = ["/usr/bin/docker", "--host", "unix:///run/docker.sock"]
    command = [*docker, "compose", "-p", "cpm", "--env-file", str(ROOT / ".env")]
    for path in files:
        command.extend(["-f", str(path)])
    model = json.loads(subprocess.check_output([*command, "config", "--format", "json"]))
    image = model["services"]["pcpm-web"]["image"]
    image_id = subprocess.check_output([*docker, "image", "inspect", "--format", "{{.Id}}", "--", image],
                                       text=True).strip()
    check_native_sni(model["services"], approved, image_id)
    print("PASS: PCPM native SNI image and socket mount")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Native SNI preflight failed: {error}")
