FROM ghcr.io/synzen/monitorss-feed-requests@sha256:09193712239279d0efe117e1ff15e4961e216f847c4a7dc528c43e1d1cd97f4b
USER root
RUN apt-get -o APT::Update::Error-Mode=any update && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends && rm -rf /var/lib/apt/lists/*
