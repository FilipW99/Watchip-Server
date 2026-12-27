# Watchip logo and icons

The logo is a W made of two overlapping strokes: the back stroke in deep
teal, the front stroke in the app's teal, with a thin gap where they cross.
Next to it, the name is written in lowercase.

<p>
  <img src="svg/icon-rounded.svg" alt="Watchip app icon" width="96">
  &nbsp;
  <img src="svg/wordmark.svg" alt="Watchip logo on dark" height="48">
</p>

The SVGs in [`svg/`](svg) are the source of truth. The PNGs in [`png/`](png)
are rendered from them by [`export.py`](export.py) and committed, so the apps
can use them as they are.

## Colours

| Use | On dark | On light |
| --- | --- | --- |
| Front stroke (and the app's accent) | `#2ed3b7` | `#0f8a78` |
| Back stroke | `#178f7d` | `#5ec5b4` |
| Wordmark | `#eceef2` | `#0e1014` |
| Background (icons, banners, splash) | `#0e1014` | |

The wordmark is Outfit ExtraBold, lowercase, letter spacing −2.5%, converted
to outlines, so no font file is needed. Outfit is under the SIL Open Font
Licence 1.1, which allows logos made with it.

## Rules

- Leave space around the logo at least as wide as one stroke of the W.
- Keep the mark at 16 px or more, and the whole logo at 80 px wide or more.
- Use `mark-light.svg` and `wordmark-light.svg` on light backgrounds. For one
  colour (print, themed or tinted icons) use `mark-mono.svg` and recolour it;
  the gap keeps the two strokes apart.
- Don't redraw, stretch, outline, add effects to, or rearrange the mark and
  the wordmark.

## Files

| File | What it is |
| --- | --- |
| `svg/mark.svg`, `mark-light.svg`, `mark-mono.svg` | The W alone, for dark and light backgrounds and in one colour |
| `svg/wordmark.svg`, `wordmark-light.svg` | The W and the name |
| `svg/icon.svg` | 1024 px app icon, square and full bleed: the platform rounds the corners |
| `svg/icon-rounded.svg` | App icon with rounded corners (the web favicon, docs) |
| `svg/icon-layer-back.svg`, `icon-layer-front.svg` | The two strokes as separate 1024 px layers, for layered icons; the background is `#0e1014` |
| `svg/android-foreground.svg`, `android-monochrome.svg` | Android adaptive icon layers (108 dp, W inside the 66 dp safe circle) |
| `svg/tv-banner.svg` | 16:9 TV banner with the logo |
| `svg/splash.svg` | 1920 × 1080 splash and launch screen |
| `svg/logo-1920x1080.svg` | The logo on a transparent 1920 × 1080 canvas |
| `svg/samsung-icon-512x423.svg` | Samsung TV icon |
| `svg/webos-icon.svg` | LG webOS icon; `export.py` puts it on the tile colour, because LG's review rejects transparent icons |
| `svg/tvos-icon-layer-*.svg` | Apple TV icon in three layers (background, back stroke, front stroke) |
| `svg/tvos-top-shelf.svg`, `tvos-top-shelf-wide.svg` | Apple TV Top Shelf images |
| `svg/macos-icon.svg` | Mac app icon: the icon on Apple's 824 px rounded square, with its shadow and a transparent margin |

## Where each platform's files go

**Web client.** `export.py` copies `favicon.svg`, `favicon-32.png` and
`apple-touch-icon.png` into `web/public/`. The logo in the top bar and on the
sign-in page is `web/src/components/Logo.tsx`, an inline copy of
`wordmark.svg`.

**LG webOS** (`png/webos/`). In `appinfo.json`:

```json
"icon": "icon-80.png",
"largeIcon": "icon-130.png",
"iconColor": "#0e1014",
"splashBackground": "splash-1920x1080.png"
```

All three LG icons are square and opaque, on the same `#0e1014` as
`iconColor`: LG's review rejects icons that are transparent, have rounded
corners, or don't match the tile colour. `store-400.png` is the 400 × 400
icon for LG Seller Lounge, and `splash-1920x1080.png` is also the launcher
and splash background image it asks for.

**Samsung Tizen** (`png/tizen/`). `icon-512x423.png` is the app icon (24-bit,
no transparency), and `logo-1920x1080.png` over `background-1920x1080.png`
is the 1920 × 1080 icon pair for Seller Office.

**Android, phones and Google TV** (`png/android/`). Copy the `mipmap-*`
folders into `res/`. The adaptive icon:

```xml
<!-- res/mipmap-anydpi-v26/ic_launcher.xml -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome" />
</adaptive-icon>
```

with `ic_launcher_background` set to `#0E1014`. `ic_launcher.png` is the
icon for Android 7 and older, `banner.png` is the TV banner
(`android:banner="@mipmap/banner"`), and `play-store-512.png` is the Play
Store icon.

**iPhone and iPad** (`png/apple/`). In Icon Composer, add
`svg/icon-layer-back.svg` and `svg/icon-layer-front.svg` as two layers on a
`#0e1014` background. Without Icon Composer, `app-icon-1024.png` works as a
single-size app icon (the system makes the dark and tinted versions).

**Mac** (`png/apple/`). macOS shows app icons as they are drawn, so the Mac
sizes of the app icon set are `macos-icon-16.png` to `macos-icon-1024.png`
(16 to 512 pt at @1x and @2x), with the rounded corners and shadow already
in them.

**Apple TV** (`png/apple/`). The app icon is an image stack of three layers,
back to front `tvos-icon-*-back.png`, `-middle.png` and `-front.png`: 400 ×
240 and 800 × 480 for the home screen, 1280 × 768 for the App Store. Top
Shelf images are `top-shelf-*.png` and `top-shelf-wide-*.png` (@1x and @2x),
and the launch image is `launch-1920x1080.png`.

**Windows** (`png/windows/`). `watchip.ico` holds the rounded icon at 16
to 256 pixels for the app's `.exe`, title bar and taskbar; `export.py`
copies it, and the 256-pixel PNG as `Logo.png`, into
`apps/windows/src/Watchip/Assets/`. `python3 branding/export.py windows`
renders only these.

## Changing the logo

Edit the SVGs, then render the PNGs again:

```sh
cargo install resvg   # once
python3 branding/export.py
```

`export.py` needs only Python 3 and `resvg` (set `RESVG` if it isn't on
`PATH`). If `wordmark.svg` changes, update `web/src/components/Logo.tsx` to
match.
