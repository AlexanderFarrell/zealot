#!/usr/bin/env bash
# Build release zealot-server and, with --install, put it in place of the
# binary the installed service runs, then restart the service.
#
#   npm run server:build     # build only
#   npm run server:update    # build, swap in, restart, show the new version
set -euo pipefail

cd "$(dirname "$0")/.."

cargo build --release -p zealot-server

# The target dir from cargo itself: ~/.cargo/config.toml may share one
# across repos, or it may be ./target.
target_dir=$(cargo metadata --format-version 1 --no-deps |
    node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>console.log(JSON.parse(s).target_directory))')
built="$target_dir/release/zealot-server"
version=$("$built" --version | sed 's/^zealot-server //')
echo "built: $built ($version)"

[[ "${1:-}" == "--install" ]] || exit 0

# The binary the service runs, as it reports it; else the usual place.
installed=""
if command -v zealot-server >/dev/null; then
    installed=$(zealot-server service status 2>/dev/null | sed -n 's/^binary: //p' | head -n1)
fi
installed=${installed:-$HOME/.local/bin/zealot-server}
mkdir -p "$(dirname "$installed")"

# Copy beside it, then rename over it: the running daemon keeps its old file
# and never sees a half-written one (overwriting in place can kill a running
# signed binary on macOS).
cp "$built" "$installed.new"
mv -f "$installed.new" "$installed"
echo "installed: $installed"

if "$installed" service status >/dev/null 2>&1 &&
    "$installed" service status | grep -q '^service: .*installed'; then
    "$installed" service restart
    for _ in $(seq 1 30); do
        status=$("$installed" service status 2>/dev/null || true)
        if grep -q "^daemon: pid .*version $version," <<<"$status"; then
            echo "$status"
            exit 0
        fi
        sleep 1
    done
    echo "$status"
    echo "the service did not come back on $version within 30 s" >&2
    exit 1
else
    echo "no service installed; run: $installed service install"
fi
