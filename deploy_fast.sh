#!/bin/bash
# 快路径部署（幂等）：把已编译的 Rust 后端二进制 + 前端 dist 同步到所有已存在的 app 实例。
#
# 覆盖目标（存在才处理，绝不写死成只有 bundle app）：
#   1) src-tauri/resources/                                    —— 下次 cargo tauri build 的输入
#   2) src-tauri/target/release/bundle/macos/AI选品工具.app     —— 上一次打包产物
#   3) /Applications/AI选品工具.app                             —— 用户实际双击运行的 app ★
# 追加额外目标：EXTRA_APP="/path/to/xxx.app" bash deploy_fast.sh
#
# 关键点：
#   - 复制前端 dist 前先删掉整个目标 .../frontend/dist（含 assets/），再整目录复制，
#     否则 Vite 旧 hash 的 index-*.js 会残留，造成「代码修了但 app 没变」的假象。
#   - 只清 frontend/dist，绝不删 .../resources 下其它内容（data/、maozi-plugin-* 等）。
#   - 每个 app 只要内容被改动，就重新 ad-hoc 签名并 codesign -v 校验；失败立即报错退出。
#   - 后端二进制用「临时文件 + mv」原子替换，避免覆盖正在运行的 ai-tool-server 造成崩溃。
#   - 复制后逐个目标做文件清单校验，保证镜像与源完全一致（无旧 bundle、无缺文件）。
#
# 前置条件（本脚本不负责构建、不启动/重启 app）：
#   cd frontend && npm run build
#   cd server   && cargo build --release --bin ai-tool-server
#
# 本脚本只做文件同步与签名校验；不编译、不启动、不重启 app。

set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
APP_NAME="AI选品工具.app"
SERVER_BIN="$ROOT/server/target/release/ai-tool-server"
SRC_DIST="$ROOT/frontend/dist"
STAGE_RES="$ROOT/src-tauri/resources"

BUNDLE_APP="$ROOT/src-tauri/target/release/bundle/macos/$APP_NAME"
INSTALLED_APP="/Applications/$APP_NAME"

log()  { printf '[deploy_fast] %s\n' "$*"; }
warn() { printf '[deploy_fast][WARN] %s\n' "$*" >&2; }
fail() { printf '[deploy_fast][ERROR] %s\n' "$*" >&2; exit 1; }

# ---------- 前置校验：缺什么就明确报什么 ----------
[ -f "$SERVER_BIN" ] || fail "未找到后端 release 二进制：$SERVER_BIN
  请先执行：cd server && cargo build --release --bin ai-tool-server"
[ -s "$SERVER_BIN" ] || fail "后端二进制为空（${SERVER_BIN}），请先重新编译 release 版本"
[ -d "$SRC_DIST" ] || fail "未找到前端构建产物：$SRC_DIST
  请先执行：cd frontend && npm run build"
[ -f "$SRC_DIST/index.html" ] || fail "前端 dist 缺少 index.html：${SRC_DIST}（构建可能未完成）"
[ -d "$SRC_DIST/assets" ] || fail "前端 dist 缺少 assets/：${SRC_DIST}（构建可能未完成）"
command -v codesign >/dev/null 2>&1 || fail "未找到 codesign；本脚本必须在 macOS 上运行"

SRC_FILE_COUNT="$(cd "$SRC_DIST" && find . -type f ! -name '.DS_Store' ! -name '._*' -print | wc -l | tr -d ' ')"
log "源产物：frontend/dist（$SRC_FILE_COUNT 个文件） / $SERVER_BIN"

if pgrep -x "ai-product-tool" >/dev/null 2>&1; then
  warn "检测到 AI选品工具 正在运行。同步完成后必须完全退出（Cmd+Q；必要时活动监视器强制退出 ai-product-tool / ai-tool-server）再重新打开，否则仍会加载旧代码。"
fi

# ---------- 同步原语 ----------
# 完整镜像前端 dist：先删掉目标 dist 整目录（含 assets/ 里的旧 hash bundle），
# 再整目录复制，最后做「相对路径文件清单」比对，确保没有残留也没有缺失。
sync_dist() {
  local dst="$1" a b
  mkdir -p "$(dirname "$dst")" || fail "无法创建目录：$(dirname "$dst")"
  rm -rf "$dst" || fail "无法清空目标前端目录（旧 bundle 清理失败）：$dst
  请检查权限/占用后重跑；本次未继续修改该目标。"
  mkdir -p "$dst" || fail "无法创建目标前端目录：$dst"
  # COPYFILE_DISABLE=1：禁止 macOS cp 生成 ._* AppleDouble 伴生文件，避免污染 app 签名封印
  COPYFILE_DISABLE=1 cp -R "$SRC_DIST/." "$dst/" || fail "复制前端 dist 失败：$SRC_DIST -> $dst"
  a="$(cd "$SRC_DIST" && find . -type f ! -name '.DS_Store' ! -name '._*' -print | LC_ALL=C sort)"
  b="$(cd "$dst"      && find . -type f ! -name '.DS_Store' ! -name '._*' -print | LC_ALL=C sort)"
  [ "$a" = "$b" ] || fail "前端 dist 镜像校验失败（可能残留旧 assets 或文件缺失）：$dst
  --- 期望文件清单 ---
$a
  --- 实际文件清单 ---
$b"
  cmp -s "$SRC_DIST/index.html" "$dst/index.html" || fail "index.html 内容不一致：$dst"
  log "  ✓ 前端 dist 已镜像（含 assets 清空，共 $(printf '%s\n' "$a" | wc -l | tr -d ' ') 个文件）：$dst"
}

# 原子替换后端二进制：临时文件 -> chmod -> mv -f，保证可执行位且不影响正在运行的旧 inode
sync_server_bin() {
  local dst="$1" tmp
  mkdir -p "$(dirname "$dst")" || fail "无法创建目录：$(dirname "$dst")"
  # 清理上次异常退出可能留下的临时文件（保证幂等、不留垃圾进签名封印）
  rm -f "${dst}.deploy_tmp."* 2>/dev/null || true
  tmp="$(mktemp "${dst}.deploy_tmp.XXXXXX")" || fail "无法创建临时文件：${dst}.deploy_tmp.XXXXXX"
  COPYFILE_DISABLE=1 cp -f "$SERVER_BIN" "$tmp" || { rm -f "$tmp"; fail "复制后端二进制失败：$SERVER_BIN -> $dst"; }
  chmod 755 "$tmp" || { rm -f "$tmp"; fail "设置可执行位失败：$tmp"; }
  mv -f "$tmp" "$dst" || { rm -f "$tmp"; fail "替换后端二进制失败：$dst"; }
  [ -x "$dst" ] || fail "后端二进制不可执行：$dst"
  cmp -s "$SERVER_BIN" "$dst" || fail "后端二进制内容校验失败：$dst"
  log "  ✓ 后端二进制已更新（可执行、内容一致）：$dst"
}

# ---------- 1) 打包输入目录：下次 cargo tauri build 会用到 ----------
log "[1/3] 更新打包输入：src-tauri/resources/ ..."
sync_server_bin "$STAGE_RES/ai-tool-server"
sync_dist "$STAGE_RES/frontend/dist"

# ---------- 2) 所有已存在的 app 实例 ----------
APP_TARGETS=("$BUNDLE_APP" "$INSTALLED_APP")
if [ -n "${EXTRA_APP:-}" ]; then
  APP_TARGETS+=("$EXTRA_APP")
fi

APP_COUNT=0
for APP in "${APP_TARGETS[@]}"; do
  if [ ! -d "$APP" ]; then
    log "[2/3] 跳过（不存在）：$APP"
    continue
  fi

  RES_DIR="$APP/Contents/Resources/resources"
  [ -d "$RES_DIR" ] || fail "app 资源目录布局不符合预期：$RES_DIR
  该 app 可能不是 Tauri 打包产物；为安全起见未做任何修改。"
  [ -w "$RES_DIR" ] || fail "无写权限：$RES_DIR
  请确认当前用户拥有 /Applications 里的 app，或以对应用户重新执行；本次未修改该 app。"

  log "[2/3] 同步 app：$APP"
  sync_server_bin "$RES_DIR/ai-tool-server"
  sync_dist "$RES_DIR/frontend/dist"

  # 兼容仍使用 BUNDLE_DIST 的旧包：仅在该目录已存在时刷新，不新建，避免制造无用目录
  if [ -d "$RES_DIR/BUNDLE_DIST" ]; then
    sync_dist "$RES_DIR/BUNDLE_DIST"
  fi

  # 顺序不能反：先清隔离属性，再签名；若签完再 xattr -cr 可能碰掉签名相关扩展属性
  xattr -cr "$APP" 2>/dev/null || true
  codesign --force --deep --sign - "$APP" || fail "ad-hoc 签名失败：$APP
  该 app 已处于「内容已改、签名未通过」状态，请勿启动，修复后重跑本脚本。"
  codesign -v "$APP" || fail "签名校验失败（codesign -v）：$APP
  该 app 已处于「内容已改、签名未通过」状态，请勿启动，修复后重跑本脚本。"
  log "  ✓ 签名校验通过（CODESIGN_OK）：$APP"
  APP_COUNT=$((APP_COUNT + 1))
done

# ---------- 3) 汇总与后续动作 ----------
log "=== 同步完成：已更新 $APP_COUNT 个 app 实例 ==="
if [ "$APP_COUNT" -eq 0 ]; then
  warn "没有任何 app 实例被更新，仅刷新了 src-tauri/resources；完整打包请执行：bash build-app.sh"
fi
log "下一步（务必执行）："
log "  1) 独立复核签名：codesign -v \"/Applications/$APP_NAME\""
log "  2) 完全退出正在运行的 AI选品工具（Cmd+Q；必要时强制退出 ai-product-tool / ai-tool-server）"
log "  3) 重新打开 /Applications/${APP_NAME}；若界面仍是旧版，清 WebView 缓存后再重启"
log "风险提示：只跑 build-app.sh 而不跑本脚本，/Applications 里的旧 app 不会被替换，会出现『代码修了但 app 没变』。"
