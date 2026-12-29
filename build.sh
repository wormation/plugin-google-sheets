set -eu
# Normalize paths even when the toolchain includes the optional rust-src component.
commit=$(rustc -Vv | sed -n 's/^commit-hash: //p')
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}/registry=/cargo/registry --remap-path-prefix=$(rustc --print sysroot)/lib/rustlib/src/rust=/rustc/$commit"
cargo build --locked --target wasm32-unknown-unknown --target-dir target --release
wasm-tools component new target/wasm32-unknown-unknown/release/guest.wasm -o plugin.wasm
