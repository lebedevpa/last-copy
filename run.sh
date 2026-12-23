#!/bin/sh
# Builds and opens the Last Copy window. Optional: ./run.sh OLD_FOLDER NEW_FOLDER to start with both places filled in.
cd "$(dirname "$0")" && cargo build --release --locked -p last-copy && exec ./target/release/last-copy "$@"
