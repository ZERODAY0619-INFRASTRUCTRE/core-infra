FROM alpine:3.24@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf
RUN apk update \
    && apk upgrade --no-cache \
    && apk add --no-cache nftables iproute2 python3
COPY entrypoint.sh /entrypoint.sh
COPY certificate-egress.py /certificate-egress.py
ENTRYPOINT ["sh", "/entrypoint.sh"]
