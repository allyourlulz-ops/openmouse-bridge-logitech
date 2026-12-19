#!/usr/bin/env bash
# Brings web-panel/ up to date with the OpenMouse web panel
# (OpenMouse-Project/openmouse, its default branch).
#
#   scripts/sync-web-panel.sh
#
# A three-way merge: the base is the last synced upstream commit
# (OPENMOUSE_WEB_SHA in packaging/logitech/upstreams.env), "ours" is
# web-panel/ as the index holds it now, "theirs" is upstream's default branch.
# Upstream paths this build never takes are removed from both the base and
# upstream's side before the merge, so they never come in:
#   functions/   the Cloudflare Pages backend
#   .github/     upstream's workflows and templates
#   the six tests of that backend (left out when web-panel/ was imported in
#   808ff8f), listed in `excluded_tests` below.
# Our own changes (web-panel/LOCAL-CHANGES.md lists them) are kept. Any
# conflict fails the run (exit 1) and leaves the tree untouched.
#
# On success the merged web-panel/ is in the index and the working tree, and
# OPENMOUSE_WEB_SHA is updated (in the working tree; the caller commits).
# Prints `unchanged <sha>` or `updated <old> <new> <commits>`.
#
# Environment:
#   WEB_REMOTE   default https://github.com/OpenMouse-Project/openmouse
#   WEB_REF      default HEAD (upstream's default branch)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
env_file="packaging/logitech/upstreams.env"
remote="${WEB_REMOTE:-https://github.com/OpenMouse-Project/openmouse}"
ref="${WEB_REF:-HEAD}"
prefix="web-panel"
excluded_dirs=(functions .github)
excluded_tests=(
    test/admin-token.test.ts
    test/admin-unban.test.ts
    test/discord-card.test.ts
    test/security-headers.test.ts
    test/security-middleware.test.ts
    test/web-security.test.ts
)

# shellcheck source=/dev/null
. "$env_file"
old="${OPENMOUSE_WEB_SHA:?upstreams.env has no OPENMOUSE_WEB_SHA}"

git fetch -q --no-tags "$remote" "+$ref:refs/upstream/web" >&2
new="$(git rev-parse refs/upstream/web)"
git cat-file -e "$old^{commit}" 2>/dev/null || git fetch -q --no-tags "$remote" "$old" >&2

if [ "$new" = "$old" ]; then
    echo "unchanged $new"
    exit 0
fi
commits="$(git rev-list --count "$old..$new" 2>/dev/null || echo "?")"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# These commits are scratch objects for git merge-tree; they need an identity
# but never land anywhere.
commit_tree() {
    GIT_AUTHOR_NAME=sync GIT_AUTHOR_EMAIL=sync@localhost \
        GIT_COMMITTER_NAME=sync GIT_COMMITTER_EMAIL=sync@localhost \
        git commit-tree "$@"
}

# An upstream commit's tree without the paths this build never takes, as a
# parentless commit (git merge-tree merges commits).
filtered() {
    local index="$work/index.$1"
    GIT_INDEX_FILE="$index" git read-tree "$2"
    GIT_INDEX_FILE="$index" git ls-files -z -- "${excluded_dirs[@]}" "${excluded_tests[@]}" |
        GIT_INDEX_FILE="$index" git update-index -z --force-remove --stdin
    commit_tree "$(GIT_INDEX_FILE="$index" git write-tree)" -m "$1"
}
base="$(filtered base "$old")"
theirs="$(filtered theirs "$new")"
ours_tree="$(git rev-parse "$(git write-tree):$prefix")"
ours="$(commit_tree "$ours_tree" -m ours)"

set +e
merged="$(git merge-tree --write-tree --name-only --no-messages \
    --merge-base="$base" "$ours" "$theirs")"
status=$?
set -e
if [ "$status" -eq 1 ]; then
    echo "::error::Merging the OpenMouse web panel $new into $prefix/ conflicts in: $(tail -n +2 <<<"$merged" | sed "s#^#$prefix/#" | tr '\n' ' ')" >&2
    tail -n +2 <<<"$merged" | sed "s#^#conflict: $prefix/#" >&2
    exit 1
fi
[ "$status" -eq 0 ] || { echo "git merge-tree failed ($status)" >&2; exit 1; }
tree="$(head -n 1 <<<"$merged")"

# Swap the merged tree in for web-panel/ in the index, then write those paths
# to the working tree (other files and untracked ones such as node_modules/
# are left alone).
git ls-files -z -- "$prefix" >"$work/before"
git update-index -z --force-remove --stdin <"$work/before"
git read-tree --prefix="$prefix/" "$tree"
git ls-files -z -- "$prefix" >"$work/after"
# Paths that were tracked before and are gone now.
comm -z -23 <(sort -z "$work/before") <(sort -z "$work/after") | xargs -0 -r rm -f --
git checkout-index -f -z --stdin <"$work/after"

sed -i "s/^OPENMOUSE_WEB_SHA=.*/OPENMOUSE_WEB_SHA=$new/" "$env_file"
echo "updated $old $new $commits"
