FROM golang:1.27.5@sha256:69a66737734b5ce5a8fd0d5f4a6f2cfa052d4c5771d9617947b0603680551deb AS builder

RUN git clone --depth 1 --branch v8.0.0 https://github.com/maxmind/geoipupdate.git /src \
    && test "$(git -C /src rev-parse HEAD)" = 07618e0e7cacbe7aaebbc26cafb54c2a9f2f3bc3
WORKDIR /src
RUN go get golang.org/x/net@v0.65.0 \
    && CGO_ENABLED=0 go build -trimpath \
        -ldflags '-s -w -X main.version=8.0.0-security-20261213' \
        -o /geoipupdate ./cmd/geoipupdate

FROM localhost/tomori/geoipupdate:8.0.0-alpine-base
RUN apk upgrade --no-cache
COPY --from=builder /geoipupdate /usr/bin/geoipupdate
