#!/usr/bin/env bash
# Packages one release archive: the binary for a target, the web client and
# the docs. Usage: package.sh <target> [<exe suffix>]
# Expects the binary in target/<target>/release and the web client in
# web-dist/. Writes dist/watchip-<version>-<target>.tar.gz (.zip on Windows).
set -euo pipefail

target="$1"
exe="${2:-}"

if [ "${IS_RELEASE:-false}" = "true" ]; then
  version="${GITHUB_REF_NAME#v}"
else
  version="dev-${GITHUB_SHA::7}"
fi
name="watchip-${version}-${target}"

mkdir -p "dist/$name"
cp "target/$target/release/watchip$exe" "dist/$name/"
cp -R web-dist "dist/$name/web"
cp README.md LICENSE CHANGELOG.md watchip.example.toml "dist/$name/"
cd dist
if [ "${RUNNER_OS:-}" = "Windows" ]; then
  7z a -tzip "$name.zip" "$name" > /dev/null
else
  tar -czf "$name.tar.gz" "$name"
fi
rm -rf "$name"
