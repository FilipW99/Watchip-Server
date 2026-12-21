# Security policy

## Reporting a vulnerability

Please don't open a public issue. Report it privately through GitHub:
**Security → Report a vulnerability** on
<https://github.com/FilipW99/Watchip-Server/security/advisories/new>.

Include what you found, how to reproduce it, and the version you tested.
You'll get a reply as soon as possible, and credit in the release notes if
you'd like.

## Supported versions

Watchip is in early development. Only the latest release gets security
fixes.

## Running Watchip safely

- Watchip is designed for home networks. If you make it reachable from the
  internet, put it behind a reverse proxy with HTTPS.
- Use a strong password for the admin account.
- Give the server read-only access to your media folders where possible
  (in Docker, mount them with `:ro`).
