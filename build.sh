#!/usr/bin/env bash
# Builds the program in this folder: "WWP Recomp.exe", or wwp-recomp on Linux. It translates the game itself, the first time it opens.
set -e; cd "$(dirname "$0")"
cargo build --release -p wwp-recomp
if [ -f target/release/wwp-recomp.exe ]; then cp target/release/wwp-recomp.exe "WWP Recomp.exe"; else cp target/release/wwp-recomp wwp-recomp; fi
