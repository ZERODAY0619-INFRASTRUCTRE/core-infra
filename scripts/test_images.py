"""Verify release names and isolation through the Docker Compose entry point."""
import json
import os
import subprocess
import unittest
from unittest.mock import patch

from check_native_sni import check_native_sni
from images import COMPONENTS, ROOT, TAG, check_names, compose


def render(project, *files, settings=None, base=None):
    flags = [part for path in files for part in ("-f", str(path))]
    env = {key: os.environ[key] for key in ("PATH", "HOME") if key in os.environ}
    output = subprocess.check_output([
        "docker", "compose", "--env-file", str(ROOT / ".env.example"), "-p", project,
        *flags, "--profile", "*", "config", "--no-env-resolution", "--format", "json",
    ], input=json.dumps(base) if base else None, cwd=ROOT, env={**env, **(settings or {})}, text=True)
    return json.loads(output)


class ReleaseNames(unittest.TestCase):
    def test_release_keeps_native_sni_on_pcpm_only(self):
        services = render("cpm", "compose.yaml", "compose.release.yaml",
                          settings={"CPM_WEB_TAG": "2.13.0-oidc-r1"})["services"]
        web = services["pcpm-web"]
        self.assertEqual(web["image"], "localhost/tomori/ingressi:2.13.0-oidc-r3")
        self.assertEqual(web["container_name"], "cpm-pcpm-web-2.13.0-oidc-r3")
        self.assertNotIn("build", web)
        self.assertEqual(services["icpm-web"]["image"], "localhost/tomori/ingressi:2.13.0-oidc-r1")
        for role in ("icpm-caddy", "pcpm-caddy"):
            mounts = [v for v in services[role]["volumes"] if v["target"] == "/run/forward"]
            if role == "icpm-caddy":
                self.assertEqual(mounts, [])
                continue
            mount, = mounts
            self.assertEqual(mount["source"], "/var/lib/vaultwarden/native-socket")
            self.assertTrue(mount["read_only"])
            self.assertFalse(mount["bind"].get("create_host_path", False))

    def test_adaptive_release_tag(self):
        import tomllib

        directory = ROOT / "deployment/continuum-router"
        version = tomllib.loads((directory / "adaptive/Cargo.toml").read_text())["package"]["version"]
        command = ["python3", "../../scripts/images.py", "continuum-adaptive"]
        name = subprocess.check_output(command + ["--revision", "2"], cwd=directory, text=True)
        self.assertEqual(name.strip(), f"localhost/tomori/continuum-adaptive:{version}-rust-r2")
        self.assertTrue(TAG.fullmatch(name.strip().split(":")[-1]))
        for args in ([], ["--revision", "0"], ["--revision", "-1"]):
            result = subprocess.run(command + args, cwd=directory, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("positive --revision", result.stderr)

    def test_native_sni_preflight_rejects_overlay_drift(self):
        services = render("cpm", "compose.yaml", "compose.release.yaml")["services"]
        approved = {
            "pcpm-web": {"image": "sha256:approved", "container_name": "cpm-pcpm-web-2.13.0-oidc-r3"},
            "pcpm-caddy": {"volumes": [{"source": "/var/lib/vaultwarden/native-socket", "target": "/run/forward"}]},
        }
        check_native_sni(services, approved, "sha256:approved")
        with self.assertRaisesRegex(ValueError, "image"):
            check_native_sni(services, approved, "sha256:other")
        with patch.dict(services["pcpm-web"], image=services["icpm-web"]["image"]):
            with self.assertRaisesRegex(ValueError, "image"):
                check_native_sni(services, approved, "sha256:approved")
        mount, = [v for v in services["pcpm-caddy"]["volumes"] if v["target"] == "/run/forward"]
        for change in ({"read_only": False}, {"bind": {"create_host_path": True}}, {"source": "/tmp"}):
            with patch.dict(mount, change), self.assertRaisesRegex(ValueError, "socket"):
                check_native_sni(services, approved, "sha256:approved")

    def test_build_ignores_site_settings_and_matches_compose(self):
        with patch.dict(os.environ, CPM_WEB_IMAGE="example.invalid/web:wrong", CPM_WEB_TAG="wrong"):
            model = compose()
        check_names(model)
        services = model["services"]
        manifest = json.loads((ROOT / "patches/caddy-proxy-manager/upstream.json").read_text())
        self.assertTrue(services["icpm-web"]["image"].startswith(
            "localhost/tomori/ingressi:" + manifest["version"] + "-oidc-"))
        for component, service in COMPONENTS.items():
            with self.subTest(component=component):
                output = subprocess.check_output(["python3", "scripts/images.py", component],
                                                 text=True, cwd=ROOT)
                self.assertEqual(output.strip(), services[service]["image"])

    def test_project_prefix_and_override_follow_the_tag(self):
        base = render("cpm", "compose.yaml", "compose.release.yaml")
        check_names(base)
        other = render("secondary", "compose.yaml", settings={"CPM_WEB_TAG": "2.13.0-oidc-r2"})
        check_names(other)
        for project, model in [("cpm", base), ("secondary", other)]:
            self.assertEqual(model["name"], project)
            for key, volume in model["volumes"].items():
                self.assertEqual(volume["name"], project + "_" + key)
        for name in ("icpm-web", "pcpm-web"):
            self.assertEqual(other["services"][name]["container_name"], "secondary-" + name + "-2.13.0-oidc-r2")
            self.assertEqual(other["services"][name]["image"], "localhost/tomori/ingressi:2.13.0-oidc-r2")
        wrong = render("cpm", "compose.yaml", settings={"CPM_WEB_IMAGE": "example.invalid/web:2.13.0-oidc-r2"})
        with self.assertRaisesRegex(ValueError, "version-flavor"):
            check_names(wrong)

    def test_overlays_keep_service_keys_and_pinned_images(self):
        roles = ["front", "front-guard", "keycloak", "keycloak-tls", "keycloak-guard", "postgres", "postgres-guard"]
        base = {"services": {role: {"image": "example.invalid/base@sha256:" + "a" * 64} for role in roles}}
        model = render("sso", "-", "deployment/keycloak/compose.names.yaml", base=base)
        self.assertEqual(set(model["services"]), set(roles))
        for role in ("front", "keycloak-tls", "postgres"):
            self.assertEqual(model["services"][role]["image"], base["services"][role]["image"])
        self.assertEqual(model["services"]["keycloak"]["container_name"], "sso-keycloak-26.8.4-jdk25-uds")
        for role in ("front", "keycloak-tls"):
            self.assertTrue(model["services"][role]["container_name"].endswith("-2.11.9-tls"))
        for role in ("front-guard", "keycloak-guard", "postgres-guard"):
            service = model["services"][role]
            self.assertTrue(service["container_name"].endswith("-" + service["image"].rsplit(":", 1)[1]))
        for path in (ROOT / "deployment/vps").glob("*/compose.images.yml"):
            with self.subTest(stack=path.parent.name):
                services = render(path.parent.name, path)["services"]
                if path.parent.name == "grafana":
                    self.assertEqual(services["telemetry-gateway"]["container_name"],
                                     "grafana-telemetry-gateway-2.11.9-tls")
                    self.assertEqual(services["source-caddy"]["image"], services["telemetry-gateway"]["image"])
                    self.assertTrue(services["source-caddy"]["image"].startswith("caddy@sha256:"))
                names = {svc["container_name"] for svc in services.values()}
                self.assertEqual(len(names), len(services))
                for name in names:
                    self.assertTrue(name.startswith(path.parent.name + "-"))
                    self.assertRegex(name, "-" + TAG.pattern + "$")

    def test_release_overlays_restrict_privileges(self):
        initializers = {"mongo", "feed-requests-postgres-db", "feed-requests-redis-cache"}
        for stack in ("monitorss", "thelounge", "matrix"):
            path = "deployment/matrix/compose.images.yaml" if stack == "matrix" else (
                f"deployment/vps/{stack}/compose.images.yml"
            )
            for role, service in render(stack, path)["services"].items():
                with self.subTest(stack=stack, role=role):
                    self.assertIn("no-new-privileges:true", service.get("security_opt", []))
                    if stack != "matrix" or role == "postgres":
                        self.assertIn("ALL", service.get("cap_drop", []))
                    # Database entrypoints adjust ownership before switching to the service user.
                    allowed = {"CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"} if role in initializers else set()
                    self.assertLessEqual(set(service.get("cap_add", [])), allowed)
                    if role == "rabbitmq-broker":
                        self.assertEqual(service.get("user"), "rabbitmq")

    def test_matrix_origin_resolves_peers_by_service_alias(self):
        path = "deployment/matrix/compose.images.yaml"
        services = render("matrix", path)["services"]
        origin = services["origin"]
        self.assertEqual(origin["container_name"], "synapse")
        peers = origin.get("environment", {})
        self.assertEqual(peers.get("MATRIX_PCPM_PEER"), "pcpm-caddy-namespace")
        self.assertEqual(peers.get("MATRIX_BRIDGE_PEER"), "bridge")
        self.assertIn(peers["MATRIX_BRIDGE_PEER"], services)
        self.assertIn(peers["MATRIX_PCPM_PEER"], render("cpm", "compose.yaml")["services"])
        custom = {"MATRIX_PCPM_PEER": "access-proxy", "MATRIX_BRIDGE_PEER": "chat-bridge"}
        configured = render("matrix", path, settings=custom)["services"]["origin"]["environment"]
        for key, alias in custom.items():
            self.assertEqual(configured[key], alias)
