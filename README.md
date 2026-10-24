<h1 align="center">
  <img src="data/icons/app.drey.PaperPlane.svg" alt="Glider" width="192" height="192"/>
  <br>
  Glider
</h1>

<p align="center"><strong>Chat over Telegram on a modern and elegant client</strong></p>

<p align="center">
  <a href="https://hosted.weblate.org/engage/paper-plane/">
    <img src="https://hosted.weblate.org/widgets/paper-plane/-/main/svg-badge.svg" alt="Translation status" />
  </a>
  <a href="https://github.com/taiwbi/glider/actions/workflows/ci.yml">
    <img src="https://github.com/taiwbi/glider/actions/workflows/ci.yml/badge.svg" alt="CI status"/>
  </a>
  <a href="https://repology.org/project/paper-plane/versions">
    <img src="https://repology.org/badge/tiny-repos/paper-plane.svg" alt="Packaging status">
  </a>
  <a href="https://t.me/glider_client">
    <img src="https://img.shields.io/static/v1?label=Chat&message=@glider_client&color=blue&logo=telegram" alt="Telegram group">
  </a>
</p>

<br>

<p align="center">
  <img width=600 src="data/resources/screenshots/screenshot1.png" alt="Screenshot"/>
</p>

Glider is an alternative Telegram client and a continuation of Paper Plane.
It uses libadwaita for its user interface and strives to meet the design principles of the GNOME desktop.

**Glider 0.2.0 is the first beta of this revival**, following Paper Plane's last beta in November 2023.
It is intended for testing and feedback and is not yet feature-complete.
Read the [0.2.0 beta release notes](docs/releases/0.2.0.md) for highlights and limitations.

Features include:

- Multiple accounts, chat folders, archives and search.
- Text, photos, videos, albums, files, emoji, stickers and GIFs.
- Replies and quotes, forwarding, reactions and pinned messages.
- Forum topics, channel comments and channel direct messages.
- An in-app media viewer and shared music and voice-message playback.
- Download progress, cancellation, retry and optional automatic downloads.
- Profile editing, profile photo history, personal channels and profile music.
- Supported bot keyboards and bundled Persian font fallback.

## Installation Instructions

### Glider 0.2.0 Beta

Use the assets attached to the [Glider releases](https://github.com/taiwbi/glider/releases).
Once the beta is published, download `glider-x86_64.flatpak` and `SHA256SUMS` into the same directory, then run:

```shell
sha256sum --ignore-missing -c SHA256SUMS
flatpak install --user ./glider-x86_64.flatpak
flatpak run app.drey.PaperPlane
```

The application ID remains `app.drey.PaperPlane` to preserve existing installations and account data.
Standalone bundles must be updated manually by installing the newer bundle.
See [Telegram API Credentials](#telegram-api-credentials) before signing in.

### Historical Paper Plane packages

Paper Plane previously distributed beta packages through Flathub Beta and third-party repositories.
Those channels are separate from this Glider release; use the Glider release assets for 0.2.0.

### Development builds

Successful runs on [Glider CI](https://github.com/taiwbi/glider/actions/workflows/ci.yml) provide a `glider-x86_64` artifact.
Unzip it and install `glider-x86_64.flatpak` with `flatpak install --user`.
Main-branch builds use `app.drey.PaperPlane.Devel` and have separate account data; tagged builds use the release application ID.

## Telegram API Credentials

Telegram requires custom clients to provide an API ID and hash. Packagers should obtain credentials at [my.telegram.org](https://my.telegram.org/) and set the `tg_api_id` and `tg_api_hash` Meson options. Local builds and pull-request CI use Telegram's public test credentials by default. Using unofficial clients or shared test credentials may lead to account restrictions. For personal builds, use your own credentials as shown below.

For GitHub push and tagged-release builds, configure the repository's Actions secrets named `TELEGRAM_API_ID` and `TELEGRAM_API_HASH` under **Settings → Secrets and variables → Actions**. Both are required for push builds. CI injects them into the selected Flatpak manifest only during the build and disables build caching for those runs. Pull-request builds never receive these secrets. Do not commit personal credentials to either manifest.

The credentials are compiled into the desktop app, so a distributed package cannot keep them confidential. GitHub Secrets keep them out of the tracked source and mask their values in CI logs; they do not make credentials embedded in a package inaccessible.

## Build Instructions

Release source archives include the Cargo dependencies needed for offline builds.
For a Git checkout, populate the ignored dependency directory before starting a sandboxed build:

```shell
build-aux/dist-vendor.sh "$PWD" "$PWD"
```

The Flatpak manifests use GNOME 50 and build the patched GTK dependency. See the [release checklist](docs/releasing.md) for packaging and verification steps.

### Gnome Builder

Using Gnome Builder is the easiest way to get the app built without even using the terminal: just clone the repository and press the big "Run" button at the top and it will automatically build all the required dependencies together with the app.

### Meson

#### Prerequisites

The following packages are required to build Glider:

- meson
- cargo
- GLib/GIO >= 2.86
- GTK >= 4.20 (the Flatpak manifests build GTK 4.22.4 with `build-aux/gtk-reversed-list.patch`)
- libadwaita >= 1.9
- libshumate >= 1.0.0
- Fontconfig >= 2.12.5
- Blueprint compiler (the Flatpak manifests use 0.20.4)
- [TDLib 1.8.61](https://github.com/tdlib/td/commit/6d509061574d684117f74133056aa43df89022fc)
- [Telegram API Credentials](https://my.telegram.org/) (optional, but recommended)

Additionally, Glider requires the following GStreamer plugins installed in your system to correctly show all media files:

- gstreamer-libav
- gstreamer-plugins-good

#### Instructions

```shell
meson setup _build -Dtg_api_id=ID -Dtg_api_hash=HASH
ninja -C _build
sudo ninja -C _build install
```

## Contribution

Any type of participation is encouraged. If you want to translate, you can refer to [our weblate project](https://hosted.weblate.org/engage/paper-plane). But also design and art contributions are welcome. For this [our design repository](https://github.com/paper-plane-developers/paper-plane-designs) is the first place to go.

If you want to contribute code, please keep your commits in the style of [conventional commits](https://www.conventionalcommits.org/en/v1.0.0). The only difference we make is that we capitalize the actual description after the colon ":" at the beginning of the sentence.


## Acknowledgment

The general code architecture was heavily inspired by [Fractal](https://gitlab.gnome.org/GNOME/fractal).

Also, some logic is inspired by [Telegram X](https://github.com/TGX-Android/Telegram-X), which helps to understand how to use some TDLib features correctly and to their fullest potential.
