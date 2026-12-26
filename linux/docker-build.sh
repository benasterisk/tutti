#!/bin/sh
# Builds the Linux packages inside an Ubuntu 22.04 container, so that they run on
# 22.04 and everything newer. Run on a machine with Docker. The build environment is
# an image made once (linux/Dockerfile); downloaded crates and compiled objects are
# kept in two volumes between runs.
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
docker build -q -t tutti-linux-build -f "$ROOT/linux/Dockerfile" "$ROOT/linux" >/dev/null
docker run --rm -v "$ROOT":/src -v tutti-registry:/root/.cargo/registry -v tutti-target:/src/target \
  tutti-linux-build sh linux/build.sh
