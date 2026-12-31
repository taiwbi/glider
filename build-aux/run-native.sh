#!/usr/bin/env bash
set -euo pipefail

SOURCE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NATIVE_DIR="$SOURCE_DIR/build/native"
WORK_DIR="$NATIVE_DIR/work"
PREFIX="$NATIVE_DIR/prefix"
LIBDIR="$PREFIX/lib/glider"
PKGCONFIG_DIR="$WORK_DIR/pkgconfig"

PROFILE="${GLIDER_PROFILE:-default}" # "default" (release) or "development" (debug)
TG_API_ID="${TG_API_ID:-17349}"
TG_API_HASH="${TG_API_HASH:-344583e45741c457fe1862106095a5eb}"

DO_BUILD=1
DO_RUN=1
REBUILD_DEPS=0
CLEAN_ALL=0
REFRESH_VENDOR=0
APP_ARGS=()

usage() {
  cat <<'EOF'
Usage: build-aux/run-native.sh [options] [-- <glider-tg args>]

Compiles and runs Glider natively (no Flatpak) into build/native/prefix.

Options:
  --dev              Build debug profile (faster compile, ir.taiwbi.Glider.Devel)
  --release          Build release profile (default, ir.taiwbi.Glider)
  --no-run           Compile and install locally, do not launch the app
  --run-only         Skip building and launch the already-built binary
  --rebuild-deps     Force rebuilding TDLib, rlottie, patched GTK4, and blueprint-compiler
  --refresh-vendor   Re-populate vendor/cargo-crates via build-aux/dist-vendor.sh
  --clean            Remove build/native completely before building
  -h, --help         Show this help

Environment variables:
  TG_API_ID          Telegram API ID (default: 17349 test credential)
  TG_API_HASH        Telegram API Hash (default: test credential)
  GLIDER_PROFILE     "default" or "development"
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dev)
      PROFILE="development"
      shift
      ;;
    --release)
      PROFILE="default"
      shift
      ;;
    --no-run)
      DO_RUN=0
      shift
      ;;
    --run-only)
      DO_BUILD=0
      shift
      ;;
    --rebuild-deps)
      REBUILD_DEPS=1
      shift
      ;;
    --refresh-vendor)
      REFRESH_VENDOR=1
      shift
      ;;
    --clean)
      CLEAN_ALL=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      APP_ARGS+=("$@")
      break
      ;;
    *)
      APP_ARGS+=("$1")
      shift
      ;;
  esac
done

if [[ "$CLEAN_ALL" -eq 1 ]]; then
  echo "==> Cleaning $NATIVE_DIR"
  rm -rf "$NATIVE_DIR"
fi

if [[ "$PROFILE" == "development" ]]; then
  MESON_BUILDTYPE="debug"
  APP_ID="ir.taiwbi.Glider.Devel"
else
  MESON_BUILDTYPE="release"
  APP_ID="ir.taiwbi.Glider"
fi

BUILD_DIR="$WORK_DIR/glider-build-$PROFILE"
BIN_PATH="$PREFIX/bin/glider-tg"

run_binary() {
  if [[ ! -x "$BIN_PATH" ]]; then
    echo "Error: Binary not found at $BIN_PATH. Run without --run-only first." >&2
    exit 1
  fi

  export LD_LIBRARY_PATH="$LIBDIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  export GSETTINGS_SCHEMA_DIR="$PREFIX/share/glib-2.0/schemas${GSETTINGS_SCHEMA_DIR:+:$GSETTINGS_SCHEMA_DIR}"
  export XDG_DATA_DIRS="$PREFIX/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"

  echo "==> Running $BIN_PATH"
  exec "$BIN_PATH" "${APP_ARGS[@]}"
}

if [[ "$DO_BUILD" -eq 0 ]]; then
  run_binary
fi

require_cmd() {
  local missing=()
  for cmd in "$@"; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
      missing+=("$cmd")
    fi
  done
  if [[ "${#missing[@]}" -gt 0 ]]; then
    echo "Error: Missing required commands: ${missing[*]}" >&2
    exit 1
  fi
}

require_cmd meson ninja cargo rustc clang pkg-config git curl unzip sha256sum patch \
  glib-compile-resources glib-compile-schemas msgfmt python3

mkdir -p "$WORK_DIR" "$PREFIX" "$LIBDIR" "$PKGCONFIG_DIR"

if [[ "$REBUILD_DEPS" -eq 1 ]]; then
  rm -rf \
    "$WORK_DIR/bp-src" "$WORK_DIR/bp-build" "$PREFIX/bin/blueprint-compiler" \
    "$WORK_DIR/tdlib-zip" "$WORK_DIR/tdlib.zip" "$LIBDIR"/libtdjson.so* "$PKGCONFIG_DIR/tdjson.pc" \
    "$WORK_DIR/rlottie" "$WORK_DIR/rlottie-build" "$WORK_DIR/rlottie-install" "$LIBDIR"/librlottie.so* "$PKGCONFIG_DIR/rlottie.pc" \
    "$WORK_DIR/gtk" "$WORK_DIR/gtk-build" "$LIBDIR"/libgtk-4.so*
fi

# 1. Ensure Cargo vendored crates exist if requested or missing
if [[ "$REFRESH_VENDOR" -eq 1 || ! -d "$SOURCE_DIR/vendor/cargo-crates" ]]; then
  echo "==> Populating vendored Cargo crates"
  "$SOURCE_DIR/build-aux/dist-vendor.sh" "$SOURCE_DIR" "$SOURCE_DIR"
fi

# 2. Ensure blueprint-compiler is available
if ! command -v blueprint-compiler >/dev/null 2>&1 && [[ ! -x "$PREFIX/bin/blueprint-compiler" ]]; then
  echo "==> [1/5] Building blueprint-compiler v0.22.2 locally"
  if ! python3 -c 'import gi' >/dev/null 2>&1; then
    echo "Error: python3-gobject (gi) is required to run blueprint-compiler." >&2
    exit 1
  fi
  BP_URL="https://gitlab.gnome.org/GNOME/blueprint-compiler/-/archive/v0.22.2/blueprint-compiler-v0.22.2.tar.gz"
  BP_SHA256="ba4dddeb22a1929ed5987e74cb69c592e22bc74f0c04cfdb9028b907cf688af6"
  curl -fsSL "$BP_URL" -o "$WORK_DIR/blueprint-compiler.tar.gz"
  echo "$BP_SHA256  $WORK_DIR/blueprint-compiler.tar.gz" | sha256sum -c -
  rm -rf "$WORK_DIR/bp-src" "$WORK_DIR/bp-build"
  mkdir -p "$WORK_DIR/bp-src"
  tar -xzf "$WORK_DIR/blueprint-compiler.tar.gz" -C "$WORK_DIR/bp-src" --strip-components=1
  meson setup "$WORK_DIR/bp-build" "$WORK_DIR/bp-src" --prefix="$PREFIX"
  meson install -C "$WORK_DIR/bp-build"
else
  echo "==> [1/5] blueprint-compiler ready"
fi
export PATH="$PREFIX/bin:$PATH"

# 3. Prebuilt TDLib 1.8.72
if [[ ! -f "$PKGCONFIG_DIR/tdjson.pc" ]] || ! compgen -G "$LIBDIR/libtdjson.so.*" >/dev/null; then
  echo "==> [2/5] Fetching prebuilt TDLib 1.8.72"
  ARCH="$(uname -m)"
  case "$ARCH" in
    x86_64)
      TDLIB_URL="https://github.com/taiwbi/tdlib-rs/releases/download/v1.5.0/tdlib-1.8.72-linux-x86_64.zip"
      TDLIB_SHA256="a6bdbe7974244389caaba9f9076e9726030ea534c9a445cc941b10630ebf7740"
      ;;
    aarch64)
      TDLIB_URL="https://github.com/taiwbi/tdlib-rs/releases/download/v1.5.0/tdlib-1.8.72-linux-aarch64.zip"
      TDLIB_SHA256="38eaf0829d9605c7b0a6da931a3a83bf5741d1fbf7e2b993c53c550882e4008a"
      ;;
    *)
      echo "Error: Unsupported architecture for prebuilt TDLib: $ARCH" >&2
      exit 1
      ;;
  esac

  curl -fsSL "$TDLIB_URL" -o "$WORK_DIR/tdlib.zip"
  echo "$TDLIB_SHA256  $WORK_DIR/tdlib.zip" | sha256sum -c -
  rm -rf "$WORK_DIR/tdlib-zip"
  unzip -q "$WORK_DIR/tdlib.zip" -d "$WORK_DIR/tdlib-zip"
  cp -a "$WORK_DIR"/tdlib-zip/tdlib/lib/libtdjson.so* "$LIBDIR/"
  ln -sf "$(basename "$(ls "$LIBDIR"/libtdjson.so.* | head -n 1)")" "$LIBDIR/libtdjson.so"
  cat > "$PKGCONFIG_DIR/tdjson.pc" <<EOF
prefix=$PREFIX
libdir=$LIBDIR
includedir=$WORK_DIR/tdlib-zip/tdlib/include

Name: tdjson
Description: Telegram Database Library (JSON interface)
Version: 1.8.72
Libs: -L\${libdir} -ltdjson
Cflags: -I\${includedir}
EOF
else
  echo "==> [2/5] Prebuilt TDLib 1.8.72 already cached"
fi

# 4. rlottie
if [[ ! -f "$PKGCONFIG_DIR/rlottie.pc" || ! -e "$LIBDIR/librlottie.so" ]]; then
  echo "==> [3/5] Building rlottie"
  rm -rf "$WORK_DIR/rlottie" "$WORK_DIR/rlottie-build" "$WORK_DIR/rlottie-install"
  git clone --depth 1 --branch main https://github.com/taiwbi/rlottie "$WORK_DIR/rlottie"
  meson setup "$WORK_DIR/rlottie-build" "$WORK_DIR/rlottie" \
    --prefix="$WORK_DIR/rlottie-install" \
    --libdir=lib \
    --buildtype=release \
    -Dexample=false \
    -Dwerror=false
  meson compile -C "$WORK_DIR/rlottie-build"
  meson install -C "$WORK_DIR/rlottie-build"
  cp -a "$WORK_DIR"/rlottie-install/lib/librlottie.so* "$LIBDIR/"
  cat > "$PKGCONFIG_DIR/rlottie.pc" <<EOF
prefix=$WORK_DIR/rlottie-install
libdir=$LIBDIR
includedir=$WORK_DIR/rlottie-install/include

Name: rlottie
Description: A platform independent standalone library that plays Lottie Animation
Version: 0.2
Libs: -L\${libdir} -lrlottie
Cflags: -I\${includedir}
EOF
else
  echo "==> [3/5] rlottie already cached"
fi

# 5. Patched GTK4 (with gtk-reversed-list.patch and gtk-text-view-keyboard-lifetime.patch)
if ! compgen -G "$LIBDIR/libgtk-4.so.1*" >/dev/null; then
  echo "==> [4/5] Building patched GTK4 (with gtk-reversed-list.patch and gtk-text-view-keyboard-lifetime.patch)"
  GTK_VER="$(pkg-config --modversion gtk4)"
  echo "System GTK4 version: $GTK_VER"
  rm -rf "$WORK_DIR/gtk" "$WORK_DIR/gtk-build"
  if ! git clone --depth 1 --branch "$GTK_VER" https://gitlab.gnome.org/GNOME/gtk.git "$WORK_DIR/gtk"; then
    echo "Tag $GTK_VER not found, falling back to 4.24.2"
    git clone --depth 1 --branch 4.24.2 https://gitlab.gnome.org/GNOME/gtk.git "$WORK_DIR/gtk"
  fi
  patch -d "$WORK_DIR/gtk" -p1 < "$SOURCE_DIR/build-aux/gtk-reversed-list.patch"
  patch -d "$WORK_DIR/gtk" -p1 < "$SOURCE_DIR/build-aux/gtk-text-view-keyboard-lifetime.patch"
  meson setup "$WORK_DIR/gtk-build" "$WORK_DIR/gtk" \
    --prefix="$PREFIX" \
    --libdir=lib/glider \
    --buildtype=release \
    -Dvulkan=disabled \
    -Dintrospection=disabled \
    -Dbuild-demos=false \
    -Dbuild-testsuite=false \
    -Dbuild-examples=false \
    -Dbuild-tests=false \
    -Ddocumentation=false \
    -Dman-pages=false \
    -Dprint-cups=disabled
  meson compile -C "$WORK_DIR/gtk-build" gtk-4
  cp -a "$WORK_DIR"/gtk-build/gtk/libgtk-4.so.1* "$LIBDIR/"
  ln -sf "$(basename "$(ls "$LIBDIR"/libgtk-4.so.1* | head -n 1)")" "$LIBDIR/libgtk-4.so"
else
  echo "==> [4/5] Patched GTK4 already cached"
fi

# 6. Build & install Glider into local $PREFIX
echo "==> [5/5] Building Glider (profile=$PROFILE, buildtype=$MESON_BUILDTYPE)"
export PKG_CONFIG_PATH="$PKGCONFIG_DIR${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export BINDGEN_EXTRA_CLANG_ARGS="-I$WORK_DIR/rlottie-install/include ${BINDGEN_EXTRA_CLANG_ARGS:-}"
export RUSTFLAGS="-C link-arg=-Wl,-rpath,$LIBDIR ${RUSTFLAGS:-}"

if [[ ! -f "$BUILD_DIR/build.ninja" ]]; then
  meson setup "$BUILD_DIR" "$SOURCE_DIR" \
    --prefix="$PREFIX" \
    --buildtype="$MESON_BUILDTYPE" \
    -Dprofile="$PROFILE" \
    -Dtg_api_id="$TG_API_ID" \
    -Dtg_api_hash="$TG_API_HASH"
else
  meson configure "$BUILD_DIR" \
    -Dprofile="$PROFILE" \
    -Dtg_api_id="$TG_API_ID" \
    -Dtg_api_hash="$TG_API_HASH"
fi

meson compile -C "$BUILD_DIR"
meson install -C "$BUILD_DIR"
glib-compile-schemas "$PREFIX/share/glib-2.0/schemas"

# Register the dev desktop entry, D-Bus service, and icons with the user's
# desktop environment so GNOME Shell and portals recognize the app ID, accept
# GNotifications, and route tg:// links via D-Bus activation.
if [[ "$PROFILE" == "development" ]]; then
  USER_DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
  USER_APPS_DIR="$USER_DATA_DIR/applications"
  USER_DBUS_DIR="$USER_DATA_DIR/dbus-1/services"
  USER_ICONS_SCALABLE="$USER_DATA_DIR/icons/hicolor/scalable/apps"
  USER_ICONS_SYMBOLIC="$USER_DATA_DIR/icons/hicolor/symbolic/apps"
  mkdir -p "$USER_APPS_DIR" "$USER_DBUS_DIR" "$USER_ICONS_SCALABLE" "$USER_ICONS_SYMBOLIC"

  if [[ -f "$PREFIX/share/applications/$APP_ID.desktop" ]]; then
    sed "s|^Exec=.*|Exec=\"$SOURCE_DIR/build-aux/run-native.sh\" --dev --run-only -- %U|" \
      "$PREFIX/share/applications/$APP_ID.desktop" > "$USER_APPS_DIR/$APP_ID.desktop"
    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database -q "$USER_APPS_DIR" || true
    fi
  fi
  if [[ -f "$PREFIX/share/dbus-1/services/$APP_ID.service" ]]; then
    sed "s|^Exec=.*|Exec=\"$SOURCE_DIR/build-aux/run-native.sh\" --dev --run-only -- --gapplication-service|" \
      "$PREFIX/share/dbus-1/services/$APP_ID.service" > "$USER_DBUS_DIR/$APP_ID.service"
  fi
  if [[ -f "$PREFIX/share/icons/hicolor/scalable/apps/$APP_ID.svg" ]]; then
    cp -f "$PREFIX/share/icons/hicolor/scalable/apps/$APP_ID.svg" "$USER_ICONS_SCALABLE/"
  fi
  if [[ -f "$PREFIX/share/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg" ]]; then
    cp -f "$PREFIX/share/icons/hicolor/symbolic/apps/$APP_ID-symbolic.svg" "$USER_ICONS_SYMBOLIC/"
  fi
  if command -v gtk4-update-icon-cache >/dev/null 2>&1; then
    gtk4-update-icon-cache -q -t -f "$USER_DATA_DIR/icons/hicolor" || true
  fi
fi

echo "==> Built native binary: $BIN_PATH"

if [[ "$DO_RUN" -eq 1 ]]; then
  run_binary
fi
