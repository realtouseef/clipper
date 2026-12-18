# Releasing Clipper

Clipper doesn't update itself. A release is a `.dmg` on the repository's [Releases](../../releases) page. People download it and drag Clipper into Applications, choosing **Replace**. Their recordings, projects, settings and models are kept, because they're stored outside the app (see [What a new version keeps](#what-a-new-version-keeps)).

## Release a version

1. **Pick the version** (see [Which number to bump](#which-number-to-bump)) and set `version` in `Cargo.toml`. Run `cargo check` so `Cargo.lock` follows.
2. **Write what's new** in `CHANGELOG.md`, under a heading with that version:

   ```markdown
   ## 1.0.1

   - Exports with a blur start faster.
   ```

3. **Test:** `cargo test`.
4. **Build the `.dmg`:**

   ```bash
   scripts/bundle.sh
   ```

   It makes `dist/Clipper-<version>.dmg`. When the certificate is in your keychain, it prints `Signing with Clipper Signing...` (see [Signing](#signing)). If it says `signing ad hoc` instead, stop: everyone would have to allow the permissions again.
5. **Commit and push** to `main`, then tag the version and push the tag:

   ```bash
   git tag v1.0.1
   ```

   ```bash
   git push origin v1.0.1
   ```

6. **Publish it** on GitHub, signed in as the repository's owner: **Releases → Draft a new release**, pick the tag, paste the version's lines from `CHANGELOG.md`, attach the `.dmg`, and click **Publish release**.

## Which number to bump

Versions follow [semantic versioning](https://semver.org): `MAJOR.MINOR.PATCH`.

| Bump | When | Example |
|---|---|---|
| PATCH | Fixes only; nothing looks or works differently | 1.0.0 → 1.0.1 |
| MINOR | Something new, or a visible change. Projects and settings still open | 1.0.1 → 1.1.0 |
| MAJOR | Older projects or settings need converting, or something people rely on is gone | 1.4.2 → 2.0.0 |

Before 1.0.0, use MINOR for anything new and PATCH for fixes. A version number is used once.

## Pull a bad release back

Delete the release on GitHub so nobody else downloads it (people who already have it keep it). Then fix the problem, bump PATCH, and release as usual.

## Signing

macOS ties someone's permissions to whoever signed the app. That decides what people go through:

| Signed with | First download | After installing a newer version |
|---|---|---|
| Nothing | Allow it in System Settings → Privacy & Security → Open Anyway | **Allow Screen Recording, Microphone and Camera again** |
| A free certificate you make | The same | Nothing |
| An Apple Developer ID ($99 a year) | Opens like any app | Nothing |

### The free certificate

Make it once, ever:

```bash
scripts/make-certificate.sh
```

It asks for a password and puts the certificate in `~/Clipper signing`. Double-click the file and give its password to add it to your keychain. From then on `scripts/bundle.sh` signs with it by itself. The first time, macOS asks whether `codesign` may use the key: type your Mac's password and click **Always Allow**. To check that the certificate is there:

```bash
security find-identity -p codesigning
```

The list should include `"Clipper Signing"`.

- **Back up the file and its password**, for example in a password manager. If you lose either, you need a new certificate, and everyone is asked for the permissions once more.
- **Never put it in git or share it.** Whoever has both can make an app that macOS takes for Clipper.
- It's valid for 20 years.

### An Apple Developer ID

It also removes the warning on the first download. Switching to it later is fine: people are asked for the permissions one last time. Set `CLIPPER_SIGN_IDENTITY` and `CLIPPER_NOTARY_PROFILE` before `scripts/bundle.sh` (its first lines say how).

## What a new version keeps

Recordings, projects, settings, models and caches are outside the app (`~/Library/Application Support/Clipper`, `~/Library/Caches/Clipper`, and the folders people pick), so replacing the app never touches them.
