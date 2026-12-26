# Relay server only: a static binary in an empty image.
FROM rust:1-alpine AS build
WORKDIR /src
COPY Cargo.toml ./
COPY proto proto
COPY update update
COPY server server
# The audio client is not built here; keep the workspace to the two crates needed.
RUN sed -i 's/members = .*/members = ["proto", "update", "server"]/' Cargo.toml \
 && cargo build --release -p tutti-server

FROM scratch
COPY --from=build /src/target/release/tutti-server /tutti-server
EXPOSE 4800/udp 4801/udp
ENTRYPOINT ["/tutti-server"]
