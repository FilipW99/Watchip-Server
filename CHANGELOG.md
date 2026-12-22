# Changelog

All notable changes to Watchip are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions
follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Subtitles, embedded or in files next to the video (`Movie.en.srt`,
  `Movie.sv.forced.srt`, `Subs/` folders). Text subtitles are converted to
  WebVTT and drawn by the web client; image subtitles (PGS, DVD, DVB) are
  burned in while transcoding. Subtitle files in older encodings such as
  Windows-1252 are read correctly. Watchip remembers each user's subtitle
  language and turns subtitles on by itself unless the audio is already in
  that language; forced subtitles are always shown.
- Subtitles from OpenSubtitles.com and SubDL: search from the player, or
  let Watchip download missing subtitles in chosen languages after every
  scan. Release builds include API keys for both sites; set up accounts and
  languages under Settings → Subtitles.
- CI on Linux, macOS and Windows; release builds for five platforms and a
  Docker image published on version tags.

### Changed

- Minimum supported Rust is now 1.94.

### Security

- Updated SQLite (via sqlx 0.9) for CVE-2026-119375 / RUSTSEC-2026-0459,
  and `ctutils` for RUSTSEC-2026-0385 (timing side channel in a dependency
  of the password hashing).

## [0.1.0]

First version.

### Added

- Movie and show libraries scanned from folders, with media info from
  ffprobe and periodic rescans.
- Metadata and artwork from TMDB, cached locally, with manual match fixing.
- Admin and user accounts, per-user watch progress, resume and next episode.
- Web client designed for TV remotes, compatible with LG webOS 5 and newer.
- Direct play, and on-the-fly HLS transcoding with instant seeking.
