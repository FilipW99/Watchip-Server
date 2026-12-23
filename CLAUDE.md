# Watchip

Self-hosted media server (Plex alternative). Rust server + Preact web client
that doubles as the future LG webOS TV app. See README.md for the overview.

## Commands

- `cargo test` from the repo root: unit tests, the API end-to-end test, and
  the ffmpeg transcoding test (skips itself without ffmpeg).
  `WATCHIP_TEST_ENCODER=h264_videotoolbox cargo test --test transcode` checks
  a hardware encoder.
- `cd web && npm run typecheck && npm run build`: the server serves
  `web/dist`.
- `cd web && npm run dev`: hot reload on :5173, proxying /api to :8460.

## Rules

- **Licences**: Watchip is AGPL-3.0-or-later and will be distributed. Only
  add crates/npm packages with permissive licences (see `deny.toml`) so the
  project can be relicensed later. Never link ffmpeg; run it as a process.
  The Docker image ships Jellyfin's ffmpeg (GPL v3): keep
  `THIRD-PARTY-NOTICES.md` and the notices in both Dockerfiles current.
- **Cross-platform**: no Unix-only APIs without a fallback (process control
  uses tokio `Child::kill`, not signals; paths via `PathBuf`; data dir via
  the `directories` crate).
- **Web client compatibility**: must run on Chromium 68 (webOS 5). Vite
  lowers syntax, but avoid newer runtime APIs (`Array.flat`,
  `Object.fromEntries`, `replaceAll`, `Promise.allSettled`, `structuredClone`)
  and CSS (`gap` on flexbox, `aspect-ratio`, `inset`, `clamp()`, `:is()`,
  `:focus-visible`). Use margins and padding-ratio boxes instead.
  `scripts/check-compat.mjs` (run by `npm run build`) looks for these
  built-ins by name, in dependencies too; one a dependency needs goes in
  `src/polyfills.ts` (Preact 11 needs `queueMicrotask`).
- **TV navigation**: every interactive element needs the `focusable` class
  and must be reachable with arrow keys. Rows use `data-nav-group`, dialogs
  and overlays `data-nav-scope`. Back is handled via `pushBackHandler`.
- **Database**: add a new numbered file in
  `crates/watchip-server/migrations/`; never edit an applied migration.
  Queries use runtime `sqlx::query*` (no compile-time `query!` macros, so no
  DATABASE_URL is needed to build).
- Stream URLs are capabilities (`/api/play/{session}/...`); everything else
  under `/api` needs a bearer token except `/api/server`, `/api/setup`,
  `/api/auth/login` and `/api/images/...`.
