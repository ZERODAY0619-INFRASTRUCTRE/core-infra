FROM clickhouse/clickhouse-server:26.9.54.4-alpine@sha256:cfa003fc6d5516369dbbfa03fe7454c0d9d2828057a6067c17659fcc935057a7

USER root
RUN apk update \
    && apk upgrade --no-cache \
    && rm -rf /var/cache/apk/*
