#!/bin/sh
# Builds the Linux packages inside an Ubuntu 22.04 container, so that they run on
# 22.04 and everything newer. Run from anywhere on a machine with Docker; the cargo
# cache is kept in the "tutti-cargo" volume between runs.
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
docker run --rm -v "$ROOT":/src -v tutti-cargo:/root/.cargo -v tutti-target:/src/target -w /src \
  -e DEBIAN_FRONTEND=noninteractive ubuntu:22.04 sh -c '
    apt-get update -qq &&
    apt-get install -y -qq --no-install-recommends ca-certificates curl build-essential pkg-config \
      libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev libjack-jackd2-dev libxdo-dev libssl-dev >/dev/null &&
    ([ -x /root/.cargo/bin/cargo ] || curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null) &&
    sh linux/build.sh'
