#!/bin/sh
# Build the pinned renderer independently of JayNet Browser's Cargo workspace.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
rev=8d783488da8a558f7e277bb3ec44d989e909c9a1
src="$root/target/standalone"
patch="$root/research/standalone.patch"
if [ ! -d "$src/.git" ]; then
    git clone --no-checkout "${RENDERER_SOURCE:-https://github.com/nocompiler-dev/h5i-browser.git}" "$src"
    git -C "$src" checkout --detach "$rev"
fi
cd "$src"
if [ "$(git rev-parse HEAD)" != "$rev" ]; then
    echo "Expected h5i-browser $rev in $src" >&2
    exit 1
fi
if git apply --check --reverse "$patch" 2>/dev/null; then
    echo "Renderer patch already applied"
else
    git apply --check "$patch"
    git apply "$patch"
fi
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --locked --bin h5i-browser "$@"
