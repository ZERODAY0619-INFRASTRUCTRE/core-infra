FROM rust:1.100.1-alpine3.24@sha256:8dff9d92dbf2ec89a5f1dca2cc9f1e8fff245268023e8697a1c219c5c175f31d AS builder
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
