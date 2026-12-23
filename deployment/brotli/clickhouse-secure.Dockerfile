FROM clickhouse/clickhouse-server:26.9.59.12-alpine@sha256:c1bc487ef2fbadd014ab3e35457538aafc2816522c1b8a501c2a8fc41e34d588

USER root
RUN apk update \
    && apk upgrade --no-cache \
    && rm -rf /var/cache/apk/*
