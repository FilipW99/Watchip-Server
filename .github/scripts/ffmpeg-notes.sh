#!/usr/bin/env bash
# Prints the release notes section about the ffmpeg build in the Docker
# image, which is Jellyfin's and under the GPL v3: its version, and where
# its source is. The release workflow attaches a copy of that source.
# Usage: ffmpeg-notes.sh <jellyfin-ffmpeg tag, such as v8.1.3-2>
set -euo pipefail

tag="${1:-}"
if [ -z "$tag" ]; then
  echo "Usage: ffmpeg-notes.sh <jellyfin-ffmpeg tag>" >&2
  exit 1
fi
version="${tag#v}"
repo="${GITHUB_REPOSITORY:-FilipW99/Watchip-Server}"
ref="${GITHUB_REF_NAME:-main}"

cat <<EOF

### Third-party software

The Docker image includes [Jellyfin's ffmpeg](https://github.com/jellyfin/jellyfin-ffmpeg) $version, which is licensed under the GPL v3. Its source is at https://github.com/jellyfin/jellyfin-ffmpeg/tree/$tag, and a copy is attached below as \`jellyfin-ffmpeg-$version-source.tar.gz\`. See [THIRD-PARTY-NOTICES.md](https://github.com/$repo/blob/$ref/THIRD-PARTY-NOTICES.md) for the libraries that come with it.
EOF
