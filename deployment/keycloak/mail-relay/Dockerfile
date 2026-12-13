FROM rust:1.100.1-alpine3.24@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS builder
RUN apk add --no-cache build-base linux-headers perl openssl
WORKDIR /build
COPY Cargo.lock Cargo.toml ./
COPY src/ src/
RUN cargo fetch --locked
RUN --network=none cargo test --frozen && cargo build --release --frozen

FROM scratch
COPY --from=builder --chmod=0555 /build/target/release/mail-relay /relay
LABEL org.opencontainers.image.title="SSO mail relay" org.opencontainers.image.version="2026.12.13" org.tomori.flavor="cloudflare-rust-r1"
USER 41981:41981
ENTRYPOINT ["/relay"]
CMD ["relay"]
