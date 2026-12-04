FROM clickhouse/clickhouse-server:26.9.45.22-alpine

USER root
RUN apk update \
    && apk upgrade --no-cache \
    && rm -rf /var/cache/apk/*
