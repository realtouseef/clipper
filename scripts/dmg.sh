#!/bin/bash
# Puts an app in a disk image: scripts/dmg.sh <Clipper.app> <out.dmg>
# Used by bundle.sh and release.sh. Signs and notarizes it with CLIPPER_SIGN_IDENTITY and
# CLIPPER_NOTARY_PROFILE (see bundle.sh); without them the image is left unsigned.
set -euo pipefail

APP=$1
DMG=$2
IDENTITY="${CLIPPER_SIGN_IDENTITY:-}"
NOTARY="${CLIPPER_NOTARY_PROFILE:-}"
VERSION=$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist")

# The app and an Applications shortcut, for drag-to-install.
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
ditto "$APP" "$STAGE/Clipper.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "Clipper $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
if [[ -n "$IDENTITY" ]]; then
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
fi

# Notarize and staple, so Gatekeeper accepts the download without a warning.
if [[ -n "$IDENTITY" && -n "$NOTARY" ]]; then
  echo "Notarizing (a few minutes)..."
  xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY" --wait
  xcrun stapler staple "$DMG"
  spctl -a -t open --context context:primary-signature -v "$DMG"
fi
