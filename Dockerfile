# syntax=docker/dockerfile:1
FROM rust:1.92-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY src ./src
COPY web ./web
COPY studio ./studio
COPY integrations ./integrations
COPY branding ./branding
RUN cargo build --locked --release

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 ca-certificates openssh-client poppler-utils tzdata git \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /data /src
WORKDIR /src
COPY --from=builder /src/target/release/reddington /usr/local/bin/reddington
COPY --from=builder /src/integrations /src/integrations
COPY --from=builder /src/studio /src/studio
ENV REDDINGTON_ADDR=0.0.0.0:3217 \
    REDDINGTON_DATA_DIR=/data \
    REDDINGTON_CONTAINER=1 \
    REDDINGTON_DB=/data/workflows.sqlite
EXPOSE 3217
VOLUME ["/data"]
CMD ["reddington"]
