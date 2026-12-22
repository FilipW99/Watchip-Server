#!/usr/bin/env bash
# Signs a release's SHA256SUMS.txt with minisign. Watchip servers update
# themselves only from releases whose checksums carry a signature from a key
# built into them, so a release changed by anyone without the secret key
# isn't installed.
#
# The secret key is the MINISIGN_SECRET_KEY repository secret, made with
# `minisign -G -W` (see CONTRIBUTING.md): an SLH-DSA key from minisign 2, or
# an Ed25519 one. MINISIGN_PASSWORD is only needed for a key that has a
# password. The public key is in crates/watchip-server/src/update/verify.rs.
#
# Usage: sign.sh <file> <version>. Writes <file>.minisig, signed together
# with the trusted comment "watchip <version>".
set -euo pipefail

file="$1"
version="$2"
# The keys in RELEASE_KEYS (not the test keys further down the file).
public_keys=$(awk '/^const RELEASE_KEYS/ { on = 1 } on { print } on && /\];/ { exit }' \
  crates/watchip-server/src/update/verify.rs | grep -oE '(RW|U0)[A-Za-z0-9+/]{54}' || true)

if [ -z "${MINISIGN_SECRET_KEY:-}" ]; then
  if [ -n "$public_keys" ]; then
    echo "::error title=Release not signed::The MINISIGN_SECRET_KEY secret is missing. Servers won't install an unsigned release by themselves. Add the secret (see CONTRIBUTING.md) and re-run this job."
    exit 1
  fi
  echo "::warning title=Release not signed::No signing key is set up yet, so servers will show this release but not install it by themselves. See \"Signing releases\" in CONTRIBUTING.md."
  exit 0
fi

if [ -z "$public_keys" ]; then
  echo "::error title=No public key::MINISIGN_SECRET_KEY is set, but RELEASE_KEYS in crates/watchip-server/src/update/verify.rs has no public key, so servers would reject this release. Add the public key there (see CONTRIBUTING.md)."
  exit 1
fi

# Minisign 2 reads both kinds of key; Ubuntu's minisign (0.11) only
# Ed25519 ones. Build a pinned minisign 2 unless one is installed.
minisign_tag=2.0.1
minisign_commit=b9f8a1081cf14b19db99268af3a03288a9bd3f63
minisign=minisign
if ! minisign -v 2> /dev/null | grep -q '^minisign [2-9]'; then
  build=$(mktemp -d)
  sudo apt-get update -qq
  sudo apt-get install -y -qq --no-install-recommends cmake libsodium-dev pkg-config > /dev/null
  git -c advice.detachedHead=false clone -q --depth 1 --branch "$minisign_tag" https://github.com/jedisct1/minisign.git "$build/src"
  if [ "$(git -C "$build/src" rev-parse HEAD)" != "$minisign_commit" ]; then
    echo "::error title=Unexpected minisign source::minisign $minisign_tag isn't commit $minisign_commit any more."
    exit 1
  fi
  cmake -S "$build/src" -B "$build/out" -DCMAKE_BUILD_TYPE=Release > /dev/null
  cmake --build "$build/out" > /dev/null
  minisign="$build/out/minisign"
fi

key_file=$(mktemp)
trap 'rm -f "$key_file"' EXIT
printf '%s\n' "$MINISIGN_SECRET_KEY" > "$key_file"
rm -f "$file.minisig"
printf '%s\n' "${MINISIGN_PASSWORD:-}" \
  | "$minisign" -S -s "$key_file" -m "$file" -t "watchip $version" -x "$file.minisig"

# Make sure servers will accept it: the secret must match a public key in
# the source.
for key in $public_keys; do
  if "$minisign" -V -q -P "$key" -m "$file" -x "$file.minisig"; then
    echo "Signed $file for watchip $version with key $key"
    exit 0
  fi
done
echo "::error title=Wrong signing key::The MINISIGN_SECRET_KEY secret doesn't match any public key in crates/watchip-server/src/update/verify.rs, so servers would reject this release."
exit 1
