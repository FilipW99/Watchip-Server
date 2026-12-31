# Contributing to Watchip

Thanks for helping. Watchip is early, so it's worth opening an issue to talk
about a larger change before writing it.

## Setup

You need Rust 1.95+, Node.js 20.19+ and ffmpeg. Then:

```bash
cd web && npm install && npm run build && cd ..
cargo run
```

The server runs on <http://localhost:8460>. For web client work, also run
`npm run dev` in `web/` and open <http://localhost:5173>, which reloads on
save and proxies API calls to the server.

## Before opening a pull request

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd web && npm run build
```

CI runs the same checks on Linux, macOS and Windows, plus a licence check
of all dependencies (`cargo deny check`).

## Guidelines

- **TV first.** Every screen must be usable with only arrow keys, OK and
  Back. Give interactive elements the `focusable` class; see the comments
  at the top of `web/src/nav.ts`.
- **Old TV browsers.** The web client must run on Chromium 68 (LG webOS 5).
  `npm run build` rejects JavaScript syntax it can't parse; for CSS and
  browser APIs, see the list in `CLAUDE.md`.
- **Cross-platform.** The server runs on Linux, macOS and Windows. Avoid
  platform-specific APIs, or add a fallback.
- **Dependencies** must have permissive licences (MIT, Apache-2.0, BSD,
  ISC, Zlib and similar). `deny.toml` lists what's allowed. ffmpeg is only
  ever run as a separate process, never linked.
- **Database changes** go in a new numbered migration in
  `crates/watchip-server/migrations/`. Never edit one that has been released.
- Note user-visible changes under *Unreleased* in `CHANGELOG.md`.

## Licence

Watchip is licensed under the AGPL-3.0-or-later, with one additional
permission for combining it with Microsoft's Windows App SDK (see
[Licence](README.md#licence) in the README). By submitting a contribution
you agree that it is licensed under the same terms, including that
permission.

## Releasing

1. Update the version in `Cargo.toml` (workspace) and `web/package.json`,
   and run `cargo check` so `Cargo.lock` follows. The apps carry it too:
   `apps/webos/appinfo.json`, `apps/tizen/config.xml`, `versionName` in
   `apps/android/app/build.gradle.kts`, `MARKETING_VERSION` in the Apple
   project, `Version` in `apps/windows/Directory.Build.props`, and the
   example in `docs/connecting.md`.
2. Move the *Unreleased* notes in `CHANGELOG.md` under the new version.
3. Commit, then tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
   When the version change is a pull request, merge it before publishing
   the tag. The release workflow first checks that the tag matches the
   version in `Cargo.toml` and in the apps, and stops if it doesn't.

The release workflow builds Linux (x86_64, arm64), macOS (Apple Silicon,
Intel) and Windows archives, the Mac app (`watchip-app-macos-*.zip`) and
the Windows app for x64 and Arm64 (`watchip-app-windows-*.zip`), publishes
them on the GitHub release with checksums, and pushes the Docker image to
`ghcr.io/filipw99/watchip-server`. The release notes are the version's
section of `CHANGELOG.md`. Tags with a hyphen, such as `v0.2.0-beta.1`, are
published as pre-releases and don't move `latest`.

The Docker image contains Jellyfin's ffmpeg, which is under the GPL v3, so
the workflow also names that ffmpeg version in the release notes and
attaches its source to the release. Keep `THIRD-PARTY-NOTICES.md` up to
date when the image gets other third-party software.

The release workflow signs `SHA256SUMS.txt` (see *Signing releases*
below). Servers install an update by themselves only from a signed release.

GitHub is often short of Mac machines, so the release and the Docker image
don't wait for the Mac builds; the Mac archives and the Mac app are added
to the release when they finish. If GitHub cancelled one (the job waited
15 minutes without starting), open the workflow run and choose *Re-run
failed jobs*.

Release binaries include Watchip's subtitle API keys from repository
secrets: OpenSubtitles.com from `OPENSUBTITLES_API_KEY` (or
`OPENSUBTITLE_API_KEY`) and SubDL from `SUBDL_KEY`. OpenSubtitles issues
one key per application and users must not be asked to create their own.
The free SubDL key allows 2,000 searches a day across everyone using it;
if that runs short, switch to SubDL Pro or let users enter their own key
(Settings → Subtitles already allows it).

Local builds pick the same keys up from `WATCHIP_OPENSUBTITLES_API_KEY` or
`OPENSUBTITLE_API_KEY`, and `WATCHIP_SUBDL_API_KEY` or `SUBDL_KEY`, at build
time or when the server starts. Without them, online search is off for that
source, unless a key is set in the configuration file.

### Signing releases

Release downloads update themselves only from releases whose
`SHA256SUMS.txt` is signed with a key they trust, so someone who can
change files on GitHub but doesn't have the key can't push code to
servers. The signature is made with [minisign](https://jedisct1.github.io/minisign/)
by `.github/scripts/sign.sh` in the release workflow.

Setting it up, once:

1. Make a key pair without a password (GitHub keeps the secret encrypted):
   `brew install minisign`, then
   `minisign -G -W -p watchip.pub -s watchip.key`. Minisign 2 makes a
   post-quantum SLH-DSA key, whose public key starts with `U0`; minisign
   0.12 and earlier, or `-E`, make an Ed25519 key starting with `RW`.
   Watchip and the release workflow accept both.
2. On GitHub, under **Settings → Secrets and variables → Actions**, add a
   repository secret named `MINISIGN_SECRET_KEY` with the whole contents of
   `watchip.key`.
3. Put the public key (the second line of `watchip.pub`) in
   `RELEASE_KEYS` in `crates/watchip-server/src/update/verify.rs`.
   Only versions built with it in can check releases.
4. Keep a copy of `watchip.key` somewhere safe, such as a password manager,
   then delete the file. If the key is lost, servers can't update
   themselves to releases signed with a new one; their admins have to
   install one release by hand.

To replace the key, add the new public key to `RELEASE_KEYS` next to the
old one and release that, then switch the secret. Remove the old public key
once servers have had time to update.

Without the secret, releases are published unsigned with a warning, and
servers show them but don't install them. Once `RELEASE_KEYS` has a key, a
release without the secret, or with a secret that doesn't match, fails.
