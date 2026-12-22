#!/usr/bin/env bash
# Build a deterministic 300-file mixed TS/TSX/JS/PHP corpus from the repo.
# Usage: make-corpus.sh <repo-root> <dest-dir>
set -euo pipefail

REPO_ROOT="${1:?usage: make-corpus.sh REPO_ROOT DEST}"
DEST="${2:?usage: make-corpus.sh REPO_ROOT DEST}"
REPO_ROOT="$(cd "$REPO_ROOT" && pwd)"

rm -rf "$DEST" "${DEST}.sha256"
mkdir -p "$DEST"

LIST_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rust-parse-poc-lists.XXXXXX")"
trap 'rm -rf "$LIST_DIR"' EXIT

copy_sample() {
  local list="$1" want="$2"
  local -a files=()
  local line
  while IFS= read -r line; do
    [ -n "$line" ] && files+=("$line")
  done < "$list"
  local total=${#files[@]}
  local out="$want"
  if [ "$out" -gt "$total" ]; then out="$total"; fi
  local i=0
  while [ "$i" -lt "$out" ]; do
    local idx=$(( i * total / out ))
    local rel="${files[$idx]}"
    mkdir -p "$DEST/$(dirname "$rel")"
    cp "$REPO_ROOT/$rel" "$DEST/$rel"
    i=$(( i + 1 ))
  done
  echo "$out" > "$list.count"
}

# 150 TypeScript files from src/
(cd "$REPO_ROOT" && find src -type f -name '*.ts') | LC_ALL=C sort > "$LIST_DIR/src-ts.txt"
copy_sample "$LIST_DIR/src-ts.txt" 150

# 40 TS/TSX files from tests/fixtures/
(cd "$REPO_ROOT" && find tests/fixtures -type f \( -name '*.ts' -o -name '*.tsx' \)) | LC_ALL=C sort > "$LIST_DIR/fixture-ts.txt"
copy_sample "$LIST_DIR/fixture-ts.txt" 40

# 60 PHP files from tests/fixtures/
(cd "$REPO_ROOT" && find tests/fixtures -type f -name '*.php') | LC_ALL=C sort > "$LIST_DIR/fixture-php.txt"
copy_sample "$LIST_DIR/fixture-php.txt" 60

# 50 JS/MJS/CJS files from the repo (excluding node_modules, .git, experiments)
(cd "$REPO_ROOT" && find . \
  \( -path './node_modules' -o -path './.git' -o -path './experiments' \) -prune -o \
  -type f \( -name '*.js' -o -name '*.mjs' -o -name '*.cjs' -o -name '*.jsx' \) -print \
  | sed 's|^\./||') | LC_ALL=C sort > "$LIST_DIR/js.txt"
copy_sample "$LIST_DIR/js.txt" 50

# Deterministic manifest: sha256 of every copied file, sorted by relative path.
# Read paths line-by-line (not via xargs) so file names containing spaces survive.
(
  cd "$DEST"
  find . -type f | LC_ALL=C sort | while IFS= read -r entry; do
    rel="${entry#./}"
    hash=$(shasum -a 256 -- "$rel" | awk '{print $1}')
    printf '%s  %s\n' "$hash" "$rel"
  done
) > "${DEST}.sha256"

count=$(find "$DEST" -type f | wc -l | tr -d ' ')
digest=$(shasum -a 256 "${DEST}.sha256" | awk '{print $1}')
echo "corpus: $count files -> $DEST"
echo "manifest: ${DEST}.sha256"
echo "manifest sha256: $digest"
