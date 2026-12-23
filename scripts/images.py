"""Resolve local build targets from the public Compose model without reading runtime settings."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
COMPONENTS = {
    "web": "icpm-web",
    "caddy": "icpm-caddy",
    "anubis": "pcpm-anubis",
    "netguard": "icpm-web-net",
    "clickhouse": "icpm-clickhouse",
    "geoipupdate": "icpm-geoipupdate",
}
TAG = re.compile(r"[0-9]+(?:\.[0-9]+){1,3}-[a-z][a-z0-9]*(?:-[a-z0-9]+)*")


def compose(*overlays):
    files = [arg for name in ("compose.yaml", *overlays) for arg in ("-f", str(ROOT / name))]
    # Neither a site .env nor an inherited image override may redirect a build.
    env = {key: os.environ[key] for key in ("HOME", "PATH", "DOCKER_CONFIG") if key in os.environ}
    return json.loads(subprocess.check_output([
        "docker", "compose", "--env-file", str(ROOT / ".env.example"), *files,
        "--profile", "*", "config", "--no-env-resolution", "--format", "json",
    ], cwd=ROOT, env=env))


def check_names(model):
    seen = set()
    for role, service in model["services"].items():
        name = service.get("container_name", "")
        if not name.startswith(model["name"] + "-") or name in seen:
            raise ValueError(f"{role}: expected a unique project-scoped container name")
        seen.add(name)
        image = service["image"]
        if "@sha256:" in image:
            if not re.search("-" + TAG.pattern + "$", name):
                raise ValueError(f"{role}: missing version-flavor on a digest-pinned service")
            continue
        tag = image.rsplit(":", 1)[-1]
        if not TAG.fullmatch(tag) or not name.endswith("-" + tag):
            raise ValueError(f"{role}: match the container name and image tag using version-flavor")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("component", choices=[*COMPONENTS, "continuum-adaptive"])
    parser.add_argument("--revision", type=int, help="Positive revision for continuum-adaptive")
    args = parser.parse_args()
    if args.component == "continuum-adaptive":
        import tomllib

        if not args.revision or args.revision < 1:
            parser.error("continuum-adaptive requires a positive --revision")
        manifest = ROOT / "deployment/continuum-router/adaptive/Cargo.toml"
        version = tomllib.loads(manifest.read_text())["package"]["version"]
        tag = f"{version}-rust-r{args.revision}"
        if not TAG.fullmatch(tag):
            parser.error("Invalid adaptive version-flavor tag")
        print(f"localhost/tomori/continuum-adaptive:{tag}")
        return
    if args.revision is not None:
        parser.error("--revision only applies to continuum-adaptive")
    model = compose()
    check_names(model)
    image = model["services"][COMPONENTS[args.component]]["image"]
    if not image.startswith("localhost/tomori/"):
        parser.error("Build targets must be local images")
    print(image)


if __name__ == "__main__":
    main()
