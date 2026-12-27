#!/usr/bin/env bash
# Builds what changed and runs the game for N seconds (default 5) without the launcher; the log goes to run.log.
# The game folder is ./game, or the one in GC_GAME.
cd "$(dirname "$0")"; X="${GC_GAME:-game}"; P=./target/release/wwp-recomp.exe
rm -f run.log; cargo build --release -p wwp-recomp > build.log 2>&1 || { grep -A6 -E '^error' build.log | head -40; exit 1; }
$P --recompile "$X" >> build.log 2>&1 || { tail -5 build.log; exit 1; }
timeout $((${1:-5}+15)) $P "$X" "${1:-5}" > run.log 2>&1; echo "exit=$? lines=$(wc -l < run.log)"
