#!/usr/bin/env bash
# Packages build/ShareMac.app (from scripts/build-app.sh) into a drag-to-install disk image.
#   ./scripts/make-dmg.sh                    # → build/ShareMac.dmg
#   VERSION=v1.2.0 ./scripts/make-dmg.sh     # → build/ShareMac-v1.2.0.dmg
#   SIGN_IDENTITY="…" ./scripts/make-dmg.sh  # also signs the disk image
set -euo pipefail

cd "$(dirname "$0")/.."
APP="build/ShareMac.app"
DMG="build/ShareMac${VERSION:+-$VERSION}.dmg"

if [[ ! -d "$APP" ]]; then
    echo "error: $APP not found; run scripts/build-app.sh first" >&2
    exit 1
fi

STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT
ditto "$APP" "$STAGING/ShareMac.app"
ln -s /Applications "$STAGING/Applications"

rm -f "$DMG"
hdiutil create -volname ShareMac -srcfolder "$STAGING" -fs HFS+ -format UDZO -ov "$DMG"

if [[ -n "${SIGN_IDENTITY:-}" ]]; then
    codesign --force --sign "$SIGN_IDENTITY" "$DMG"
fi
echo "Built $DMG"
