"""Preview or apply a private release plan without recreating containers."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from images import ROOT, TAG


def display_rule(container, name, image, keep_name=False):
    """Bind a readable local tag to one name and its verified image identity."""
    actual = container["Name"].removeprefix("/") if keep_name else name
    component, separator, tag = image.partition(":")
    if not separator or not re.fullmatch(r"localhost/tomori/[a-z][a-z0-9-]*", component):
        raise ValueError("Expected a local image alias")
    if not TAG.fullmatch(tag) or not name.endswith("-" + tag):
        raise ValueError("The image and name must end in the same version-flavor")
    if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)+", name.removesuffix("-" + tag)):
        raise ValueError("Expected a project and role before the release tag")
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", actual):
        raise ValueError("Invalid Docker name")

    # The CLI can show a short ID, a full ID or a digest reference. Compose
    # also records the image ID or the platform manifest in its image label.
    iid = container["Image"]
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", iid):
        raise ValueError("Invalid image ID")
    values = [iid, iid[7:], iid[7:19]]
    source = container["Config"]["Image"]
    if re.fullmatch(r"[a-zA-Z0-9._/:-]+@sha256:[0-9a-f]{64}", source):
        values.append(source)
    checks = [f'(eq .Image "{value}")' for value in values]
    label = (container["Config"].get("Labels") or {}).get("com.docker.compose.image")
    manifest = (container.get("ImageManifestDescriptor") or {}).get("digest")
    if label in (iid, manifest) and label and re.fullmatch(r"sha256:[0-9a-f]{64}", label):
        checks.append(f'(eq (.Label "com.docker.compose.image") "{label}")')
    condition = f'and (eq .Names "{actual}") (or {" ".join(checks)})'
    return condition, image, name if actual != name else None


def ps_format(rules):
    """Keep native columns and fall back to Docker's values on any mismatch."""
    def column(index, fallback):
        parts = []
        for rule in sorted(rules):
            if rule[index]:
                prefix = "{{else if " if parts else "{{if "
                suffix = " ({{.Names}})" if index == 2 else ""
                parts.append(prefix + rule[0] + "}}" + rule[index] + suffix)
        if not parts:
            return fallback
        return "".join(parts) + "{{else}}" + fallback + "{{end}}"

    return "table " + "\t".join([
        "{{.ID}}", column(1, "{{.Image}}"), "{{.Command}}", "{{.RunningFor}}",
        "{{.Status}}", "{{.Ports}}", column(2, "{{.Names}}"),
    ])


def docker(*args):
    # CLI errors can include private references. Keep them out of public logs.
    return subprocess.run(["docker", *args], capture_output=True, text=True, check=True).stdout


def snapshot(identifier, *, prepare=False):
    item, = json.loads(docker("container", "inspect", identifier))
    state = item["State"]
    if prepare and item["Id"] == identifier and state.get("Status") == "created":
        return item
    if item["Id"] != identifier or not state["Running"] or state.get("Paused") or state.get("Restarting"):
        raise ValueError("Expected the specified running container")
    if state.get("Health", {}).get("Status", "healthy") != "healthy":
        raise ValueError("Wait for a healthy container")
    return item


def identity(item):
    networks = item["NetworkSettings"]["Networks"]
    return (item["Id"], item["Image"], item["Config"]["Image"], item["RestartCount"],
            item["State"]["Pid"], item["State"]["StartedAt"], item["Mounts"],
            {k: (v["EndpointID"], v["IPAddress"], v.get("GlobalIPv6Address")) for k, v in networks.items()})


def plan_entries(plan, *, prepare=False):
    if not isinstance(plan, list) or not plan:
        raise ValueError("Supply a nonempty list")
    occupied = set(docker("ps", "-a", "--format", "{{.Names}}").splitlines())
    seen, names, tags = set(), set(), {}
    entries = []
    for row in plan:
        if not isinstance(row, dict) or set(row) - {"id", "image_id", "name", "tag", "keep_name"}:
            raise ValueError("Invalid plan entry")
        cid, iid, name, tag = (row[key] for key in ("id", "image_id", "name", "tag"))
        keep = row.get("keep_name", False)
        if not re.fullmatch("[0-9a-f]{64}", cid) or not isinstance(keep, bool):
            raise ValueError("Expected a full container ID and a boolean keep_name")
        item = snapshot(cid, prepare=prepare)
        rule = display_rule(item, name, tag, keep)
        old = item["Name"][1:]
        if cid in seen or name in names or (name != old and name in occupied):
            raise ValueError("Duplicate target or occupied name")
        if iid != item["Image"] or tags.setdefault(tag, iid) != iid:
            raise ValueError("The reviewed image identity does not match the requested alias")
        if prepare and not keep and old != name:
            raise ValueError("Set container_name in Compose before preparing the display")
        if not keep and old != name:
            for endpoint in item["NetworkSettings"]["Networks"].values():
                if old in (endpoint.get("DNSNames") or []) and old not in (endpoint.get("Aliases") or []):
                    raise ValueError("Rename would remove a DNS name. Preserve it with keep_name")
        seen.add(cid)
        names.add(name)
        entries.append((item, old if keep else name, rule))
    return entries


def compose_names(entries, project):
    services = {}
    for item, name, _ in entries:
        labels = item["Config"].get("Labels") or {}
        if labels.get("com.docker.compose.project") != project:
            continue
        service = labels.get("com.docker.compose.service")
        if not service or service in services or not re.fullmatch("[a-zA-Z0-9_.-]+", service):
            raise ValueError("Expected one container per Compose service")
        services[service] = {"container_name": name}
    if not services:
        raise ValueError("No selected containers belong to the requested project")
    return {"services": services}


def check_tag(tag, iid):
    try:
        current = docker("image", "inspect", "--format", "{{.Id}}", tag).strip()
    except subprocess.CalledProcessError as error:
        if "no such image" in error.stderr.lower():
            return False
        raise
    if current != iid:
        raise ValueError("Refusing to move an existing image tag")
    return True


def verify(entries, template=None):
    # A created container must be visible before the first application process starts.
    prepared = any(item["State"].get("Status") == "created" for item, _, _ in entries)
    flags = ["--all"] if prepared else []
    if template is not None:
        flags += ["--no-trunc", "--format", template]
    lines = docker("ps", *flags).splitlines()[1:]
    rendered = {row[0]: row for line in lines if (row := line.split())}
    for original, name, (_, tag, display) in entries:
        current = snapshot(original["Id"], prepare=prepared)
        if identity(current) != identity(original) or current["Name"] != "/" + name:
            raise ValueError("Runtime identity or name changed")
        expected = [display, "(" + name + ")"] if display else [name]
        identifier = original["Id"] if template is not None else original["Id"][:12]
        row = rendered.get(identifier, [])
        if len(row) < 3 or row[1] != tag or row[-len(expected):] != expected:
            raise ValueError("Docker cannot verify the requested display")


def replace_settings(path, previous, updated):
    """Do not overwrite a concurrent CLI edit when installing or reverting the display."""
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as output:
        temporary = Path(output.name)
        try:
            if updated is not None:
                output.write(updated)
                output.flush()
                os.fsync(output.fileno())
            if (path.read_bytes() if path.exists() else None) != previous:
                raise ValueError("CLI settings changed during the update")
            if updated is None:
                path.unlink()
            else:
                os.replace(temporary, path)
        finally:
            temporary.unlink(missing_ok=True)


def check_coverage(entries):
    active = set(docker("ps", "--quiet", "--no-trunc").splitlines())
    planned = {item["Id"] for item, _, _ in entries}
    if active != planned:
        raise ValueError("The plan must cover every running container")


def apply(entries, template, path, previous, settings):
    renamed = []
    try:
        for original, name, (_, tag, _) in entries:
            cid, iid = original["Id"], original["Image"]
            if not check_tag(tag, iid):
                docker("image", "tag", iid, tag)
            if not check_tag(tag, iid):
                raise ValueError("Image alias is unavailable")
            if original["Name"] != "/" + name:
                current = snapshot(cid)
                if identity(current) != identity(original) or current["Name"] != original["Name"]:
                    raise ValueError("Container changed during preflight")
                docker("rename", cid, name)
                renamed.append((cid, name, original["Name"][1:]))
        verify(entries, template)
        updated = json.dumps({**settings, "psFormat": template}, indent=2).encode()
        replace_settings(path, previous, updated)
        try:
            verify(entries)
        except (Exception, KeyboardInterrupt):
            replace_settings(path, updated, previous)
            raise
    except (Exception, KeyboardInterrupt):
        failed = 0
        for cid, name, old in reversed(renamed):
            try:
                if docker("container", "inspect", "--format", "{{.Name}}", cid).strip() != "/" + name:
                    raise ValueError("Another process changed the name")
                docker("rename", cid, old)
            except (ValueError, OSError, subprocess.CalledProcessError):
                failed += 1
        if failed:
            raise ValueError(f"Check the {failed} names that could not be restored") from None
        raise


def private_path(path):
    if path.is_symlink() or path.resolve().is_relative_to(ROOT):
        raise ValueError("Keep the plan and Docker settings outside the checkout")
    if path.exists() and (not path.is_file() or path.stat().st_uid != os.geteuid()):
        raise ValueError("Expected a file owned by the current user")
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--compose", metavar="PROJECT", help="Emit a names-only override for this project")
    action.add_argument("--apply", action="store_true", help="Install aliases, names and the CLI display")
    action.add_argument("--prepare", action="store_true", help="Install verified aliases before starting created containers")
    action.add_argument("--verify", action="store_true", help="Check running identities, aliases and the default docker ps output")
    action.add_argument("--verify-all", action="store_true", help="Also require every running container in the plan")
    parser.add_argument("--previous-format", help="SHA-256 of the reviewed psFormat to replace")
    args = parser.parse_args()
    if args.previous_format and not (args.apply or args.prepare):
        parser.error("--previous-format requires --apply or --prepare")
    plan = private_path(args.plan)
    if plan.stat().st_mode & 0o077:
        raise ValueError("Restrict plan permissions to the owner")
    entries = plan_entries(json.loads(plan.read_bytes()), prepare=args.prepare)
    if args.compose:
        print(json.dumps(compose_names(entries, args.compose), indent=2))
        return
    template = ps_format([rule for _, _, rule in entries])
    config = Path(os.environ.get("DOCKER_CONFIG") or Path.home() / ".docker")
    path = private_path(config / "config.json")
    previous = path.read_bytes() if path.exists() else None
    settings = json.loads(previous) if previous is not None else {}
    if not isinstance(settings, dict) or not isinstance(settings.get("psFormat", ""), str):
        raise ValueError("Invalid Docker CLI settings")
    existing = settings.get("psFormat", "")
    verify_only = args.verify or args.verify_all
    if args.verify_all:
        check_coverage(entries)
    if verify_only:
        verify(entries)
    elif args.previous_format is not None or existing and existing != template:
        digest = hashlib.sha256(existing.encode()).hexdigest()
        if args.previous_format != digest:
            raise ValueError(f"Review the existing psFormat before replacing it (SHA-256 {digest})")
    for item, _, (_, tag, _) in entries:
        if not check_tag(tag, item["Image"]) and verify_only:
            raise ValueError("The requested local alias is missing")
    if args.apply or args.prepare:
        apply(entries, template, path, previous, settings)
    count = sum(item["Name"] != "/" + name for item, name, _ in entries)
    action = "Verified" if verify_only else "Preview"
    if args.apply or args.prepare:
        action = "Prepared" if args.prepare else "Applied"
    print(f"{action} containers={len(entries)} renames={count}")


if __name__ == "__main__":
    try:
        main()
    except ValueError as error:
        sys.exit(str(error))
    except (KeyError, TypeError, OSError, subprocess.CalledProcessError):
        sys.exit("Check the private plan, Docker context and access permissions")
