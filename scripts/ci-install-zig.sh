#!/usr/bin/env bash
# 给 CI 装 Zig：取官方发行包，按官方 index.json 里的 sha256 校验后解包，安装目录交给 GITHUB_PATH。
# 不用 mlugg/setup-zig（勘误 E-98）：它的 v1 不查 index.json，按旧规则 `zig-<os>-<arch>-<版本>`
# 自己拼文件名，官方兜底源又是 ziglang.org/builds。0.17.x 的发行包叫 `zig-<arch>-<os>-<版本>`、
# 放在 /download/<版本>/ 下，所以它取哪个源都是 404。
#
# 用法：ci-install-zig.sh <版本> <安装目录（绝对路径）>
# 需要：curl、jq、tar（认得 xz）、sha256sum。装完的 zig 在 <安装目录>/zig；
# 设了 GITHUB_PATH 就把安装目录追加进去，后面的步骤才找得到。
set -euo pipefail

INDEX_URL=https://ziglang.org/download/index.json

fail() {
  echo "$*" >&2
  exit 1
}

[ "$#" -eq 2 ] || fail "用法：$0 <版本> <安装目录（绝对路径）>"
version=$1
prefix=$2
case "$prefix" in
  /*) ;;
  *) fail "安装目录要写绝对路径：$prefix" ;;
esac
platform="$(uname -m)-$(uname -s | tr '[:upper:]' '[:lower:]')"

# ziglang.org 偶发 TLS 握手失败（实测遇到过 SSL_ERROR_SYSCALL），失败就重试几次
fetch() {
  curl -fsSL --retry 3 --retry-all-errors --connect-timeout 20 "$@"
}

index=$(fetch "$INDEX_URL") || fail "取不到官方 index.json：$INDEX_URL"
entry=$(jq -e --arg v "$version" --arg p "$platform" '.[$v][$p] // empty' <<<"$index") \
  || fail "官方 index.json 里没有 $version 的 $platform 发行包"
tarball_url=$(jq -r '.tarball' <<<"$entry")
expected=$(jq -r '.shasum' <<<"$entry")

archive="$prefix.tar.xz"
fetch -o "$archive" "$tarball_url" || fail "取不到发行包：$tarball_url"
echo "$expected  $archive" | sha256sum --check - \
  || fail "发行包的 sha256 与官方 index.json 对不上：$archive"

mkdir -p "$prefix"
tar -xJf "$archive" -C "$prefix" --strip-components=1
installed=$("$prefix/zig" version) || fail "解包出来的 zig 跑不起来：$prefix/zig"
[ "$installed" = "$version" ] || fail "解包出来的 zig 是 $installed，不是 $version"
[ -z "${GITHUB_PATH:-}" ] || echo "$prefix" >> "$GITHUB_PATH"
echo "Zig $installed 装在 $prefix"
