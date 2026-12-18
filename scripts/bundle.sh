#!/bin/bash
# Builds a shareable Clipper.dmg (and Clipper.app) into dist/.
#
#   scripts/bundle.sh            # build, bundle ffmpeg, sign, make the .dmg
#   scripts/bundle.sh --gpu      # speech to text on the GPU (Metal)
#   scripts/bundle.sh --app-only # stop at the signed Clipper.app
#
# Signing (RELEASING.md compares the choices): with the free certificate from
# scripts/make-certificate.sh in Keychain Access, it's used on its own, so a new version keeps
# the permissions people gave the last one. Or, for a .dmg that opens without warnings:
#   CLIPPER_SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
#   CLIPPER_NOTARY_PROFILE=clipper   # from: xcrun notarytool store-credentials clipper
# Without them the app is signed ad hoc: it works, but people have to allow it once in
# System Settings → Privacy & Security ("Open Anyway"), and its permissions with every new build.
#
# The app runs on Apple Silicon Macs with macOS 15 or later.
set -euo pipefail
cd "$(dirname "$0")/.."

FEATURES=()
APP_ONLY=
for arg in "$@"; do
  case "$arg" in
    --gpu) FEATURES=(--features gpu) ;;
    --app-only) APP_ONLY=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done
IDENTITY="${CLIPPER_SIGN_IDENTITY:-}"
NOTARY="${CLIPPER_NOTARY_PROFILE:-}"
# Never by accident without it: that would cost everyone their permissions.
if [[ -z "$IDENTITY" ]] && security find-identity -p codesigning 2>/dev/null | grep -q '"Clipper Signing"'; then
  IDENTITY="Clipper Signing"
  export CLIPPER_SIGN_IDENTITY="$IDENTITY"
fi

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
APP=dist/Clipper.app
DMG=dist/Clipper-$VERSION.dmg

echo "Building Clipper $VERSION (release)..."
cargo build --release ${FEATURES[@]+"${FEATURES[@]}"}
# ffmpeg + ffprobe that ship inside the app (pinned, checksum-verified download).
scripts/fetch-ffmpeg.sh

rm -rf "$APP" dist/*.dmg dist/dmg
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/clipper "$APP/Contents/MacOS/Clipper"

# Helpers next to the executable (Clipper looks there first): the ScreenCaptureKit programs
# and ffmpeg/ffprobe.
HELPERS=$(dirname "$(ls -t target/release/build/clipper-*/out/clipper-shot | head -1)")
cp "$HELPERS/clipper-capture" "$HELPERS/clipper-shot" "$HELPERS/clipper-vision" vendor/ffmpeg/ffmpeg vendor/ffmpeg/ffprobe "$APP/Contents/MacOS/"
cp assets/licenses/FFmpeg.txt "$APP/Contents/Resources/FFmpeg-LICENSE.txt"

# App icon from the mascot.
ICONSET=$(mktemp -d)/Clipper.iconset
"$APP/Contents/MacOS/Clipper" --write-iconset "$ICONSET"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Clipper</string>
  <key>CFBundleDisplayName</key><string>Clipper</string>
  <key>CFBundleIdentifier</key><string>app.clipper.Clipper</string>
  <key>CFBundleExecutable</key><string>Clipper</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.video</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Clipper records your microphone with your screen recordings.</string>
  <key>NSCameraUsageDescription</key><string>Clipper records your webcam as its own track in screen recordings.</string>
</dict>
</plist>
PLIST

# Sign the helpers first, then the app. A signature with a certificate uses the hardened runtime
# (required for notarization) with the camera and microphone entitlements.
NESTED=("$APP/Contents/MacOS/clipper-capture" "$APP/Contents/MacOS/clipper-shot" "$APP/Contents/MacOS/clipper-vision" "$APP/Contents/MacOS/ffmpeg" "$APP/Contents/MacOS/ffprobe")
if [[ -n "$IDENTITY" ]]; then
  echo "Signing with ${IDENTITY}..."
  codesign --force --timestamp --options runtime --sign "$IDENTITY" "${NESTED[@]}"
  codesign --force --timestamp --options runtime --entitlements scripts/Clipper.entitlements --sign "$IDENTITY" "$APP"
else
  echo "No CLIPPER_SIGN_IDENTITY: signing ad hoc."
  codesign --force --sign - "${NESTED[@]}"
  codesign --force --sign - "$APP"
fi
codesign --verify --deep --strict "$APP"

if [[ -n "$APP_ONLY" ]]; then
  echo "Built $APP"
  exit 0
fi

scripts/dmg.sh "$APP" "$DMG"

echo
echo "Built $DMG ($(du -h "$DMG" | cut -f1))"
if [[ -z "$IDENTITY" || -z "$NOTARY" ]]; then
  echo "Not notarized: people who download it allow it once in System Settings → Privacy & Security → Open Anyway."
fi
