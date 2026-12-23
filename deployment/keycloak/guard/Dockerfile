FROM rust:1.100.1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS builder
RUN cargo install --locked --git https://github.com/TomoriLab/netguard \
    --rev 14bfbb52f62cadc018d703b27a3fac1330f162f9 netguard \
    && test "$(netguard --version)" = "netguard 0.2.0"

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime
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
