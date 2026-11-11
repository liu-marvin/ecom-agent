#!/usr/bin/env python3
"""检查Ozon页面实际链接格式"""
import re
from pathlib import Path

html = Path("/Users/marvin/Downloads/Товары из Китая — OZON.html").read_text(encoding='utf-8')

# 查找所有包含product的链接
links = re.findall(r'href="([^"]*product[^"]*)"', html)
print(f"找到 {len(links)} 个包含product的链接:")
for link in links[:10]:
    print(f"  {link}")

# 查找tile-root附近的链接
tile_sections = re.findall(r'(tile-root[^}]{0,2000})', html, re.DOTALL)
print(f"\n找到 {len(tile_sections)} 个tile-root区域")
if tile_sections:
    # 在第一个tile-root区域中查找链接
    first_tile = tile_sections[0]
    tile_links = re.findall(r'href="([^"]+)"', first_tile)
    print(f"第一个tile-root区域中的链接:")
    for link in tile_links[:5]:
        print(f"  {link}")
