#!/usr/bin/env bash
# 校验 third-party/patches 里的补丁是否与当前 vendored 源码保持一致。
# 用法: bash scripts/verify-patches.sh  (在 turboview 目录或任意目录执行均可)
set -euo pipefail

cd "$(dirname "$0")/.."

shopt -s nullglob
files=(third-party/patches/*.patch)
if [ ${#files[@]} -eq 0 ]; then
  echo "verify-patches: no patches found" >&2
  exit 1
fi

# git apply 在非 git 目录下也能工作，GitHub Windows runner 自带 git，优先使用。
if command -v git >/dev/null 2>&1; then
  if git apply -R --check "${files[@]}"; then
    echo "verify-patches: ${#files[@]} patch(es) verified (git apply)"
    exit 0
  fi
  echo "FAIL: vendored source does not match third-party/patches/*.patch" >&2
  exit 1
fi

if ! command -v patch >/dev/null 2>&1; then
  echo "verify-patches: neither git nor patch found, skipping" >&2
  exit 0
fi

for f in "${files[@]}"; do
  if patch -p1 -R --dry-run -f --silent < "$f" >/dev/null 2>&1; then
    echo "ok   $f (already applied)"
  else
    echo "FAIL $f: vendored source does not match patch" >&2
    exit 1
  fi
done
echo "verify-patches: ${#files[@]} patch(es) verified"