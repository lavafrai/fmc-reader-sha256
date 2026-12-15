#!/usr/bin/env bash
# Package the adapter only. Test it against the exact upstream checkout a store build will use.
set -euo pipefail
stage=$(mktemp -d)
cp -R store/apps store/scripts "$stage/"
git rev-parse HEAD > "$stage/apps/reader/reader.rev"
sed -i "s/^version = .*/version = \"$READER_BUILD_VERSION\"/" "$stage/apps/reader/store.toml"
tar -czf "out/fmc-reader-$READER_BUILD_VERSION-store.tar.gz" -C "$stage" apps scripts

# Model the store's workspace. The loader linker script enforces the 128 KiB limit.
(cd "$stage" && bash scripts/fetch-reader)
cat > "$stage/apps/Cargo.toml" <<'TOML'
[workspace]
resolver = "3"
members = ["reader"]
[workspace.package]
version = "0.1.0"
edition = "2024"
[profile.release]
panic = "abort"
opt-level = "s"
lto = true
codegen-units = 1
[profile.release.package.reader]
opt-level = "z"
[profile.release.package.fmc-reader]
opt-level = "z"
TOML

# Cargo inherits the watch target and linker flags from the current checkout.
build=(cargo build --manifest-path "$stage/apps/Cargo.toml" --release -p reader
       --config "target.thumbv7em-none-eabi.rustflags=[\"--remap-path-prefix=$stage/.sdk/fmc-reader=reader\"]")
"${build[@]}"
"${build[@]}" --features locale-ru
