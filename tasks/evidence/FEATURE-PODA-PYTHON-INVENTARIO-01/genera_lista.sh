#!/usr/bin/env bash
# Source list, read from the base tree: every Python file outside tests/ (by suffix or shebang) plus the three orphan
# units. Any failed read ends the script with rc != 0 and names the path.
set -euo pipefail
base=80c7c3fb
cd "$(git rev-parse --show-toplevel)"
fail() { echo "genera_lista: cannot read $1" >&2; exit 1; }
tree=$(git -c core.quotePath=false ls-tree -r --name-only "$base") || fail "tree of $base"
{
  while IFS= read -r f; do
    case $f in
      tests/*) ;;
      *.py) echo "$f" ;;
      *)
        blob=$(git cat-file blob "$base:$f" | tr -d '\0') || fail "$f"
        IFS= read -r first <<<"$blob" || true
        if [[ $first =~ ^'#!'.*python ]]; then echo "$f"; fi
        ;;
    esac
  done <<<"$tree"
  for unit in bb-vigilante-termico bb-daily bb-boot-audit; do
    git cat-file -e "$base:systemd/$unit.service" || fail "systemd/$unit.service"
    echo "systemd/$unit.service"
  done
} | LC_ALL=C sort
