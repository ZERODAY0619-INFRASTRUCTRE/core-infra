FROM rust:1.100.1-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS builder
RUN cargo install --locked --git https://github.com/TomoriLab/netguard \
    --rev 14bfbb52f62cadc018d703b27a3fac1330f162f9 netguard \
    && test "$(netguard --version)" = "netguard 0.2.0"

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS runtime
RUN apt-get update -o APT::Update::Error-Mode=any \
    && apt-get install -y --no-install-recommends nftables
COPY --from=builder /usr/local/cargo/bin/netguard /usr/bin/netguard
RUN --network=none set -eu; \
    netguard --version; nft --version; mkdir /payload; \
    cp --parents /usr/bin/netguard /usr/sbin/nft /payload; \
    ldd /usr/bin/netguard /usr/sbin/nft | awk '/=> \// {print $3} NF == 2 && $1 ~ /^\// {print $1}' | \
        sort -u | xargs -r cp -L --parents -t /payload

FROM scratch
COPY --from=runtime /payload/ /
ENV PATH=/usr/bin:/usr/sbin
RUN --network=none ["/usr/bin/netguard", "--version"]
ENTRYPOINT ["/usr/bin/netguard"]
