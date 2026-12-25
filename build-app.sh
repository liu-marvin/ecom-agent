#!/bin/bash
# AI 选品工具 - 完整打包脚本
# 功能：将 Rust 后端、Electron 驱动、毛子 ERP 插件打包成 macOS .app 应用

set -e  # 遇到错误立即退出

# 颜色输出
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

log_info() {
    echo -e "${GREEN}[INFO]${NC} $1"
}

log_warn() {
    echo -e "${YELLOW}[WARN]${NC} $1"
}

log_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

# 项目根目录
PROJECT_ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$PROJECT_ROOT"

log_info "开始打包 AI 选品工具..."
log_info "项目根目录: $PROJECT_ROOT"

# 步骤 1: 检查依赖
log_info "步骤 1/7: 检查依赖..."

if ! command -v cargo &> /dev/null; then
    log_error "未找到 cargo，请先安装 Rust"
    exit 1
fi

if ! command -v npm &> /dev/null; then
    log_error "未找到 npm，请先安装 Node.js"
    exit 1
fi

if ! command -v npx &> /dev/null; then
    log_error "未找到 npx，请确认 Node.js 安装完整"
    exit 1
fi

log_info "✓ 依赖检查通过"

# 步骤 2: 构建前端
log_info "步骤 2/7: 构建前端..."

if [ -d "frontend" ]; then
    cd frontend
    npm install
    npm run build
    cd "$PROJECT_ROOT"
    log_info "✓ 前端构建完成"
else
    log_warn "frontend 目录不存在，跳过前端构建"
fi

# 步骤 3: 编译 Rust 后端
log_info "步骤 3/7: 编译 Rust 后端..."

cd server
cargo build --release
cd "$PROJECT_ROOT"

# 复制后端二进制、数据目录和前端 dist 到 Tauri 资源目录
mkdir -p src-tauri/resources
# COPYFILE_DISABLE=1：禁止 macOS cp 生成 ._* AppleDouble 伴生文件，避免污染 app 签名封印
COPYFILE_DISABLE=1 cp -f server/target/release/ai-tool-server src-tauri/resources/ai-tool-server
chmod 755 src-tauri/resources/ai-tool-server

# 复制 data 目录（先清理旧的，避免嵌套 data/data/）
rm -rf src-tauri/resources/data
COPYFILE_DISABLE=1 cp -r server/data src-tauri/resources/data

# [M8-T2] 不再把 server/shared 拷贝到 resources/server。
# 原因：6 个生产探针已由 Rust 侧 include_str! 编译期内联
# （server/src/collectors.rs:144,159,470 与 server/src/source_collector.rs:49,53,63），
# 运行期无文件缺失风险；Electron 即将退役，其运行期路径依赖随之取消。
# 扩展侧如仍需共享脚本，由扩展的独立构建步骤按需拷贝（决策点 4），不在此统一拷贝。
rm -rf src-tauri/resources/server

# 打包前端 dist 到 resources/frontend/dist
# 先整体删除目标 frontend/（含 dist/assets 里的旧 hash bundle），再整目录复制：
# 只删 frontend/，绝不删 resources/ 下 data/、maozi-plugin-* 等其它资源。
# 复制后做文件清单比对，防止残留旧 JS 或漏文件导致「代码修了但 app 没变」。
STAGE_DIST="src-tauri/resources/frontend/dist"
rm -rf src-tauri/resources/frontend || { log_error "无法清空 src-tauri/resources/frontend（旧 bundle 清理失败）"; exit 1; }
mkdir -p "$STAGE_DIST" || { log_error "无法创建 $STAGE_DIST"; exit 1; }
COPYFILE_DISABLE=1 cp -R frontend/dist/. "$STAGE_DIST/" || { log_error "复制前端 dist 失败：frontend/dist -> $STAGE_DIST"; exit 1; }
SRC_LIST="$(cd frontend/dist && find . -type f ! -name '.DS_Store' ! -name '._*' -print | LC_ALL=C sort)"
DST_LIST="$(cd "$STAGE_DIST" && find . -type f ! -name '.DS_Store' ! -name '._*' -print | LC_ALL=C sort)"
if [ "$SRC_LIST" != "$DST_LIST" ]; then
    log_error "前端 dist 同步校验失败：$STAGE_DIST 与 frontend/dist 文件清单不一致（可能残留旧 assets）"
    printf '%s\n' "$SRC_LIST" >&2
    printf '%s\n' "$DST_LIST" >&2
    exit 1
fi
log_info "✓ 前端 dist 已同步（已清空旧 assets，共 $(printf '%s\n' "$SRC_LIST" | wc -l | tr -d ' ') 个文件）"

log_info "✓ Rust 后端编译完成（含 data 目录和前端 dist）"

# 步骤 4: Electron 应用（已退役 — 反向控制链路移除，electron-app 已归档至 archived/）
# M7-T5：electron-app 不再参与构建。WebView 宿主由 Tauri+frontend 承载，扩展仅作 M5 采集源。
# 原 npm install / cp -r electron-app / codesign / provenance 清除等逻辑全部移除。

# 步骤 5: 准备毛子 ERP 插件
log_info "步骤 5/7: 准备毛子 ERP 插件..."

PLUGIN_SOURCE="$PROJECT_ROOT/maozi-plugin-3.0.9"
PLUGIN_DEST="src-tauri/resources/maozi-plugin-3.0.9"

if [ -d "$PLUGIN_SOURCE" ]; then
    rm -rf "$PLUGIN_DEST"
    cp -r "$PLUGIN_SOURCE" "$PLUGIN_DEST"
    log_info "✓ 毛子 ERP 插件复制完成"
else
    log_error "毛子 ERP 插件源路径不存在: $PLUGIN_SOURCE"
    exit 1
fi

# 步骤 6: 生成应用图标
log_info "步骤 6/7: 生成应用图标..."

LOGO_PATH="$PROJECT_ROOT/logo.png"
if [ -f "$LOGO_PATH" ]; then
    mkdir -p src-tauri/icons
    
    # 使用 Python 和 Pillow 生成各种尺寸的图标
    # 用绝对路径调用 managed python venv（带 Pillow），避免 PATH 里 python3 缺依赖
    PYTHON_BIN="/Users/marvin/.workbuddy/binaries/python/envs/default/bin/python3"
    if [ ! -x "$PYTHON_BIN" ]; then
        PYTHON_BIN="python3"  # 兜底
    fi
    "$PYTHON_BIN" << 'PYTHON_SCRIPT' || log_warn "Pillow 图标生成失败，继续 Tauri 打包（图标非关键路径）"
from PIL import Image

logo = Image.open('logo.png')
if logo.mode != 'RGBA':
    logo = logo.convert('RGBA')

# 生成 PNG 图标
sizes = [(32, '32x32.png'), (128, '128x128.png'), (256, 'icon_256.png')]
for size, filename in sizes:
    img = logo.resize((size, size), Image.LANCZOS)
    img.save(f'src-tauri/icons/{filename}', 'PNG')

# 生成 macOS iconset
import os
os.makedirs('src-tauri/icons/icon.iconset', exist_ok=True)

iconset_sizes = [
    (16, 'icon_16x16.png'),
    (32, 'icon_16x16@2x.png'),
    (32, 'icon_32x32.png'),
    (64, 'icon_32x32@2x.png'),
    (128, 'icon_128x128.png'),
    (256, 'icon_128x128@2x.png'),
    (256, 'icon_256x256.png'),
    (512, 'icon_256x256@2x.png'),
    (512, 'icon_512x512.png'),
    (1024, 'icon_512x512@2x.png'),
]

for size, filename in iconset_sizes:
    img = logo.resize((size, size), Image.LANCZOS)
    img.save(f'src-tauri/icons/icon.iconset/{filename}', 'PNG')

print('✓ 图标文件已生成')
PYTHON_SCRIPT
    
    # 使用 iconutil 生成 ICNS
    cd src-tauri/icons
    iconutil -c icns icon.iconset -o icon.icns
    rm -rf icon.iconset
    cd "$PROJECT_ROOT"
    
    log_info "✓ 应用图标已生成"
else
    log_warn "Logo 文件不存在: $LOGO_PATH"
    log_warn "跳过图标生成，使用现有图标（如果有）"
fi

# 步骤 7: 执行 Tauri 打包
log_info "步骤 7/7: 执行 Tauri 打包..."

cd src-tauri
cargo tauri build

cd "$PROJECT_ROOT"

# 步骤 8: 隔离属性清理（ad-hoc 无证书方案）
# 说明：本构建环境无 Apple Developer ID 证书，只能 ad-hoc / 不签名。
# Electron.app 是扁平 framework 布局，macOS Tahoe 26 下 `codesign --deep` 会因
# "ambiguous (could be app or framework)" 在 Electron Framework.framework 上失败；
# 而 @electron/osx-sign 又强制要求真实证书（不支持 ad-hoc）。
# 故采用稳妥方案：保留 Electron.app 的 npm 原始签名（运行时 AMFI 可识别，
# 不重签即不被破坏），仅清除 .app 的隔离属性（provenance / quarantine），
# 使双击时可经【系统设置 → 隐私与安全性 → 仍要打开】绕过 Gatekeeper
# （ad-hoc 无证书分发的正常现象，非应用缺陷）。
log_info "清理 .app 隔离属性（保留 Electron.app 原始签名，避免 Tahoe 26 重签破坏）..."

APP_BUNDLE="src-tauri/target/release/bundle/macos/AI选品工具.app"
if [ -d "$APP_BUNDLE" ]; then
    xattr -dr com.apple.provenance "$APP_BUNDLE" 2>/dev/null || true
    xattr -dr com.apple.quarantine "$APP_BUNDLE" 2>/dev/null || true
    log_info "✓ 隔离属性已清理（双击若提示『无法验证开发者』，请前往 系统设置 → 隐私与安全性 → 点击『仍要打开』）"
else
    log_warn "未找到应用 bundle，跳过隔离属性清理"
fi

# 打包完成
log_info "========================================="
log_info "打包完成！"
log_info "========================================="
log_info "应用位置: src-tauri/target/release/bundle/macos/AI选品工具.app"
log_info ""
log_info "使用方法："
log_info "1. 双击 AI选品工具.app 启动应用"
log_info "2. 或拖到 /Applications 目录安装"
log_info ""
log_info "注意事项："
log_info "- 首次运行可能需要在系统偏好设置中允许打开"
log_info "- 应用包含 Rust 后端、Tauri 壳与毛子 ERP 插件"
log_info ""
log_warn "========================================="
log_warn "重要：本脚本只重新生成 src-tauri/target/release/bundle/macos/AI选品工具.app"
log_warn "它不会替换 /Applications/AI选品工具.app（用户实际双击运行的那个）。"
log_warn "若不同步，会出现『代码修了但 app 没变』的假象。请紧接着执行："
log_warn "    bash deploy_fast.sh"
log_warn "该脚本会同步后端二进制 + 前端 dist 到 bundle app 与 /Applications app，"
log_warn "并对两者执行 codesign --force --deep --sign - 与 codesign -v 校验。"
log_warn "执行后请完全退出正在运行的 app，再重新打开。"
log_warn "========================================="
