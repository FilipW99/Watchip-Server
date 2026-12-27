#!/bin/sh
# Stands in for mt.exe (Windows' manifest tool) in check.sh: creates the -out: file.
for a in "$@"; do case "$a" in -out:*) out="${a#-out:}"; mkdir -p "$(dirname "$out")"; : > "$out";; esac; done
