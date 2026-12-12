FROM postgres:17.12-alpine3.24@sha256:df4939fd88f9ee26401fafed5288c170bd5898da6bf640aa904192aed8f18c1c

USER root
RUN apk upgrade --no-cache
RUN rm /usr/local/bin/gosu \
    && adduser -D -u 999 -G postgres -h /var/lib/postgresql/data pgdata

ENV HOME=/var/lib/postgresql/data
USER pgdata
