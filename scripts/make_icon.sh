#!/bin/bash
# 渲染 macOS 风格应用图标：从 SVG 源生成全套尺寸 PNG + icns
# 用法：bash scripts/make_icon.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/scripts/icon_macos.svg"
ICONS="$ROOT/src-tauri/icons"
TMP="$(mktemp -d)"
ICONSET="$TMP/ozon.iconset"

echo "源文件: $SRC"
echo "输出目录: $ICONS"

mkdir -p "$ICONSET"

# 名称:边长(px) —— 使用普通数组以兼容 macOS 自带 bash 3.2
entries=(
  "icon_16x16:16"
  "icon_16x16@2x:32"
  "icon_32x32:32"
  "icon_32x32@2x:64"
  "icon_128x128:128"
  "icon_128x128@2x:256"
  "icon_256x256:256"
  "icon_256x256@2x:512"
  "icon_512x512:512"
  "icon_512x512@2x:1024"
)

for e in "${entries[@]}"; do
  name="${e%%:*}"
  px="${e##*:}"
  rsvg-convert -w "$px" -h "$px" "$SRC" -o "$ICONSET/${name}.png"
done

# 生成 icns
iconutil --convert icns --output "$TMP/icon.icns" "$ICONSET"

# 复制到项目图标目录
mkdir -p "$ICONS"
cp "$ICONSET/icon_32x32.png"      "$ICONS/32x32.png"
cp "$ICONSET/icon_32x32@2x.png"   "$ICONS/32x32@2x.png"
cp "$ICONSET/icon_128x128.png"    "$ICONS/128x128.png"
cp "$ICONSET/icon_256x256.png"    "$ICONS/icon_256.png"
cp "$TMP/icon.icns"               "$ICONS/icon.icns"

echo "已生成:"
ls -la "$ICONS"
echo "临时文件在: $TMP (可手动清理)"
