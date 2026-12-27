# Third-party notices

Watchip is licensed under the GNU Affero General Public License v3.0 or
later; see [LICENSE](LICENSE). This file covers software by others that
comes with Watchip's Docker image and with the Windows app.

The release archives for Linux, macOS and Windows don't include ffmpeg.
You install it yourself, under its own licence.

Neither includes Google's Cast SDK (the Web Sender). When the web client
is opened in Chrome over HTTPS, the player loads it from Google
(`www.gstatic.com`) to cast to Chromecasts, under Google's terms; it isn't
distributed with Watchip.

## ffmpeg in the Docker image

The Docker image (`ghcr.io/filipw99/watchip-server`, and images built from
this repository's Dockerfiles) includes Jellyfin's build of
[FFmpeg](https://ffmpeg.org): the `jellyfin-ffmpeg8` package from
Jellyfin's Debian repository, installed in `/usr/lib/jellyfin-ffmpeg`.
Watchip runs it as a separate program and doesn't link to it.

- **Licence:** GNU General Public License v3.0 or later, because it is
  built with `--enable-gpl` and `--enable-version3`. The licence text is in
  `/usr/share/common-licenses/GPL-3` in the image and at
  <https://www.gnu.org/licenses/gpl-3.0.html>. FFmpeg's copyright notices
  are in `/usr/share/doc/jellyfin-ffmpeg8/copyright`.
- **Version:** each image names the exact package version, and links to
  its source, in `/usr/share/doc/watchip/ffmpeg-source.txt`.
  [GitHub releases](https://github.com/FilipW99/Watchip-Server/releases)
  after 0.1.0 name it in their notes too.
- **Source:** <https://github.com/jellyfin/jellyfin-ffmpeg>, at the tag
  for the package version: package version `8.1.3-2-trixie` is tag
  `v8.1.3-2`. The tag holds FFmpeg's source with Jellyfin's changes, and
  the scripts that build the package (`debian/rules` and
  `docker-build.sh`). GitHub releases after 0.1.0 also have a copy of that
  source attached, as `jellyfin-ffmpeg-<version>-source.tar.gz`.

To see the version and source of an image:

```bash
docker run --rm --entrypoint cat ghcr.io/filipw99/watchip-server \
  /usr/share/doc/watchip/ffmpeg-source.txt
```

The 0.1.0 image doesn't have that file yet; this shows its package
version instead:

```bash
docker run --rm --entrypoint dpkg-query ghcr.io/filipw99/watchip-server:0.1.0 \
  --show jellyfin-ffmpeg8
```

### Libraries that come with ffmpeg

Jellyfin compiles a number of libraries into the package, in
`/usr/lib/jellyfin-ffmpeg/lib`: among them libass, dav1d, SVT-AV1, zimg,
libplacebo and the Vulkan loader, plus drivers for hardware video
decoding (Mesa and Intel's on x86_64, Rockchip's on arm64). Each is under
its own licence, mostly MIT, BSD, ISC, Apache-2.0 or LGPL.
`docker-build.sh` at the same tag names the version of each and where its
source comes from.

The other libraries ffmpeg uses, such as x264, x265, LAME and Opus, are
ordinary Debian packages. Their copyright notices and licences are in
`/usr/share/doc/<package>/copyright` in the image, and their source is
available from Debian (<https://sources.debian.org>, or
`apt-get source <package>`).

### Fraunhofer FDK AAC

The package includes `libfdk-aac`, built from
[fdk-aac-stripped](https://gitlab.freedesktop.org/wtaymans/fdk-aac-stripped),
a reduced version of the Fraunhofer FDK AAC library. Its licence requires
its full text to come with every binary copy. The text is in
[`docker/licenses/FDK-AAC.txt`](docker/licenses/FDK-AAC.txt), and in the
image in `/usr/share/doc/watchip/FDK-AAC.txt`. Its source is free of charge
at the link above; `docker-build.sh` names the version used.

## Where to find these files in the image

`/usr/share/doc/watchip` holds Watchip's own `LICENSE`, this file,
`ffmpeg-source.txt` and `FDK-AAC.txt`.

## The Windows app

The Windows app (`watchip-app-windows-*.zip`, built from
[`apps/windows`](apps/windows)) is self-contained: its folder holds the
parts of .NET and the Windows App SDK it runs on, so nothing else needs
installing. It plays video with Windows' own Media Foundation, which is
part of Windows and not shipped with the app. It includes no ffmpeg and
no GPL or LGPL code.

The app's folder has Watchip's `LICENSE.txt`, this file, and a
`licenses` folder with the full licence texts named below. Watchip's
licence carries an additional permission (AGPL section 7) for conveying
it combined with the Windows App SDK; see the README's
[Licence](README.md#licence) section.

- **.NET** (the runtime and libraries, by the .NET Foundation and
  Microsoft): MIT License. `licenses/dotnet-license.txt`, and
  `licenses/dotnet-third-party-notices.txt` for the code by others that
  .NET includes. Source: <https://github.com/dotnet/dotnet>.
- **Windows App SDK**, including WinUI 3 (by Microsoft):
  `Microsoft.WindowsAppSDK.*` 2.7 NuGet packages, under the *Microsoft
  Software License Terms* for the Windows App SDK, which allow its runtime
  files to be distributed with an app. It is not open source software
  under those terms (the parts Microsoft publishes on GitHub are under the
  MIT License there). `licenses/WindowsAppSDK-license.txt`, and
  `licenses/WindowsAppSDK-notice.txt` for the open source code it
  includes.
- **C#/WinRT** and the **Windows SDK projection** for .NET
  (`WinRT.Runtime.dll`, `Microsoft.Windows.SDK.NET.dll`, by Microsoft):
  MIT License. Source: <https://github.com/microsoft/CsWinRT>.
- **WebView2 loader** (`WebView2Loader.dll`, by Microsoft, which comes with
  WinUI 3; the app doesn't show web pages): BSD 3-Clause License, below.

### WebView2 loader

```text
Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```
