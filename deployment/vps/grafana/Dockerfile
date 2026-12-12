FROM grafana/grafana:13.4.0@sha256:0dcf4655bb133fe9f477dadc16c89b28d3da234b4598221ea693c391ac0d68b2 AS upstream
FROM python:3.12-alpine@sha256:bc21b0346f531d55bcf3759f1f03df668fa0f0ba6bb1f5fa50f395f9dd680ea7 AS patch
COPY --from=upstream /usr/share/grafana/public/build/99947.*.js /usr/share/grafana/public/build/56092.*.js /usr/share/grafana/public/build/runtime.*.js /usr/share/grafana/public/build/assets-manifest.json /patched/
COPY patches/ /patches/
RUN --network=none python /patches/package-home.py /patched
FROM upstream
COPY --from=patch /patched/ /usr/share/grafana/public/build/
