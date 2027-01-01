#!/usr/bin/env bash
# Scream test in a throwaway clone at the base: each lot of lotes/ is one commit (deletions in .rm, companion edits in
# .patch), followed by test collection and the SPEC inventory gate; then `git revert` in reverse order must give back
# the exact base tree. No test is executed and nothing touches the host. Usage: simula_retiro.sh <scratch directory>
set -euo pipefail
base=80c7c3fb
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
copy=$(mktemp -d "${1:?scratch directory}/sim.XXXXXX")
git clone -q --shared --no-checkout "$repo" "$copy"
cd "$copy"
git checkout -q --detach "$base"
export PYTHONDONTWRITEBYTECODE=1 GIT_AUTHOR_NAME=sim GIT_AUTHOR_EMAIL=sim GIT_COMMITTER_NAME=sim GIT_COMMITTER_EMAIL=sim

retired=$(awk -F'\t' '$2=="RETIRAR"{print $1}' "$here/veredictos.tsv" | LC_ALL=C sort)
listed=$(grep -hv '^tests/' "$here"/lotes/*.rm | LC_ALL=C sort)
[ "$retired" = "$listed" ] || { echo "FAIL: lots and RETIRAR rows differ"; diff <(echo "$retired") <(echo "$listed"); exit 1; }

check() {
  local out
  out=$(python3 -m pytest --collect-only -q -p no:cacheprovider tests 2>&1) || { echo "$out" | tail -20; echo "FAIL $1: collect"; exit 1; }
  echo "$1 collect_rc=0: $(echo "$out" | tail -1 | sed 's/ in [0-9.]*s.*//')"
  out=$(python3 -m tools.inventario --check 2>&1) || { echo "$out" | tail -20; echo "FAIL $1: inventario"; exit 1; }
  echo "$1 inventario_rc=0: $(echo "$out" | tail -1)"
}

check base
for rm_file in "$here"/lotes/*.rm; do
  lot=$(basename "$rm_file" .rm)
  patch=${rm_file%.rm}.patch
  if [ -e "$patch" ]; then git apply --index --unidiff-zero "$patch"; fi
  xargs git rm -q -- <"$rm_file"
  git commit -qm "$lot"
  check "$lot"
done
for commit in $(git rev-list "$base"..HEAD); do
  git revert --no-edit "$commit" >/dev/null
  echo "revert $(git log -1 --format=%s "$commit") rc=0"
done
[ "$(git rev-parse 'HEAD^{tree}')" = "$(git rev-parse "$base^{tree}")" ] || { echo "FAIL: tree differs from base"; exit 1; }
echo "OK: tree after reverts equals $base: $(git rev-parse 'HEAD^{tree}')"
