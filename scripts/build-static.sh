#!/usr/bin/env bash
# 静态构建（架构说明 §9）：两个 musl target，cargo zigbuild 出全静态二进制。
# 产物放 dist/：resguard-linux-amd64、resguard-linux-arm64、resguard.service（总览 D-21）。
set -euo pipefail

cd "$(dirname "$0")/.."

targets=(x86_64-unknown-linux-musl aarch64-unknown-linux-musl)
names=(resguard-linux-amd64 resguard-linux-arm64)

dry_run=false
case "${1:-}" in
  --dry-run) dry_run=true ;;
  "") ;;
  *) echo "用法：$0 [--dry-run]（--dry-run 只打印命令）" >&2; exit 2 ;;
esac

# 试跑时只打印命令；真跑时执行。
run() {
  echo "+ $*"
  "$dry_run" || "$@"
}

run rustup target add "${targets[@]}"
run mkdir -p dist
for i in "${!targets[@]}"; do
  run cargo zigbuild --release --target "${targets[$i]}"
  run install -m 755 "target/${targets[$i]}/release/resguard" "dist/${names[$i]}"
done
run install -m 644 packaging/resguard.service dist/resguard.service
