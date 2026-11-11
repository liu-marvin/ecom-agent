import re

with open("/Users/marvin/Downloads/Товары из Китая — OZON.html", "r", encoding="utf-8") as f:
    html = f.read()

# 查找maozierp-ui的template内容
maozi_match = re.search(r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>', html, re.DOTALL)
maozi_content = maozi_match.group(1)

template_match = re.search(r'<template[^>]*shadowrootmode="open"[^>]*>(.*?)</template>', maozi_content, re.DOTALL)
template_content = template_match.group(1)

print(f"template内容长度: {len(template_content)}")

# 找到所有中文字符及其位置
chinese_chars = re.finditer(r'[\u4e00-\u9fff]+', template_content)
print(f"\n=== 中文字符位置 ===")
for i, match in enumerate(chinese_chars):
    if i < 20:  # 只显示前20个
        pos = match.start()
        text = match.group()
        context = template_content[max(0, pos-50):pos+len(text)+50]
        print(f"位置 {pos}: '{text}'")
        print(f"  上下文: ...{context}...")

# 检查template中是否包含div结构
print(f"\n=== 查找div结构 ===")
# 查找包含style属性的div
styled_divs = re.findall(r'<div[^>]*style="[^"]*"[^>]*>', template_content)
print(f"带style属性的div数量: {len(styled_divs)}")

# 查找包含span的div
div_with_span = re.findall(r'<div[^>]*>\s*<span', template_content)
print(f"包含span的div数量: {len(div_with_span)}")

# 打印template的中间部分（可能数据在中间）
mid_point = len(template_content) // 2
print(f"\n=== template中间部分（位置{mid_point-500}到{mid_point+500}）===")
print(template_content[mid_point-500:mid_point+500])

# 查找所有包含数字和百分号的内容（可能是佣金数据）
percentage_pattern = r'\d+%'
percentages = re.findall(percentage_pattern, template_content)
print(f"\n=== 找到的百分比数据 ===")
print(f"总数: {len(percentages)}")
if percentages:
    print(f"前20个: {percentages[:20]}")
