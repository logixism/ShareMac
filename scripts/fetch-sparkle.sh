#!/usr/bin/env bash
# Downloads the Sparkle release that build-app.sh embeds into .sparkle/<version>, unless it is there already.
set -euo pipefail

cd "$(dirname "$0")/.."
VERSION="2.10.1"
# From Sparkle's Package.swift at commit ab7d71291238df6e0492143b120c9b696a35f603, the 2.10.1 tag.
SHA256="4c2e48a3e50ebcc2c88a58a4c7264a1a99c3c31857ce754357afb9cdb323022a"
TARGET=".sparkle/$VERSION"

if [[ -d "$TARGET/Sparkle.framework" ]]; then exit 0; fi

mkdir -p .sparkle
# Next to the target, so that the final move is a rename.
WORK="$(mktemp -d .sparkle/download.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

curl --fail --silent --show-error --location --output "$WORK/sparkle.zip" \
    "https://github.com/sparkle-project/Sparkle/releases/download/$VERSION/Sparkle-for-Swift-Package-Manager.zip"
echo "$SHA256  $WORK/sparkle.zip" | shasum -a 256 --check --status || {
    echo "error: the Sparkle download does not have the expected checksum" >&2
    exit 1
}
ditto -xk "$WORK/sparkle.zip" "$WORK/archive"
mkdir "$WORK/sparkle"
mv "$WORK/archive/Sparkle.xcframework/macos-arm64_x86_64/Sparkle.framework" "$WORK/archive/bin" "$WORK/sparkle"
rm -rf "$TARGET"
mv "$WORK/sparkle" "$TARGET"
