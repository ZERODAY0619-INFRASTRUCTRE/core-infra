#!/usr/bin/env python3
"""Offline repository/Compose contract checks; no daemon calls or secret resolution."""
import json, os, subprocess, pathlib, tempfile
from images import check_names, compose
from site_config import settings, render, KEYS
ROOT = pathlib.Path(__file__).resolve().parent.parent

def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()

def contract(config):
    keys = ("init", "network_mode", "networks", "ports", "cap_add", "cap_drop", "security_opt",
            "read_only", "restart", "depends_on", "sysctls", "devices", "healthcheck", "profiles")
    result = {name: {**{k: value[k] for k in keys if k in value},
                   "volumes": [{k: v[k] for k in ("type", "target", "read_only") if k in v}
                               | ({"source": v["source"]} if v["type"] == "volume" else {})
                               for v in value.get("volumes", [])]}
            for name, value in config["services"].items()}
    for service in result.values():
        health = service.get("healthcheck", {})
        if "test" in health:
            health["test"] = [v.rstrip() for v in health["test"]]
    return result

def check_continuum_overlay():
    directory = ROOT / "deployment/continuum-router"
    # Some Compose versions parse the colon in an unexpanded required variable
    # as a mount separator. Resolve paths against fixtures, never the host environment.
    environment = {name: os.environ[name] for name in ("HOME", "PATH", "DOCKER_CONFIG") if name in os.environ}
    environment.update(
        ADAPTIVE_IMAGE_ID="sha256:" + "a"*64,
        TAILSCALE_NAMESPACE="fixture", UPSTREAM_BASE_URL="http://model.invalid",
        AIGO_STATE_DIR="/fixture/state", CA_BUNDLE="/fixture/ca",
        PCPM_SOCKET_DIR="/fixture/socket", METRICS_TOKEN_FILE="/fixture/token",
        METRICS_PKI_DIR="/fixture/pki",
        ROUTER_VALKEY_PASSWORD_FILE="/fixture/router-valkey-pass",
        VALKEY_PASSWORD_FILE="/fixture/valkey-pass",
        VALKEY_PKI_DIR="/fixture/valkey-pki",
        VALKEY_CA_BUNDLE="/fixture/valkey-ca-bundle",
    )

    def render_router(*overlays):
        files = [arg for name in ("compose.yaml", *overlays) for arg in ("-f", name)]
        return json.loads(subprocess.check_output([
            "docker", "compose", "--env-file", ".env.example", *files,
            "config", "--no-env-resolution", "--format", "json",
        ], cwd=directory, env=environment))

    # The private adapter must not change the router, publish ports or mount credentials.
    base = render_router()
    enabled = render_router("compose.baze.yaml")
    for parent, overlays in ((base, []), (enabled, ["compose.baze.yaml"])):
        scoped = render_router(*overlays, "compose.scoped.yaml")
        adaptive = render_router(*overlays, "compose.scoped.yaml", "compose.adaptive.yaml")["services"]
        ingress = adaptive["ingress"]
        exporter_port = ingress["environment"].pop("ADAPTIVE_EXPORTER_PORT")
        assert exporter_port == adaptive["adaptive"]["environment"]["ADAPTIVE_EXPORTER_PORT"]
        receiver = next(m for m in ingress["volumes"] if m["target"] == "/etc/caddy/adaptive/metrics.caddy")
        assert receiver["read_only"] and receiver["source"] == str(directory / "observability/adaptive.caddy")
        ingress["volumes"].remove(receiver)
        assert ingress == scoped["services"]["ingress"]
        assert adaptive["router"]["environment"]["TOMORI_ADAPTIVE"] == "1"
        assert adaptive["router"]["environment"]["TOMORI_SCOPED_KEYS"] == "1"
        proxy = adaptive["adaptive"]
        assert proxy["image"] == adaptive["router"]["image"] == environment["ADAPTIVE_IMAGE_ID"]
        assert proxy["network_mode"] == adaptive["router"]["network_mode"]
        assert not proxy.get("ports") and proxy["read_only"]
        mounts = {v["target"]: v for v in proxy["volumes"]}
        assert set(mounts) == {"/run/secrets/metrics-token", "/etc/continuum/adaptive.conf"}
        assert all(v["read_only"] for v in mounts.values())
        assert mounts["/etc/continuum/adaptive.conf"] in adaptive["router"]["volumes"]
        valkey_stack = render_router(*overlays, "compose.scoped.yaml", "compose.adaptive.yaml", "compose.valkey.yaml")["services"]
        valkey = valkey_stack["valkey"]
        assert valkey["network_mode"] == adaptive["router"]["network_mode"]
        assert not valkey.get("ports") and valkey["read_only"]
        assert valkey["user"] == "999:1000" and valkey["cap_drop"] == ["ALL"]
        vmounts = {v["target"]: v for v in valkey["volumes"]}
        assert set(vmounts) == {"/etc/valkey/valkey.conf", "/run/valkey-tls", "/run/secrets/valkey-password"}
        assert all(v["read_only"] for v in vmounts.values())
        assert valkey_stack["router"]["environment"]["SSL_CERT_FILE"] == "/run/valkey-tls/ca-bundle.crt"
        rmounts = {v["target"]: v for v in valkey_stack["router"]["volumes"]}
        assert "/run/secrets/valkey-password" in rmounts and rmounts["/run/secrets/valkey-password"]["read_only"]
        assert "/run/valkey-tls/ca-bundle.crt" in rmounts and rmounts["/run/valkey-tls/ca-bundle.crt"]["read_only"]
        assert scoped["services"]["ingress"] == parent["services"]["ingress"]
        router = scoped["services"]["router"]
        assert router["environment"].pop("TOMORI_SCOPED_KEYS") == "1"
        grants = [m for m in router["volumes"] if m["target"] == "/run/continuum-scoped"]
        assert len(grants) == 1
        mount = grants[0]
        assert mount["type"] == "bind" and mount["read_only"] is True
        assert pathlib.Path(mount["source"]) == directory / "credentials/scoped"
        default = next(m["bind"] for m in router["volumes"] if m["target"] == "/etc/aigo.toml")
        assert mount["bind"].get("create_host_path", "create_host_path" not in default) is False
        router["volumes"].remove(mount)
        assert router == parent["services"]["router"], "Scoped access changed unrelated settings"
    ingress = enabled["services"]["ingress"]
    # Compose can omit an inherited image command or render it as null.
    original_command = base["services"]["ingress"].pop("command", None)
    command = ingress.pop("command")
    assert original_command is None
    assert command == ["caddy", "run", "--config", "/etc/caddy/baze.caddy", "--adapter", "caddyfile"]
    mounts = ingress["volumes"]
    # Compose 2.38 omits false, while 5.8 omits true. The short-form Caddyfile
    # mount always creates missing paths, so it identifies the omitted value.
    default_bind = next(entry["bind"] for entry in mounts if entry["target"] == "/etc/caddy/Caddyfile")
    omitted_create_host_path = "create_host_path" not in default_bind
    for filename in ("baze.caddy", "baze-models.json"):
        mount = next(entry for entry in mounts if entry["target"] == "/etc/caddy/" + filename)
        assert mount["type"] == "bind" and mount["source"] == str(directory / filename)
        assert mount.get("read_only") is True
        assert mount["bind"].get("create_host_path", omitted_create_host_path) is False
        mounts.remove(mount)
    assert enabled == base, "The BAZE overlay may only select its Caddyfile and add two read-only mounts"

def main():
    check_continuum_overlay()
    site = settings(ROOT / ".env.example", environ={})
    c = compose()
    check_names(c)
    assert contract(c) == json.loads((ROOT / "config/common/deployment-contract.json").read_text()), "Deployment network/volume contract changed"
    keycloak = compose("compose.keycloak.yaml")
    dependencies = keycloak["services"]["pcpm-web"]["depends_on"]
    assert "pcpm-authentik-relay" not in dependencies
    dependencies["pcpm-authentik-relay"] = c["services"]["pcpm-web"]["depends_on"]["pcpm-authentik-relay"]
    assert keycloak == c, "Keycloak startup changed another service or dependency"
    app = ROOT / "apps/caddy-proxy-manager"
    subprocess.run(["python3", str(ROOT / "scripts/app-source.py"), "check"], check=True)
    assert not git("ls-files", "apps/caddy-proxy-manager"), "Generated app source must not be tracked"
    s = c["services"]
    internal_web, public_web = s["icpm-web"], s["pcpm-web"]
    assert internal_web["image"] == public_web["image"], "Instances must use one web image"
    assert not internal_web.get("build") and not public_web.get("build"), "Web image must be prebuilt"
    internal_caddy, public_caddy = s["icpm-caddy"], s["pcpm-caddy"]
    assert internal_caddy["image"] == public_caddy["image"], "Instances must use one Caddy image"
    assert internal_caddy["build"] == public_caddy["build"], "Instances must use one Caddy build"
    assert pathlib.Path(internal_caddy["build"]["context"]) == app
    assert s["pcpm-anubis"]["user"] == "10001:10001"
    assert not s["pcpm-anubis"].get("build"), "Anubis image must be prebuilt"
    envs = {instance: s[instance + "-web"]["environment"] for instance in ("icpm", "pcpm")}
    assert all(not service.get("env_file") for service in s.values()), "Use only the root .env"
    assert not envs["icpm"].get("ANUBIS_PROTECTED_DOMAIN")
    assert envs["pcpm"]["ANUBIS_PROTECTED_DOMAIN"] == site["ANUBIS_PROTECTED_DOMAIN"]
    for service in s.values():
        for volume in service.get("volumes", []):
            if volume["type"] != "bind": continue
            p = pathlib.Path(volume["source"])
            if p == ROOT / "deployment/runtime": continue
            if p.is_relative_to(ROOT / "deployment/generated"):
                relative = p.relative_to(ROOT / "deployment/generated")
                template = ROOT / "config/templates" / relative
                assert template.is_dir() or template.with_name(template.name + ".tmpl").is_file(), "Missing template"
                continue
            assert p.exists(), "Missing bind source: " + str(p)
    for f in git("ls-files").splitlines():
        p = pathlib.PurePosixPath(f)
        assert not any(x in p.parts for x in ("node_modules", "backups", "runtime", "generated", ".next")), f
        assert not f.endswith((".db", ".key", ".pem", ".log")), f
        assert not (f.startswith("deployment/secrets/") and not f.endswith(".example")), f
        assert not (p.name.startswith(".env") and p.name != ".env.example"), f
    with tempfile.TemporaryDirectory() as output:
        render(site, pathlib.Path(output))
    print("PASS: pinned upstream + custom patch, both instance profiles, network/volume contracts, bind paths and tracked file exclusions")

if __name__ == "__main__": main()
