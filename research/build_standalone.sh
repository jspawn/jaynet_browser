#!/bin/sh
# Build the pinned renderer independently of JayNet Browser's Cargo workspace.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
rev=8d783488da8a558f7e277bb3ec44d989e909c9a1
src="$root/target/standalone"
if [ ! -d "$src/.git" ]; then
    git clone --no-checkout "${RENDERER_SOURCE:-https://github.com/nocompiler-dev/h5i-browser.git}" "$src"
    git -C "$src" checkout --detach "$rev"
fi
cd "$src"
if [ "$(git rev-parse HEAD)" != "$rev" ]; then
    echo "Expected h5i-browser $rev in $src" >&2
    exit 1
fi
# The hardening patch builds on the existing reader changes. Unstack it
# before checking the base patches so rebuilds and existing trees both work.
hardening="$root/research/table-budget.patch"
if git apply --check --reverse "$hardening" 2>/dev/null; then
    git apply --reverse "$hardening"
fi
for patch in "$root/research/standalone.patch" "$root/research/reader.patch" "$root/research/table-budget.patch"; do
    if git apply --check --reverse "$patch" 2>/dev/null; then
        echo "Already applied $patch"
    else
        git apply --check "$patch"
        git apply "$patch"
    fi
done
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --locked --bin h5i-browser "$@"

# Make the optional reader discoverable next to the matching local CLI.
profile=debug
for arg do
    if [ "$arg" = --release ]; then profile=release; fi
done
if [ -z "${CARGO_TARGET_DIR:-}" ] && [ -x "target/$profile/h5i-browser" ]; then
    mkdir -p "$root/target/$profile"
    link="$root/target/$profile/jaynet-renderer"
    if [ ! -e "$link" ] && [ ! -L "$link" ]; then
        ln -s "../standalone/target/$profile/h5i-browser" "$link"
    fi
fi
