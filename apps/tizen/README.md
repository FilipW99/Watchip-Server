# Watchip for Samsung TVs (Tizen)

The Samsung app for Tizen 5.5 (2020 TVs) and newer. Like the
[LG app](../webos/README.md) it contains only a server picker, then loads
the chosen server's own web client full screen. The picker's source is in
[`web/src/tv/`](../../web/src/tv); this folder holds the Tizen manifest,
`config.xml`, and the icon comes from
[`branding/png/tizen/`](../../branding).

## Building

```bash
cd web
npm ci
npm run tv -- --no-ipk
```

puts the app's files in `apps/tizen/build/app`. Samsung TVs only install
apps signed with a certificate made for them, so the package (`.wgt`) is
made on your own computer with Samsung's tools:

1. Install [Tizen Studio](https://developer.samsung.com/smarttv/develop/getting-started/setting-up-sdk/installing-tv-sdk.html)
   with the TV extensions, and in its Certificate Manager create a
   **Samsung** certificate profile. It asks for the TV's DUID, which the
   TV's Device Manager connection (below) fills in.
2. With Tizen Studio's `tools/ide/bin` on `PATH`:

   ```bash
   cd web
   TIZEN_PROFILE=<your profile name> npm run tv -- --no-ipk --wgt
   ```

   writes `apps/tizen/build/watchip-tizen-<version>.wgt`.

## Installing on your own TV

1. On the TV, open **Apps**, press `1`, `2`, `3`, `4`, `5` on the remote,
   turn on **Developer mode** and enter your computer's IP address. Restart
   the TV.
2. Connect to it from Tizen Studio's Device Manager (or
   `sdb connect <TV's IP address>`).
3. Install and start it:

   ```bash
   tizen install -n watchip-tizen-<version>.wgt -t <TV's name from sdb devices> -- apps/tizen/build
   tizen run -p WatchipTV1.Watchip -t <TV's name>
   ```

## How it behaves

The same as the LG app. The remote's play, pause, stop, rewind, fast
forward and subtitle keys are registered with `tvinputdevice`. The TV's
address comes from `webapis.network` or `tizen.systeminfo`.
