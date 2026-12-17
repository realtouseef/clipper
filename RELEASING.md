# Releasing Clipper

A release does two things: it puts a `.dmg` on GitHub for new people, and it puts an update on
the **feed**, where installed copies of Clipper find it. Pushing a version tag does both.

## Release a version

1. **Pick the version** (see [Which number to bump](#which-number-to-bump)) and set `version` in `Cargo.toml`. Run `cargo check` so `Cargo.lock` follows.
2. **Write what's new** in `CHANGELOG.md`, under a heading with exactly that version:

   ```markdown
   ## 1.0.1

   - Exports with a blur start faster.
   ```

   People read this inside Clipper. The release stops if the section is missing.
3. **Test:** `cargo test`.
4. **Commit and push** to `main`.
5. **Tag and push the tag.** The tag is `v` and the version from `Cargo.toml`; the release stops if they differ.

   ```bash
   git tag v1.0.1
   ```

   ```bash
   git push origin v1.0.1
   ```

6. **Watch** the *Release* workflow in the repository's Actions tab. When it's green, installed copies pick the version up within 12 hours, or at their next launch.
7. **Check it:** in an installed Clipper, open Settings (the gear) and click **Check now**.

To try the pipeline without publishing anything, run the workflow by hand: Actions → Release → Run workflow. The files end up under the run's artifacts.

## Which number to bump

Versions follow [semantic versioning](https://semver.org): `MAJOR.MINOR.PATCH`.

| Bump | When | Example |
|---|---|---|
| PATCH | Fixes only; nothing looks or works differently | 1.0.0 → 1.0.1 |
| MINOR | Something new, or a visible change. Projects and settings still open | 1.0.1 → 1.1.0 |
| MAJOR | Older projects or settings need converting, or something people rely on is gone | 1.4.2 → 2.0.0 |
| Beta | A try-out of the version to come: add `-beta.N` and count up | 1.1.0-beta.1 → 1.1.0-beta.2 → 1.1.0 |

Before 1.0.0, use MINOR for anything new and PATCH for fixes.

A version number is used once. Clipper never installs an older version over a newer one, and `scripts/release.sh` refuses a version that's already on the feed.

## Channels

| Tag | Stable gets it | Beta gets it |
|---|---|---|
| `v1.1.0` | yes | yes |
| `v1.1.0-beta.1` | no | yes |

Finished versions go to both, so people on Beta are never behind. Someone who leaves Beta keeps the version they have until Stable is newer.

## The feed

The feed is a plain folder of files served over HTTPS. Its address is one constant, `FEED_URL` in `src/updater/mod.rs`. It's a GitHub release tagged `updates`, marked as a pre-release so it never shows up as the latest version of Clipper:

```
https://github.com/realtouseef/clipper/releases/download/updates/
  releases.osx-arm64-stable.json                the list Clipper reads: versions, notes, sizes, checksums
  releases.osx-arm64-beta.json
  Clipper-1.0.1-osx-arm64-stable-full.nupkg     the whole app
  Clipper-1.0.1-osx-arm64-stable-delta.nupkg    only what changed since the version before
  Clipper-1.0.1-osx-arm64-beta-full.nupkg
  …
```

- **Don't delete the `updates` release or rename its files.** Installed copies ask for exactly these names.
- The list keeps the last 10 versions. Packages that are no longer in a list can be deleted from the release.
- To move the feed elsewhere, change `FEED_URL` and upload the same files there. Copies that are already installed keep asking the old address, so leave one last update there that has the new one.

## Pull a bad release back

You can't take an update back from people who installed it. You can stop it from spreading, then ship a fix:

1. Download the channel's list from the `updates` release, remove the bad version's entries from `Assets`, and upload the list again under the same name. Do it for both channels.
2. Fix the problem, bump PATCH, and release as usual.

## Signing and notarization

Without a certificate the app is signed ad hoc. That works, with two costs:

- People have to allow the first download in System Settings → Privacy & Security → Open Anyway.
- macOS sees every update as a different app, so **it asks for Screen Recording, Microphone and Camera again after each update**.

A Developer ID certificate (an Apple Developer membership) removes both. Add these secrets under the repository's Settings → Secrets and variables → Actions:

| Secret | What it is |
|---|---|
| `MACOS_CERTIFICATE_P12` | The "Developer ID Application" certificate with its private key, exported from Keychain Access as `.p12`, in base64: `base64 -i certificate.p12 \| pbcopy` |
| `MACOS_CERTIFICATE_PASSWORD` | The password you gave that `.p12` |
| `MACOS_SIGN_IDENTITY` | Its name: `Developer ID Application: Your Name (TEAMID)` |
| `NOTARY_APPLE_ID` | The Apple Account of the developer membership |
| `NOTARY_TEAM_ID` | The 10-character team ID |
| `NOTARY_PASSWORD` | An app-specific password from [account.apple.com](https://account.apple.com) |

The first release with a certificate asks people for the permissions once more. After that they stick.

## Release from your own Mac

The workflow only runs these scripts, so you can too. You need the [.NET SDK](https://dotnet.microsoft.com/download) and `vpk`, in the version `Cargo.toml` pins for `velopack`:

```bash
dotnet tool install --global vpk --version 1.2.161
```

For signing, set `CLIPPER_SIGN_IDENTITY` and `CLIPPER_NOTARY_PROFILE` (see `scripts/bundle.sh`). Then, for a finished version:

```bash
scripts/release.sh stable
```

```bash
scripts/publish.sh stable
```

```bash
scripts/release.sh beta --skip-build
```

```bash
scripts/publish.sh beta
```

For a beta, only the `beta` lines, without `--skip-build`. Last, put `dist/Clipper-<version>.dmg` on a GitHub release for the version's tag.

Use this `.dmg` and not one from `scripts/bundle.sh`: only a packed app has the updater inside and can update itself.

When you update `velopack` in `Cargo.toml`, update `vpk` with it. The release stops if they differ.

## What Clipper does with an update

- It checks 10 seconds after launch and every 12 hours, and downloads in the background if **Download updates automatically** is on.
- Each package is checked against its checksum. A damaged one is deleted and the current version stays.
- It installs when the person clicks **Restart to update**, or when they quit. Never during a countdown, recording, export, transcription, model download, or while pictures are being processed or saved.
- Recordings, projects, settings, models and caches are outside the app (`~/Library/Application Support/Clipper`, `~/Library/Caches/Clipper`, and the folders people pick), so replacing the app never touches them.
- Versions up to 0.8.4 have no updater. People on those install a newer `.dmg` once, by hand.
