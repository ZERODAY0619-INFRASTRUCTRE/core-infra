# syntax=docker/dockerfile:1
ARG BASE_IMAGE
FROM --platform=$BUILDPLATFORM ghcr.io/techarohq/anubis@sha256:cb7de96564da9b3f9de363af9f931ac7cb4cbc02243befc58387e31745b96e27 AS upstream_anubis
FROM --platform=$BUILDPLATFORM golang:1.27.5@sha256:69a66737734b5ce5a8fd0d5f4a6f2cfa052d4c5771d9617947b0603680551deb AS themed_anubis
WORKDIR /src
ADD --checksum=sha256:037b101bf401070779cd60ae637eb9cab380c06f736f2c261c427805115ad43c https://github.com/TecharoHQ/anubis/releases/download/v1.29.0/anubis-src-vendor-npm-1.29.0.tar.gz /tmp/upstream.tar.gz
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
      go build -mod=vendor -trimpath -ldflags="-s -w -X github.com/TecharoHQ/anubis.Version=v1.29.0 -X main.themeRevision=$revision" -o /out/anubis ./cmd/anubis; \
    install -Dm644 LICENSE /out/licenses/anubis

FROM oven/bun:1.4.5-slim@sha256:b780593f3e10918cbdaec3d5a08d52224b9198069a65eb47812085c2ec007643 AS patched_bun
FROM ${BASE_IMAGE}

USER root
COPY --from=patched_bun /usr/local/bin/bun /usr/local/bin/bun
COPY --from=themed_anubis /out/anubis /ko-app/anubis
COPY --from=themed_anubis /out/licenses/anubis /usr/share/doc/anubis/copyright
RUN apt-get -o APT::Update::Error-Mode=any update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*
