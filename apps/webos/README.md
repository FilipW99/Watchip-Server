# Watchip for LG TVs (webOS)

The LG app for webOS 5 (2020 TVs) and newer. It contains only a server
picker: it finds Watchip servers on the TV's network, or takes an address,
then loads that server's own web client full screen. The client therefore
always matches the server's version, and new Watchip features reach the TV
without a new app. Signing in works with a code entered on a phone. See
[`docs/connecting.md`](../../docs/connecting.md) for how apps find and check
servers.

The picker's source is in [`web/src/tv/`](../../web/src/tv), next to the web
client whose navigation and styles it shares. This folder holds the LG
manifest, `appinfo.json`; the icons come from
[`branding/png/webos/`](../../branding).

## Building

```bash
cd web
npm ci
npm run tv
```

This builds the picker into `web/dist-tv`, puts the LG app's files in
`apps/webos/build/app`, and packages them as
`apps/webos/build/watchip-app-lg-<version>.ipk` with LG's `ares-package`
(fetched by `npx`). The version is the web client's. Releases attach the
`.ipk` too.

## Installing on your own TV

Apps outside LG's store are installed in Developer Mode:

1. Create a free account at <https://webostv.developer.lge.com>.
2. On the TV, install **Developer Mode** from the LG Content Store, open it,
   sign in, and turn on **Dev Mode Status** (the TV restarts). Open it again
   and turn on **Key Server**. It shows the TV's IP address.
3. On a computer on the same network, add the TV once:

   ```bash
   npx --package @webos-tools/cli ares-setup-device
   ```

   Choose *add*, name it `tv`, enter the TV's IP address, port `9922`, user
   `prisoner`, authentication `password`, and leave the password empty. Then
   fetch the TV's key, entering the passphrase the Developer Mode app shows:

   ```bash
   npx --package @webos-tools/cli ares-novacom --device tv --getkey
   ```

4. Install and start the app:

   ```bash
   npx --package @webos-tools/cli ares-install --device tv watchip-app-lg-<version>.ipk
   npx --package @webos-tools/cli ares-launch --device tv io.github.filipw99.watchip
   ```

Developer Mode switches itself off after a while (the Developer Mode app
shows the time left; **Extend** resets it), and apps installed this way
are removed when it does. On a TV with the
[Homebrew Channel](https://www.webosbrew.org), the `.ipk` can be installed
from there instead.

`npx --package @webos-tools/cli ares-inspect --device tv --app io.github.filipw99.watchip --open`
opens Chrome's developer tools for the app.

## Publishing on LG's store

Apps reach the LG Content Store through
[LG Seller Lounge](https://seller.lgappstv.com), where every new version
goes through LG's review (a pretest, a function test and a content test)
before it is sold. What the review checks, and what has to stay true:

- **Supported platforms**: select webOS 5.0 and later only. LG tests on
  every platform the upload lists, and the picker needs webOS 5's engine.
- **Icons**: square, not rounded, and opaque, on the same colour as
  `iconColor`. `branding/export.py` renders them that way. The 400 × 400
  store icon is `branding/png/webos/store-400.png`, and
  `splash-1920x1080.png` doubles as the launcher background image.
- **Version**: each upload needs a higher `version` than the last one LG
  saw; the app id can never change.
- **Remote**: everything works with the arrow keys, OK and Back, and with
  the Magic Remote's pointer. Back on the first page leaves the app through
  `PalmSystem.platformBack()`, which shows LG's own exit question where the
  TV has one.
- **`requiredACG`**: webOS 27 refuses apps without it. It must list every
  Luna access group the app calls (today only `network.query`).
- **A server to test with**: the app is only a server picker, so the test
  information must give LG's testers (in Korea) an internet address of a
  Watchip server with free-to-share films and a test account. Never put
  that address or account in this repository.

Each submission also needs LG's self-checklist and UX scenario document,
filled in for that version; their templates are in Seller Lounge.

## How it behaves

- On start it reconnects to the server used last time; if that fails it
  looks for the same server (by its id) on the network, in case its address
  changed, and otherwise offers the list.
- Servers are found by asking every address of the TV's /24 network for
  `GET /api/server` on port 8460: web apps can't use DNS-SD. Others are
  added by typing their address.
- Back on the home screen of the web client leaves the app (on webOS 6
  and later the TV asks first). *Settings → Change server* and *Change
  server* on the sign-in page go back to the picker.
- The app reads the TV's address from the connection manager (Luna
  `com.palm.connectionmanager/getStatus`), so `appinfo.json` asks for the
  `network.query` access group.
