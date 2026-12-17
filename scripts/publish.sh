#!/bin/bash
# Uploads what release.sh made to the update feed: scripts/publish.sh <stable|beta>
# From that moment, installed copies of Clipper on that channel get the version.
#
# The feed is one GitHub release, tagged "updates", that only holds files. Needs `gh`, signed
# in (or GH_TOKEN) with write access to the repository.
set -euo pipefail
cd "$(dirname "$0")/.."

CHANNEL="${1:-}"
NAME="osx-arm64-$CHANNEL"
OUT="dist/feed/$CHANNEL"
[[ -f "$OUT/releases.$NAME.json" ]] || { echo "publish: nothing in $OUT, run scripts/release.sh $CHANNEL first" >&2; exit 1; }
REPO=$(sed -n 's|^pub const FEED_URL: &str = "https://github.com/\([^/]*/[^/]*\)/releases/download/updates";$|\1|p' src/updater/mod.rs)
[[ -n "$REPO" ]] || { echo "publish: the feed isn't a GitHub release, upload $OUT by hand" >&2; exit 1; }

# A pre-release, so it never shows up as the latest version of Clipper.
gh release view updates --repo "$REPO" >/dev/null 2>&1 ||
  gh release create updates --repo "$REPO" --prerelease --latest=false --title "Update files" \
    --notes "Files Clipper downloads to update itself. To install Clipper, get the latest release instead."

# The list goes last: nothing is offered before it can be downloaded.
gh release upload updates "$OUT"/*.nupkg --repo "$REPO" --clobber
gh release upload updates "$OUT/releases.$NAME.json" --repo "$REPO" --clobber
echo "Published to $CHANNEL: https://github.com/$REPO/releases/tag/updates"
