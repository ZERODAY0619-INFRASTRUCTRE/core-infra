#!/bin/sh
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
python3 "$ROOT/scripts/app-source.py" prepare
"$ROOT/scripts/validate.sh"
APP="$ROOT/apps/caddy-proxy-manager"
REV=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["patched_tree"][:12])' "$ROOT/patches/caddy-proxy-manager/upstream.json")
VERSION=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$ROOT/patches/caddy-proxy-manager/upstream.json")
APP_VERSION="${VERSION}+tomori.${REV}"
case "${1:-all}" in
  all) set -- web caddy anubis netguard clickhouse ;;
  web|caddy|anubis|netguard|clickhouse) set -- "$1" ;;
  *) echo "Usage: $0 [all|web|caddy|anubis|netguard|clickhouse]" >&2; exit 2 ;;
esac
for component in "$@"; do
  image=$(python3 "$ROOT/scripts/images.py" "$component")
  case "$component" in
    web|caddy)
      APP_VERSION="$APP_VERSION" "$ROOT/deployment/security-hardening/build-secure-$component.sh" "$image"
      ;;
    anubis)
      docker build --network "${CPM_BUILD_NETWORK:-host}" \
        --label "org.opencontainers.image.revision=$REV" \
        --label "org.opencontainers.image.version=$APP_VERSION" \
        --build-arg "APP_VERSION=$APP_VERSION" \
        -f "$APP/docker/anubis/Dockerfile" -t "$image-base" "$APP"
      docker build --network "${CPM_BUILD_NETWORK:-host}" \
        --build-arg "BASE_IMAGE=$image-base" \
        -f "$ROOT/deployment/security-hardening/anubis-secure.Dockerfile" \
        -t "$image" "$ROOT/deployment/security-hardening"
      ;;
    netguard)
      docker build --network "${CPM_BUILD_NETWORK:-host}" -t "$image" "$ROOT/deployment/netguard"
      ;;
    clickhouse)
      docker build --network "${CPM_BUILD_NETWORK:-host}" \
        -f "$ROOT/deployment/security-hardening/clickhouse-secure.Dockerfile" -t "$image" "$ROOT/deployment/security-hardening"
      ;;
  esac
  printf 'Built %s\n' "$image"
done
