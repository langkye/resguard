#!/bin/sh
# 开发期前台起 daemon，把输出落一份到 var/logs/daemon.log，方便翻看。
# 产品不写文件日志（已裁定）：这只在开发期用；IDE 里跑 daemon 直接看 Run 窗口。
set -e
cd "$(dirname "$0")/.."
mkdir -p var/logs
cargo run -p resguard -- daemon 2>&1 | tee var/logs/daemon.log
