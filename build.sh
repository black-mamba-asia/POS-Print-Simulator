#!/usr/bin/env sh
# Build posprint-sim + sendprint for the current OS into dist/.
# macOS gets a double-clickable "POS Print Simulator.app".
# Cross-OS builds are easiest on each OS (see .github/workflows/build.yml).
set -e
cd "$(dirname "$0")"
cargo test --workspace
cargo build --release -p posprint-sim -p sendprint
out="dist/posprint-sim-$(uname -s | tr '[:upper:]' '[:lower:]')-$(uname -m)"
rm -rf "$out" && mkdir -p "$out"
ext=""; case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ext=".exe";; esac
cp "target/release/sendprint$ext" README.md LICENSE "$out/"
if [ "$(uname -s)" = Darwin ]; then
  scripts/bundle-macos.sh target/release/posprint-sim "$out"
else
  cp "target/release/posprint-sim$ext" "$out/"
fi
echo "done: $out"
