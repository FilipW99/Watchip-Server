# Builds Watchip from source:
#   docker build -t watchip .
#   docker run -p 8460:8460 -v watchip-data:/data -v /path/to/media:/media:ro watchip
# Release images are built by .github/workflows/release.yml from
# docker/Dockerfile.release instead.

FROM node:25-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-trixie AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY watchip.example.toml ./
RUN cargo build --release --locked --package watchip-server

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg ca-certificates tini \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 1000 --user-group --home-dir /data --no-create-home watchip \
    && mkdir -p /data \
    && chown watchip:watchip /data
COPY --from=server /src/target/release/watchip /usr/local/bin/watchip
COPY --from=web /src/web/dist /usr/share/watchip/web
ENV WATCHIP_DATA_DIR=/data \
    WATCHIP_BIND=0.0.0.0:8460 \
    WATCHIP_WEB_DIR=/usr/share/watchip/web
VOLUME ["/data"]
EXPOSE 8460
USER watchip
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/watchip"]
