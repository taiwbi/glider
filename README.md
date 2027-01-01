<h1 align="center">
  <img src="data/icons/ir.taiwbi.Glider.svg" alt="Glider" width="192" height="192"/>
  <br>
  Glider
</h1>

<p align="center"><strong>Chat over Telegram on a modern and elegant client</strong></p>

<p align="center">
  <a href="https://github.com/taiwbi/glider/actions/workflows/ci.yml">
    <img src="https://github.com/taiwbi/glider/actions/workflows/ci.yml/badge.svg" alt="CI status"/>
  </a>
  <a href="https://t.me/glider_client">
    <img src="https://img.shields.io/static/v1?label=Chat&message=@glider_client&color=blue&logo=telegram" alt="Telegram group">
  </a>
</p>

<br>

<p align="center">
  <img width=600 src="data/resources/screenshots/screenshot1.png" alt="Screenshot"/>
</p>

Glider is a fork of [Paper Plane](https://github.com/paper-plane-developers/paper-plane), an alternative Telegram client.
It uses libadwaita for its user interface and strives to meet the design principles of the GNOME desktop.

Features include, more are being added with each release:

- Multiple accounts, chat folders, archives and search.
- Text, photos, videos, albums, files, emoji, stickers and GIFs.
- Replies and quotes, forwarding, reactions and pinned messages.
- Forum topics, channel comments and channel direct messages.
- An in-app media viewer and shared music and voice-message playback.
- Download progress, cancellation, retry and optional automatic downloads.
- Profile editing, profile photo history, personal channels and profile music.
- Supported bot keyboards and bundled Persian font fallback.

## Installation Instructions

### Glider Releases

Download the package for your distribution from the [Glider releases](https://github.com/taiwbi/glider/releases) page:

```shell
sha256sum --ignore-missing -c SHA256SUMS
```

- **Flatpak (Universal Linux)**:
    ```shell
    flatpak install --user ./glider-0.4.0-x86_64.flatpak
    flatpak run ir.taiwbi.Glider
    ```
- **Ubuntu (`.deb`)**:
    ```shell
    sudo apt install ./glider-tg_0.4.0_amd64.deb
    ```
- **Fedora (`.rpm`)**:
    ```shell
    sudo dnf install ./glider-tg-0.4.0-1.*.x86_64.rpm
    ```
- **Arch Linux (`.pkg.tar.zst`)**:
    ```shell
    sudo pacman -U ./glider-tg-0.4.0-1-x86_64.pkg.tar.zst
    ```

### Development builds

Successful runs on [Glider CI](https://github.com/taiwbi/glider/actions/workflows/ci.yml) provide built package artifacts for all the four package formats. Download and install them the same way as the release packages above. Keep in mind the development builds use Telegram's test application ID and hash, not Glider's!

## Telegram API Credentials

Telegram requires custom clients to provide an API ID and hash. Packagers should obtain credentials at [my.telegram.org](https://my.telegram.org/) and set the `tg_api_id` and `tg_api_hash` Meson options. Local builds and pull-request CI use Telegram's public test credentials by default. Using unofficial clients or shared test credentials may lead to account restrictions.

## Build Instructions

Release source archives include the Cargo dependencies needed for offline builds. For a Git checkout, populate the ignored dependency directory before starting a sandboxed build:

```shell
build-aux/dist-vendor.sh "$PWD" "$PWD"
```

### Gnome Builder

Using Gnome Builder is the easiest way to get the app built without even using the terminal: just clone the repository and press the big "Run" button at the top and it will automatically build all the required dependencies together with the app.

### Meson

#### Prerequisites

The following packages are required to build Glider:

- meson
- cargo
- GLib/GIO >= 2.88
- GTK >= 4.22
- libadwaita >= 1.9
- libshumate >= 1.0.0
- Fontconfig >= 2.12.5
- Blueprint compiler
- [tdlib-rs v1.5.0](https://github.com/taiwbi/tdlib-rs/tree/v1.5.0) (TDLib 1.8.72)
- [Telegram API Credentials](https://my.telegram.org/) (optional, but recommended)

Additionally, Glider requires the following GStreamer plugins installed in your system to correctly show all media files:

- gstreamer-libav
- gstreamer-plugins-good

#### Instructions

The easiest way to build and run Glider natively is with the repository's helper script:

```shell
./build-aux/run-native.sh
```

It automatically prepares vendored Cargo crates, `blueprint-compiler`, prebuilt TDLib 1.8.72, `rlottie`, and the patched GTK4 under `build/native/`, then compiles and launches Glider.

Common options:

```shell
# Build and run the debug/development profile (ir.taiwbi.Glider.Devel)
./build-aux/run-native.sh --dev

# Build only without launching
./build-aux/run-native.sh --no-run

# Supply your own Telegram API credentials
TG_API_ID=ID TG_API_HASH=HASH ./build-aux/run-native.sh
```

Run `./build-aux/run-native.sh --help` for the full list of options. For staged builds (e.g. packaging), you can use `./build-aux/build-native.sh <source_dir> <work_dir> <stage_dir>`.

## Contribution

The best contribution you can make is reporting accurate and detailed issues, including steps to reproduce, expected vs. actual behavior, and any relevant logs or screenshots.

Please note that pull requests aren't accepted at this time, as I want to keep changes closely reviewed to help prevent security issues. Thank you for understanding!

## Acknowledgment

Thank you to the [Paper Plane](https://github.com/paper-plane-developers/paper-plane) developers for everything they have done and for starting and building this project.

The general code architecture was heavily inspired by [Fractal](https://gitlab.gnome.org/GNOME/fractal).

Also, some logic is inspired by [Telegram X](https://github.com/TGX-Android/Telegram-X), which helps to understand how to use some TDLib features correctly and to their fullest potential.
