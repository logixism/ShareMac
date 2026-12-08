#!/usr/bin/env bash
# Builds ShareMac.app into ./build.
#   CONFIG=debug ./scripts/build-app.sh       # debug build
#   SIGN_IDENTITY="Developer ID Application: …" ./scripts/build-app.sh
#   VERSION=1.2.0 ./scripts/build-app.sh       # app version (a leading "v" is dropped); defaults to the
#                                              # latest git tag, so Sparkle only offers newer releases
# Signing identity, in order: $SIGN_IDENTITY, then "ShareMac Local Signing" (created by
# scripts/create-signing-identity.sh, or by this script on first run), then ad-hoc.
# Ad-hoc builds lose the Screen Recording permission after every rebuild.
set -euo pipefail

cd "$(dirname "$0")/.."
CONFIG="${CONFIG:-release}"
APP="build/ShareMac.app"

swift build -c "$CONFIG"
BIN_DIR="$(swift build -c "$CONFIG" --show-bin-path)"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Frameworks"
cp "$BIN_DIR/ShareMac" "$APP/Contents/MacOS/ShareMac"
ditto "$BIN_DIR/Sparkle.framework" "$APP/Contents/Frameworks/Sparkle.framework"
cp Resources/Info.plist "$APP/Contents/Info.plist"
VERSION="${VERSION:-$(git describe --tags --abbrev=0 2>/dev/null || true)}"
if [[ -n "$VERSION" ]]; then
    # Sparkle compares CFBundleVersion, so both keys carry the release version.
    /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION#v}" \
        -c "Set :CFBundleVersion ${VERSION#v}" "$APP/Contents/Info.plist"
fi

ICONSET="build/AppIcon.iconset"
if [[ ! -f build/AppIcon.icns ]]; then
    rm -rf "$ICONSET"
    swift scripts/make-icon.swift "$ICONSET"
    iconutil -c icns "$ICONSET" -o build/AppIcon.icns
fi
cp build/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

if [[ -z "${SIGN_IDENTITY:-}" ]]; then
    LOCAL_IDENTITY="ShareMac Local Signing"
    if ! security find-certificate -c "$LOCAL_IDENTITY" >/dev/null 2>&1; then
        ./scripts/create-signing-identity.sh || true
    fi
    if security find-certificate -c "$LOCAL_IDENTITY" >/dev/null 2>&1; then
        SIGN_IDENTITY="$LOCAL_IDENTITY"
    else
        echo "warning: no signing identity; signing ad-hoc" >&2
        SIGN_IDENTITY="-"
    fi
fi
codesign --force --sign "$SIGN_IDENTITY" "$APP"
echo "Signed with: $SIGN_IDENTITY"
echo "Built $APP"
