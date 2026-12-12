#!/usr/bin/env python3
"""Run CPM Compose commands and start the recovery relay independently for Keycloak."""
import json
import os
from pathlib import Path
import subprocess
import sys

from images import check_names

ROOT = Path(__file__).resolve().parent.parent
RELAY = "pcpm-authentik-relay"
OIDC_SETTINGS = ("PROVIDER_ID", "ISSUER", "AUDIENCE", "JWKS_URI")
UP = ["up", "--detach", "--no-build", "--pull", "never"]
WAIT = ["--wait", "--wait-timeout", "240"]


def keycloak_configured(compose):
    # Read the resolved service environment without printing site configuration.
    model = subprocess.check_output([*compose, "config", "--no-env-resolution",
                                     "--format", "json"])
    config = json.loads(model)
    check_names(config)
    environment = config["services"]["pcpm-web"]["environment"]
    return all((environment.get("INGRESSI_VERIFIED_OIDC_" + key) or "").strip()
               for key in OIDC_SETTINGS)


def execute(arguments):
    os.execvp(arguments[0], arguments)


def run(compose, arguments):
    boot = arguments == ["boot"]
    if not boot and arguments[:1] != ["up"]:
        execute([*compose, *arguments])
    if not keycloak_configured(compose):
        execute([*compose, *(UP + WAIT if boot else arguments)])

    compose = [*compose, "-f", str(ROOT / "compose.keycloak.yaml")]
    if not boot:
        execute([*compose, *arguments])

    services = subprocess.check_output([*compose, "config", "--services"], text=True).splitlines()
    if RELAY not in services:
        execute([*compose, *UP, *WAIT])
    # Compose waits for all selected services, even those no other service needs.
    required = [service for service in services if service != RELAY]
    relay_start = [*compose, *UP, "--wait-timeout", "30"]
    subprocess.run([*relay_start, RELAY], check=False)
    subprocess.run([*compose, *UP, *WAIT, *required], check=True)
    retry = subprocess.run([*relay_start, "--no-recreate", RELAY], check=False)
    if retry.returncode:
        print("CPM started. Check the Authentik recovery relay with docker compose ps --all.",
              file=sys.stderr)


if __name__ == "__main__":
    separator = sys.argv.index("--")
    try:
        run(sys.argv[1:separator], sys.argv[separator + 1:])
    except ValueError as error:
        sys.exit(str(error))
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
