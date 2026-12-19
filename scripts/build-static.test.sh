#!/usr/bin/env bash
# build-static.sh 的试跑测试：--dry-run 只打印命令，不需要工具链。
set -euo pipefail
cd "$(dirname "$0")/.."

# 断言不过要说出原因：`set -e` 下的裸断言只会静默退出，看不出是哪一条没过。
fail() {
  echo "$*"
  exit 1
}

# dist/ 的内容指纹：文件清单，加上每个文件的校验和与大小。
dist_fingerprint() {
  {
    find dist | LC_ALL=C sort
    find dist -type f -exec cksum {} + | LC_ALL=C sort
  }
}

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

# 试跑不该留痕迹。真跑过构建之后 dist/ 本来就在：先记下它在不在、里面有什么。
dist_existed=false
fingerprint_before=
if [ -e dist ]; then
  dist_existed=true
  fingerprint_before=$(dist_fingerprint) || fail "读不到 dist/ 的内容指纹"
fi

actual="$(bash scripts/build-static.sh --dry-run)"
if [ "$actual" != "$expected" ]; then
  echo "试跑输出与预期不符（< 预期，> 实际）："
  diff <(echo "$expected") <(echo "$actual") || true
  exit 1
fi

# 试跑不留痕迹：原本没有的 dist/ 不能冒出来，原本有的内容要一字节不差。
if [ "$dist_existed" = false ] && [ -e dist ]; then
  fail "试跑留下了痕迹：原本没有的 dist/ 出现了"
fi
if [ "$dist_existed" = true ]; then
  [ -e dist ] || fail "试跑把原本存在的 dist/ 弄没了"
  fingerprint_after=$(dist_fingerprint) || fail "试跑之后读不到 dist/ 的内容指纹"
  if [ "$fingerprint_after" != "$fingerprint_before" ]; then
    echo "试跑改动了原本存在的 dist/（< 试跑前，> 试跑后）："
    diff <(echo "$fingerprint_before") <(echo "$fingerprint_after") || true
    exit 1
  fi
fi

# 不认识的参数：退出码 2
if bash scripts/build-static.sh --nonsense >/dev/null 2>&1; then
  echo "不认识的参数应该以退出码 2 结束"
  exit 1
fi
echo "build-static.sh：通过"
