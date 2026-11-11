#!/usr/bin/env python3
"""检查1688页面属性结构"""
import re
from pathlib import Path

html = Path("/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html").read_text(encoding='utf-8')

# 查找重量相关行
lines = html.split('\n')
for i, line in enumerate(lines):
    if '重量' in line or '净重' in line or '毛重' in line:
        print(f"行 {i+1}: {line[:200]}")
        if i > 0:
            print(f"  上一行: {lines[i-1][:200]}")
        if i < len(lines) - 1:
            print(f"  下一行: {lines[i+1][:200]}")
        print()

# 查找属性相关的class
print("\n=== 查找属性相关class ===")
attr_classes = re.findall(r'class="([^"]*(?:attr|prop|spec)[^"]*)"', html)
unique_classes = list(set(attr_classes))[:20]
print(f"找到 {len(unique_classes)} 个唯一class:")
for cls in unique_classes:
    print(f"  {cls}")
