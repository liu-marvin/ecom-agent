#!/bin/bash
# AI选品工具 - 自动构建 + 签名脚本
# 解决 macOS Gatekeeper 拦截问题（com.apple.provenance / quarantine）
#
# 注意：本脚本只编译 Tauri 壳，不编译 Rust 后端。改过 server/src 后须先同步二进制：
#   cd server && cargo build --release --bin ai-tool-server && cd ..
#   cp server/target/release/ai-tool-server src-tauri/resources/
# 完整打包（含后端编译）请用 build-app.sh。
#
# 注意：本脚本直接使用 src-tauri/resources 里的现有资源，不会刷新前端 dist / 后端二进制。
# 改过前端或后端后，务必先执行 bash deploy_fast.sh（会刷新 resources、同步到
# /Applications/AI选品工具.app 并重签名），否则会把旧资源打进新包，且用户实际运行的
# /Applications 旧 app 不会被替换，出现「代码修了但 app 没变」的假象。

set -euo pipefail

APP_NAME="AI选品工具"
TAURI_DIR="src-tauri"
APP_DIR="${TAURI_DIR}/target/release/bundle/macos"
APP_PATH="${APP_DIR}/${APP_NAME}.app"

echo "========================================="
echo "  AI选品工具 - 构建 + 签名"
echo "========================================="

# 1. 构建前端（如果需要）
echo "[1/5] 构建前端..."
if [ -f "frontend/package.json" ]; then
    cd frontend
    npm run build
    cd ..
fi

# 2. 刷新打包资源里的 data/（完整脚本 build-app.sh 会做，快速路径原来漏了）
# bundle 内 app.db 是类目树等种子数据的唯一来源；不刷新会把上一次的旧库带进新包。
echo "[2/5] 刷新打包资源 data/ ..."
if [ -d "server/data" ]; then
    mkdir -p "${TAURI_DIR}/resources"
    rm -rf "${TAURI_DIR}/resources/data"
    cp -R "server/data" "${TAURI_DIR}/resources/data"
    echo "  ✓ 已刷新 ${TAURI_DIR}/resources/data"
else
    echo "  ! 未找到 server/data，跳过（保留现有资源）"
fi

# 3. 构建 Tauri 应用
echo "[3/5] 构建 Tauri 应用..."
cd "${TAURI_DIR}"
cargo tauri build --release
cd ..

# 4. Ad-hoc 签名（清除 com.apple.provenance）
echo "[4/5] Ad-hoc 签名应用..."
if [ -d "${APP_PATH}" ]; then
    codesign --force --deep --sign - "${APP_PATH}"
    echo "  ✓ 签名完成: ${APP_PATH}"
else
    echo "   应用未找到: ${APP_PATH}"
    exit 1
fi

# 5. 清除隔离属性
echo "[5/5] 清除隔离属性..."
xattr -cr "${APP_PATH}" 2>/dev/null || true
echo "  ✓ 隔离属性已清除"

echo ""
echo "========================================="
echo "  构建完成！"
echo "  应用位置: ${APP_PATH}"
echo "========================================="
echo ""
echo "运行方式："
echo "  open \"${APP_PATH}\""
echo ""
echo "[WARN] 若 /Applications/AI选品工具.app 存在，还需执行 bash deploy_fast.sh 同步并签名，"
echo "       否则用户运行的仍是旧 app（代码修了但 app 没变）；改完资源后重新打开 app 才生效。"
echo ""
