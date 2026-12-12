#!/bin/sh
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
python3 "$ROOT/scripts/app-source.py" prepare
if [ "${1-}" = --keycloak-only ]; then
    shift
    python3 "$ROOT/scripts/render-config.py" --keycloak-only
    exec python3 "$ROOT/scripts/cpm-compose.py" docker compose --env-file "$ROOT/.env" \
        -f "$ROOT/compose.yaml" -f "$ROOT/compose.keycloak-only.yaml" -- "$@"
fi
python3 "$ROOT/scripts/render-config.py"
exec python3 "$ROOT/scripts/cpm-compose.py" docker compose --env-file "$ROOT/.env" -f "$ROOT/compose.yaml" -- "$@"
