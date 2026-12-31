#!/usr/bin/env bash
# 主程序应保持安全 Rust；FFI/平台适配的 unsafe 只允许出现在下列文件。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

if [[ ! -d turboview/src ]]; then
  echo "::error::turboview/src not found from $ROOT"
  exit 1
fi

allowed=(
  "turboview/src/archive.rs"
  "turboview/src/scanner.rs"
  "turboview/src/task.rs"
  "turboview/src/turbo.rs"
  "turboview/src/webp_native.rs"
  "turboview/src/wic.rs"
  "turboview/src/win32.rs"
)

bad=0
files=$(grep -RIlE '\bunsafe\b' turboview/src --include='*.rs' | sort || true)
for file in $files; do
  ok=0
  for a in "${allowed[@]}"; do
    if [[ "$file" == "$a" ]]; then ok=1; break; fi
  done
  if [[ $ok -eq 0 ]]; then
    echo "::error::unsafe usage outside allowed platform/FFI boundary: $file"
    bad=1
  fi
done

if [[ $bad -ne 0 ]]; then
  echo "Move platform/FFI unsafe into win32.rs, wic.rs, turbo.rs, webp_native.rs, scanner.rs, archive.rs or task.rs."
  exit 1
fi
count=$(printf '%s\n' "$files" | grep -c . || true)
echo "unsafe boundary check passed ($count allowed files use unsafe)"
