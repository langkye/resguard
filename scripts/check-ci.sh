#!/usr/bin/env bash
# CI 必须跑到的命令，一样都不能少。清单与各子计划「完成标准」里本地要跑的检查是同一份。
set -euo pipefail
cd "$(dirname "$0")/.."
workflow=.github/workflows/ci.yml

while IFS= read -r command; do
  if ! grep -qF -- "$command" "$workflow"; then
    echo "CI 里缺这一条：$command"
    exit 1
  fi
done <<'PLAN'
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs web/test/page.test.mjs
bash scripts/build-static.test.sh
bash scripts/build-static.sh
cargo test --release -p resguard --test e2e -- --ignored --nocapture
cargo llvm-cov --workspace --fail-under-lines 80
PLAN
echo "CI 工作流该有的步骤都在"
