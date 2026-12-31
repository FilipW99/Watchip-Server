# Watchip for iPhone, iPad, Apple TV and Mac

One SwiftUI app for iOS, iPadOS and tvOS 17 and later, and macOS 14 and
later. It finds or asks for a Watchip server, signs in, browses the
libraries and plays with Apple's own player, which plays more files as they
are than a browser does (HEVC, Dolby audio), so the server converts less.

## Layout

```text
Watchip.xcodeproj    One app target for all four devices (Xcode 26 or
                     later), plus the Apple TV's Top Shelf extension
Watchip-Info.plist   Network permissions (see below), the watchip:// links
Watchip-macOS.entitlements  The Mac app's sandbox
Watchip/             The app: SwiftUI screens and the player
  App/               Start-up, which server is open, who is signed in;
                     MacApp.swift has the Mac's menus and Settings window
  Connect/           Choosing a server and signing in
  Browse/            Home, libraries, search, item pages; the Mac's
                     sidebar is MainView+Mac.swift
  Player/            AVPlayerViewController, progress, subtitles, Up next
    Mac/             The Mac's player: AVPlayerView in the window, its top
                     bar, keyboard, media keys, picture in picture
  Settings/
WatchipTopShelf/     The Top Shelf extension (Apple TV only)
WatchipKit/          Everything that doesn't draw, as a Swift package:
                     the API client, checking and finding servers, saved
                     servers, WebVTT subtitles, what the device plays,
                     what the Top Shelf shows
```

How apps find servers, check addresses and sign in is shared with the other
Watchip apps and described in [docs/connecting.md](../../docs/connecting.md).

## Building

Open `Watchip.xcodeproj` in Xcode, pick the *Watchip* scheme and an iPhone,
iPad or Apple TV simulator, or *My Mac*, and run. On a Mac it runs without
an Apple ID: Xcode signs it to run on that Mac only. To run it on your own device, choose
your team under *Signing & Capabilities* (a free Apple ID works, but the app
then stops opening after 7 days) and, if Xcode says the bundle identifier is
taken, change it to something of your own. On Apple TV, change the App
Group under *Signing & Capabilities* of both the *Watchip* and
*WatchipTopShelf* targets to one of your own as well (and in
`TopShelfSnapshot.appGroup`), or remove it there: the app then runs without
a Top Shelf.

From the command line:

```bash
xcodebuild build -project apps/apple/Watchip.xcodeproj -scheme Watchip \
  -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO
xcodebuild build -project apps/apple/Watchip.xcodeproj -scheme Watchip \
  -destination 'generic/platform=macOS' -configuration Release \
  -derivedDataPath build CODE_SIGN_STYLE=Manual CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM=
open build/Build/Products/Release/Watchip.app
swift test --package-path apps/apple/WatchipKit   # also runs on Linux
```

CI builds all three platforms and runs the package tests on every pull
request that touches `apps/apple` ([`.github/workflows/apple.yml`](../../.github/workflows/apple.yml)).
The Mac build is kept as the `watchip-macos` artifact of the *Apple app*
workflow: a zip with `Watchip.app` for Apple silicon and Intel Macs. Each
release has the same build as `watchip-app-macos-<version>.zip` (made by
the release workflow's *Build the Mac app* job). It isn't signed with an
Apple Developer ID or notarized, so the first time macOS refuses to open
it: open it once, then choose *Open Anyway* under
*System Settings → Privacy & Security* (or run
`xattr -dr com.apple.quarantine Watchip.app`). Without a Developer ID
each build is also a new app to the keychain, so a newer build may ask
once to use the sign-in an older one saved (or sign in again). Signing
and notarizing it needs the Apple Developer Program.

## Signing in

The app asks for a server's address (or picks one found on the network)
and remembers each server it has signed in to, as described in
[docs/connecting.md](../../docs/connecting.md). Apple TV signs in with a
code by default: it shows a code and a QR code of the server's `/link`
page, and someone signed in on a phone or computer enters it. On iPhone,
iPad and Mac, *Settings → Sign in a TV* enters such a code too.

## On a Mac

The Mac app is the same app with a Mac interface where the iPhone one
wouldn't fit:

- **Browsing.** A sidebar has Home and each library, with the search
  field at the top and the server and account at the bottom. Settings
  (⌘,) has the server, the account and *Sign in a TV*; *Switch server…*
  is next to it in the app menu. Rows of cards have arrows to page through
  them, as a mouse's wheel doesn't scroll sideways.
- **Playing.** The video fills the window, with AVKit's floating controls
  at the bottom (play, the timeline, volume, picture in picture) and a bar
  across the top with Back, *Back to the beginning*, *Skip to the end*,
  *Subtitles*, *Audio* and full screen, which comes and goes with them.
  The *Up next* card and *Skip intro* sit at the bottom right.
- **Keyboard.** Space plays and pauses, ← and → jump 10 seconds (30 with
  ⇧), F switches full screen, Esc leaves full screen and then the player,
  and Return presses *Skip intro* or *Play now*. The *Playback* menu in the
  menu bar has the same, with ⌘← and ⌘→ for 10 seconds and ⇧⌘← and ⇧⌘→
  for the beginning and the end, and the *Subtitles* and *Audio* menus. The
  keyboard's media keys and Control Center's *Now Playing* control the
  video too.
- **Picture in picture.** AVKit's button in the controls moves the video
  to a small window above everything, and the app's window goes back to
  browsing until the small window brings it back. Closing the small window
  ends playback.
- **Quitting** while a video plays saves where it stopped first.

The app runs in the App Sandbox with only outgoing network connections
allowed, keeps its sign-in tokens in the login keychain, and tells the
server it is a "Mac".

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
iPad a *Subtitles & audio* button appears with the player's controls; on a
Mac they are in the player's top bar and the *Playback* menu.

Like the web client, the *Subtitles* menu has:

- **Timing…** for the subtitle shown: show it 0.1 or 1 second earlier or
  later, *Sync to the speech* (the server lines it up with the audio), or
  *Reset*. Changes are saved on the server for that subtitle, for every
  device. A downloaded subtitle is synced to the speech by itself the first
  time it is shown.
- **Find online…**: searches the subtitle sites the server is set up for
  (OpenSubtitles, SubDL) in a chosen language, best matches for the file
  first, and downloads the one picked.

Progress is saved every 10 seconds, on pause and on leaving. When the
server found where an episode's end credits start, an *Up next* card shows
the next episode then, with a 10-second countdown; *Watch credits* hides it
and the next episode starts when they end. Otherwise the card shows in the
last 30 seconds (5% of short episodes) and the next episode starts at the
end. Autoplay can be turned off in the web client's *Settings → Playback*;
after three in a row without a button press the card asks *Still
watching?*. During an intro the player offers *Skip intro*. On Apple TV
these buttons are the player's own, at the bottom right, where a press of
the remote takes them; on iPhone, iPad and Mac they are on the card or
above the player's controls.

*Back to the beginning* and *Skip to the end* start the video over or
skip to its end, which counts it as watched and starts the next episode
(or closes the player when there is none). On Apple TV they are buttons
in the player's info bar, before Subtitles and Audio; on iPhone and iPad
they sit either side of the *Subtitles & audio* button; on a Mac they are
in the player's top bar.

Picture in picture works on iPhone, iPad, Apple TV and Mac: swipe home or
use the player's button, and the video keeps playing in a corner while you
browse. Subtitles drawn by the app don't show in the small window.

## Top Shelf

On Apple TV, with Watchip in the top row of the Home Screen, the Top Shelf
shows *Continue watching* and what was recently added to the first two
libraries. Picking an item opens its page; the play button plays it (or,
for a show, the episode to continue with).

The extension can't sign in, so the app saves what to show (item names,
progress and picture addresses, which need no sign-in) in an App Group
shared with the extension whenever Home loads or a video ends, and clears
it on signing out. Items open the app with `watchip://item/<id>` and
`watchip://play/<id>` links that also name the server.

## Network permissions

- **Plain http.** Watchip servers usually run on plain http at home, at
  whatever address their owner chose, so `NSAllowsArbitraryLoads` is on.
  The app warns when a server outside the home network isn't https.
- **Local network.** Finding servers uses Bonjour (`_watchip._tcp`) and a
  quick check of port 8460 on the device's own network, which is why iOS
  and macOS ask for local network access.

## Not done yet

- Downloads for offline viewing.
- Subtitles in picture in picture.
