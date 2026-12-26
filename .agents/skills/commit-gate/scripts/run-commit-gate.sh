#!/usr/bin/env bash

set -euo pipefail

usage() {
  cat <<'EOF'
Usage: .agents/skills/commit-gate/scripts/run-commit-gate.sh [--help]

Validate the staged snapshot and install it when the CLI can change
or a merge keeps the HEAD tree.

Exit codes:
  0  commit allowed
  1  validation failed
  2  commit decision is indeterminate
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --help|-h)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
skill_root="$(cd "$script_dir/.." && pwd -P)"
repo_root="$(cd "$skill_root/../../.." && pwd -P)"
temporary_root=""

cleanup() {
  local original_status=$?
  trap - EXIT

  if [[ -n "$temporary_root" && -e "$temporary_root" ]]; then
    if ! "$python_bin" -c 'import pathlib, shutil, sys
path = pathlib.Path(sys.argv[1])
if path.is_symlink() or not path.is_dir():
    raise SystemExit("temporary root identity check failed")
shutil.rmtree(path)' "$temporary_root"; then
      echo "Failed to remove temporary root: $temporary_root" >&2
      exit 2
    fi
  fi

  exit "$original_status"
}

trap cleanup EXIT

command -v git >/dev/null || { echo "git is required" >&2; exit 2; }
command -v bash >/dev/null || { echo "bash is required" >&2; exit 2; }
# Windows Git Bash often provides only `python`, and `python3` may be a store stub that fails.
python_bin=""
for candidate in python3 python; do
  if command -v "$candidate" >/dev/null && "$candidate" -c 'import sys; sys.exit(sys.version_info[0] != 3)' 2>/dev/null; then
    python_bin="$candidate"
    break
  fi
done
[[ -n "$python_bin" ]] || { echo "Python 3 (python3 or python) is required for safe cleanup" >&2; exit 2; }

# Normalize through pwd -P because Git Bash reports `D:/...` from git but `/d/...` from pwd.
resolved_git_root="$(git -C "$repo_root" rev-parse --show-toplevel 2>/dev/null)" \
  && resolved_git_root="$(cd "$resolved_git_root" && pwd -P)" || {
  echo "Failed to resolve the Git repository root" >&2
  exit 2
}
if [[ "$resolved_git_root" != "$repo_root" ]]; then
  echo "Repository root mismatch: expected $repo_root, got $resolved_git_root" >&2
  exit 2
fi

temporary_root="$(mktemp -d "${TMPDIR:-/tmp}/a3-rust-cruiser-commit-gate.XXXXXX")" || {
  echo "Failed to create a temporary root" >&2
  exit 2
}

# write-tree rewrites the index file even when its content is unchanged, which makes a
# concurrent commit security gate report a change, so run it on a copy.
write_staged_tree() {
  local index_path
  local index_copy="$temporary_root/current.index"
  index_path="$(git -C "$repo_root" rev-parse --path-format=absolute --git-path index)" || return 1
  # Reading a copy does not take the index lock, so stop explicitly while an update is in progress.
  if [[ -e "$index_path.lock" ]]; then
    echo "The index is locked by another Git process" >&2
    return 1
  fi
  cp "$index_path" "$index_copy" || return 1
  GIT_INDEX_FILE="$index_copy" git -C "$repo_root" write-tree
}

head_tree="$(git -C "$repo_root" rev-parse 'HEAD^{tree}' 2>/dev/null)" || {
  echo "Failed to resolve the HEAD tree" >&2
  exit 2
}
staged_tree="$(write_staged_tree)" || {
  echo "Failed to capture the staged tree" >&2
  exit 2
}
merge_keeps_head_tree="false"
if [[ "$staged_tree" == "$head_tree" ]]; then
  # rev-parse --verify MERGE_HEAD は同名の branch や tag にも一致するため、状態ファイルを確認する。
  merge_head_path="$(git -C "$repo_root" rev-parse --path-format=absolute --git-path MERGE_HEAD)" || {
    echo "Failed to resolve the merge state path" >&2
    exit 2
  }
  if [[ ! -f "$merge_head_path" ]]; then
    echo "No staged changes; commit gate stopped" >&2
    exit 2
  fi
  merge_keeps_head_tree="true"
fi

workspace_root="$temporary_root/workspace"
snapshot_index="$temporary_root/staged.index"
changed_paths="$temporary_root/changed-paths"
mkdir -p "$workspace_root"

if ! GIT_INDEX_FILE="$snapshot_index" git -C "$repo_root" read-tree "$staged_tree"; then
  echo "Failed to prepare the staged tree index" >&2
  exit 2
fi
if ! GIT_INDEX_FILE="$snapshot_index" git -C "$repo_root" checkout-index --all --force --prefix="$workspace_root/"; then
  echo "Failed to materialize the staged snapshot" >&2
  exit 2
fi

local_install="$workspace_root/.agents/skills/local-install/scripts/install-local.sh"
if [[ ! -f "$local_install" ]]; then
  echo "The staged snapshot does not contain the local-install entrypoint" >&2
  exit 2
fi

# tree を変えないマージは変更パスが無く経路を選べないため、安全側の導入で確認する。
install_required="$merge_keeps_head_tree"
if ! git -C "$repo_root" diff-tree --no-commit-id --name-only --no-renames -z -r "$head_tree" "$staged_tree" > "$changed_paths"; then
  echo "Failed to classify the staged tree" >&2
  exit 2
fi
while IFS= read -r -d '' staged_path; do
  case "$staged_path" in
    README.md|CHANGELOG.md|CONTRIBUTING.md|SECURITY.md|LICENSE|docs/*|examples/*|tests/*|skills/*|sdd/*|.ci/*|.github/*|.gitignore|.gitattributes|.agents/skills/local-install/SKILL.md|.agents/skills/commit-gate/*)
      ;;
    *)
      install_required="true"
      break
      ;;
  esac
done < "$changed_paths"

verify_staged_tree_unchanged() {
  local current_tree
  current_tree="$(write_staged_tree)" || {
    echo "Failed to recapture the staged tree" >&2
    return 1
  }
  [[ "$current_tree" == "$staged_tree" ]] || {
    echo "The staged tree changed while the commit gate was running" >&2
    return 1
  }
}

verify_staged_tree_unchanged || exit 2

if [[ "$install_required" == "true" ]]; then
  echo "Validating and installing the staged snapshot"
  if ! bash "$local_install"; then
    echo "Commit gate failed: local-install validation did not pass" >&2
    exit 1
  fi
else
  echo "CLI inputs are unchanged; verifying the existing installation"
  if ! bash "$local_install" --verify-installed; then
    echo "Commit gate failed: local-install validation did not pass" >&2
    exit 1
  fi
fi

verify_staged_tree_unchanged || exit 2

echo "Commit gate passed"
