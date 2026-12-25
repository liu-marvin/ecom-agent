#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

chmod +x "$ROOT/.githooks/pre-commit" "$ROOT/scripts/arch_guard.sh" "$ROOT/scripts/check_all.sh" "$ROOT/scripts/install-hooks.sh"
git config core.hooksPath .githooks

echo "已启用本仓库 Git Hooks：core.hooksPath = $(git config core.hooksPath)"
