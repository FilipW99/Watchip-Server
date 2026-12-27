# How apps find and connect to a Watchip server

Anyone can run a Watchip server: at home over plain http, or in public over
https behind a reverse proxy. Every Watchip app (TV, phone, tablet) picks a
server the same way, described here, so nothing is tied to one server.

## 1. Checking an address: `GET /api/server`

Public (no token), CORS open to any origin.

```json
{
  "product": "watchip",
  "id": "0f8c2e4a-9b1d-4c3e-8a57-2d6f1e9b3c40",
  "name": "Watchip",
  "version": "1.0.2",
  "api_version": 1,
  "setup_required": false
}
```

- `product`: always `"watchip"`. This is how an app knows it reached Watchip.
- `id`: random UUID made the first time the server starts, kept in its
  database. Stays the same across restarts, updates and address changes
  (and moves with the database to another computer). Use it as the key for
  saved servers.
- `name`: chosen by the admin (`[server] name`), default "Watchip". For display.
- `version`: the server's version (semver).
- `api_version`: whole number, 1 for now. Raised only when a change would
  break existing apps; new fields and endpoints don't raise it.
- `setup_required`: the server has no accounts yet.

Servers 0.3.0 and older answer with only `name`, `version` and
`setup_required`.

## 2. Turning what the user typed into an address

1. Trim spaces and trailing slashes. Keep a path if there is one
   (`https://example.com/watchip` behind a reverse proxy); API calls go to
   `<base>/api/...`.
2. With a scheme (`http://`, `https://`): try only that.
3. Without a scheme, try in this order:
   - with a port: `https://host:port`, then `http://host:port`
   - without a port: `https://host`, then `http://host:8460`, then `http://host`

   Watchip itself speaks plain http on 8460; https almost always means a
   reverse proxy on 443. Trying them at once is fine, but an earlier one
   that answers wins over a later one.
4. Each try: `GET <base>/api/server`, 5 s timeout, follow redirects. When
   redirected, the base becomes the final URL minus `/api/server`.
5. Accept on HTTP 200 with a JSON object whose `product` is `"watchip"`. Then:
   - `api_version` higher than the app knows: "This server runs a newer
     Watchip (x.y.z). Update the app."
   - `setup_required`: "Finish setting up this server in a browser at
     <base>" (or run setup, if the app has it).
6. Otherwise say why, checking in this order over all candidates:
   - JSON with `version` and `setup_required` but no `product`: old Watchip.
     "This server runs Watchip 0.3.0. Update it to use the app."
   - Something answered, but not Watchip: "<host> answered, but it isn't a
     Watchip server. Watchip uses port 8460 unless it was changed."
   - TLS certificate not trusted (native apps can tell): "<host> has a
     certificate this device doesn't trust."
   - Nothing answered: "Couldn't reach <host>. Check the address and that
     Watchip is running."
7. IPv6 literals are typed in brackets: `[fd00::12]:8460`.

## 3. Saved servers and signing in

- Key saved servers by `id`; keep name, version, the addresses that worked
  (last good one first) and the token.
- A known `id` at a new address (found on the network, or typed) updates
  that server instead of adding a second one. On launch, try the last good
  address, then the others.
- Password sign-in: `POST /api/auth/login`
  `{"username", "password", "device_name"}` -> `{"token", "user"}`. Send the
  token as `Authorization: Bearer <token>`. A 401 means it was revoked: sign
  in again.
- `device_name` (shown to the user in Settings later): "LG TV",
  "Samsung TV", "Android phone", "Android tablet", "Google TV", "iPhone",
  "iPad", "Apple TV", "Windows PC".
- Warn (don't block) when the address is `http://` and the host isn't
  local: local means private IPv4 (10/8, 172.16/12, 192.168/16), CGNAT
  100.64/10 (Tailscale), link-local, IPv6 fc00::/7 and fe80::/10,
  `.local` names and names without a dot.

## 4. Finding servers on the home network

Use both ways where the platform allows, merge by `id`, and confirm each
with `GET /api/server` before listing it.

a) DNS-SD (Bonjour): service type `_watchip._tcp`, domain `local.`.
   Instance name "<server name> (<first 8 characters of id>)". TXT keys:
   `id`, `name`, `version`, `api` (= api_version). Port = Watchip's http
   port; connect to `http://<address>:<port>`.
   - iOS/tvOS: `NWBrowser(for: .bonjour(type: "_watchip._tcp", domain: "local."))`;
     Info.plist `NSBonjourServices = ["_watchip._tcp"]` and
     `NSLocalNetworkUsageDescription`.
   - Android: `NsdManager.discoverServices("_watchip._tcp", PROTOCOL_DNS_SD, ...)`.
   - Windows: `DeviceInformation.CreateWatcher` with the DNS-SD protocol id
     `{4526e8c1-8aac-4153-9b16-55e86ada0e54}` and
     `System.Devices.Dnssd.ServiceName:="_watchip._tcp"`, kind
     `AssociationEndpointService`.
   - Not heard from servers in Docker with default (bridge) networking:
     multicast doesn't leave the container. That is the README's standard
     install, hence (b).
   - The server stops announcing with `advertise = false` under `[server]`.

b) Port sweep: `GET http://<a.b.c.N>:8460/api/server` for N = 1..254 on the
   device's own IPv4 /24, 1.5 s timeout, at most 32 at a time. Finds Docker
   installs on the default port. Run it only while the server picker is
   open. The TV apps (web apps) can only do this one.

## 5. Signing in with a code (TV remotes)

Typing a password with a remote is slow, so a TV can show a code instead
and someone signed in on a phone or computer enters it.

1. `POST /api/auth/code` (no token) `{"device_name": "LG TV"}` ->
   `{"code": "K7M4QX", "secret": "<64 hex>", "expires_in": 600, "interval": 2}`.
   409 while the server has no accounts; 503 when too many codes wait.
   Servers before this feature answer 404.
2. Show: "On your phone or computer, go to `<base>/link` and enter
   K7M 4QX", and a QR code of `<base>/link?code=K7M4QX`. Codes are six
   characters from `ABCDEFGHJKLMNPQRSTUVWXYZ23456789` (no 0, O, 1 or I).
3. Every `interval` seconds: `POST /api/auth/code/poll` (no token)
   `{"secret"}` -> one of
   - `{"status": "pending"}`
   - `{"status": "approved", "token", "user"}`: signed in, like a password
     sign-in. Given once.
   - `{"status": "expired"}`: expired, used, or unknown (codes live in
     memory, so a server restart expires them). Ask for a new code.
4. The web client's `/link` page enters the code: `POST
   /api/auth/code/approve` (token) `{"code"}` -> `{"device_name"}`. Case,
   spaces and dashes don't matter. 400 when no such code is waiting, 409
   when another user already entered it. A signed-in app may offer the same
   (a phone signing in the TV). The device is signed in as whoever entered
   the code, so it is never entered automatically from a link: the page
   fills it in from `?code=` and waits for a button press.

## 6. The LG and Samsung apps

The TV apps ([`apps/webos`](../apps/webos), [`apps/tizen`](../apps/tizen))
only contain the server picker (`web/src/tv`). Once a server is chosen,
they load its own web client full screen in a frame, at
`<base>/?app=webos` or `?app=tizen`, so the client always matches the
server's version. Native apps use the API directly, which is why
`api_version` exists.

The client and the app talk with `postMessage`, `{"watchip": <message>}`:

- `ready`: the client has started (the app then gives it the keyboard
  focus; without it within 30 s, the app offers to try again).
- `exit`: Back was pressed on the client's home screen; the app closes.
- `change-server`: *Change server* was chosen; the app shows its list.

On a TV the client's sign-in page starts with a sign-in code (section 5).

