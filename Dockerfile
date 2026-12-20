# syntax=docker/dockerfile:1
FROM rust:1.96-bookworm AS build

RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config protobuf-compiler cmake \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY web/ web/

# The default development image trades build time for speed of iteration.
# A release build can be selected with --build-arg BUILD_PROFILE=release.
ARG BUILD_PROFILE=dev
ENV CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_INCREMENTAL=false
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    touch src/main.rs \
    && cargo build --locked --profile "$BUILD_PROFILE" --bin rustwa \
    && if [ "$BUILD_PROFILE" = dev ]; then BUILD_DIR=debug; else BUILD_DIR="$BUILD_PROFILE"; fi \
    && install -D -m 0755 "target/$BUILD_DIR/rustwa" /out/rustwa

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 65532 -g 65532 -m 0700 /data

COPY --from=build /out/rustwa /usr/local/bin/rustwa
USER 65532:65532
WORKDIR /data
ENV HOME=/data RUSTWA_DATA_DIR=/data RUSTWA_HTTP_ADDRESS=0.0.0.0:18093
VOLUME ["/data"]
EXPOSE 18093
ENTRYPOINT ["rustwa"]
CMD ["http"]
