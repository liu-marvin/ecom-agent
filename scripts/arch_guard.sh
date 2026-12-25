#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/server"

echo "[arch_guard] 运行架构与防漂移守护测试..."
cargo test --test arch_guard
