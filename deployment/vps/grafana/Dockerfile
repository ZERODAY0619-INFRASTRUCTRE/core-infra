FROM grafana/grafana:13.4.1@sha256:5733544633c2af3000acf7cb689848aaa9a87f8562d15e3f27b3f0f1341263a7 AS upstream
FROM python:3.12-alpine@sha256:3ed2b2d6f92e4b4fce1ae0ea0e6759f05799626387ec288962e947565ab7d3dc AS patch
COPY --from=upstream /usr/share/grafana/public/build/99947.*.js /usr/share/grafana/public/build/56092.*.js /usr/share/grafana/public/build/runtime.*.js /usr/share/grafana/public/build/assets-manifest.json /patched/
COPY patches/ /patches/
RUN --network=none python /patches/package-home.py /patched
FROM upstream
COPY --from=patch /patched/ /usr/share/grafana/public/build/
