#!/usr/bin/env bash
# build-static.sh 的试跑测试：--dry-run 只打印命令，不需要工具链。
set -euo pipefail
cd "$(dirname "$0")/.."

expected=$(cat <<'PLAN'
+ rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
+ mkdir -p dist
+ cargo zigbuild --release --target x86_64-unknown-linux-musl
+ install -m 755 target/x86_64-unknown-linux-musl/release/resguard dist/resguard-linux-amd64
+ cargo zigbuild --release --target aarch64-unknown-linux-musl
+ install -m 755 target/aarch64-unknown-linux-musl/release/resguard dist/resguard-linux-arm64
+ install -m 644 packaging/resguard.service dist/resguard.service
PLAN
)
actual="$(bash scripts/build-static.sh --dry-run)"
if [ "$actual" != "$expected" ]; then
  echo "试跑输出与预期不符（< 预期，> 实际）："
  diff <(echo "$expected") <(echo "$actual") || true
  exit 1
fi

# 试跑不留痕迹
[ ! -e dist ]
# 不认识的参数：退出码 2
if bash scripts/build-static.sh --nonsense >/dev/null 2>&1; then
  echo "不认识的参数应该以退出码 2 结束"
  exit 1
fi
echo "build-static.sh：通过"
