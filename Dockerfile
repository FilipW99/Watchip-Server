# syntax=docker/dockerfile:1
# Builds Watchip from source:
#   docker build -t watchip .
#   docker run -p 8460:8460 -v watchip-data:/data -v /path/to/media:/media:ro watchip
# Release images are built by .github/workflows/release.yml from
# docker/Dockerfile.release instead.

FROM node:24-slim AS web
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
# ffmpeg is Jellyfin's build. Like Debian's it has zscale for converting HDR
# on the processor, and it can also convert HDR on NVIDIA cards
# (tonemap_cuda). It runs as a separate process; Watchip doesn't link it.
# The key is Jellyfin's signing key, fingerprint
# 4918 AABC 486C A052 358D  778D 4902 3CD0 1DE2 1A7B.
ADD --chmod=644 --checksum=sha256:a0cde241ae297fa6f0265c0bf15ce9eb9ee97c008904a59ab367a67d59532839 \
    https://repo.jellyfin.org/jellyfin_team.gpg.key /etc/apt/keyrings/jellyfin.asc
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tini \
    && printf '%s\n' 'Types: deb' 'URIs: https://repo.jellyfin.org/debian' 'Suites: trixie' \
        'Components: main' 'Signed-By: /etc/apt/keyrings/jellyfin.asc' \
        > /etc/apt/sources.list.d/jellyfin.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends jellyfin-ffmpeg8 \
    && rm -rf /var/lib/apt/lists/* \
    && /usr/lib/jellyfin-ffmpeg/ffmpeg -hide_banner -version \
    && useradd --system --uid 1000 --user-group --home-dir /data --no-create-home watchip \
    && mkdir -p /data \
    && chown watchip:watchip /data
COPY --from=server /src/target/release/watchip /usr/local/bin/watchip
COPY --from=web /src/web/dist /usr/share/watchip/web
ENV WATCHIP_DATA_DIR=/data \
    WATCHIP_BIND=0.0.0.0:8460 \
    WATCHIP_WEB_DIR=/usr/share/watchip/web \
    PATH=/usr/lib/jellyfin-ffmpeg:$PATH \
    NVIDIA_DRIVER_CAPABILITIES=compute,video,utility
VOLUME ["/data"]
EXPOSE 8460
USER watchip
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/watchip"]
