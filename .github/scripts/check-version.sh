#!/usr/bin/env bash
# Checks that every file carrying Watchip's version says the same as
# Cargo.toml, and, given a tag's version, that the tag matches too. The
# release workflow runs it before building, so a tag published before its
# release pull request is merged fails at once, instead of shipping a server
# that calls itself the previous version (and that servers then refuse to
# install, as happened with v1.1.0).
#
# Usage: check-version.sh [<tag version>]   e.g. check-version.sh 1.2.0
set -euo pipefail

cd "$(dirname "$0")/../.."

# The first match of a sed expression in a file, or nothing.
first() { sed -n "$2" "$1" | head -n 1; }

version=$(first Cargo.toml '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p')
if [ -z "$version" ]; then
  echo "::error title=Version::No version under [workspace.package] in Cargo.toml"
  exit 1
fi
# Apple's version is numbers only: 1.2.0-beta.1 is 1.2.0 there.
numbers=${version%%-*}

failed=0
expect() { # <file> <found> <wanted>
  if [ "$2" != "$3" ]; then
    echo "::error file=$1,title=Version::$1 says '${2:-nothing}', expected $3 (from Cargo.toml)"
    failed=1
  else
    echo "$1: $2"
  fi
}

expect Cargo.lock "$(awk '/^name = "watchip-server"$/ { getline; gsub(/^version = "|"$/, ""); print; exit }' Cargo.lock)" "$version"
expect web/package.json "$(first web/package.json 's/^  "version": "\(.*\)",$/\1/p')" "$version"
expect web/package-lock.json "$(first web/package-lock.json 's/^  "version": "\(.*\)",$/\1/p')" "$version"
expect apps/webos/appinfo.json "$(first apps/webos/appinfo.json 's/^  "version": "\(.*\)",$/\1/p')" "$version"
expect apps/tizen/config.xml "$(first apps/tizen/config.xml '/<widget/,/>/s/.* version="\([^"]*\)".*/\1/p')" "$version"
expect apps/android/app/build.gradle.kts "$(first apps/android/app/build.gradle.kts 's/^ *versionName = "\(.*\)"$/\1/p')" "$version"
expect apps/windows/Directory.Build.props "$(first apps/windows/Directory.Build.props 's/^ *<Version>\(.*\)<\/Version>$/\1/p')" "$version"
# Every build configuration of every Apple target.
apple=apps/apple/Watchip.xcodeproj/project.pbxproj
while IFS= read -r found; do
  expect "$apple" "$found" "$numbers"
done < <(sed -n 's/^[[:space:]]*MARKETING_VERSION = \(.*\);$/\1/p' "$apple" | sort -u)

if [ $# -gt 0 ] && [ "$1" != "$version" ]; then
  echo "::error title=Version::The tag is v$1, but Cargo.toml says $version. Merge the release pull request first, then publish the tag on the commit that has it."
  failed=1
fi

exit "$failed"
