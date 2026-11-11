import re

with open("/Users/marvin/Downloads/Товары из Китая — OZON.html", "r", encoding="utf-8") as f:
    html = f.read()

# 查找maozierp-ui
maozi_match = re.search(r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>', html, re.DOTALL)
if not maozi_match:
    print("未找到maozierp-ui")
    exit()

maozi_content = maozi_match.group(1)
print(f"maozierp-ui内容长度: {len(maozi_content)}")

# 查找template
template_match = re.search(r'<template[^>]*shadowrootmode="open"[^>]*>(.*?)</template>', maozi_content, re.DOTALL)
if not template_match:
    print("未找到template")
    exit()

template_content = template_match.group(1)
print(f"template内容长度: {len(template_content)}")

# 查找包含"类目："的div
idx = template_content.find('类目：')
if idx >= 0:
    # 打印类目周围的HTML结构（前后500字符）
    start = max(0, idx - 200)
    end = min(len(template_content), idx + 500)
    print(f"\n=== 类目周围HTML (位置{start}-{end}) ===")
    print(template_content[start:end])
else:
    print("\n未找到'类目：'文本")
    # 搜索其他ERP字段
    for keyword in ['rFBS', 'SKU', '月销量', '长宽高']:
        idx2 = template_content.find(keyword)
        if idx2 >= 0:
            print(f"找到 '{keyword}' 在位置 {idx2}")
            print(template_content[max(0,idx2-100):idx2+200])
            break
