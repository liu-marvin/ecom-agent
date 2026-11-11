import re

with open("/Users/marvin/Downloads/Товары из Китая — OZON.html", "r", encoding="utf-8") as f:
    html = f.read()

# 查找maozierp-ui的完整内容（包括template内外的部分）
maozi_match = re.search(r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>', html, re.DOTALL)
maozi_content = maozi_match.group(1)

print(f"maozierp-ui总内容长度: {len(maozi_content)}")

# 分离template内容和template外的内容
template_match = re.search(r'<template[^>]*shadowrootmode="open"[^>]*>(.*?)</template>', maozi_content, re.DOTALL)

if template_match:
    template_content = template_match.group(1)
    # template外的内容 = 总内容 - template内容
    template_full = template_match.group(0)
    outside_template = maozi_content.replace(template_full, '')
    
    print(f"\ntemplate内容长度: {len(template_content)}")
    print(f"template外内容长度: {len(outside_template)}")
    
    # 检查template外是否有中文
    chinese_outside = re.findall(r'[\u4e00-\u9fff]', outside_template)
    print(f"template外中文字符数量: {len(chinese_outside)}")
    
    # 在template外查找ERP关键词
    keywords = ['类目', 'rFBS', 'FBP', 'SKU', '月销量', '长宽高', '重量', '品牌']
    print(f"\n=== 在template外查找关键词 ===")
    for kw in keywords:
        count = outside_template.count(kw)
        if count > 0:
            print(f"  ✓ 找到 '{kw}': {count}次")
            idx = outside_template.find(kw)
            print(f"    上下文: ...{outside_template[max(0,idx-80):idx+120]}...")
        else:
            print(f"  ✗ 未找到 '{kw}'")
    
    # 打印template外的前2000字符
    print(f"\n=== template外内容前2000字符 ===")
    print(outside_template[:2000])
else:
    print("未找到template")
