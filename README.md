<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="branding/svg/wordmark.svg">
    <img alt="Watchip" src="branding/svg/wordmark-light.svg" height="56">
  </picture>
</h1>

[![CI](https://github.com/FilipW99/Watchip-Server/actions/workflows/ci.yml/badge.svg)](https://github.com/FilipW99/Watchip-Server/actions/workflows/ci.yml)
[![Licence: AGPL-3.0](https://img.shields.io/badge/licence-AGPL--3.0-blue.svg)](LICENSE)

Watchip is a self-hosted media server: point it at your movie and TV folders
and watch them from a browser, the LG and Samsung TV apps, or the apps for
Android, iPhone, iPad, Apple TV, Mac and Windows. It is an alternative to
Plex and Jellyfin, written in Rust.

**Status: 1.0.** The apps are new and not in the app stores yet, so
they're installed by hand for now (see [Roadmap](#roadmap)).

## What works today

- **Libraries** of movies or shows, scanned from one or more folders. The
  folders are watched, so new, changed and deleted files show up seconds
  after they've finished copying, and only what changed is scanned; folders
  on network shares are checked every minute instead (see
  [How new files are found](#how-new-files-are-found)). A folder that goes
  missing (an unplugged drive) doesn't wipe the library.
- **Media info** for every file via `ffprobe`: container, codecs, resolution,
  HDR, audio and subtitle tracks.
- **Metadata and artwork from TMDB**: titles, overviews, genres, ratings,
  posters, backdrops, and season/episode details. Images are cached on the
  server. Wrong matches can be fixed from the web client.
- **Web client designed for TVs**: everything works with arrow keys, OK and
  Back (as well as mouse and keyboard), so TVs run it too. Home screen with
  *Continue watching* and *Recently added*, library grids,
  show/season/episode pages, search, settings.
- **LG and Samsung TV apps** (webOS 5 and Tizen 5.5, 2020 TVs and newer):
  they find Watchip servers on the TV's network, or take an address, and
  open that server's own web client, so they always match the server's
  version. Not in LG's or Samsung's store yet; see
  [The TV apps](#the-tv-apps) for installing them with Developer Mode.
- **Android app** for phones, tablets and Google TV / Android TV (Android
  7.0 and newer), with its own player, so many files play without being
  converted. Not on Google Play yet; see [The Android app](#the-android-app).
- **Apple app** for iPhone, iPad, Apple TV and Mac (iOS, iPadOS and tvOS
  17 and newer, macOS 14 and newer), with Apple's own player, which plays
  HEVC and Dolby sound as they are, picture in picture, and a Top Shelf on
  Apple TV. Not on the App Store yet; the Mac app is a download on each
  release. See [The Apple app](#the-apple-app).
- **Windows app** for Windows 10 and 11 PCs (x64 and Arm64), a native
  WinUI 3 app that plays with Windows' own player and the PC's hardware
  decoders, with full screen, a mini player and the media keys. Unpack
  and run, no installer yet; see [The Windows app](#the-windows-app).
- **Direct play** of files the client supports, with seeking (HTTP range
  requests).
- **Direct stream** when the client plays the video but not the container or
  the audio (an H.264 MKV with DTS or AC-3 sound in a browser, say): the
  video is copied into an HLS stream unchanged and only the audio is
  converted, so it costs almost no processor time and keeps the original
  picture quality. Works for H.264 video, and HEVC on clients that play it
  (Safari, TVs), in MKV, WebM, MP4, MOV, MPEG-TS and AVI files, with seeking
  anywhere.
- **On-the-fly transcoding** to H.264/AAC HLS with ffmpeg for everything else,
  including instant seeking anywhere in the file. Uses VideoToolbox on macOS;
  libx264, NVENC and Quick Sync are supported. With NVENC, decoding, scaling
  and HDR to SDR conversion run on the NVIDIA card as well, so 4K HDR plays
  even on a slow server processor.
- **Subtitles**, embedded or in files next to the video. Text subtitles (SRT,
  ASS/SSA, WebVTT, MP4 timed text) are drawn by the client, so they never
  force a transcode; files in older encodings such as Windows-1252 are
  converted to UTF-8. ASS/SSA keep their styling: colours, outlines,
  shadows and boxes, positions, rotation, fades, moves and karaoke. Their
  fonts are used when the device has them (fonts embedded in the file
  aren't), and vector drawings are left out. Subtitles inside MKV files are
  read through the file's index, so they show up within seconds even in a
  75 GB remux. Image subtitles (Blu-ray PGS, DVD and DVB, and VobSub
  `.idx`/`.sub` files) are burned into the video while transcoding.
  Watchip remembers the subtitle language each user last picked and turns
  it on by itself, except when the audio is already in that language;
  forced subtitles are always shown.
- **Subtitles from the internet**: search OpenSubtitles.com and SubDL from
  the player (results made for your exact file come first), or have Watchip
  download missing subtitles in your languages by itself after every scan.
  Downloads are saved next to the video, or in Watchip's data folder when
  the media folder is read-only.
- **Subtitles in sync**: the first time a subtitle file is shown, Watchip
  listens for where people speak in the video and moves the subtitles to
  match, also when they were made for a release at another frame rate (25
  against 23.976 fps) and drift further off as the film goes on. Subtitles
  that already match are left alone, and so are ones that don't clearly
  match at all (made for another cut). In the player, *Subtitles → Timing…*
  moves them earlier or later by hand, or syncs any track on request; the
  timing is saved with the file for everyone.
- **Up next and autoplay**: when an episode's end credits start, the
  player shows the next one (the next in the season, then the following
  season; specials lead only to other specials) and starts it 10 seconds
  later. *Watch credits* (or Back) lets the credits play, and the next
  episode starts when they end. Where Watchip doesn't know where the
  credits start, the card shows in the last 30 seconds and the next episode
  starts when the episode ends. After three episodes in a row without a
  button press, Watchip asks whether you're still watching instead of
  playing on. Each user can turn autoplay off under **Settings →
  Playback**; the next episode is then offered but only starts when chosen.
- **Skip intro**: Watchip finds where each episode's opening titles and end
  credits are by itself, in the background while nobody is watching. It
  goes by chapter names (*Opening*, *Intro*, *Ending*, *Credits* and the
  like) when the file has them, then by music the episodes of a season
  share (the theme tune, an end song that comes back), and for end credits
  with a different song each time, by the picture (light text on black).
  The player shows *Skip intro* during the intro, and *Skip credits* for
  credits with a scene after them (those episodes keep Up next in the last
  30 seconds, so the scene isn't skipped); on a TV the button has the
  remote, so OK skips. An episode counts as watched once its end credits
  start. Nothing needs to be set up or marked by hand;
  `detect_intros_and_credits = false` under `[scanner]` turns it off. See
  [How intros and credits are found](#how-intros-and-credits-are-found).
- **Back to the beginning, skip to the end**: buttons on either side of the
  player's 10-second jumps start the video over or skip to its end.
  Skipping to the end counts the video as watched and starts the next
  episode, or closes the player for a movie or a show's last episode. The
  previous and next track keys of keyboards and remotes do the same.
- **Full screen**: in a browser, the player's full screen button, F, or a
  double-click on the video fill the screen; the next episode stays full
  screen.
- **Casting**: the player's cast button plays the video on a Chromecast or
  Google TV, which Watchip finds on its network and controls itself, so it
  works from any browser and the TV app. In Safari it also offers AirPlay
  to an Apple TV. See [Casting](#casting).
- **Accounts**: an admin created on first run, plus additional users. Watch
  progress, watched state, resume and *next episode* are per user. TVs sign
  in with a code instead of a password typed with the remote: open
  `<server>/link` on your phone (or scan the QR code the TV shows) and
  enter it.
- **Updates**: Watchip tells admins when a new release is out. Release
  downloads update themselves, by a button press or automatically when
  nobody is watching, and only from releases signed with Watchip's key (see
  [Updating](#updating)).

## Running it

### With Docker

```bash
docker run -d --name watchip -p 8460:8460 \
  -v watchip-data:/data \
  -v /path/to/media:/media:ro \
  ghcr.io/filipw99/watchip-server:latest
```

Images are published for every tagged release. The image includes
[Jellyfin's ffmpeg build](https://github.com/jellyfin/jellyfin-ffmpeg) and
runs on x86_64 and arm64 (Raspberry Pi 4/5, most NAS boxes). See
[`docker/compose.yml`](docker/compose.yml) for a Compose file. Add libraries
for folders under `/media` in Settings. The ffmpeg in the image is under the
GPL v3; [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) says where to get
its source.

Docker's default network hides Chromecasts from the container. To cast to
them, run it with `--network host` instead of `-p 8460:8460`, or add them by
address under Settings (see [Casting](#casting)).

With an NVIDIA graphics card, install the
[NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/),
add `--gpus all` to `docker run`, and set `video_encoder = "h264_nvenc"` in
`watchip.toml` in the data volume. Watchip then decodes, scales and converts
HDR on the card too; compiled GPU code is cached in `/data/cache/cuda`.

### From a release download

Download the archive for your system from
[Releases](https://github.com/FilipW99/Watchip-Server/releases), unpack it,
install ffmpeg, and run `./watchip` (or `watchip.exe`). The web client is in
the `web` folder next to the binary and is found automatically. (The
`watchip-app-macos-*` and `watchip-app-windows-*` zips are the
[Mac app](#the-apple-app) and the [Windows app](#the-windows-app), not the
server.)

### From source

You need:

- [Rust](https://rustup.rs) 1.95 or newer
- [Node.js](https://nodejs.org) 20.19+ (only to build the web client)
- [ffmpeg](https://ffmpeg.org) with `ffprobe` (`brew install ffmpeg`,
  `apt install ffmpeg`, or a Windows build on `PATH`)

```bash
# 1. Build the web client
cd web
npm install
npm run build
cd ..

# 2. Run the server
cargo run --release
```

Open <http://localhost:8460>, create the admin account, then go to
**Settings → Add library**.

For titles and posters, create a free TMDB API key at
<https://www.themoviedb.org/settings/api> and paste it under
**Settings → Metadata**, then press **Refresh metadata** on your libraries.

For subtitles from the internet, go to **Settings → Subtitles**. Release
builds come with keys for SubDL and OpenSubtitles.com, so searching works
straight away; sign in with a free OpenSubtitles account to go from 5 to 20
OpenSubtitles downloads a day. Pick languages under *Download
automatically* to have missing subtitles fetched without asking. Builds
made from source, including `docker build`, have no keys: paste a free
SubDL key there, or set `WATCHIP_SUBDL_API_KEY`.

To reach Watchip from a TV or phone, use your computer's address on the
local network, e.g. `http://192.168.1.20:8460`. Watchip also announces
itself on the local network (DNS-SD, service `_watchip._tcp`) so apps can
list it without an address; `advertise = false` under `[server]` turns that
off. [docs/connecting.md](docs/connecting.md) describes how apps find and
check a server.

### How new files are found

Watchip watches library folders for changes, so a new episode shows up a
few seconds after it has finished copying, and only the folders that
changed are scanned. Every library is also scanned in full when Watchip
starts, for whatever changed while it was off, and every 12 hours, to catch
anything watching missed.

Network shares are the exception. Linux, macOS and Windows only report
changes made through the computer itself, so a file copied to a NAS from
another computer raises no event on the Watchip server. Watchip recognises
folders on NFS and SMB shares and on mounts such as rclone and sshfs, as
well as folders shared into Docker Desktop or WSL, and checks those for
changes every minute instead. It compares each folder's modification time,
one small request per folder, and only lists the folders that changed.
**Settings → Libraries** shows how each folder is watched. A video
overwritten in place under the same name on a share doesn't change its
folder's time; the 12-hourly scan picks it up. To check every folder this
way, for example a mergerfs pool whose disks get files written to directly,
set `poll_all = true`.

On Linux, every watched folder takes one inotify watch, and the number of
watches is limited per user. The limit is shared with other programs
watching the same media, such as Plex or Jellyfin, also across Docker
containers. If it runs out, Watchip checks that library folder every minute
instead and says so in Settings. To raise the limit, run
`sudo sysctl fs.inotify.max_user_watches=524288` on the host (and add
`fs.inotify.max_user_watches=524288` to `/etc/sysctl.conf` to keep it).

The settings for all this are under `[scanner]` in `watchip.toml`.

### Updating

Watchip asks GitHub twice a day whether a new release is out, and shows it
under **Settings → Updates** (admins also see a dot on Settings). Nothing
but that request is sent; turn it off there, or with `check = false` under
`[updates]` in `watchip.toml`.

- **Release downloads** update themselves. Press *Install and restart*, or
  leave *Install updates automatically* on: a release is then installed a
  day after it comes out (so a broken one can be withdrawn first), at a
  time when nobody is watching. Watchip downloads the archive for your
  system and installs it only if its checksum is in the release's
  `SHA256SUMS.txt` and that file's signature matches the key built into
  Watchip. It then checks that the new program starts, copies the database
  to `backups/` in the data folder (the last three copies are kept), swaps
  the program and the `web` folder, and restarts, keeping its process id, so
  a service manager such as systemd doesn't notice. The old version stays
  next to it as `watchip-previous` and `web-previous`: to go back, stop
  Watchip, rename those two back to `watchip` and `web`, and put back the
  database copy. Watchip needs write access to its own folder for this;
  otherwise Settings says why it can't update itself.
- **Docker**: a container can't replace its own image, so Settings shows
  the commands instead. With Compose, `docker compose pull && docker
  compose up -d` in the folder with `compose.yml`; your data volume stays as
  it is. To have this happen by itself, run that command from a nightly
  cron job or systemd timer, or use a container updater such as
  [What's Up Docker](https://github.com/getwud/wud). Use the `latest` tag
  to follow releases; `1` stays on 1.x, and `1.0` on 1.0.x.
- **Built from source**: Settings only tells you about new releases; pull
  and build again.

To check a download by hand, verify the checksums' signature with
[minisign](https://jedisct1.github.io/minisign/) (version 2 or later for a
key starting with `U0`) and the public key from
[`verify.rs`](crates/watchip-server/src/update/verify.rs), then the
archive's checksum:

```bash
minisign -V -m SHA256SUMS.txt -x SHA256SUMS.txt.minisig -P <public key>
sha256sum --check --ignore-missing SHA256SUMS.txt
```

### Command line

```text
watchip [OPTIONS] [COMMAND]

Commands:
  serve           Run the server (the default)
  reset-password  Set a new password for a user

Options:
  -c, --config <CONFIG>             TOML config file        [env: WATCHIP_CONFIG]
      --data-dir <DATA_DIR>         Database, caches, transcodes [env: WATCHIP_DATA_DIR]
      --bind <BIND>                 e.g. 0.0.0.0:8460       [env: WATCHIP_BIND]
      --web-dir <WEB_DIR>           Built web client        [env: WATCHIP_WEB_DIR]
      --tmdb-api-key <KEY>          TMDB key                [env: WATCHIP_TMDB_API_KEY]
```

All settings are described in [`watchip.example.toml`](watchip.example.toml).
Logging is controlled with `RUST_LOG`, e.g. `RUST_LOG=watchip_server=debug`.

### Naming your files

Watchip understands the same layout as Plex and Jellyfin:

```text
Movies/
  Blade Runner (1982)/Blade Runner (1982).mkv
  Arrival (2016).mp4
Shows/
  Severance (2022)/
    Season 01/
      Severance - S01E01 - Good News About Hell.mkv
      Severance - S01E02.mkv
```

Subtitle files are found when they're named after the video, optionally
with a language and `forced`, `sdh` or `default`:
`Blade Runner (1982).en.srt`, `Blade Runner (1982).sv.forced.srt`,
`Blade Runner (1982).English.SDH.ass`. For VobSub, name the `.idx` file
this way and keep its `.sub` file next to it; each language in it becomes
a track. They can also be in a `Subs` folder
next to the video, and a folder holding a single video takes any subtitle
file in it (`English.srt`, `Subs/2_English.srt`).

Scene-style names (`The.Matrix.1999.1080p.BluRay.x264.mkv`,
`Show.Name.S01E02.720p.mkv`, `1x02`) work too. Folders named `Extras`,
`Featurettes`, `Trailers` and files ending in `-trailer` or `-sample` are
skipped. To force a match, put the TMDB id in the folder name:
`Dune (2021) {tmdb-438631}`.

### Casting

The cast button in the player appears when there is somewhere to cast to:

- **Chromecasts and Google TVs.** Watchip finds them on its network (mDNS)
  and controls them itself with Google's Cast protocol, through the
  Default Media Receiver every Chromecast has. The browser only talks to
  Watchip, so casting works from any browser over plain http, from phones
  and from the TV app, and the video keeps playing when the page is
  closed. While casting, the player is a remote for the TV, and watch
  progress is saved as the TV plays. Chromecasts show text subtitles
  themselves; image subtitles (PGS, VobSub) are burned into the video.
  Files a Chromecast can't play (HEVC, DTS sound, 4K on older models) are
  converted like for any other client.
- **Chromecasts on your own network, from Chrome**, when Watchip is opened
  over HTTPS (Chrome on a computer or Android). This is for a Watchip that
  runs somewhere else, such as a hosted server, which can't see the
  Chromecasts in your home: Chrome finds them and casts itself, with
  Google's Cast SDK, which the player loads from Google in Chrome on HTTPS
  pages (it isn't part of Watchip). The player is a remote here too, and
  saves the watch progress while the page stays open. The Chromecast
  fetches the video from Watchip's HTTPS address, so that address needs a
  certificate the Chromecast trusts (Let's Encrypt is fine). Chrome's own
  Cast menu works too: Watchip plays on the Chromecast it connects.
- **Chromecasts, from Edge** (and Chrome on a plain-http page), when
  neither of the above can: the browser sends the player's video to the
  Chromecast itself (the Remote Playback API). The video stops showing on
  the computer and the player's controls drive the TV, but the browser
  only passes on picture and sound: text subtitles stay behind (image
  subtitles, burned in, still show), and the next episode waits for the
  cast button, since casting again takes a click. Edge's own *Cast media
  to device* menu mirrors the whole tab instead, so use the player's cast
  button.
- **Apple TV, from Safari** on a Mac, iPhone or iPad, with AirPlay. Safari
  hands the stream's address to the Apple TV, so Watchip switches to H.264
  first if needed. Text subtitles reach the Apple TV inside the HLS stream
  (as WebVTT), so a video with any plays as HLS while AirPlaying; image
  subtitles are burned in.

Either way the TV loads the video from Watchip itself, so it needs an
address it can reach. Chromecasts get the address you opened Watchip at,
or Watchip's own network address when that is `localhost`; set
`server_url` under `[cast]` in `watchip.toml` to choose another. AirPlay
doesn't work from a page opened at `localhost`.

Watchip only finds Chromecasts on its own network. In Docker that takes
host networking (`--network host`, or `network_mode: host` in Compose),
which only helps when Watchip runs on the same home network as the
Chromecasts. Host networking also opens Watchip's port (plain http) on
every network the machine is on, whatever `ports` said; behind a reverse
proxy on the same machine, set `WATCHIP_BIND=127.0.0.1:8460` too. Otherwise,
or for a Chromecast on another subnet, add it by its IP address under
**Settings → Casting**. On a server out on the internet, leave Docker's
networking alone and cast from Chrome. `enabled = false` under `[cast]`
turns Chromecast support off, Chrome's and Edge's casting included.

## Development

```bash
# Server on http://localhost:8460
cargo run

# Web client with hot reload on http://localhost:5173 (proxies /api to :8460)
cd web && npm run dev

# Checks that CI runs (the transcoding test needs ffmpeg)
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test
cd web && npm run build   # type check, build, Chromium 68 check
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for guidelines and how releases are
made.

### Layout

```text
crates/watchip-server/      The server (binary: watchip)
  migrations/               SQLite schema, embedded in the binary
  src/api/                  HTTP handlers (/api/...)
  src/db/                   Database queries
  src/library/              Folder scanning and watching, file-name parsing
  src/media/                Finding ffmpeg, ffprobe; NVIDIA (CUDA) support
  src/metadata/             TMDB client and image cache
  src/playback/             Direct play vs. transcode decision, HLS transcoder
  src/subtitles/            Finding subtitle tracks, reading them out of MKV
                            files, WebVTT conversion, PGS, VobSub, online
                            search and automatic downloads, syncing to the
                            speech
  src/update/               Update checks, signature checks, self-install
  tests/                    End-to-end API, transcoding and subtitle tests
docs/connecting.md          How apps find and connect to a server
apps/android/               Android app (phones, tablets, Google TV)
apps/apple/                 Apple app (iPhone, iPad, Apple TV, Mac)
apps/windows/               Windows app (WinUI 3, C#)
apps/webos/, apps/tizen/    LG and Samsung TV app manifests and install steps
web/                        Web client (Preact + TypeScript + Vite)
  src/nav.ts                Arrow-key (spatial) navigation for TV remotes
  src/pages/                Screens
  src/tv/                   The TV apps' server picker (tv.html)
```

### How playback works

1. The client sends what it can play (containers, video and audio codecs,
   detected with `canPlayType`) when starting playback.
2. If the file fits, the client streams the original file directly.
3. Otherwise the server creates an HLS session: a full VOD playlist with
   6-second segments is generated up front from the file's duration, and
   ffmpeg encodes segments with keyframes forced on every boundary. Seeking
   to a segment that isn't ready restarts ffmpeg at that point with
   timestamps offset to match the playlist, so seeking is immediate and the
   player never notices the restart. ffmpeg is stopped when it gets far ahead
   of playback or nobody is watching, and old segments are deleted.
   With `h264_nvenc`, formats the card is known to decode (H.264 8-bit, HEVC
   8- and 10-bit, VC-1, and AV1 on cards that pass a check at start-up) are
   decoded, scaled and, with `tonemap_cuda`, converted from HDR on the card.
   If ffmpeg fails there before its first segment, or encodes nothing for
   10 seconds, the session continues on the processor.
   When the client can play the video codec inside HLS (H.264 for the web
   client, and HEVC where the browser or TV plays it) and only the
   container or audio is the problem, the video is copied instead of
   encoded. Copied video can only be cut at its own keyframes, so the server
   first reads where they are from the file's index (Matroska Cues, or the
   MP4 sample tables; this takes a fraction of a second) and makes each
   segment run from one keyframe to the first one at least 6 seconds later.
   ffmpeg then copies the video and cuts at exactly those times, and
   restarts after a seek begin at the segment's keyframe, so the pieces fit
   together. Files without an index (MPEG-TS, AVI, MKV files written as a
   live stream) are read through with ffprobe instead, a few seconds per
   gigabyte. The server does that in the background while nobody is
   watching and keeps the result; a file played before it has been read
   waits up to 4 seconds for it, and is encoded that time if it takes
   longer. Seeking in such a file can't land exactly on a keyframe, so a
   restart begins up to 2 seconds of video early and drops that stretch,
   which keeps the audio from starting late. AVI files store no
   presentation times and ffmpeg makes them up, which only works for video
   without B-frames; other AVI video is encoded. H.264 goes into MPEG-TS
   segments. HEVC goes into fragmented MP4 segments, since hls.js and Apple
   players only take HEVC that way; their shared header is served once as
   `init.mp4`. Files with keyframes more than 30 seconds apart are encoded
   as before, and the web client asks for an encoded stream if the browser
   fails on a copied one. Set `remux = false` under `[transcode]` to always
   encode, or `scan_keyframes = false` to only read files in full when
   they're played.
   ffmpeg writes nothing until the audio track's first frame arrives, so
   for a track that starts late (some files have none for the first
   minute) the server looks up where it starts when playback begins. Up to
   the segment where it starts, ffmpeg runs with silence as the audio; from
   that segment on it uses the track, with silence until the track begins.
   Such tracks are converted rather than copied.

4. Subtitles: the response lists every subtitle track and which one to
   show. Text tracks come from `/api/play/{session}/subtitles/{id}.vtt`,
   converted the first time and cached under `<data dir>/cache/subtitles`.
   Embedded tracks of an MKV file are read through its index (the Cues,
   which mkvmerge and ffmpeg fill with every subtitle block), so only the
   subtitles are read, starting where the viewer is. Other files, and MKV
   files without such an index, go through ffmpeg, which has to read the
   whole file: it starts where the viewer is too, and the request answers
   `202 Accepted` with the cues found so far until it's done, so the client
   asks again (`?at=<seconds>` says where the viewer is; a request without
   it, such as a Chromecast's, waits for the whole track). All text tracks
   of a file are read together. ASS and SSA tracks come unchanged from
   `{id}.ass` instead (fonts embedded in the file are left out), and
   `web/src/components/AssSubtitles.tsx` lays them out the way libass does,
   as HTML over the video. The client draws the cues itself, so they look
   the same everywhere. Choosing an image track starts a transcode with the
   subtitles laid over the video.

   A text track can have a timing (`timing` in the track's entry): its cue
   written for time `t` is shown at `speed * t + offset`. The client applies
   it; Chromecasts get the cues moved by the server (`{id}.vtt?offset=&speed=`).
   Timings come from `POST /api/items/{id}/subtitles/sync`, which finds
   where people speak with [Earshot](https://github.com/pykeio/earshot) (a
   small voice activity model in Rust) on up to ten two-minute stretches of
   the audio, cached under `<data dir>/cache/speech`, and slides the cues
   over them at the usual frame-rate ratios; or from
   `PUT /api/items/{id}/subtitles/timing` when set by hand.

Stream URLs contain a random session id rather than the user's token, so
`<video>` elements and native HLS players (Safari, TVs) can load them.

### How intros and credits are found

The play response lists `markers`: the intro and the end credits, each
with `start_secs`, `end_secs`, `at_end` and `source`. Credits are `at_end`
when at most 35 seconds follow them (studio logos, a preview of the next
episode); the clients show *Up next* when those start. Credits with more
after them, such as a scene, get *Skip credits* instead. They are stored per
file (`media_markers`) by a background job (`src/markers/`) that runs like
the keyframe scans: a few minutes after start-up and then every 10
minutes, only while no stream has been used for 5 minutes and no library
scan runs. It looks at each episode once, and again when the episodes next
to it change. For each episode it tries, in order:

1. Chapters (ffprobe): the first chapter named like an intro (*Opening*,
   *Intro*, *OP*, *Opening credits* ...) and the last named like credits
   (*Ending*, *ED*, *Credits*, *End credits* ...), in several languages.
2. Shared audio: the first quarter (at most 10 minutes) and the last
   quarter (at most 8 minutes) of the audio are decoded by ffmpeg at 5.5
   kHz and turned into a fingerprint, a 32-bit hash every eighth of a
   second from the energy in 33 bands between 300 and 2000 Hz
   (`src/media/fingerprint.rs`, after Haitsma and Kalker). Each region is
   compared with the same region of up to four neighbouring episodes of the
   show, same season first; a stretch of 15 seconds or more that two
   episodes share is a candidate, and the one most neighbours agree on
   wins (an intro is at most 150 seconds long). Fingerprints are cached
   under `<data dir>/cache/markers` and removed after 90 days unused.
3. The picture, for end credits not found by their music: the keyframes of
   the last 8 minutes are decoded small and grey, and the last run of 15
   seconds or more of frames that are mostly black with light, text-like
   rows, ending within two minutes of the end, is taken as the credits;
   where they start and end is then found to a quarter of a second
   (`src/media/credits.rs`).

Without either, the clients fall back to the last 30 seconds.
`examples/markers_check.rs` prints what each method finds for a few files,
for trying it on real episodes.

### How casting works

`crates/watchip-server/src/cast/` speaks the Cast v2 protocol: TLS to port
8009 (Chromecasts use self-signed certificates), length-prefixed protobuf
messages carrying JSON, and a heartbeat every 5 seconds. Casting starts an
ordinary playback session for what every Chromecast plays (MP4 or WebM
with H.264 or VP8 up to 1080p, AAC, MP3, Opus, Vorbis or FLAC sound; HLS
in MPEG-TS with H.264 and AAC), then launches the Default Media Receiver
(app `CC1AD845`) and loads the stream URL into it, with text subtitles as
WebVTT side tracks. A task per cast follows the device's media status: it
saves watch progress every 10 seconds, marks the video watched at the end,
notices when the cast is stopped or replaced on the TV, and loads an
encoded stream if the device fails on the original file. The web client
polls `GET /api/cast/devices/{id}` once a second while casting.

Casting from Chrome (`web/src/chromecast.ts`) does the same from the page,
with the Web Sender SDK: it starts a playback session with the same
capabilities, loads it into the Default Media Receiver with the session's
absolute HTTPS URLs, follows the media status, saves progress, and falls
back to an encoded stream. Chrome rejoins the cast after a reload; the
playback session's details are kept in `sessionStorage` for that.

AirPlay needs little from the server: Safari's `<video>` element hands
the stream over. A session started with `hls_subtitles` lists the text
tracks in the HLS master playlist as WebVTT renditions
(`subtitles/{id}.m3u8`), whose cues carry an `X-TIMESTAMP-MAP` onto the
segments' timestamps and the track's synced timing, and the player
selects the chosen one in Safari's text tracks.

### The TV apps

The LG ([`apps/webos`](apps/webos)) and Samsung ([`apps/tizen`](apps/tizen))
apps contain only a server picker, built from `web/src/tv` with
`cd web && npm run tv`. It finds servers by asking every address on the
TV's network for `/api/server` on port 8460 (web apps can't use DNS-SD),
or takes an address, remembers the servers used, and reconnects to the
last one on start. Then it opens that server's web client full screen in
a frame, so the client is always the server's own version. The client
signs the TV in with a code entered on a phone, and tells the app when
Back should close it or *Change server* was chosen (see
[docs/connecting.md](docs/connecting.md)).

- All navigation works with the remote's arrow keys, OK and Back (key code
  461 on LG, 10009 on Samsung), the media keys, and the Magic Remote pointer.
- The bundles target Chromium 68 (webOS 5 and Tizen 5.5, 2020 TVs and
  newer), and the CSS avoids features older TV browsers lack.

Each release has the LG package (`watchip-app-lg-<version>.ipk`). Samsung
TVs only install apps signed for them, so the Samsung package is built
with Tizen Studio. The READMEs in [`apps/webos`](apps/webos/README.md) and
[`apps/tizen`](apps/tizen/README.md) have the steps for installing on your
own TV with Developer Mode.

### The Android app

[`apps/android`](apps/android) is a native app (Kotlin, Jetpack Compose)
for phones, tablets and Google TV / Android TV, on Android 7.0 and newer.
It finds servers with DNS-SD and a sweep of port 8460, or takes an address,
and signs in with a password or a code like the TV apps. Unlike them it
has its own screens and player: Media3 ExoPlayer reads MKV, MP4, WebM and
MPEG-TS and uses the device's own decoders, so the app tells the server
which codecs this device plays (HEVC, AV1, VP9, Dolby and DTS passthrough)
and many files play directly. It draws text subtitles itself from the
server's WebVTT.

CI builds a debug APK for every pull request that touches the app (the
`watchip-android-debug` artifact of the *Android* workflow). See
[`apps/android/README.md`](apps/android/README.md) for building, installing
and release signing.

### The Apple app

[`apps/apple`](apps/apple) is one SwiftUI app for iPhone, iPad, Apple TV
and Mac, on iOS, iPadOS and tvOS 17 and newer and macOS 14 and newer. It finds servers with Bonjour and
a sweep of port 8460, or takes an address, and signs in with a password or
a code (the Apple TV shows a code by default). It plays with
`AVPlayerViewController`, telling the server which codecs the device
plays (HEVC and AV1 where it decodes them in hardware, AC-3 and E-AC-3
sound), so many files play directly, and draws text subtitles itself from
the server's WebVTT. Picture in
picture works on all four, and on Apple TV the Top Shelf shows *Continue
watching* and what was recently added. On a Mac it has a sidebar, a
*Playback* menu and the usual keyboard shortcuts (space, arrows, F, Esc),
and plays in its window or full screen.

The Mac app is on each release as `watchip-app-macos-<version>.zip`, one
app for Apple silicon and Intel Macs: unzip it and move `Watchip.app` to
*Applications*. It isn't signed with an Apple Developer ID yet, so the
first time macOS refuses to open it: choose *Open Anyway* under *System
Settings → Privacy & Security* and enter your password (or run
`xattr -dr com.apple.quarantine Watchip.app`).

CI builds it for the iOS and tvOS simulators and the Mac, and runs the
`WatchipKit` package tests, for every pull request that touches the app
(the *Apple* workflow); the Mac app is kept as its `watchip-macos`
artifact. Running it on your own iPhone, iPad or Apple TV needs Xcode and
an Apple ID; see [`apps/apple/README.md`](apps/apple/README.md).

### The Windows app

[`apps/windows`](apps/windows) is a native app for Windows 10 (version
2004 and newer) and Windows 11, on x64 and Arm64, written in C# with WinUI
3 on .NET. It finds servers with DNS-SD and a sweep of port 8460, or takes
an address, and signs in with a password or a code. It plays with Windows'
own player (Media Foundation), telling the server which codecs the PC
decodes (HEVC, AV1 and VP9 when their Microsoft Store extensions are
installed, Dolby Digital where Windows has it), so many files play
directly, and draws text subtitles itself from the server's WebVTT. The
player has the other apps' buttons and menus, full screen, a mini player
that stays on top, and works with the keyboard and media keys.

It is self-contained: releases have a zip per architecture,
`watchip-app-windows-<version>-x64.zip` for most PCs and `-arm64.zip` for
Arm PCs such as Snapdragon laptops. Unpack it anywhere and run
`Watchip.exe`, with nothing else to install. It isn't signed yet, so the
first time Windows SmartScreen stops it: choose *More info*, then *Run
anyway*. CI builds both for every pull request
that touches the app and runs the x64 build against a real server with
screenshots (the *Windows app* workflow). See
[`apps/windows/README.md`](apps/windows/README.md).

## Distribution notes

- Dependencies are limited to permissive licences (MIT, Apache-2.0, BSD, ISC,
  Zlib and similar); [`deny.toml`](deny.toml) enforces this with
  `cargo deny check`.
- ffmpeg is never linked, only run as a separate program, so Watchip carries
  no LGPL/GPL obligations of its own. If you ship an ffmpeg build alongside
  Watchip, follow that build's licence. The release archives don't include
  ffmpeg. The Docker image does (Jellyfin's build, GPL v3), so it carries
  the licence notices in `/usr/share/doc/watchip`, and each GitHub release
  names that ffmpeg version and attaches its source. See
  [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
- The Windows app carries the .NET runtime (MIT) and Microsoft's Windows
  App SDK runtime, which Microsoft lets apps redistribute under its own
  licence terms (not an open source licence). Video plays through Windows'
  own Media Foundation, so the app ships no ffmpeg or GPL code. See
  [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md#the-windows-app).
- TMDB: *This product uses the TMDB API but is not endorsed or certified by
  TMDB.* TMDB's terms require this notice and their logo in an About/Credits
  area, and a separate agreement for commercial use. Users bring their own
  API key.
- OpenSubtitles.com: Watchip uses one API key for the application, as their
  [integrator terms](https://opensubtitles.stoplight.io/docs/opensubtitles-api/f43c0749230b3-terms-of-use-for-integrators)
  require; users sign in with their own account, and downloads count
  against it. On a free key the credit *Subtitles provided by
  OpenSubtitles.com* must show wherever subtitles are searched or picked
  (it does). Subtitles are stored only for the user who asked, next to
  their own videos.

## Licence

Watchip is free software under the [GNU Affero General Public License
v3.0 or later](LICENSE). If you run a modified version for other people,
including as a hosted service, you must offer them its source code.

The [Windows app](#the-windows-app) ships with Microsoft's Windows App
SDK runtime, which isn't open source, so Watchip's licence has one
exception for it:

> Additional permission under GNU AGPL version 3 section 7: if you modify
> this program, or any covered work, by combining it with Microsoft's
> Windows App SDK (or a modified version of it), containing parts covered
> by the Microsoft Software License Terms, the licensors of this program
> grant you additional permission to convey the resulting work.

## Roadmap

- Apps for TVs and phones, in this order:
  - LG webOS and Samsung TVs (Tizen): done, apart from getting them into
    LG's and Samsung's stores
  - Android, one app for phones and Google TV / Android TV (most Fire TV
    devices can use it too): first version done, not on Google Play yet
  - Apple, one Swift app for iPhone, iPad, Apple TV and Mac: first version
    done, not on the App Store yet
  - Windows, a native WinUI 3 app: first version done, no installer or
    Microsoft Store listing yet
  - Roku, if people ask for it
