#!/usr/bin/env bash
# Builds "WWP Recomp.exe" in this folder. The program itself translates the game, the first time it opens.
set -e; cd "$(dirname "$0")"
cargo build --release -p wwp-recomp
cp target/release/wwp-recomp.exe "WWP Recomp.exe"
