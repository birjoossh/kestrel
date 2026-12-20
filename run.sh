#!/usr/bin/env bash
# Build and start Kestrel on macOS.
#
#   ./run.sh                 start the hint daemon (⌥Space toggles hints, ⌥Z panic, ^C quits)
#   ./run.sh probe [secs]    R1/R12 coverage report for the frontmost app
#   ./run.sh dump [secs] [--deep] [--pid N]
#                            dump the frontmost app's AX tree (--deep: phase 2;
#                            --pid: that app instead, deep, no focus needed)
#   ./run.sh click <x> <y>   post a synthetic left-click
#   ./run.sh demo            text-mode walkthrough of the core engine (any OS)
#   ./run.sh test            run the full test suite
#
# Set RELEASE=1 for an optimised build.
#
# First run: macOS asks for Accessibility permission. Grant it to your terminal
# app in System Settings > Privacy & Security > Accessibility (and Input
# Monitoring, for the hotkey), then re-run.
set -euo pipefail

export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk

cd "$(dirname "$0")"

profile=debug
cargo_flags=()
if [[ "${RELEASE:-0}" == 1 ]]; then
    profile=release
    cargo_flags=(--release)
fi

cmd="${1:-run}"

case "$cmd" in
    demo)
        exec cargo run "${cargo_flags[@]+"${cargo_flags[@]}"}" -p kestrel-core --bin demo
        ;;
    test)
        exec cargo test --workspace
        ;;
esac

if [[ "$(uname)" != Darwin ]]; then
    echo "kestrel-macos only runs on macOS. Try: ./run.sh demo" >&2
    exit 1
fi

cargo build "${cargo_flags[@]+"${cargo_flags[@]}"}" -p kestrel-macos

# Run the binary directly rather than through `cargo run`, so the process the
# TCC permission applies to is the same one every time.
[[ $# -gt 0 ]] && shift
exec "./target/$profile/kestrel-macos" "$cmd" "$@"
