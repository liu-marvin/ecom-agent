import re

with open("/Users/marvin/Downloads/Товары из Китая — OZON.html", "r", encoding="utf-8") as f:
    html = f.read()

# 查找maozierp-ui
maozi_match = re.search(r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>', html, re.DOTALL)
maozi_content = maozi_match.group(1)

# 查找template
template_match = re.search(r'<template[^>]*shadowrootmode="open"[^>]*>(.*?)</template>', maozi_content, re.DOTALL)
template_content = template_match.group(1)

print(f"template内容长度: {len(template_content)}")

# 检查template中是否包含中文
chinese_chars = re.findall(r'[\u4e00-\u9fff]', template_content)
print(f"template中文字符数量: {len(chinese_chars)}")

# 检查是否包含ERP相关关键词
keywords = ['类目', 'rFBS', 'FBP', 'SKU', '月销量', '长宽高', '重量', '品牌']
for kw in keywords:
    count = template_content.count(kw)
    if count > 0:
        print(f"  ✓ 找到 '{kw}': {count}次")
        # 打印第一次出现的位置和上下文
        idx = template_content.find(kw)
        print(f"    位置: {idx}")
        print(f"    上下文: ...{template_content[max(0,idx-50):idx+100]}...")
    else:
        print(f"  ✗ 未找到 '{kw}'")

# 检查template的前1000字符
print(f"\n=== template前1000字符 ===")
print(template_content[:1000])

# 检查是否包含div和span结构
div_count = template_content.count('<div')
span_count = template_content.count('<span')
print(f"\n=== 结构统计 ===")
print(f"div标签数量: {div_count}")
print(f"span标签数量: {span_count}")
