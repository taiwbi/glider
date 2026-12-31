#!/usr/bin/env bash
set -euo pipefail

SOURCE_DIR="$(cd "${1:?Usage: build-native.sh <source_dir> <work_dir> <stage_dir>}" && pwd)"
WORK_DIR="$(mkdir -p "$2" && cd "$2" && pwd)"
STAGE_DIR="$(mkdir -p "$3" && cd "$3" && pwd)"

TG_API_ID="${TG_API_ID:-17349}"
TG_API_HASH="${TG_API_HASH:-344583e45741c457fe1862106095a5eb}"

PRIVATE_LIBDIR="$STAGE_DIR/usr/lib/glider"
PKGCONFIG_DIR="$WORK_DIR/pkgconfig"
mkdir -p "$PRIVATE_LIBDIR" "$PKGCONFIG_DIR"

echo "==> [1/4] Fetching prebuilt TDLib 1.8.72"
TDLIB_URL="https://github.com/taiwbi/tdlib-rs/releases/download/v1.5.0/tdlib-1.8.72-linux-x86_64.zip"
TDLIB_SHA256="a6bdbe7974244389caaba9f9076e9726030ea534c9a445cc941b10630ebf7740"
curl -fsSL "$TDLIB_URL" -o "$WORK_DIR/tdlib.zip"
echo "$TDLIB_SHA256  $WORK_DIR/tdlib.zip" | sha256sum -c -
rm -rf "$WORK_DIR/tdlib-zip"
unzip -q "$WORK_DIR/tdlib.zip" -d "$WORK_DIR/tdlib-zip"
cp -a "$WORK_DIR"/tdlib-zip/tdlib/lib/libtdjson.so* "$PRIVATE_LIBDIR/"
if [ ! -e "$PRIVATE_LIBDIR/libtdjson.so" ]; then
  ln -sf "$(basename "$(ls "$PRIVATE_LIBDIR"/libtdjson.so.* | head -n 1)")" "$PRIVATE_LIBDIR/libtdjson.so"
fi
cat > "$PKGCONFIG_DIR/tdjson.pc" <<EOF
prefix=$STAGE_DIR/usr
libdir=$PRIVATE_LIBDIR
includedir=$WORK_DIR/tdlib-zip/tdlib/include

Name: tdjson
Description: Telegram Database Library (JSON interface)
Version: 1.8.72
Libs: -L\${libdir} -ltdjson
Cflags: -I\${includedir}
EOF

echo "==> [2/4] Building rlottie"
rm -rf "$WORK_DIR/rlottie" "$WORK_DIR/rlottie-build" "$WORK_DIR/rlottie-install"
git clone --depth 1 --branch main https://github.com/taiwbi/rlottie "$WORK_DIR/rlottie"
meson setup "$WORK_DIR/rlottie-build" "$WORK_DIR/rlottie" \
  --prefix=/usr \
  --libdir=lib/glider \
  --buildtype=release \
  -Dexample=false \
  -Dwerror=false
ninja -C "$WORK_DIR/rlottie-build"
DESTDIR="$WORK_DIR/rlottie-install" ninja -C "$WORK_DIR/rlottie-build" install
cp -a "$WORK_DIR"/rlottie-install/usr/lib/glider/librlottie.so* "$PRIVATE_LIBDIR/"
cat > "$PKGCONFIG_DIR/rlottie.pc" <<EOF
prefix=$WORK_DIR/rlottie-install/usr
libdir=$PRIVATE_LIBDIR
includedir=$WORK_DIR/rlottie-install/usr/include

Name: rlottie
Description: A platform independent standalone library that plays Lottie Animation
Version: 0.2
Libs: -L\${libdir} -lrlottie
Cflags: -I\${includedir}
EOF

echo "==> [3/4] Building patched GTK4 (with gtk-reversed-list.patch and gtk-text-view-keyboard-lifetime.patch)"
GTK_VER="$(pkg-config --modversion gtk4)"
echo "System GTK4 version: $GTK_VER"
rm -rf "$WORK_DIR/gtk" "$WORK_DIR/gtk-build"
if ! git clone --depth 1 --branch "$GTK_VER" https://gitlab.gnome.org/GNOME/gtk.git "$WORK_DIR/gtk"; then
  echo "Tag $GTK_VER not found, falling back to 4.22.4"
  git clone --depth 1 --branch 4.22.4 https://gitlab.gnome.org/GNOME/gtk.git "$WORK_DIR/gtk"
fi
patch -d "$WORK_DIR/gtk" -p1 < "$SOURCE_DIR/build-aux/gtk-reversed-list.patch"
patch -d "$WORK_DIR/gtk" -p1 < "$SOURCE_DIR/build-aux/gtk-text-view-keyboard-lifetime.patch"
meson setup "$WORK_DIR/gtk-build" "$WORK_DIR/gtk" \
  --prefix=/usr \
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
cp -a "$WORK_DIR"/gtk-build/gtk/libgtk-4.so.1* "$PRIVATE_LIBDIR/"

echo "==> [4/4] Building Glider"
rm -rf "$WORK_DIR/glider-build"
export PKG_CONFIG_PATH="$PKGCONFIG_DIR${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export BINDGEN_EXTRA_CLANG_ARGS="-I$WORK_DIR/rlottie-install/usr/include ${BINDGEN_EXTRA_CLANG_ARGS:-}"
export RUSTFLAGS="-C link-arg=-Wl,-rpath,/usr/lib/glider"
meson setup "$WORK_DIR/glider-build" "$SOURCE_DIR" \
  --prefix=/usr \
  --buildtype=release \
  -Dprofile=default \
  -Dtg_api_id="$TG_API_ID" \
  -Dtg_api_hash="$TG_API_HASH"
ninja -C "$WORK_DIR/glider-build"
DESTDIR="$STAGE_DIR" ninja -C "$WORK_DIR/glider-build" install

mv "$STAGE_DIR/usr/bin/glider-tg" "$PRIVATE_LIBDIR/glider-tg"
cat > "$STAGE_DIR/usr/bin/glider-tg" <<'EOF'
#!/bin/sh
export LD_LIBRARY_PATH="/usr/lib/glider${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec /usr/lib/glider/glider-tg "$@"
EOF
chmod 0755 "$STAGE_DIR/usr/bin/glider-tg"
