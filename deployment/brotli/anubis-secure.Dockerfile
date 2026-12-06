# syntax=docker/dockerfile:1
ARG BASE_IMAGE
FROM --platform=$BUILDPLATFORM ghcr.io/techarohq/anubis@sha256:5fcbce70ee6168be5b226d19bec90111d0acd0daf13028fa06b044cf3ebbbd5f AS upstream_anubis
FROM --platform=$BUILDPLATFORM golang:1.27.4@sha256:205c7636d74e0ffbe3d007162df7d74f859f5a8c8322dfb9f907977686c126cf AS themed_anubis
WORKDIR /src
ADD --checksum=sha256:524faa5da63fe45ccc8f070cd8bb12c2ac98599ed4832a17b42c2d09c19c66c2 https://github.com/TecharoHQ/anubis/releases/download/v1.28.2/anubis-src-vendor-npm-1.28.2.tar.gz /tmp/upstream.tar.gz
RUN tar -xzf /tmp/upstream.tar.gz --strip-components=1 && rm /tmp/upstream.tar.gz
# The release image contains the exact workers and WASM modules that clients already cache.
RUN --network=none --mount=type=bind,from=upstream_anubis,source=/ko-app/anubis,target=/tmp/upstream-anubis \
    /tmp/upstream-anubis -extract-resources /tmp/upstream-assets \
    && rm -r web/static && mv /tmp/upstream-assets/static web/static && rm -r /tmp/upstream-assets
COPY anubis/theme.css /tmp/theme.css
COPY anubis/theme.go cmd/anubis/theme.go
ARG TARGETOS
ARG TARGETARCH
RUN --network=none set -eu; \
    test -s xess/xess.min.css && test -s web/static/js/main.mjs; \
    cat /tmp/theme.css >> xess/xess.min.css; \
    revision=$(sha256sum /tmp/theme.css | cut -c1-16); \
    CGO_ENABLED=0 GOOS="$TARGETOS" GOARCH="$TARGETARCH" GOTOOLCHAIN=local \
      go build -mod=vendor -trimpath -ldflags="-s -w -X github.com/TecharoHQ/anubis.Version=v1.28.2 -X main.themeRevision=$revision" -o /out/anubis ./cmd/anubis; \
    install -Dm644 LICENSE /out/licenses/anubis

FROM oven/bun:1.4.4-slim@sha256:1846adf22496bd711036aae8be147e57bdebbaea2e5264e3e0b5af1db187d9a4 AS patched_bun
FROM ${BASE_IMAGE}

USER root
COPY --from=patched_bun /usr/local/bin/bun /usr/local/bin/bun
COPY --from=themed_anubis /out/anubis /ko-app/anubis
COPY --from=themed_anubis /out/licenses/anubis /usr/share/doc/anubis/copyright
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*
