#!/bin/sh
set -eu
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
(cd original && cargo build --offline --locked --bin h5i --no-default-features --features browser)
(cd standalone && cargo build --offline --locked --bin h5i-browser)
