#!/bin/bash
# Builds one release for one channel, ready to upload: scripts/release.sh <stable|beta> [--skip-build]
#
#   dist/feed/<channel>/   what goes on the update feed (scripts/publish.sh uploads it)
#   dist/Clipper-X.Y.Z.dmg the download for new people, made from the same app
#
# The version is Cargo.toml's and the release notes are its section of CHANGELOG.md.
# --skip-build packs the dist/Clipper.app that's already there.
# Signing: CLIPPER_SIGN_IDENTITY and CLIPPER_NOTARY_PROFILE, as in bundle.sh. The first can be the
# free certificate from make-certificate.sh. Without it the app is signed ad hoc. RELEASING.md has the whole routine.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "release: $*" >&2; exit 1; }

CHANNEL="${1:-}"
[[ "$CHANNEL" == stable || "$CHANNEL" == beta ]] || fail "say which channel: stable or beta"
SKIP_BUILD=
[[ "${2:-}" == "--skip-build" ]] && SKIP_BUILD=1

# The feed is the app's own constant, so the two can't drift apart.
FEED="${CLIPPER_FEED_URL:-$(sed -n 's/^pub const FEED_URL: &str = "\(.*\)";$/\1/p' src/updater/mod.rs)}"
[[ "$FEED" == https://* ]] || fail "no https feed address in src/updater/mod.rs"
NAME="osx-arm64-$CHANNEL"
OUT="dist/feed/$CHANNEL"
IDENTITY="${CLIPPER_SIGN_IDENTITY:-}"
NOTARY="${CLIPPER_NOTARY_PROFILE:-}"

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || fail "$VERSION isn't a version like 1.2.3 or 1.3.0-beta.1"
[[ "$CHANNEL" == beta || "$VERSION" != *-* ]] || fail "$VERSION is a beta: it can't go on the stable channel"

# The app and the packer have to be the same version of Velopack.
WANT=$(sed -n 's/^velopack = .*version = "=\([^"]*\)".*/\1/p' Cargo.toml)
command -v vpk >/dev/null || fail "vpk is missing: dotnet tool install --global vpk --version $WANT"
HAVE=$(vpk -h | sed -n 's/.*Velopack CLI \([0-9][0-9.]*[0-9]\).*/\1/p')
[[ "$HAVE" == "$WANT" ]] || fail "vpk is ${HAVE:-unknown}, the app uses $WANT: dotnet tool update --global vpk --version $WANT"

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# "What's new": the lines under "## <version>" in CHANGELOG.md.
awk -v want="$VERSION" '/^## /{on=($2==want); next} on' CHANGELOG.md | sed -e '/./,$!d' > "$WORK/notes.md"
grep -q '[^[:space:]]' "$WORK/notes.md" || fail "CHANGELOG.md has no section for $VERSION"

[[ -n "$SKIP_BUILD" ]] || scripts/bundle.sh --app-only
[[ -d dist/Clipper.app ]] || fail "there's no dist/Clipper.app to pack"
BUILT=$(plutil -extract CFBundleShortVersionString raw dist/Clipper.app/Contents/Info.plist)
[[ "$BUILT" == "$VERSION" ]] || fail "dist/Clipper.app is $BUILT, not $VERSION"

# The feed as it is now: what to make the delta from, and what to keep listing. Only "not
# there yet" may count as empty: anything else would publish a feed without its history.
rm -rf "$OUT"
mkdir -p "$OUT" "$WORK/pack"
CODE=$(curl -sSL --proto '=https' --proto-redir '=https' -o "$WORK/old.json" -w '%{http_code}' "$FEED/releases.$NAME.json")
case "$CODE" in
  200) jq -e '.Assets | type == "array"' "$WORK/old.json" >/dev/null || fail "the feed at $FEED can't be read" ;;
  404) echo "Nothing on the $CHANNEL channel yet: the first release."; echo '{"Assets":[]}' > "$WORK/old.json" ;;
  *) fail "the feed answered $CODE ($FEED)" ;;
esac
if jq -e --arg v "$VERSION" 'any(.Assets[]; .Version == $v)' "$WORK/old.json" >/dev/null; then
  fail "$VERSION is already on the $CHANNEL channel: bump the version"
fi
# The newest full package is the last release (a release only ever adds a newer one).
PREV=$(jq -r '[.Assets[] | select(.Type == "Full")][0].FileName // empty' "$WORK/old.json")
if [[ -n "$PREV" ]]; then
  [[ "$PREV" =~ ^[A-Za-z0-9._-]+\.nupkg$ ]] || fail "odd file name on the feed: $PREV"
  echo "Getting $PREV, to make the small update from..."
  curl -fsSL --proto '=https' --proto-redir '=https' -o "$WORK/pack/$PREV" "$FEED/$PREV"
  SUM=$(jq -r --arg f "$PREV" '.Assets[] | select(.FileName == $f) | .SHA256' "$WORK/old.json" | tr 'A-F' 'a-f')
  [[ "$(shasum -a 256 "$WORK/pack/$PREV" | cut -d' ' -f1)" == "$SUM" ]] || fail "$PREV doesn't match its checksum"
fi

# The helpers are signed already (bundle.sh), so vpk signs only its updater and the app. Ad hoc
# ("-") when there's no certificate: adding the updater breaks the app's first signature.
SIGN=(--signAppIdentity "${IDENTITY:--}" --signEntitlements scripts/Clipper.entitlements --signDisableDeep)
[[ -n "$IDENTITY" && -n "$NOTARY" ]] && SIGN+=(--notaryProfile "$NOTARY")
vpk pack --packId Clipper --packVersion "$VERSION" --packDir dist/Clipper.app --packTitle Clipper --packAuthors Clipper \
  --mainExe Clipper --releaseNotes "$WORK/notes.md" --channel "$NAME" --outputDir "$WORK/pack" --noInst "${SIGN[@]}"

# What's uploaded: this version's packages, and the list with the last 10 versions in it (an
# app more than 10 behind gets the full download anyway).
NEW=$(jq -c --arg v "$VERSION" '[.Assets[] | select(.Version == $v)]' "$WORK/pack/releases.$NAME.json")
[[ $(jq 'length' <<<"$NEW") -gt 0 ]] || fail "vpk packed nothing for $VERSION"
jq -c --argjson new "$NEW" '
  ($new + .Assets) as $all
  | (reduce $all[].Version as $v ([]; if index($v) then . else . + [$v] end) | .[:10]) as $keep
  | {Assets: [$all[] | select(.Version as $v | $keep | index($v))]}
' "$WORK/old.json" > "$OUT/releases.$NAME.json"
while read -r f; do cp "$WORK/pack/$f" "$OUT/"; done < <(jq -r '.[].FileName' <<<"$NEW")

# The download for new people has to be the app vpk packed: only that one can update itself.
ditto -x -k "$WORK/pack/Clipper-$NAME-Portable.zip" "$WORK/app"
codesign --verify --deep --strict "$WORK/app/Clipper.app"
[[ -e "$WORK/app/Clipper.app/Contents/MacOS/UpdateMac" ]] || fail "the packed app has no updater in it"
# With a certificate, macOS has to know the app by it and not by this one build ("cdhash"), or
# everyone is asked for their permissions again.
if [[ -n "$IDENTITY" ]] && codesign -d -r- "$WORK/app/Clipper.app" 2>/dev/null | grep -q cdhash; then
  fail "the packed app isn't signed with $IDENTITY"
fi
DMG="dist/Clipper-$VERSION.dmg"
rm -f "$DMG"
scripts/dmg.sh "$WORK/app/Clipper.app" "$DMG"

echo
echo "Clipper $VERSION for $CHANNEL:"
du -h "$OUT"/* "$DMG"
[[ -n "$IDENTITY" && -n "$NOTARY" ]] || echo "Not notarized: people allow it once in System Settings → Privacy & Security → Open Anyway."
