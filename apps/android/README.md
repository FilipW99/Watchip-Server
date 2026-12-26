# Watchip for Android

One app for Android phones, tablets and Android TV / Google TV (most Fire TV
devices run it too), on Android 7.0 and newer. Written in Kotlin with Jetpack Compose, and it plays
video with [Media3 ExoPlayer](https://developer.android.com/media/media3),
which reads MKV, MP4, WebM and MPEG-TS itself and hands the streams to the
device's decoders. Files the device plays as they are aren't converted by
the server, and Dolby and DTS sound is passed on to a TV or receiver that
takes it.

## What it does

- **Servers**: finds Watchip servers on the home network (DNS-SD and a sweep
  of port 8460 for servers in Docker), or connects to any address typed in,
  at home over http or on the internet over https. It remembers each server
  with its own sign-in, keyed by the server's id, so a server reached at a
  home and a public address is one entry, and it falls back to another
  known address when the last one stops answering. See
  [docs/connecting.md](../../docs/connecting.md).
- **Signing in**: with a password, or with a code shown on the TV and
  approved on another device (the default on TVs). Signed-in phones can
  approve a TV's code under Settings.
- **Browsing**: home rows (Continue watching, Recently added), libraries
  sorted by title, date added, year or rating, shows, seasons and episodes,
  search.
- **Playing**: resume or start over, progress saved to the server every 10
  seconds and on pause, back to the beginning and skip to the end (which
  counts the video as watched and starts the next episode), audio track and
  subtitle choice, the next episode offered in the last 30 seconds and
  started automatically (with "Still watching?" after three in a row), as
  in the web client. Text subtitles come from the server as WebVTT and are
  drawn by the app, with the server's timing corrections; image subtitles
  (PGS, DVD) are burned in by the server.
- **Subtitle tools** in the subtitle menu, as in the web client: *Timing…*
  moves the shown subtitles earlier or later (0.1 s and 1 s steps) while
  they keep playing, or has the server sync them to the speech; the timing
  is saved on the server for everyone. *Search online…* searches the
  subtitle sites the server is set up with (SubDL, OpenSubtitles) and
  shows the one picked straight away.
- **Picture in picture** on phones and tablets (Android 8 and newer): the
  player's button, or leaving the app while a video plays (Home, or
  switching apps), keeps it playing in a small window with play and pause
  buttons. Most TVs don't offer picture in picture, so the button isn't
  shown there.
- **TV remotes**: everything works with the D-pad, OK and Back. In the
  player, OK plays and pauses, Left and Right seek 10 seconds, and the
  media keys work.

## Building

You need JDK 17 or newer and the Android SDK (Android Studio has both).
Open `apps/android` in Android Studio, or from the command line:

```sh
cd apps/android
./gradlew assembleDebug         # app/build/outputs/apk/debug/
./gradlew testDebugUnitTest     # unit tests
./gradlew lintDebug
```

Point the build at the SDK with `ANDROID_HOME` or a `local.properties` file
containing `sdk.dir=/path/to/sdk`.

`LiveServerTest` runs the app's API code (connecting, signing in, browsing,
starting playback, subtitles, progress, code sign-in) against a real server
when `WATCHIP_TEST_SERVER` is set; see the test for what the server needs.

CI builds every pull request that touches this folder and attaches the debug
APK to the run (`watchip-android-debug`). To install it on a phone, open the
APK there and allow installing unknown apps; on a TV, use `adb install` or an
app such as Downloader. Debug builds are signed with the committed
`app/debug.keystore`, so one installs over another, and have the id
`app.watchip.android.debug`, so they sit next to a release build.

## Releasing

Release builds need Watchip's upload key, which isn't in the repository.
Put a `keystore.properties` next to this README (it is ignored by git):

```properties
storeFile=/path/to/watchip-upload.jks
storePassword=...
keyAlias=watchip
keyPassword=...
```

or set `WATCHIP_KEYSTORE`, `WATCHIP_KEYSTORE_PASSWORD`, `WATCHIP_KEY_ALIAS`
and `WATCHIP_KEY_PASSWORD`, then run `./gradlew bundleRelease` for Google
Play (`app/build/outputs/bundle/release/`). Without a key, release builds
come out unsigned.

## Licences

Watchip is AGPL-3.0-or-later. Every library the app uses is under the
Apache License 2.0 (AndroidX, Media3, Kotlin and kotlinx, OkHttp, Coil), as
are the Material icons in `ui/Icons.kt`; the app lists them under Settings →
About. Keep it that way: only add libraries with permissive licences (see
`deny.toml` at the repository root), and don't add ExoPlayer's FFmpeg
extension, which would link ffmpeg.
