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
# Where to get the source of this ffmpeg build, which is under the GPL v3
# (see THIRD-PARTY-NOTICES.md). Jellyfin tags each build on GitHub: package
# version 8.1.3-2-trixie is tag v8.1.3-2.
RUN version="$(dpkg-query --show --showformat='${Version}' jellyfin-ffmpeg8)" \
    && tag="v${version%-*}" \
    && if ! printf '%s\n' "$tag" | grep -Eqx 'v[0-9]+(\.[0-9]+)+-[0-9]+'; then \
        echo "Can't tell the source tag for jellyfin-ffmpeg8 $version" >&2; exit 1; fi \
    && test -f /usr/share/common-licenses/GPL-3 \
    && test -f /usr/share/doc/jellyfin-ffmpeg8/copyright \
    && mkdir -p /usr/share/doc/watchip \
    && printf '%s\n' \
        "This image includes Jellyfin's build of FFmpeg: the jellyfin-ffmpeg8" \
        "package, version $version, in /usr/lib/jellyfin-ffmpeg." \
        "It is licensed under the GNU General Public License v3.0 or later;" \
        "the licence text is in /usr/share/common-licenses/GPL-3." \
        "" \
        "Its source code, with the scripts that build it, is at" \
        "https://github.com/jellyfin/jellyfin-ffmpeg/tree/$tag" \
        "" \
        "See THIRD-PARTY-NOTICES.md in this folder for the libraries that" \
        "come with it." \
        > /usr/share/doc/watchip/ffmpeg-source.txt
COPY LICENSE THIRD-PARTY-NOTICES.md docker/licenses/ /usr/share/doc/watchip/
COPY --from=server /src/target/release/watchip /usr/local/bin/watchip
COPY --from=web /src/web/dist /usr/share/watchip/web
# WATCHIP_PACKAGE tells Watchip it runs in this image, so for updates it
# shows how to pull a new image instead of replacing its own files.
ENV WATCHIP_DATA_DIR=/data \
    WATCHIP_BIND=0.0.0.0:8460 \
    WATCHIP_PACKAGE=docker \
    WATCHIP_WEB_DIR=/usr/share/watchip/web \
    PATH=/usr/lib/jellyfin-ffmpeg:$PATH \
    NVIDIA_DRIVER_CAPABILITIES=compute,video,utility
VOLUME ["/data"]
EXPOSE 8460
USER watchip
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/watchip"]
