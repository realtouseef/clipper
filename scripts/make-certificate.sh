#!/bin/bash
# Makes the certificate Clipper's releases are signed with: scripts/make-certificate.sh [folder]
# Run it once, ever.
#
# It's free, and it makes every version count as the same app to macOS, so people keep their
# permissions (Screen Recording, Microphone, Camera) when Clipper updates. It is not an Apple
# certificate: the first download still has to be allowed by hand. RELEASING.md compares them.
#
# The certificate goes in "~/Clipper signing", as a file locked with a password you pick. Back
# up both. Whoever has them can make an app macOS takes for Clipper, so never put them in git.
set -euo pipefail
cd "$(dirname "$0")/.."

NAME="Clipper Signing"
DIR="${1:-$HOME/Clipper signing}"
FILE="$DIR/clipper-signing.p12"
REPO=$(sed -n 's|^pub const FEED_URL: &str = "https://github.com/\([^/]*/[^/]*\)/releases/download/updates";$|\1|p' src/updater/mod.rs)

# A second certificate would make everyone allow everything again.
if [[ -e "$FILE" ]]; then
  echo "You already have one: $FILE" >&2
  echo "Keep using it. With another one, macOS asks everybody for the permissions again." >&2
  exit 1
fi

echo "Pick a password for the certificate (8 characters or more; it isn't shown)."
read -rsp "Password: " PASSWORD; echo
[[ ${#PASSWORD} -ge 8 ]] || { echo "That's shorter than 8 characters. Nothing was made." >&2; exit 1; }
read -rsp "Once more: " AGAIN; echo
[[ "$PASSWORD" == "$AGAIN" ]] || { echo "Those two aren't the same. Nothing was made." >&2; exit 1; }
export PASSWORD

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
cat > "$WORK/certificate.cnf" <<CNF
[req]
distinguished_name = name
x509_extensions = use
prompt = no
[name]
CN = $NAME
[use]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
subjectKeyIdentifier = hash
CNF

# Valid for 20 years. macOS's own openssl: newer ones write files Keychain can't read. The key
# is never on disk without its password.
/usr/bin/openssl req -x509 -newkey rsa:2048 -sha256 -days 7300 -config "$WORK/certificate.cnf" \
  -passout env:PASSWORD -keyout "$WORK/key.pem" -out "$WORK/certificate.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -name "$NAME" -inkey "$WORK/key.pem" -in "$WORK/certificate.pem" \
  -passin env:PASSWORD -passout env:PASSWORD -out "$WORK/made.p12"
mkdir -p "$DIR"
chmod 700 "$DIR"
install -m 600 "$WORK/made.p12" "$FILE"
echo
echo "Made $FILE"
echo "Back up that file and its password. If you lose either, everyone is asked for the permissions once more."

# GitHub signs the releases, so it needs all three. The owner's account, even when gh is using
# another one right now.
OWNER=${REPO%%/*}
TOKEN=
command -v gh >/dev/null && TOKEN=$(gh auth token --user "$OWNER" 2>/dev/null || true)
echo
if [[ -n "$TOKEN" ]]; then
  read -rp "Add it to the secrets of $REPO on GitHub now, as $OWNER? [y/N] " ANSWER || ANSWER=
  if [[ "$ANSWER" == [yY]* ]]; then
    export GH_TOKEN="$TOKEN"
    base64 -i "$FILE" | gh secret set MACOS_CERTIFICATE_P12 --repo "$REPO"
    printf %s "$PASSWORD" | gh secret set MACOS_CERTIFICATE_PASSWORD --repo "$REPO"
    printf %s "$NAME" | gh secret set MACOS_SIGN_IDENTITY --repo "$REPO"
    echo "Done. The next release is signed with it."
    exit 0
  fi
fi
cat <<LATER
To add it yourself: github.com/$REPO, Settings → Secrets and variables → Actions, three secrets:

  MACOS_CERTIFICATE_P12        what this copies:  base64 -i "$FILE" | pbcopy
  MACOS_CERTIFICATE_PASSWORD   the password
  MACOS_SIGN_IDENTITY          $NAME
LATER
