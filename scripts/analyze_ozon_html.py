#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""分析Ozon HTML文件，找出ERP数据和商品标题的正确位置"""

import re
from html.parser import HTMLParser

# 读取HTML文件
with open("/Users/marvin/Downloads/Товары из Китая — OZON.html", "r", encoding="utf-8") as f:
    html = f.read()

print(f"HTML总长度: {len(html)} 字符\n")

# 1. 查找maozierp-ui的完整结构
print("=" * 80)
print("1. 分析 Maozi ERP 插件结构")
print("=" * 80)

maozi_match = re.search(r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>', html, re.DOTALL)
if maozi_match:
    maozi_content = maozi_match.group(1)
    print(f"✓ 找到 maozierp-ui，内容长度: {len(maozi_content)} 字符")
    
    # 查找template标签
    template_match = re.search(r'<template[^>]*shadowrootmode="open"[^>]*>(.*?)</template>', maozi_content, re.DOTALL)
    if template_match:
        template_content = template_match.group(1)
        print(f"✓ 找到 template，内容长度: {len(template_content)} 字符")
        
        # 查找包含"类目："的div
        category_pattern = r'<div[^>]*>\s*<span[^>]*>类目：</span>\s*<span[^>]*>(.*?)</span>'
        category_matches = re.findall(category_pattern, template_content, re.DOTALL)
        print(f"✓ 找到 {len(category_matches)} 个类目字段")
        if category_matches:
            print(f"  示例类目: {category_matches[0][:100]}")
        
        # 查找所有label-value对
        print("\n查找所有 label-value 对:")
        label_value_pattern = r'<div[^>]*>\s*<span[^>]*>([^<]+：)</span>\s*<span[^>]*>(.*?)</span>'
        label_value_matches = re.findall(label_value_pattern, template_content, re.DOTALL)
        print(f"✓ 找到 {len(label_value_matches)} 个 label-value 对")
        for i, (label, value) in enumerate(label_value_matches[:10]):
            value_clean = re.sub(r'<[^>]+>', '', value).strip()[:80]
            print(f"  {i+1}. {label} -> {value_clean}")
    else:
        print("✗ 未找到 template 标签")
        
    # 检查是否有其他结构
    if '<div style="display: flex; flex-direction: column;' in template_content:
        print("\n✓ 找到数据容器: <div style=\"display: flex; flex-direction: column;\">")
else:
    print("✗ 未找到 maozierp-ui 标签")

# 2. 查找商品标题的结构
print("\n" + "=" * 80)
print("2. 分析商品标题结构")
print("=" * 80)

# 查找产品链接
product_links = re.findall(r'<a[^>]*href="(/product/[^"]+)"[^>]*>(.*?)</a>', html, re.DOTALL)
print(f"✓ 找到 {len(product_links)} 个产品链接")

# 分析前5个产品的标题
for i, (url, link_content) in enumerate(product_links[:5]):
    # 提取SKU
    sku_match = re.search(r'-(\d+)/?$', url)
    sku = sku_match.group(1) if sku_match else "unknown"
    
    # 清理HTML标签
    text_content = re.sub(r'<[^>]+>', ' ', link_content)
    text_content = re.sub(r'\s+', ' ', text_content).strip()
    
    print(f"\n产品 {i+1} (SKU: {sku}):")
    print(f"  URL: {url[:80]}...")
    print(f"  原始内容长度: {len(link_content)} 字符")
    print(f"  文本内容: {text_content[:150]}")
    
    # 查找标题元素
    # 尝试多种选择器
    title_patterns = [
        (r'<span[^>]*class="[^"]*tile-title[^"]*"[^>]*>(.*?)</span>', "tile-title"),
        (r'<div[^>]*class="[^"]*title[^"]*"[^>]*>(.*?)</div>', "title div"),
        (r'<h[23][^>]*>(.*?)</h[23]>', "h2/h3"),
        (r'<span[^>]*>(.*?)</span>', "span"),
    ]
    
    for pattern, pattern_name in title_patterns:
        title_matches = re.findall(pattern, link_content, re.DOTALL)
        if title_matches:
            # 找到最长的文本作为标题
            titles = [(re.sub(r'<[^>]+>', '', t).strip(), len(t)) for t in title_matches]
            titles = [(t, l) for t, l in titles if len(t) > 10]  # 过滤掉太短的
            if titles:
                best_title = max(titles, key=lambda x: x[1])
                print(f"  ✓ 从 {pattern_name} 提取到标题: {best_title[0][:100]}")
                break

print("\n" + "=" * 80)
print("3. 分析产品卡片容器")
print("=" * 80)

# 查找产品卡片容器
card_patterns = [
    (r'data-widget="cardWrapper"', "data-widget='cardWrapper'"),
    (r'class="[^"]*tile-root[^"]*"', "tile-root"),
    (r'class="[^"]*searchItem[^"]*"', "searchItem"),
]

for pattern, pattern_name in card_patterns:
    matches = re.findall(pattern, html)
    print(f"✓ 找到 {len(matches)} 个 {pattern_name} 容器")

# 查找第一个完整的产品卡片
first_card_match = re.search(r'<div[^>]*data-widget="cardWrapper"[^>]*>(.*?)</div>\s*</div>\s*</div>', html, re.DOTALL)
if first_card_match:
    card_html = first_card_match.group(1)
    print(f"\n✓ 第一个产品卡片内容长度: {len(card_html)} 字符")
    
    # 提取卡片中的所有文本
    card_text = re.sub(r'<[^>]+>', ' ', card_html)
    card_text = re.sub(r'\s+', ' ', card_text).strip()
    print(f"  卡片文本: {card_text[:200]}")

print("\n" + "=" * 80)
print("分析完成")
print("=" * 80)
