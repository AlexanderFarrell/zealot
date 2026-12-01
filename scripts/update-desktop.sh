#!/usr/bin/env bash
# Build the desktop app for this machine and, with --install, install it.
#
#   npm run desktop:build    # build only
#   npm run desktop:update   # build and install
#
# macOS: builds "Zealot Desktop.app" and puts it in /Applications.
# Linux: builds the AppImage in the Ubuntu 22.04 container (needs Docker) and
#        installs it for this user with scripts/linux-install.sh.
set -euo pipefail

cd "$(dirname "$0")/.."
install=false
[[ "${1:-}" == "--install" ]] && install=true

case "$(uname -s)" in
Darwin)
    npm run tauri:desktop:build -w @zealot/desktop -- --bundles app
    target_dir=$(cargo metadata --format-version 1 --no-deps |
        node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).target_directory))')
    built="$target_dir/release/bundle/macos/Zealot Desktop.app"
    echo "built: $built"
    $install || exit 0

    if pgrep -f "/Zealot Desktop.app/Contents/MacOS/" >/dev/null; then
        echo "Zealot Desktop is running; quit it (⌘Q) and run this again." >&2
        exit 1
    fi
    dest="/Applications/Zealot Desktop.app"
    # Copy beside, then swap, so a failed copy leaves the old app in place.
    rm -rf "$dest.new"
    ditto "$built" "$dest.new"
    rm -rf "$dest"
    mv "$dest.new" "$dest"
    echo "installed: $dest"
    ;;
Linux)
    ./scripts/build-desktop-appimage
    $install || exit 0
    ./scripts/linux-install.sh
    ;;
*)
    echo "desktop:update knows macOS and Linux; see docs/building.md" >&2
    exit 1
    ;;
esac
