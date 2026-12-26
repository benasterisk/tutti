# The build environment of the Linux packages: Ubuntu 22.04, so that what is built
# here runs on 22.04 and everything newer. Used by linux/docker-build.sh.
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive PATH=/root/.cargo/bin:$PATH
RUN apt-get update -qq \
 && apt-get install -y -qq --no-install-recommends ca-certificates curl build-essential pkg-config dpkg-dev \
      libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev libjack-jackd2-dev libxdo-dev libssl-dev \
 && rm -rf /var/lib/apt/lists/* \
 && curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
WORKDIR /src
