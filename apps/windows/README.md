# Watchip for Windows

A native Windows app for watching from a Watchip server, on Windows 10
(version 2004 or newer) and Windows 11, on x64 and Arm64 PCs. Written in C#
with [WinUI 3](https://learn.microsoft.com/windows/apps/winui/winui3/)
(the Windows App SDK) on .NET 10, so it looks and behaves like other
Windows 11 apps: Mica backdrop, the system title bar and back button, a
navigation pane, Fluent icons, keyboard and screen reader support. It
plays video with Windows' own player (Media Foundation), which uses the
PC's hardware decoders, so files the PC plays as they are aren't converted
by the server.

## What it does

- **Servers**: finds Watchip servers on the home network (DNS-SD through
  Windows, and a sweep of port 8460 for servers in Docker), or connects to
  any address typed in. It remembers each server with its own sign-in,
  keyed by the server's id, and falls back to another known address when
  the last one stops answering. See
  [docs/connecting.md](../../docs/connecting.md).
- **Signing in**: with a password, or with a code approved on another
  device. Settings can approve a TV's code. Sign-ins are kept in Windows'
  Credential Manager, not in a file.
- **Browsing**: Home (Continue watching, Recently added), libraries sorted
  by title, date added, year or rating, shows, seasons and episodes (an
  episode's page lists the show's other episodes), and search from the
  title bar with suggestions as you type.
- **Playing**: resume or start over, progress saved to the server, back to
  the beginning and skip to the end (which counts the video as watched and
  starts the next episode), audio track and subtitle choice, Skip intro,
  the next episode offered at the credits and started automatically (with
  "Still watching?" after three in a row), as in the other apps. Text
  subtitles come from the server as WebVTT and are drawn by the app, with
  the server's timing corrections; image subtitles (PGS, DVD) are burned in
  by the server. *Timing…* and *Search online…* in the subtitle menu work
  as in the web client.
- **Windows**: full screen (F11, F or a double-click), a mini player that
  stays on top of other windows, the keyboard's media keys and Windows'
  media flyout, and the PC doesn't go to sleep while a video plays.

What the PC plays directly depends on its decoders, which the app asks
Windows for when it starts: H.264, AAC and MP3 always; HEVC, AV1 and VP9
with the *HEVC Video Extensions*, *AV1 Video Extension* and *VP9 Video
Extensions* from the Microsoft Store; Dolby Digital where Windows has it.
The rest the server converts, as for any other app.

### Keys in the player

| Key | Does |
| --- | --- |
| Space or K | Play or pause |
| Left / Right, or J / L | Back or forward 10 seconds |
| Up / Down | Volume |
| M | Mute |
| F or F11 | Full screen |
| C | Subtitles menu |
| Home | Back to the beginning |
| Escape | Leave full screen or the mini player |
| Alt+Left, or the mouse's back button | Back |

## Installing

There is no installer yet. Download `watchip-app-windows-<version>-x64.zip`
(or `-arm64.zip` for Arm PCs, such as Snapdragon laptops) from a release,
or the `watchip-windows-x64` artifact of a *Windows app* workflow run,
unpack it anywhere, and run `Watchip.exe`. Everything it needs is in that
folder. Windows SmartScreen warns about it the first time, because the app
isn't signed yet: choose *More info*, then *Run anyway*.

The app keeps its saved servers, settings and log in
`%LOCALAPPDATA%\Watchip` (Settings has a link to the log folder).

## Building

You need Windows, the [.NET 10 SDK](https://dotnet.microsoft.com/download)
and nothing else (Visual Studio is optional: open `Watchip.slnx` with the
*WinUI application development* workload).

```powershell
cd apps/windows
dotnet build src/Watchip -p:Platform=x64                       # Debug build
dotnet publish src/Watchip -c Release -p:Platform=x64 -r win-x64 -o out/x64
dotnet test tests/Watchip.Core.Tests                           # shared logic
```

Use `-p:Platform=ARM64 -r win-arm64` for Arm64. The app's version comes
from `Directory.Build.props` (see CONTRIBUTING.md).

The project is split in two: `src/Watchip.Core` is plain .NET (the server
API, finding and choosing servers, the playback rules, subtitles, Up next)
and builds and tests on any OS; `src/Watchip` is the WinUI app. Screens
are XAML with their code-behind, without data binding; the cards in rows
and grids are small controls that fill themselves from the item they show.

### Tests

- `Watchip.Core.Tests` runs the shared logic's unit tests anywhere. With
  `WATCHIP_TEST_SERVER=host:port` (and `WATCHIP_TEST_USER`,
  `WATCHIP_TEST_PASSWORD` if not the defaults in the test) it also
  connects, signs in, browses and plays against a real server.
- `scripts/make-test-server.ps1` makes a few short test videos with ffmpeg
  (a movie with two audio tracks and subtitles, a show with three
  episodes), starts a Watchip server on them and waits for the scan.
- `scripts/smoke-test.ps1` drives the built app through Windows' UI
  Automation against that server: connects and signs in, opens Home, a
  library, a movie, plays it, turns on subtitles, goes to a show's episode,
  plays it and skips to the next. It saves a screenshot of each step.

CI (`.github/workflows/windows.yml`) runs all three on a Windows machine
for every pull request that touches this folder, with the latest released
server, and keeps the builds and the screenshots as artifacts. The
screenshots are also printed into the log as base64 JPEG between
`SCREENSHOT <name> BEGIN` and `END` lines, for reading without
downloading the artifact.

### Without Windows

WinUI's XAML compiler only runs on Windows, but
`tools/linux-check/check.sh` checks most of the app on Linux or macOS: it
compiles the C# against stubs for what the XAML compiler would generate,
then checks the XAML against WinUI's metadata (element and property
names, enum values, event handlers, resource keys). It doesn't replace a
Windows build; CI's is the one that counts.

## Licences

The app is AGPL-3.0-or-later like the rest of Watchip. Its folder also
holds the .NET runtime (MIT) and the Windows App SDK, whose runtime
Microsoft lets apps redistribute under its own licence terms; the full
list and texts are in [THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)
and in the app under Settings, About. No ffmpeg and no GPL code is shipped
with the app.

Because the Windows App SDK isn't open source, Watchip's licence has an
exception for it:

> Additional permission under GNU AGPL version 3 section 7: if you modify
> this program, or any covered work, by combining it with Microsoft's
> Windows App SDK (or a modified version of it), containing parts covered
> by the Microsoft Software License Terms, the licensors of this program
> grant you additional permission to convey the resulting work.
