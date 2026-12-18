# gavel netlab: one image for the lab's server and client containers.
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends iproute2 iputils-ping dnsutils curl iptables dnsmasq python3 procps \
 && rm -rf /var/lib/apt/lists/*
