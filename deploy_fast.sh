#!/bin/bash
# 快路径部署：Rust 二进制 + 前端 dist 同步到已打包的 app（存在时）。
set -e
ROOT=/Users/marvin/Documents/ozon/ai-product-tool
APP="$ROOT/src-tauri/target/release/bundle/macos/AI选品工具.app"

cp "$ROOT/server/target/release/ai-tool-server" "$ROOT/src-tauri/resources/ai-tool-server"
echo "已更新 src-tauri/resources/ai-tool-server"

# 前端静态目录：server 的 static_dir() 取 <exe 同级>/frontend/dist，
# 历史脚本里的 BUNDLE_DIST 目录在当前打包布局中并不存在，会导致前端改动静默不生效。
SRC_DIST="$ROOT/frontend/dist"
DST_DIST="$ROOT/src-tauri/resources/frontend/dist"
mkdir -p "$DST_DIST"
rm -rf "$DST_DIST"
cp -R "$SRC_DIST" "$DST_DIST"
echo "已更新 $DST_DIST"

if [ -d "$APP" ]; then
  cp "$ROOT/server/target/release/ai-tool-server" "$APP/Contents/Resources/resources/ai-tool-server"
  APP_DIST="$APP/Contents/Resources/resources/frontend/dist"
  mkdir -p "$APP_DIST"
  rm -rf "$APP_DIST"
  cp -R "$SRC_DIST" "$APP_DIST"
  echo "已更新 $APP_DIST"
  # 兼容仍使用 BUNDLE_DIST 的旧包
  if [ -d "$APP/Contents/Resources/resources/BUNDLE_DIST" ]; then
    rm -rf "$APP/Contents/Resources/resources/BUNDLE_DIST"
    mkdir -p "$APP/Contents/Resources/resources/BUNDLE_DIST"
    cp -R "$SRC_DIST/." "$APP/Contents/Resources/resources/BUNDLE_DIST/"
  fi
  codesign --force --deep --sign - "$APP"
  codesign -v "$APP" && echo "CODESIGN_OK"
  echo "已更新 app bundle: $APP"
else
  echo "未找到已打包 app（$APP），仅更新了 resources；完整打包请跑 bash build-app.sh"
fi
