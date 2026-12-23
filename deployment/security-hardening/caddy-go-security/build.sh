#!/bin/sh
set -eu

# Compile the upstream entry point and the reviewed plugin set in one locked module.
# Resolving a new module with xcaddy can silently select older transitive versions.
caddy_dir=$(go list -mod=readonly -m -f '{{.Dir}}' github.com/caddyserver/caddy/v2)
plugins=$(go list -mod=readonly -m -f '{{.Path}}')
mkdir -p cmd/release
sed "/github.com\\/caddyserver\\/caddy\\/v2\\/modules\\/standard/a\\    _ \"$plugins\"" \
  "$caddy_dir/cmd/caddy/main.go" > cmd/release/main.go
grep -Fq "_ \"$plugins\"" cmd/release/main.go
CGO_ENABLED=0 GOOS="$TARGETOS" GOARCH="$TARGETARCH" go build -mod=readonly -trimpath \
  -ldflags="-s -w" -o "${CADDY_OUTPUT:-/usr/bin/caddy}" ./cmd/release
