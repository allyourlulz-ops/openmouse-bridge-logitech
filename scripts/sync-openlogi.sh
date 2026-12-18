#!/usr/bin/env bash
# Refreshes the vendored OpenLogi crates (vendor/openlogi/) from OpenLogi.
#
#   scripts/sync-openlogi.sh [branch]   (default: OpenLogi's default branch,
#                                        `master` as of 2026-12)
#
# Copies openlogi-hidpp, openlogi-hidpp-derive and openlogi-device-registry
# and OpenLogi's two licence files as they are, then re-applies the one edit
# this build makes to them, their Cargo.toml (scripts/openlogi_manifest.py:
# workspace keys resolved, `[lints] workspace = true` dropped). Records the
# commit in packaging/logitech/upstreams.env as OPENLOGI_SHA.
#
# Prints `unchanged <sha>` or `updated <old> <new>`. Environment:
#   OPENLOGI_REMOTE   clone URL (default https://github.com/AprilNEA/OpenLogi)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
ref="${1:-}"
remote="${OPENLOGI_REMOTE:-https://github.com/AprilNEA/OpenLogi}"
env_file="packaging/logitech/upstreams.env"
crates=(openlogi-hidpp openlogi-hidpp-derive openlogi-device-registry)

# shellcheck source=/dev/null
. "$env_file"
old="${OPENLOGI_SHA:?upstreams.env has no OPENLOGI_SHA}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
git clone -q --depth 1 ${ref:+--branch "$ref"} "$remote" "$work/openlogi"
new="$(git -C "$work/openlogi" rev-parse HEAD)"

for crate in "${crates[@]}"; do
    src="$work/openlogi/crates/$crate"
    [ -f "$src/Cargo.toml" ] || { echo "OpenLogi $new has no crates/$crate" >&2; exit 1; }
    rm -rf "vendor/openlogi/$crate"
    mkdir -p "vendor/openlogi/$crate"
    cp -a "$src/." "vendor/openlogi/$crate/"
    python3 scripts/openlogi_manifest.py "$work/openlogi" "$src/Cargo.toml" \
        "vendor/openlogi/$crate/Cargo.toml" "$new"
done
cp "$work/openlogi/LICENSE-MIT" "$work/openlogi/LICENSE-APACHE" vendor/openlogi/

sed -i "s/^OPENLOGI_SHA=.*/OPENLOGI_SHA=$new/" "$env_file"

if [ "$old" = "$new" ] && git diff --quiet -- vendor/openlogi "$env_file" \
    && [ -z "$(git status --porcelain -- vendor/openlogi)" ]; then
    echo "unchanged $new"
else
    echo "updated $old $new"
fi
