# Watchip for iPhone, iPad and Apple TV

One SwiftUI app for iOS, iPadOS and tvOS 17 and later. It finds or asks for
a Watchip server, signs in, browses the libraries and plays with Apple's own
player, which plays more files as they are than a browser does (HEVC, Dolby
audio), so the server converts less.

## Layout

```text
Watchip.xcodeproj    One target for all three devices (Xcode 26 or later)
Watchip-Info.plist   Network permissions (see below)
Watchip/             The app: SwiftUI screens and the player
  App/               Start-up, which server is open, who is signed in
  Connect/           Choosing a server and signing in
  Browse/            Home, libraries, search, item pages
  Player/            AVPlayerViewController, progress, subtitles
  Settings/
WatchipKit/          Everything that doesn't draw, as a Swift package:
                     the API client, checking and finding servers, saved
                     servers, WebVTT subtitles, what the device plays
```

How apps find servers, check addresses and sign in is shared with the other
Watchip apps and described in [docs/connecting.md](../../docs/connecting.md).

## Building

Open `Watchip.xcodeproj` in Xcode, pick the *Watchip* scheme and an iPhone,
iPad or Apple TV simulator, and run. To run it on your own device, choose
your team under *Signing & Capabilities* (a free Apple ID works, but the app
then stops opening after 7 days) and, if Xcode says the bundle identifier is
taken, change it to something of your own.

From the command line:

```bash
xcodebuild build -project apps/apple/Watchip.xcodeproj -scheme Watchip \
  -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO
swift test --package-path apps/apple/WatchipKit   # also runs on Linux
```

CI builds both platforms and runs the package tests on every pull request
that touches `apps/apple` ([`.github/workflows/apple.yml`](../../.github/workflows/apple.yml)).

## Signing in

The app asks for a server's address (or picks one found on the network)
and remembers each server it has signed in to, as described in
[docs/connecting.md](../../docs/connecting.md). Apple TV signs in with a
code by default: it shows a code and a QR code of the server's `/link`
page, and someone signed in on a phone or computer enters it. On iPhone
and iPad, *Settings → Sign in a TV* enters such a code too.

## How it plays

The app tells the server what the device plays (H.264, HEVC and AV1 when
the device decodes them in hardware, AAC, AC-3, E-AC-3, FLAC, ALAC; MP4 and
MOV files) and plays what comes back in `AVPlayerViewController`: the
original file, or HLS with the video copied or converted. If the original
or a copied stream fails to play, it asks for a fully converted one, like
the web client.

Text subtitles are fetched as WebVTT and drawn over the video by the app,
so they work for every file and stream, keep the timing fixes made on the
server, and show while an embedded track is still being read. Image
subtitles (PGS, VobSub) are burned in by the server. On Apple TV the
*Subtitles* and *Audio* menus are in the player's info bar; on iPhone and
iPad a *Subtitles & audio* button appears with the player's controls.

Progress is saved every 10 seconds, on pause and on leaving, and the next
episode starts by itself (unless turned off in the web client's
*Settings → Playback*), up to three in a row without a button press.

## Network permissions

- **Plain http.** Watchip servers usually run on plain http at home, at
  whatever address their owner chose, so `NSAllowsArbitraryLoads` is on.
  The app warns when a server outside the home network isn't https.
- **Local network.** Finding servers uses Bonjour (`_watchip._tcp`) and a
  quick check of port 8460 on the device's own network, which is why iOS
  asks for local network access.

## Not done yet

- Picture in picture (off for now), and an *Up next* card before the end.
- Subtitle timing changes and online subtitle search, which the web client
  has.
- Downloads for offline viewing.
- A Top Shelf extension on Apple TV.
