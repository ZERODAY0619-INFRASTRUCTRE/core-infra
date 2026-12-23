FROM quay.io/keycloak/keycloak@sha256:9e492e285f1fc43166e7d57dc3c65dc0bb4ed91655e09277e6ba7b10be619824 AS release
FROM docker.io/library/caddy@sha256:9ee998103a2bc0d4392bbe9738b4069da1562d6920b3cd8088cfd098a8270120 AS epoll
COPY --from=release /opt/keycloak/lib/lib/main/io.netty.netty-transport-native-epoll-*-linux-aarch_64.jar /tmp/epoll.jar
RUN mkdir /native && unzip -p /tmp/epoll.jar META-INF/native/libnetty_transport_native_epoll_aarch_64.so > /native/libnetty_transport_native_epoll_aarch_64.so && test -s /native/libnetty_transport_native_epoll_aarch_64.so
FROM registry.access.redhat.com/ubi9/openjdk-25-runtime@sha256:ef1538805ba6d42cbbdf3b384905a4e025c6d4e748eef8e2fef9c939975e32fd
COPY --from=release --chown=1000:0 /opt/keycloak/ /opt/keycloak/
COPY --chmod=0555 start.sh /opt/keycloak/start-sso.sh
ENV KC_RUN_IN_CONTAINER=true KC_DB=postgres KC_HEALTH_ENABLED=true KC_METRICS_ENABLED=true
USER 1000:0
WORKDIR /opt/keycloak
RUN JAVA_OPTS_KC_HEAP="-Xms128m -Xmx650m" JAVA_OPTS_APPEND=-XX:ActiveProcessorCount=2 /opt/keycloak/bin/kc.sh build
COPY --from=epoll --chmod=0555 /native/ /opt/idp-native/
ENTRYPOINT ["/opt/keycloak/start-sso.sh"]
LABEL org.opencontainers.image.version="26.8.4" org.opencontainers.image.title="Keycloak" org.tomori.flavor="jdk25-uds"
