FROM postgres:17.12-alpine3.24@sha256:b1a82bbd00d3a590fa07ae000cf6043af30b41589fe4d1bfc758239d5ea610d7

USER root
RUN apk upgrade --no-cache
RUN rm /usr/local/bin/gosu \
    && adduser -D -u 999 -G postgres -h /var/lib/postgresql/data pgdata

ENV HOME=/var/lib/postgresql/data
USER pgdata
