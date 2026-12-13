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
    test "$(./aigo-server --version)" = "aigo-server 2.0.4"; \
    test "$(./continuum-router --version)" = "continuum-router 2.3.1"; \
    chmod 0555 aigo aigo-server continuum-router; \
    chmod -R a+rX model-metadata.d model-metadata.yaml

LABEL org.opencontainers.image.title="AI:GO headless server" \
      org.opencontainers.image.version="2.0.4" org.tomori.flavor="continuum-2.3.1-r1"
ENV HOME=/var/lib/aigo AIGO_DATA_DIR=/var/lib/aigo PATH="/opt/aigo:${PATH}"
USER 41983:41983
ENTRYPOINT ["/opt/aigo/aigo-server"]
CMD ["--config", "/etc/aigo.toml", "--pid-file", "/run/aigo/server.pid"]
