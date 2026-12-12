"""Exercise private release plans with synthetic identities and optional local Docker."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import uuid

from release_names import (ROOT, apply, check_coverage, check_tag, compose_names, display_rule, docker,
                           identity, plan_entries, private_path, ps_format, snapshot)


def container():
    return {
        "Id": "a" * 64, "Image": "sha256:" + "b" * 64, "Name": "/demo-web-1",
        "Config": {"Image": "example.invalid/web@sha256:" + "c" * 64, "Labels": {
            "com.docker.compose.project": "demo", "com.docker.compose.service": "web",
        }},
        "State": {"Running": True, "Pid": 42, "StartedAt": "unchanged"},
        "Mounts": [], "RestartCount": 0, "NetworkSettings": {"Networks": {}},
    }


def entry(item):
    return {"id": item["Id"], "image_id": item["Image"],
            "name": "demo-web-1.2.3-oidc", "tag": "localhost/tomori/web:1.2.3-oidc"}


class ReleasePlan(unittest.TestCase):
    def setUp(self):
        self.item = container()
        self.row = entry(self.item)

    def plan(self, *rows):
        with patch("release_names.docker", return_value=""), patch("release_names.snapshot", return_value=self.item):
            return plan_entries(list(rows))

    def test_overlay_contains_only_the_service_and_name(self):
        entries = self.plan(self.row)
        overlay = compose_names(entries, "demo")
        self.assertEqual(overlay, {"services": {"web": {"container_name": self.row["name"]}}})
        self.assertEqual(self.item, container())
        with self.assertRaises(ValueError):
            compose_names(entries, "different")

    def test_conflicts_and_unsafe_input(self):
        for change in ({"id": "short"}, {"tag": "localhost/tomori/web:1.2.3-other"},
                       {"name": "demo-{{.Image}}-1.2.3-oidc"}, {"keep_name": "false"},
                       {"image_id": "sha256:" + "e" * 64}, {"unexpected": 1}):
            with self.subTest(field=next(iter(change))), self.assertRaises(ValueError):
                self.plan(self.row | change)
        with self.assertRaises(ValueError):
            self.plan(self.row, self.row)
        with patch("release_names.docker", return_value="sha256:" + "f" * 64), self.assertRaises(ValueError):
            check_tag(self.row["tag"], self.row["image_id"])
        with self.assertRaises(ValueError):
            private_path(ROOT / "plan.json")

    def test_publish_scan_blocks_renamed_private_files(self):
        scan = runpy.run_path(str(ROOT / "scripts/scan-publish.py"))["runtime_settings"]
        for settings in ([self.row], {"psFormat": "table"}, {"auths": {}},
                         {"bomFormat": "CycloneDX"}, {"spdxVersion": "SPDX-2.3"}):
            self.assertTrue(scan(json.dumps(settings).encode()))
        self.assertFalse(scan(b'{"services": {}}'))
        self.assertFalse(scan(b'Example field "psFormat"'))

    def test_preserve_dns_and_distinguish_alias_from_real_name(self):
        self.item["NetworkSettings"]["Networks"]["primary"] = {"DNSNames": ["demo-web-1"]}
        with self.assertRaisesRegex(ValueError, "DNS"):
            self.plan(self.row)
        entries = self.plan(self.row | {"keep_name": True})
        self.assertEqual(entries[0][1], "demo-web-1")
        fmt = ps_format([entries[0][2]])
        self.assertIn("demo-web-1.2.3-oidc ({{.Names}})", fmt)
        self.assertIn('(eq .Names "demo-web-1")', fmt)
        self.assertIn("{{else}}{{.Image}}", fmt)
        self.assertIn("{{else}}{{.Names}}", fmt)

    def test_only_verified_compose_labels_can_select_a_tag(self):
        labels = self.item["Config"]["Labels"]
        for value, expected in [(self.item["Image"], True), ("sha256:" + "f" * 64, False)]:
            labels["com.docker.compose.image"] = value
            condition, _, _ = display_rule(self.item, self.row["name"], self.row["tag"])
            self.assertEqual(".Label" in condition, expected)
            self.assertIn(self.item["Config"]["Image"], condition)

    def test_coverage_rejects_an_unplanned_container(self):
        entries = self.plan(self.row)
        with patch("release_names.docker", return_value=self.item["Id"] + "\n"):
            check_coverage(entries)
        with patch("release_names.docker", return_value=self.item["Id"] + "\n" + "c" * 64):
            with self.assertRaisesRegex(ValueError, "every running"):
                check_coverage(entries)

    def test_default_display_failure_restores_previous_settings(self):
        entries = self.plan(self.row | {"keep_name": True})
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "config.json"
            previous = b'{"detachKeys":"ctrl-e,e"}'
            path.write_bytes(previous)
            with patch("release_names.check_tag", return_value=True), \
                    patch("release_names.verify", side_effect=[None, ValueError("default display")]):
                with self.assertRaisesRegex(ValueError, "default display"):
                    apply(entries, "table", path, previous, json.loads(previous))
            self.assertEqual(path.read_bytes(), previous)

    def test_failed_check_restores_name_without_writing_config(self):
        entries = self.plan(self.row)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "config.json"
            with patch("release_names.check_tag", return_value=True), \
                    patch("release_names.snapshot", return_value=self.item), \
                    patch("release_names.docker", return_value="/" + self.row["name"]) as command, \
                    patch("release_names.verify", side_effect=ValueError("drift")):
                with self.assertRaisesRegex(ValueError, "drift"):
                    apply(entries, "table", path, None, {})
            self.assertEqual(command.call_args.args, ("rename", self.item["Id"], "demo-web-1"))
            self.assertFalse(path.exists())


@unittest.skipUnless(os.environ.get("RELEASE_TEST_IMAGE"), "requires a local image with Python")
class DockerRelease(unittest.TestCase):
    def test_live_rename_shared_image_and_cli_config(self):
        iid = docker("image", "inspect", "--format", "{{.Id}}", os.environ["RELEASE_TEST_IMAGE"]).strip()
        prefix = "release" + uuid.uuid4().hex[:12]
        tag = "localhost/tomori/" + prefix + ":1.2.3-test"
        with tempfile.TemporaryDirectory() as folder:
            env = dict(os.environ, DOCKER_CONFIG=folder)
            env["DOCKER_HOST"] = docker("context", "inspect", "--format", "{{.Endpoints.docker.Host}}").strip()
            env.pop("DOCKER_CONTEXT", None)
            settings = Path(folder) / "config.json"
            settings.write_text(json.dumps({"detachKeys": "ctrl-e,e"}))
            plan = Path(folder) / "plan.json"
            command = ["python3", str(ROOT / "scripts/release_names.py"), str(plan)]

            def start(role):
                cid = docker("run", "--pull=never", "-d", "--name", prefix + "-" + role,
                             "--network", "none", "--read-only", "--cap-drop=ALL", "--entrypoint",
                             "python3", iid, "-c", "import time; time.sleep(90)").strip()
                self.addCleanup(docker, "rm", "-fv", cid)
                return snapshot(cid)

            first, stable, other = (start(role) for role in ("old", "dns", "other"))
            rows = [entry(item) | {"name": prefix + "-" + role + "-1.2.3-test", "tag": tag,
                                   "keep_name": item == stable}
                    for item, role in [(first, "web"), (stable, "gateway")]]
            plan.write_text(json.dumps(rows))
            plan.chmod(0o600)
            subprocess.run(command, check=True, env=env)
            self.assertEqual(snapshot(first["Id"])["Name"], first["Name"])
            self.assertFalse(check_tag(tag, iid))
            subprocess.run([*command, "--apply"], check=True, env=env)
            self.addCleanup(docker, "image", "rm", tag)
            subprocess.run([*command, "--apply"], check=True, env=env)
            for item in (first, stable, other):
                self.assertEqual(identity(snapshot(item["Id"])), identity(item))
            self.assertEqual(json.loads(settings.read_text())["detachKeys"], "ctrl-e,e")
            output = subprocess.check_output(["docker", "ps"], text=True, env=env)
            self.assertEqual(output.count(tag), 2)
            self.assertIn(rows[1]["name"] + " (" + stable["Name"][1:] + ")", output)
            self.assertIn(other["Name"][1:], output)
            self.assertEqual(snapshot(first["Id"])["Name"], "/" + rows[0]["name"])
            self.assertEqual(snapshot(stable["Id"])["Name"], stable["Name"])

    def test_prepare_pinned_alias_before_start_and_verify_default_output(self):
        image = os.environ["RELEASE_TEST_IMAGE"]
        iid = docker("image", "inspect", "--format", "{{.Id}}", image).strip()
        prefix = "prepare" + uuid.uuid4().hex[:12]
        name = prefix + "-web-1.2.3-test"
        alias = "localhost/tomori/" + prefix + ":1.2.3-test"
        cid = docker("create", "--name", name, "--pull=never", "--network", "none", "--read-only",
                     "--cap-drop=ALL", "--entrypoint", "python3", iid, "-c", "import time; time.sleep(90)").strip()
        self.addCleanup(docker, "rm", "-fv", cid)
        with tempfile.TemporaryDirectory() as folder:
            env = dict(os.environ, DOCKER_CONFIG=folder)
            env["DOCKER_HOST"] = docker("context", "inspect", "--format", "{{.Endpoints.docker.Host}}").strip()
            env.pop("DOCKER_CONTEXT", None)
            path = Path(folder) / "config.json"
            previous = {"detachKeys": "ctrl-e,e", "psFormat": "table {{.Names}}"}
            path.write_text(json.dumps(previous))
            plan = Path(folder) / "plan.json"
            plan.write_text(json.dumps([{"id": cid, "image_id": iid, "name": name, "tag": alias}]))
            plan.chmod(0o600)
            command = ["python3", str(ROOT / "scripts/release_names.py"), str(plan)]

            def invoke(*args):
                return subprocess.run([*command, *args], text=True, env=env, capture_output=True)

            self.assertNotEqual(invoke("--apply").returncode, 0)
            self.assertNotEqual(invoke("--prepare").returncode, 0)
            self.assertEqual(json.loads(path.read_text()), previous)
            review = hashlib.sha256(previous["psFormat"].encode()).hexdigest()
            prepared = invoke("--prepare", "--previous-format", review)
            self.assertEqual(prepared.returncode, 0, prepared.stderr)
            self.addCleanup(docker, "image", "rm", alias)
            self.assertEqual(docker("inspect", "--format", "{{.State.Status}}", cid).strip(), "created")
            self.assertEqual(json.loads(path.read_text())["detachKeys"], previous["detachKeys"])
            self.assertIn(alias, subprocess.check_output(["docker", "ps", "-a"], text=True, env=env))
            docker("start", cid)
            self.assertIn(alias, subprocess.check_output(["docker", "ps"], text=True, env=env))
            self.assertEqual(invoke("--verify").returncode, 0)
            path.write_text(json.dumps(previous))
            self.assertNotEqual(invoke("--verify").returncode, 0)
            self.assertEqual(json.loads(path.read_text()), previous)
