#!/usr/bin/env bash
# Brings the Logitech build up to date with its upstreams and decides
# whether there is something to release. Run from a clean checkout of main
# (full history); it commits at most one commit on top of HEAD and never
# pushes.
#
#   scripts/sync-upstreams.sh
#
# 1. OpenMouse Bridge: a three-way merge of upstream's main into HEAD, with
#    the last synced upstream commit (packaging/logitech/upstreams.env) as
#    the merge base. Lines both sides always edit (the version, the
#    `-logi.N` changelog sections) are taken out before the merge and put
#    back after (scripts/logi_tree.py), so they never conflict. Upstream's
#    .github/workflows are never taken: this repository runs only its own
#    workflow. A conflict in Cargo.lock alone takes upstream's lock and lets
#    cargo re-resolve it; any other conflict fails the run.
#    The merge lands as one ordinary commit (upstream's history is not
#    imported), which the default GITHUB_TOKEN may push: it cannot push
#    commits that touch workflow files, and upstream's do.
# 2. OpenLogi: scripts/sync-openlogi.sh refreshes vendor/openlogi/.
# 3. OpenMouse web panel: scripts/sync-web-panel.sh three-way merges
#    upstream's default branch into web-panel/ (base: OPENMOUSE_WEB_SHA).
#    Upstream's functions/, .github/ and backend tests are never taken; a
#    conflict fails the run.
# 4. Version: `<upstream version>-logi.<N>`. N goes up by one from the
#    current version when that version was already released, so every
#    release is newer than the last.
#
# Environment:
#   RELEASED        true when a release of the current version exists
#   FORCE           true to release even when neither upstream changed
#   SKIP_OPENLOGI   true to leave vendor/openlogi/ as it is
#   SKIP_WEB        true to leave web-panel/ as it is
#   BRIDGE_REMOTE   default https://github.com/OpenMouse-Project/OpenMouse-Bridge
#   BRIDGE_REF      default main
#   WEB_REMOTE      default https://github.com/OpenMouse-Project/openmouse
#   GITHUB_OUTPUT   if set, `release`, `version`, `bridge_sha`, `openlogi_sha`,
#                   `web_sha` and `changed` are written there
#
# Exit status: 0 with release=true/false; non-zero on a conflict or error.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
env_file="packaging/logitech/upstreams.env"
RELEASED="${RELEASED:-false}"
FORCE="${FORCE:-false}"
SKIP_OPENLOGI="${SKIP_OPENLOGI:-false}"
SKIP_WEB="${SKIP_WEB:-false}"
remote="${BRIDGE_REMOTE:-https://github.com/OpenMouse-Project/OpenMouse-Bridge}"
bridge_ref="${BRIDGE_REF:-main}"

output() {
    echo "$1=$2"
    if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "$1=$2" >>"$GITHUB_OUTPUT"; fi
}

[ -z "$(git status --porcelain)" ] || { echo "the working tree is not clean" >&2; exit 1; }
# shellcheck source=/dev/null
. "$env_file"
old_bridge="$OPENMOUSE_BRIDGE_SHA"
old_openlogi="$OPENLOGI_SHA"
old_web="$OPENMOUSE_WEB_SHA"
read -r current_version _ current_n < <(python3 scripts/logi_tree.py info)
echo "current: $current_version (released: $RELEASED)"

git fetch -q --no-tags "$remote" "+refs/heads/$bridge_ref:refs/upstream/bridge"
new_bridge="$(git rev-parse refs/upstream/bridge)"
git cat-file -e "$old_bridge^{commit}" 2>/dev/null || git fetch -q --no-tags "$remote" "$old_bridge"
notes="$(mktemp)"
saved="$(mktemp)"
trap 'rm -f "$notes" "$saved"' EXIT

bridge_changed=false
if [ "$new_bridge" != "$old_bridge" ]; then
    bridge_changed=true
    commits="$(git rev-list --count "$old_bridge..$new_bridge" 2>/dev/null || echo "?")"
    echo "OpenMouse Bridge: $old_bridge -> $new_bridge ($commits commits)"

    # Our side, with the version and logi changelog sections taken out.
    python3 scripts/logi_tree.py normalize "$saved"
    git add Cargo.toml Cargo.lock CHANGELOG.md
    normalized="$(git commit-tree "$(git write-tree)" -p HEAD -m "normalized for the upstream merge")"
    git reset -q --hard HEAD

    set +e
    merged="$(git merge-tree --write-tree --name-only --no-messages \
        --merge-base="$old_bridge" "$normalized" "$new_bridge")"
    status=$?
    set -e
    [ "$status" -le 1 ] || { echo "git merge-tree failed ($status)" >&2; exit 1; }
    tree="$(head -n 1 <<<"$merged")"
    take_upstream_lock=false
    blocking=()
    while IFS= read -r path; do
        [ -n "$path" ] || continue
        case "$path" in
            .github/workflows/*) ;;
            Cargo.lock) take_upstream_lock=true ;;
            *) blocking+=("$path") ;;
        esac
    done < <(tail -n +2 <<<"$merged")
    if [ "${#blocking[@]}" -gt 0 ]; then
        echo "::error::Merging OpenMouse Bridge $new_bridge conflicts in: ${blocking[*]}" >&2
        printf 'conflict: %s\n' "${blocking[@]}" >&2
        exit 1
    fi

    # The merged tree, with our workflows and (on a lock conflict) upstream's
    # Cargo.lock.
    index="$(mktemp -u)"
    GIT_INDEX_FILE="$index" git read-tree "$tree"
    GIT_INDEX_FILE="$index" git rm -r -q --cached --ignore-unmatch .github/workflows
    if git cat-file -e "$normalized:.github/workflows" 2>/dev/null; then
        GIT_INDEX_FILE="$index" git read-tree --prefix=.github/workflows/ "$normalized:.github/workflows"
    fi
    if [ "$take_upstream_lock" = true ]; then
        echo "Cargo.lock conflicted; taking upstream's and re-resolving"
        GIT_INDEX_FILE="$index" git update-index --add \
            --cacheinfo "100644,$(git rev-parse "$new_bridge:Cargo.lock"),Cargo.lock"
    fi
    final="$(GIT_INDEX_FILE="$index" git write-tree)"
    rm -f "$index"
    git read-tree -u --reset "$final"

    sed -i "s/^OPENMOUSE_BRIDGE_SHA=.*/OPENMOUSE_BRIDGE_SHA=$new_bridge/" "$env_file"
    {
        echo "- Merged upstream OpenMouse Bridge \`main\` at"
        echo "  [\`${new_bridge:0:7}\`](https://github.com/OpenMouse-Project/OpenMouse-Bridge/commit/$new_bridge)"
        echo "  ($commits new upstream commit(s) since \`${old_bridge:0:7}\`)."
    } >>"$notes"
else
    echo "OpenMouse Bridge: unchanged at $new_bridge"
fi

openlogi_changed=false
if [ "$SKIP_OPENLOGI" != true ]; then
    result="$(scripts/sync-openlogi.sh)"
    echo "OpenLogi: $result"
    case "$result" in
        updated*)
            openlogi_changed=true
            # shellcheck source=/dev/null
            . "$env_file"
            {
                echo "- Refreshed OpenLogi's HID++ crates to"
                echo "  [\`${OPENLOGI_SHA:0:7}\`](https://github.com/AprilNEA/OpenLogi/commit/$OPENLOGI_SHA)"
                echo "  (was \`${old_openlogi:0:7}\`)."
            } >>"$notes"
            ;;
    esac
fi

web_changed=false
if [ "$SKIP_WEB" != true ]; then
    result="$(scripts/sync-web-panel.sh)"
    echo "OpenMouse web panel: $result"
    case "$result" in
        updated*)
            web_changed=true
            read -r _ _ _ web_commits <<<"$result"
            # shellcheck source=/dev/null
            . "$env_file"
            {
                echo "- Merged the OpenMouse web panel (\`web-panel/\`) at"
                echo "  [\`${OPENMOUSE_WEB_SHA:0:7}\`](https://github.com/OpenMouse-Project/openmouse/commit/$OPENMOUSE_WEB_SHA)"
                echo "  ($web_commits new upstream commit(s) since \`${old_web:0:7}\`)."
            } >>"$notes"
            ;;
    esac
fi

# Upstream's version is what the (normalized, merged) tree says without our
# suffix: when the bridge was merged, Cargo.toml holds upstream's version now.
read -r tree_version base_version _ < <(python3 scripts/logi_tree.py info)
changed=false
if [ "$bridge_changed" = true ] || [ "$openlogi_changed" = true ] || [ "$web_changed" = true ]; then
    changed=true
fi

if [ "$changed" = false ] && [ "$RELEASED" = true ] && [ "$FORCE" != true ]; then
    output changed false
    output release false
    output version "$current_version"
    echo "No upstream changed since $current_version; nothing to release."
    exit 0
fi

if [ "$RELEASED" = true ]; then n=$((current_n + 1)); else n="$current_n"; fi
[ "$n" -ge 1 ] || n=1
version="$base_version-logi.$n"

if [ "$changed" = false ] && [ "$version" = "$current_version" ]; then
    # The current version was never released (it was bumped by hand): build
    # it as it is.
    output changed false
    output release true
    output version "$version"
    . "$env_file"
    output bridge_sha "$OPENMOUSE_BRIDGE_SHA"
    output openlogi_sha "$OPENLOGI_SHA"
    output web_sha "$OPENMOUSE_WEB_SHA"
    exit 0
fi

if [ "$bridge_changed" = true ]; then
    python3 scripts/logi_tree.py restore "$saved" "$version"
else
    python3 scripts/logi_tree.py set-version "$version"
fi
if [ "$changed" = false ]; then
    echo "- Rebuilt on request with every upstream unchanged." >>"$notes"
fi
{ echo "### Upstream"; echo; cat "$notes"; } >"$notes.section"
python3 scripts/logi_tree.py add-notes "$version" "$notes.section"
rm -f "$notes.section"

# Re-resolve the lock for whatever the merge or the refresh changed (adds
# and removes what it must, upgrades nothing else).
if command -v cargo >/dev/null 2>&1; then
    cargo metadata --format-version 1 >/dev/null
fi

. "$env_file"
git add -A
git commit -q -m "Sync upstreams ($version)

OpenMouse Bridge: $OPENMOUSE_BRIDGE_SHA
OpenLogi: $OPENLOGI_SHA
OpenMouse web panel: $OPENMOUSE_WEB_SHA"
echo "committed $(git rev-parse HEAD) as $version"
output changed true
output release true
output version "$version"
output bridge_sha "$OPENMOUSE_BRIDGE_SHA"
output openlogi_sha "$OPENLOGI_SHA"
output web_sha "$OPENMOUSE_WEB_SHA"
