#!/usr/bin/env bash
# Prints the release notes' Downloads section, which says which file is for
# what, grouped into apps, server and checking: GitHub lists a release's
# files by name only. The links point at the release's files; the Mac ones
# work once the Mac builds have been added. Lists rather than tables, since
# servers show the start of the notes as plain lines under Settings →
# Updates.
# Usage: downloads-notes.sh <version> [<jellyfin-ffmpeg version, such as 8.1.4-1>]
set -euo pipefail

version="${1:-}"
if [ -z "$version" ]; then
  echo "Usage: downloads-notes.sh <version> [<jellyfin-ffmpeg version>]" >&2
  exit 1
fi
ffmpeg="${2:-}"
repo="${GITHUB_REPOSITORY:-FilipW99/Watchip-Server}"
owner=$(printf '%s' "${repo%%/*}" | tr '[:upper:]' '[:lower:]')
base="https://github.com/$repo/releases/download/v$version"

# shellcheck disable=SC2016 # the backticks are Markdown
file() { printf '[`%s`](%s/%s)' "$1" "$base" "$1"; }

cat <<EOF

### Downloads

#### Apps

- Mac with Apple silicon or Intel, macOS 14 and newer: $(file "watchip-app-macos-$version.zip")
- Windows 10 (version 2004 and newer) or 11, most PCs: $(file "watchip-app-windows-$version-x64.zip")
- Windows on Arm, such as Snapdragon laptops: $(file "watchip-app-windows-$version-arm64.zip")
- LG TV, installed with Developer Mode: $(file "watchip-app-lg-$version.ipk")
- iPhone, iPad, Apple TV, Android and Samsung TVs: not downloads yet, see the [README](https://github.com/$repo#readme)

#### Server

- Docker, x86_64 or arm64, with ffmpeg included: \`docker pull ghcr.io/$owner/watchip-server:$version\`
- Linux, x86_64: $(file "watchip-$version-x86_64-unknown-linux-gnu.tar.gz")
- Linux, arm64 (such as a 64-bit Raspberry Pi): $(file "watchip-$version-aarch64-unknown-linux-gnu.tar.gz")
- Mac with Apple silicon: $(file "watchip-$version-aarch64-apple-darwin.tar.gz")
- Mac with Intel: $(file "watchip-$version-x86_64-apple-darwin.tar.gz")
- Windows, x64: $(file "watchip-$version-x86_64-pc-windows-msvc.zip")

The archives need ffmpeg installed. Once running, they update themselves under *Settings → Updates*.

#### Checking the files

- $(file SHA256SUMS.txt): the SHA-256 of every file, signed with Watchip's minisign key in $(file SHA256SUMS.txt.minisig)
EOF
if [ -n "$ffmpeg" ]; then
  echo "- $(file "jellyfin-ffmpeg-$ffmpeg-source.tar.gz"): the source of the ffmpeg in the Docker image (see *Third-party software*)"
fi
