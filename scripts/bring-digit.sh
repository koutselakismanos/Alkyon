#!/bin/bash
# Merges a newer Digit into the current branch. Digit's files are renamed first, by the same rules as ours,
# so that Git compares like with like. Each renamed copy of Digit is a commit that the next one builds on.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
[ -z "$(git status --porcelain)" ] || { echo "Commit or put away your changes first." >&2; exit 1; }
git fetch https://github.com/altugcetin/digit main
new=$(git rev-parse FETCH_HEAD)
last=$(git log -1 --format=%H --grep='^Digit-commit: ' HEAD)
[ -n "$last" ] || { echo "This branch holds no renamed copy of Digit to build on." >&2; exit 1; }
if git merge-base --is-ancestor "$new" "$last"; then echo "Nothing new in Digit."; exit 0; fi

tree=$(mktemp -d)
trap 'git worktree remove --force "$tree"' EXIT
git worktree add -q --detach "$tree" "$new"
script=$PWD/scripts/rename-digit.py
(cd "$tree" && python3 "$script" && cargo metadata --format-version 1 >/dev/null && git add -A)
commit=$(git commit-tree "$(git -C "$tree" write-tree)" -p "$last" -p "$new" \
    -m "Digit at ${new:0:7}, renamed to Alkyon" -m "Digit-commit: $new")
git merge --no-edit "$commit"
