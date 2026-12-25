#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export TMPDIR="${TMPDIR:-/tmp}"

FULL_MODE="${CI:-0}"
for arg in "$@"; do
  if [ "$arg" = "--full" ]; then
    FULL_MODE="1"
  fi
done

NET_FLAG=""
if [ -n "${CARGO_NET_OFFLINE:-}" ]; then
  NET_FLAG="$CARGO_NET_OFFLINE"
fi

run_clippy_new_crates() {
  local server_dir="$ROOT/server"
  cd "$server_dir"
  if cargo clippy --version >/dev/null 2>&1; then
    cargo clippy -p platform-spi -p selection-core -p selection-store $NET_FLAG --all-targets -- -D warnings
  elif cargo +nightly-2025-10-12-aarch64-apple-darwin clippy --version >/dev/null 2>&1; then
    cargo +nightly-2025-10-12-aarch64-apple-darwin clippy -p platform-spi -p selection-core -p selection-store $NET_FLAG --all-targets -- -D warnings
  elif [ "${CI:-0}" = "1" ]; then
    echo "[ERROR] CI 环境缺少 cargo-clippy" >&2
    exit 1
  else
    echo "[WARN] 当前默认工具链未安装 clippy，跳过新 Crate clippy 检查"
  fi
}

echo "=== [G1] Cargo Workspace 编译检查 ==="
(cd "$ROOT/server" && cargo check --workspace $NET_FLAG --all-targets)

echo "=== [G2] Rust fmt & 新 Crate clippy ==="
(cd "$ROOT/server" && cargo fmt -p platform-spi -p selection-core -p selection-store -- --check)
run_clippy_new_crates

echo "=== [G3] 依赖安全与冗余扫描 ==="
if command -v cargo-deny >/dev/null 2>&1; then
  (cd "$ROOT/server" && cargo deny check)
elif [ "${CI:-0}" = "1" ]; then
  echo "[ERROR] CI 环境缺少 cargo-deny（请安装：cargo install cargo-deny --locked）" >&2
  exit 1
else
  echo "[WARN] 未安装 cargo-deny，跳过 G3 deny 检查（推荐安装：cargo install cargo-deny --locked）"
fi

if command -v cargo-machete >/dev/null 2>&1; then
  (cd "$ROOT/server" && cargo machete)
elif [ "${CI:-0}" = "1" ]; then
  echo "[WARN] 未安装 cargo-machete / cargo-udeps"
else
  echo "[WARN] 未安装 cargo-machete，跳过未使用依赖扫描（推荐安装：cargo install cargo-machete --locked）"
fi

echo "=== [G4] 前端增量 TypeScript + Biome + 单测 + 构建 ==="
(cd "$ROOT/frontend" && npm run typecheck && npm run lint && npm run test:unit && npm run build)

echo "=== [G5] 后端库测试 + 架构守护（arch_guard） ==="
(cd "$ROOT/server" && cargo test --workspace $NET_FLAG --lib -- --test-threads=1)
(cd "$ROOT/server" && cargo test --test arch_guard $NET_FLAG)

if [ "$FULL_MODE" = "1" ]; then
  echo "=== [G5-FULL] 运行全量后端集成测试（含本地端口 mock 测试） ==="
  (cd "$ROOT/server" && cargo test --workspace $NET_FLAG --tests -- --test-threads=1)
else
  echo "[INFO] 如需运行包含本地 HTTP 端口绑定的全量集成测试，请执行：bash scripts/check_all.sh --full"
fi

echo "=== [ALL PASSED] 全部机械门禁校验通过 ==="
