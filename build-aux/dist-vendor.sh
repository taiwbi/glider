#!/usr/bin/env bash
set -euo pipefail

mkdir -p "$1"
dist=$(cd "$1" && pwd)
source_root=$(cd "$2" && pwd)

cd "$source_root"
mkdir -p "$dist/.cargo" "$dist/vendor"

if [[ "$dist" != "$source_root" ]]; then
  cp -a vendor/origami vendor/gtk-rlottie "$dist/vendor/"
fi

config=$(cargo vendor --locked "$dist/vendor/cargo-crates")
printf '%s\n' "$config" \
  | sed 's|^directory = ".*"|directory = "vendor/cargo-crates"|' \
  > "$dist/.cargo/config.toml"

