# Changelog

All notable changes to Watchip are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions
follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.1.1] - 2026-12-31

Watchip 1.1.1 replaces 1.1.0, which was published before its version number was raised.
Its server called itself 1.0.2, so servers couldn't update to it, and the Mac app was missing.
1.1.1 also adds a full screen button to the web player, and casting from Edge.
What's new since 1.0.2 is in [1.1.0's notes](https://github.com/FilipW99/Watchip-Server/blob/main/CHANGELOG.md#110---2026-12-31): apps for the Mac and for Windows PCs, *Skip intro* for short intros, and a list of the files a scan skipped.
The apps aren't signed yet, so macOS and Windows ask once before opening them.
Coming from 1.0.2 or older, the database gets a new table, and older versions can't open it afterwards.
Release downloads copy it to `backups/` before updating; with Docker or a build from source, copy `watchip.db` (and `watchip.db-wal`) from the data folder first.

### Added

- A full screen button in the web player, at the end of its row of buttons.
  F and double-clicking the video do the same, and Esc leaves full screen.
  The next episode stays full screen; leaving the player leaves it. TVs
  have no button (the TV apps fill the screen already), and neither does
  an iPhone, where Safari only lets its own player go full screen.

### Changed

- Watchip's licence has one additional permission under section 7 of the
  AGPL, for combining it with Microsoft's Windows App SDK, which the
  Windows app ships with (see *Licence* in the README).
- The LG app's file is now `watchip-app-lg-<version>.ipk`, next to the
  other apps, and each release's notes end with a list of which download
  is for what.

### Fixed

- 1.1.0's server, Docker image and LG app said they were 1.0.2, because
  1.1.0 was published before its version number was raised. Release
  downloads couldn't update to it (each try stopped with "the new version
  doesn't run properly on this computer") and kept offering it, and the
  release had no Mac app. A release now stops before building anything
  when its tag doesn't match the version in the code.
- Casting from Edge: when the server can't see the Chromecasts itself (in
  Docker, or on a server out on the internet), the web player only offered
  Chrome's kind of casting, so Edge showed no cast button. Edge's own Cast
  menu mirrors the whole tab, so the video played on both screens and the
  TV couldn't be controlled. Where Chrome's casting isn't available, the
  cast button now has the browser send the player's video to the
  Chromecast (the Remote Playback API, which Edge has): the video stops on
  the computer and the player's controls drive the TV. Text subtitles stay
  on the computer this way, and the player says so. This also works in
  Chrome on a plain-http page.
- In Chrome on HTTPS, casting from Chrome's own Cast menu connected the
  Chromecast but played nothing on it. The player now plays on it, as
  with its cast button.

## [1.1.0] - 2026-12-31

Watchip 1.1.0 adds apps for the Mac and for Windows PCs, both downloads on this release.
*Skip intro* now finds the short intros many sitcoms have, and Settings lists the files a scan skipped.
The apps aren't signed yet, so macOS and Windows ask once before opening them.
This version adds a table to the database, and older versions can't open it afterwards.
Release downloads copy it to `backups/` before updating; with Docker or a build from source, copy `watchip.db` (and `watchip.db-wal`) from the data folder first.

### Added

- A Mac app: the Apple app now runs on macOS 14 and newer too, with a
  sidebar for Home, the libraries and search, Settings in the app menu,
  and a *Playback* menu. It plays in its window or full screen with
  Apple's player, and has the other Apple apps' *Back to the beginning*,
  *Skip to the end*, subtitle and audio menus, *Up next*, *Skip intro* and
  picture in picture. Space, the arrow keys, F, Esc and the keyboard's
  media keys control the video. Releases include it as
  `watchip-app-macos-<version>.zip`, one app for Apple silicon and Intel
  Macs. It isn't signed with an Apple Developer ID yet, so the first time
  macOS refuses to open it: choose *Open Anyway* under *System Settings →
  Privacy & Security*.
- A Windows app for Windows 10 (version 2004 and newer) and Windows 11
  PCs, x64 and Arm64: a native WinUI 3 app with the other apps' screens
  (finding servers, signing in with a password or a code, Home, libraries,
  show, season and episode pages, search, settings). It plays with
  Windows' own player and the PC's hardware decoders, telling the server
  what the PC plays, so many files play without being converted: HEVC, AV1
  and VP9 too once the Microsoft Store's *HEVC Video Extensions*, *AV1
  Video Extension* or *VP9 Video Extensions* are installed. The player has
  *Back to the beginning*, *Skip to the end*, audio and subtitle menus with
  *Timing…* and *Search online…*, *Skip intro* and *Up next*, full screen,
  a mini player that stays on top, keyboard shortcuts and the media keys.
  Releases include it as `watchip-app-windows-<version>-x64.zip`, for most
  PCs, and `-arm64.zip`, for Arm PCs such as Snapdragon laptops: unpack it
  anywhere and run `Watchip.exe`, with nothing to install. It isn't signed
  yet, so the first time Windows SmartScreen stops it: choose *More info*,
  then *Run anyway*.

### Changed

- *Skip intro* now also finds intros from 8 seconds long (they had to be
  15), so shows with a short theme, as many sitcoms have, get the button.
  An intro shorter than 15 seconds counts only when most of the episodes
  it's compared with share it, so other music doesn't pass for one, and a
  channel's logo of a few seconds still doesn't. Every episode is looked
  at again after the update; the audio already read is kept, so this is
  much quicker than the first time.
- The search for intros and credits listens to another sound track in
  the same language, such as the AC-3 that usually comes with it, instead
  of Dolby TrueHD, which takes ffmpeg about ten times longer to read.
  Commentary, audio descriptions and stereo tracks next to surround
  TrueHD are passed over.

### Fixed

- Episodes named without an `E` (`Show S02 01.mkv`) or with nothing
  between the show's name and the number (`groupshows05e01.mkv`) were
  skipped without a word. They're now found when they sit in the folder
  of the same season (`Season 2`), so a show's title that happens to
  contain something like `s13e2` isn't mistaken for an episode number.
- Files a scan skips are no longer only in the debug log. Settings shows
  how many each library skipped, and *Skipped files* lists them with the
  reason, such as "No season and episode number in the name". Newly
  skipped files are also logged at the info level.
- HDR10 and Dolby Vision films copied into HLS didn't play in Safari or
  the Apple app, which fell back to a slower 1080p stream. The playlist
  now tells Apple's players the video's range (`VIDEO-RANGE`: SDR, PQ or
  HLG) and frame rate (`FRAME-RATE`), always both, since HLG stops playing
  when given only the range. The frame rate is now read when files are
  scanned, and asked for at playback for files scanned before.
- When SubDL or TMDB couldn't be reached, the warning in the log included
  the request's address, and with it the API key. The address is now left
  out of these errors.

## [1.0.2] - 2026-12-27

Watchip 1.0.2 lists a show's episodes on each episode's page.
Choosing something in *Continue watching* with a TV remote opens its page instead of starting the video.
The database doesn't change.

### Added

- An episode's page lists the show's episodes, starting with its own
  season (with buttons for the other seasons), so another episode is one
  step away, in the web client, the LG and Samsung apps, the Android app
  and the Apple app. The episode shown is highlighted. In the web client,
  the TV apps and the Android app, the one picked takes the page's place,
  so Back still goes where the first one was opened from.

### Fixed

- Holding OK on a TV remote for a moment, as when choosing something in
  *Continue watching*, opened its page and then pressed the page's Play
  button too, so the video started instead. The web client and the LG and
  Samsung apps now act once per press of OK.

## [1.0.1] - 2026-12-26

Watchip 1.0.1 adds *Back to the beginning* and *Skip to the end* buttons.
Playback on LG TVs no longer stops partway through an episode.
Play at the end of an episode now starts the next one on TVs.
The LG app is ready for LG's store, and the database doesn't change.

### Added

- *Back to the beginning* and *Skip to the end* buttons in the player, on
  either side of the 10-second jumps, in the web client, the LG and Samsung
  apps, the Android app (where *Skip to the end* replaces the *Next
  episode* button) and the Apple app. Skipping to the end counts the video
  as watched and starts the next episode, or closes the player when there
  is none. The previous and next track keys of keyboards and remotes do the
  same.

### Changed

- The LG app's icons are square and opaque on the tile colour, as LG's
  store review asks: it rejects transparent icons.

### Fixed

- Playback on LG TVs stopped for good, partway through many episodes,
  until paused or skipped. When the server copies a file's video into the
  stream, it restarts ffmpeg each time playback catches up with what it
  made, and the new run's audio started a little after where the last run's
  ended whenever the keyframe there has frames that show before it (common
  in HEVC). LG's TVs stop at any gap in the audio, however short. A new run
  now carries the audio on from exactly where the segment before ends, and
  the player skips forward half a second when playback is stuck with video
  loaded past it.
- Once an episode had ended and *Up next* waited for an answer, the
  player's own Play button (which a TV remote reached as soon as the
  controls came up) played the same episode again from the start, and
  counted it as unwatched again. Play now starts the next episode there,
  in the web client, the LG and Samsung apps and the Android app, and on
  TVs the card keeps the remote while the controls show. *Back to the
  beginning* still watches the episode again.
- OK on the position bar of the web client and the TV apps went back to
  the beginning of the video. It now plays or pauses.

## [1.0.0] - 2026-12-23

Watchip 1.0 adds *Skip intro* and *Up next* at the end credits, an app
for Android phones, tablets and TVs, and one for iPhone, iPad and Apple TV.

This version adds tables to the database, and older versions can't open it
afterwards. Release downloads copy it to `backups/` before updating; with
Docker or a build from source, copy `watchip.db` (and `watchip.db-wal`)
from the data folder first.

### Added

- Skip intro, and *Up next* when the end credits start. Watchip finds the
  opening titles and end credits of episodes by itself, in the background
  while nobody is watching: from chapter names, from music the episodes of
  a season share, and from the picture for credits with a different song
  every time (light text on black). The web client, the LG and Samsung
  apps, the Android app and the Apple app then show *Skip intro* (and *Skip
  credits* for credits with a scene after them), and show the next episode
  as soon as the end credits start, starting it 10 seconds later. *Watch
  credits* (or Back) lets the credits play; the next episode then starts
  when they end. Episodes count as watched once their end credits start.
  Episodes where nothing is found keep the card in the last 30 seconds.
  `detect_intros_and_credits = false` under `[scanner]` turns it off. The
  play response has a new `markers` list.
- An Android app for phones, tablets and Google TV / Android TV (Android
  7.0 and newer), in `apps/android`. It finds servers on the network or
  takes an address, remembers several servers, signs in with a password or
  a code, and has home, library, show and search screens. Its own player
  (Media3 ExoPlayer) plays MKV, MP4, WebM and MPEG-TS with the device's
  decoders, so many files play without being converted, and passes Dolby
  and DTS sound to a receiver. Resume, audio and subtitle choice, the Up
  next card, *Subtitles → Timing…* (earlier or later, or synced to the
  speech) and *Search online…* work as in the web client. On phones and
  tablets the video goes into a picture-in-picture window from the
  player's button or when you leave the app while it plays. Not on Google
  Play yet: CI builds a debug APK for installing by hand.
- An app for iPhone, iPad and Apple TV (iOS, iPadOS and tvOS 17 and
  newer), in `apps/apple`. It finds servers on the network or takes an
  address, remembers several servers, and signs in with a password or a
  code (the Apple TV shows one by default; iPhone and iPad can enter a
  TV's code). It plays with Apple's own player, which plays HEVC and Dolby
  sound as they are, so the server converts less. Resume, audio and
  subtitle choice, *Skip intro*, the Up next card, *Subtitles → Timing…*
  and *Find online…* work as in the web client, and picture in picture
  works on all three. On Apple TV, the Top Shelf shows *Continue watching*
  and what was recently added. Not on the App Store yet: build it with
  Xcode (see `apps/apple/README.md`).

### Changed

- The Docker image is also tagged with the major version (`1`), for
  staying on 1.x.

### Fixed

- The web client, and so the LG and Samsung apps, works on 2020 TVs (LG
  webOS 5, Samsung Tizen 5.5). Their browser engine lacks a function the
  client's UI library uses to redraw, so nothing changed after the first
  screen. The build now also checks for such functions.
- On those TVs, leaving the player now saves the exact position and ends
  the stream on the server. Their engine refused both requests, so up to
  10 seconds of progress were lost, and a video being converted kept
  converting until the server gave up on it.

## [0.4.0] - 2026-12-22

This version changes the database (keyframe index, subtitle timings), and
older versions can't open it afterwards. Release downloads copy it to
`backups/` before updating. With Docker or a build from source, stop
Watchip and copy `watchip.db` from the data folder (`/data` in the
container) first, with `watchip.db-wal` if it's there.

### Added

- Apps can find and recognise a server. `GET /api/server` now also says
  `"product": "watchip"`, the server's `id` (made on first start, kept
  across restarts, updates and address changes) and an `api_version`, and
  the server announces itself on the local network as `_watchip._tcp`
  (DNS-SD, also known as Bonjour). `advertise = false` under `[server]`
  turns the announcement off. [docs/connecting.md](docs/connecting.md)
  describes how apps use this.
- Signing in with a code, for TVs: the sign-in page on a TV shows a
  six-character code and a QR code; open `<server>/link` on a phone or
  computer where you're signed in (or scan the QR code), enter the code,
  and the TV signs in. Any browser can sign in this way under *Sign in
  with a code*, and *Settings → Sign in a TV with a code* opens the page
  for entering one.
- Apps for LG TVs (webOS 5 and newer) and Samsung TVs (Tizen 5.5 and
  newer, both 2020 TVs on). They find Watchip servers on the TV's network,
  or take an address, and open that server's own web client full screen,
  so the client always matches the server. They remember the servers
  used and reconnect to the last one (finding it again if its address
  changed). Back on the home screen closes the app, and *Settings → Change
  server* returns to the list. Releases include the LG package
  (`watchip-webos-<version>.ipk`); `cd web && npm run tv` builds both. See
  `apps/webos/README.md` and `apps/tizen/README.md` for installing them in
  Developer Mode.
- Subtitles are synced to the speech. The first time a subtitle file is
  shown (downloaded, or next to the video), Watchip finds where people
  speak in the video and moves the subtitles to match: a constant delay,
  and subtitles made for another frame rate (25 against 23.976 or 24 fps)
  that drift further off as the film goes on. Subtitles that already match
  are left alone, and so are ones that don't clearly match (made for
  another cut). For a long video it reads ten two-minute stretches, once,
  and one video at a time. In the player, *Subtitles → Timing…* moves
  subtitles earlier or later by hand (0.1 s and 1 s steps, also with the
  remote) while they keep showing, or syncs any track, embedded ones too.
  Timings are saved per file for everyone, and Chromecasts get the moved
  subtitles. Turn automatic syncing off with `sync_automatically = false`
  under `[subtitles]`.
- Direct stream for more files: video from MPEG-TS recordings and AVI
  files is copied into the stream too, and HEVC video is copied for
  clients that play HEVC (Safari, TVs, and browsers whose Media Source
  takes it), in fragmented MP4 segments. Files without a keyframe index
  (MPEG-TS, AVI, MKV written as a live stream) are read through once in the
  background while nobody is watching, and the keyframes are kept in the
  database; turn that off with `scan_keyframes = false` under
  `[transcode]`. AVI video with B-frames is still encoded, since AVI stores
  no presentation times.
- Casting from Chrome on HTTPS pages: when Watchip runs where it can't see
  your Chromecasts (a hosted server), Chrome finds the ones on your own
  network and casts itself, with Google's Cast SDK (loaded from Google in
  Chrome on HTTPS pages only). The cast button also offers Chrome's
  Chromecasts next to the ones Watchip finds. Casting from Chrome saves the
  watch progress while the page stays open, and Chrome rejoins the cast
  after a reload.
- AirPlay shows subtitles on the Apple TV: text subtitles go into the HLS
  playlist as WebVTT renditions, with their synced timing, and the one
  chosen in the player is shown. A video with text subtitles is streamed
  as HLS while AirPlaying (its video is copied when it's H.264).

### Changed

- New logo: a W of two overlapping teal strokes, in the web client's top
  bar, on the sign-in page and as the browser icon (which also has a PNG
  fallback and an icon for *Add to Home Screen* on iPhone and iPad). The
  logo and the icons for the LG, Samsung, Android and Apple apps are in
  `branding/`.
- Building Watchip needs Rust 1.95 or newer (was 1.94).
- Settings → Casting no longer suggests host networking for Docker when
  Watchip is opened over HTTPS at a public address, where it can't help,
  and otherwise says that it opens port 8460 without TLS to every network
  the machine is on.
- Moving a cast to another device from the player stops it on the device
  it played on.

### Fixed

- Online subtitles made for another episode or film are left out. A
  subtitle that someone on OpenSubtitles tied to the wrong file came first
  in the list, and was downloaded automatically: House of Cards S01E01 got
  episode 4's subtitles, which no timing could fix. When subtitles don't
  match the speech at all, the player now says so.
- In Chrome, files whose timestamps don't start at zero (recordings and
  files cut from a broadcast, for example) showed subtitles early by that
  much when played directly, and resumed and saved positions that much
  off.
- Direct stream of files whose timestamps don't start at zero (cut from a
  broadcast or a stream): the stream counted from zero instead of the
  file's start time, so subtitles could be off by that much, and after a
  seek the converted audio started that much late, so playback stalled.
- The HLS playlist of a copied video gave the file's average bitrate as
  its bandwidth, and Apple's players logged "Segment exceeds specified
  bandwidth for variant" (-12318) on busier stretches. It now gives the
  busiest segment's bitrate, read from the file's index.
- Casting to a Chromecast again right after stopping it there could fail
  with "nothing is playing on the device", when the device answered the
  launch at once.

## [0.3.0] - 2026-12-22

### Added

- ASS/SSA subtitles keep their styling. The player draws them itself, laid
  out the way libass (mpv, VLC) does: fonts, sizes, colours, outlines,
  shadows and boxes, alignment, margins and positions, rotation, fades,
  moves, karaoke, and lines that would overlap moved apart. Fonts come from
  the device (fonts embedded in the file aren't loaded yet), and vector
  drawings aren't drawn. Other players can still fetch any text track as
  WebVTT.
- VobSub subtitle files (`.idx` with its `.sub`): every language in the
  index is its own track, burned into the video while transcoding, like
  DVD subtitles inside a file.
- Library folders are watched for changes: new, changed, renamed and
  deleted videos show up a few seconds after they've finished copying, and
  only the changed folders are scanned. Folders on network shares (NFS,
  SMB, rclone and similar mounts) and folders shared into Docker Desktop or
  WSL don't report changes made by other computers, so Watchip checks those
  for changes every minute instead, by comparing folder modification times.
  Settings shows how each library folder is watched. New `[scanner]`
  settings: `watch`, `poll_seconds`, `poll_all` and `settle_seconds`.
- Casting. The player's cast button plays the video on a Chromecast or
  Google TV. Watchip finds them on its network and controls them itself,
  so casting works from any browser over plain http, from phones and from
  the TV app; the player becomes a remote meanwhile, and watch progress is
  saved as the TV plays. Chromecasts Watchip can't find (in Docker without
  host networking, or on another subnet) can be added by address under
  Settings → Casting. In Safari, the same button offers AirPlay to an Apple
  TV.

### Changed

- The full rescan of every library now runs every 12 hours instead of every
  hour (`interval_minutes`), as a safety net for what watching can't see.
  Libraries are still scanned when Watchip starts, also with
  `interval_minutes = 0` while watching is on.
- Embedded text subtitles show up within seconds, even in very large
  files. Watchip used to read the whole video with ffmpeg first, which took
  minutes for a 75 GB remux and slowed down playback starting at the same
  time. Subtitles in MKV files are now read through the file's index (which
  mkvmerge and ffmpeg write), so only the subtitles themselves are read: on
  a 20 GB test file, 4 MB in 0.05 seconds instead of 20 GB in 14 seconds.
  Other files still go through ffmpeg, which now starts where you are
  watching, and the subtitles it has found show while it reads the rest.

## [0.2.0] - 2026-12-22

### Added

- Updates from GitHub releases. Watchip checks for a new release twice a
  day and shows it to admins under Settings → Updates, with its release
  notes, and with a dot on Settings. Release downloads (Linux, macOS,
  Windows) install it themselves, with *Install and restart* or
  automatically: a day after the release comes out, when nobody is
  watching. Before installing, Watchip checks the download against the
  release's checksums, whose signature must match the key built into
  Watchip, checks that the new program runs, and backs up the database to
  `backups/` in the data folder. The previous version is kept next to the
  program as `watchip-previous` and `web-previous`. Docker installs show the
  commands that pull the new image. Checks can be turned off under
  Settings, or with `check = false` under `[updates]` in `watchip.toml`.
  Version 0.1.0 can't update itself, so install this release by hand.
- Releases are signed: `SHA256SUMS.txt.minisig` is a
  [minisign](https://jedisct1.github.io/minisign/) signature of
  `SHA256SUMS.txt`.
- Up next and autoplay: in the last 30 seconds of an episode the player
  shows the next one, and starts it when the episode ends. *Play now* skips
  the credits and *Cancel* (or Back) keeps watching; it all works with the
  remote's arrow keys, OK and Back. After three episodes in a row without a
  button press, the player asks whether you're still watching instead.
  Autoplay can be turned off per user under Settings → Playback.
- Direct stream: when the client plays the video but not the file's
  container or audio (an H.264 MKV with AC-3 or DTS sound in a browser, for
  example), the video is copied into the HLS stream unchanged and only the
  audio is converted. It uses almost no processor time and keeps the
  original quality, and seeking works as before. Needs a keyframe index in
  the file, which MKV, WebM, MP4 and MOV files have; other files are still
  encoded. The player shows *Direct stream* instead of *Transcoding*, and
  switches to encoding by itself if the browser can't play the copied
  stream. Turn it off with `remux = false` under `[transcode]`.
- Licence notices in the Docker image, in `/usr/share/doc/watchip`:
  Watchip's licence, the version of the ffmpeg build in the image with a
  link to its source, and the licence of the Fraunhofer FDK AAC library
  that comes with it. GitHub releases name that ffmpeg version and attach
  its source. See `THIRD-PARTY-NOTICES.md`.
- Player: a Back button at the top left of the controls.

### Changed

- Player: the forward button jumps 10 seconds instead of 30, like the back
  button, and both show the number. The remote's rewind and fast-forward
  keys still jump 30 seconds.
- Player: the Subtitles button is always there. For a video without
  subtitles it says so and offers *Search online*; when no subtitle site is
  set up, it says where to add a SubDL key.

### Fixed

- Files whose audio track starts late (a minute in, for example) play from
  the start: silence fills in until the track begins. Before, ffmpeg wrote
  nothing until the first audio arrived, so the first segment took as long
  as decoding up to there, and sessions on an NVIDIA card took that for a
  stalled card and moved to the processor for good. In the browser,
  playback then stopped for good just before the audio began, also with
  direct streaming.
- A job on the graphics card that is slow to finish its first segment but
  keeps encoding frames is no longer taken for a stalled card (needs ffmpeg
  6.1 or later).

## [0.1.0] - 2026-12-22

First release.

### Added

- Movie and show libraries scanned from folders, with media info from
  ffprobe and periodic rescans.
- Metadata and artwork from TMDB, cached locally, with manual match fixing.
- Admin and user accounts, per-user watch progress, resume and next episode.
- Web client designed for TV remotes, compatible with LG webOS 5 and newer.
- Direct play, and on-the-fly HLS transcoding with instant seeking. HDR is
  converted to SDR when ffmpeg has the `zscale` filter.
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
- With `h264_nvenc`, video is also decoded and scaled on the NVIDIA card,
  and HDR is converted to SDR there with Jellyfin's ffmpeg (`tonemap_cuda`).
  On a slow server processor this takes 4K from half of real time to about
  four times real time, and makes 4K HDR playable. Formats the card can't
  decode stay on the processor, and a session whose decoding fails on the
  card switches to the processor by itself. Turn it off with
  `hardware_decoding = "off"` under `[transcode]`.
- The compiled code of the CUDA filters is kept in `<data dir>/cache/cuda`
  and prepared at start-up, so the first viewer doesn't wait half a minute.
- Release archives for Linux (x86_64, arm64), macOS (Apple silicon, Intel)
  and Windows, and a Docker image for x86_64 and arm64 that ships
  Jellyfin's ffmpeg build.

[Unreleased]: https://github.com/FilipW99/Watchip-Server/compare/v1.1.1...HEAD
[1.1.1]: https://github.com/FilipW99/Watchip-Server/releases/tag/v1.1.1
[1.1.0]: https://github.com/FilipW99/Watchip-Server/releases/tag/v1.1.0
[1.0.2]: https://github.com/FilipW99/Watchip-Server/releases/tag/v1.0.2
[1.0.1]: https://github.com/FilipW99/Watchip-Server/releases/tag/v1.0.1
[1.0.0]: https://github.com/FilipW99/Watchip-Server/releases/tag/v1.0.0
[0.4.0]: https://github.com/FilipW99/Watchip-Server/releases/tag/v0.4.0
[0.3.0]: https://github.com/FilipW99/Watchip-Server/releases/tag/v0.3.0
[0.2.0]: https://github.com/FilipW99/Watchip-Server/releases/tag/v0.2.0
[0.1.0]: https://github.com/FilipW99/Watchip-Server/releases/tag/v0.1.0
