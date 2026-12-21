FROM rust:1.100.1-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS launcher
WORKDIR /build
COPY launcher/ ./
COPY adaptive.conf.example /adaptive.conf.example
RUN --network=none cargo test --locked --offline && cargo build --locked --offline --release

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
ARG TARGETARCH

# The server archive includes its compatible Continuum Router and model metadata.
WORKDIR /opt/aigo
RUN --network=none --mount=type=bind,target=/release \
    set -eu; \
    case "$TARGETARCH" in arm64) arch=aarch64 ;; amd64) arch=x86_64 ;; *) exit 1 ;; esac; \
    cd /release/dist; \
    for component in server cli; do \
        archive="aigo-$component-linux-$arch.tar.gz"; \
        grep -F "  $archive" ../SHA256SUMS | sha256sum --strict --check -; \
        tar --no-same-owner -xzf "$archive" -C /opt/aigo; \
    done; \
    cd /opt/aigo; \
    test "$(./aigo-server --version)" = "aigo-server 2.1.0-canary.261217"; \
    test "$(./aigo --version)" = "backend-ai-go 2.1.0-canary.261217"; \
    test "$(./continuum-router --version)" = "continuum-router 2.4.0"; \
    mv continuum-router continuum-router.bin; \
    chmod 0555 aigo aigo-server continuum-router.bin; \
    chmod -R a+rX model-metadata.d

COPY --from=launcher --chmod=0555 /build/target/release/continuum-launcher /opt/aigo/continuum-router
LABEL org.opencontainers.image.title="AI:GO headless server" \
      org.opencontainers.image.version="2.1.0-canary.261217" org.tomori.flavor="continuum-2.4.0-r2"
ENV HOME=/var/lib/aigo AIGO_DATA_DIR=/var/lib/aigo PATH="/opt/aigo:${PATH}"
USER 41983:41983
ENTRYPOINT ["/opt/aigo/aigo-server"]
CMD ["--config", "/etc/aigo.toml", "--pid-file", "/run/aigo/server.pid"]
