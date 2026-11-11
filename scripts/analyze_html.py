#!/usr/bin/env python3
"""分析Ozon和1688 HTML文件，提取关键数据结构"""
import re
import json

# ============ Ozon HTML分析 ============
print("=" * 60)
print("Ozon HTML 分析")
print("=" * 60)

with open('/Users/marvin/Downloads/Товары из Китая — OZON.html', 'r', encoding='utf-8') as f:
    html = f.read()

# 找到maozierp-ui标签
matches = list(re.finditer(r'<maozierp-ui[^>]*>', html))
print(f'找到 {len(matches)} 个 maozierp-ui 标签')

for i, m in enumerate(matches):
    start = m.start()
    # 找到对应的template shadowrootmode
    template_match = re.search(r'<template shadowrootmode="open">(.*?)</template>', html[start:start+2000000], re.DOTALL)
    if template_match:
        content = template_match.group(1)
        fields = {
            '类目': re.search(r'类目[：:]\s*([^<\n]+)', content),
            'rFBS佣金': re.search(r'rFBS佣金[：:]\s*([^<\n]+)', content),
            'FBP佣金': re.search(r'FBP佣金[：:]\s*([^<\n]+)', content),
            'SKU': re.search(r'SKU[：:]\s*(\d+)', content),
            '品牌': re.search(r'品牌[：:]\s*([^<\n]+)', content),
            '月销量': re.search(r'月销量[：:]\s*([^<\n]+)', content),
            '月销售额': re.search(r'月销售额[：:]\s*([^<\n]+)', content),
            '日销量': re.search(r'日销量[：:]\s*([^<\n]+)', content),
            '广告费占比': re.search(r'广告费占比[：:]\s*([^<\n]+)', content),
            '长宽高': re.search(r'长\s*宽\s*高[：:]\s*([^<\n]+)', content),
            '重量': re.search(r'重量[：:]\s*([^<\n]+)', content),
            '发货模式': re.search(r'发货模式[：:]\s*([^<\n]+)', content),
            '跟卖最低价': re.search(r'跟卖最低价[：:]\s*([^<\n]+)', content),
            '跟卖最高价': re.search(r'跟卖最高价[：:]\s*([^<\n]+)', content),
        }
        print(f'\n--- ERP数据 #{i+1} ---')
        for k, v in fields.items():
            if v:
                print(f'  {k}: {v.group(1).strip()}')
            else:
                print(f'  {k}: 未找到')
        
        # 打印前800字符看结构
        print(f'\n--- 模板内容前800字符 ---')
        print(content[:800])
        break

# ============ 1688 HTML分析 ============
print("\n" + "=" * 60)
print("1688 HTML 分析")
print("=" * 60)

with open('/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html', 'r', encoding='utf-8') as f:
    html1688 = f.read()

# 1. 标题
title_match = re.search(r'id="productTitle".*?<h1>(.*?)</h1>', html1688, re.DOTALL)
if title_match:
    print(f'标题: {title_match.group(1).strip()}')

# 2. 价格
price_match = re.search(r'<span class="currency">(\d+)</span><span class="currency">\.(\d+)</span>', html1688)
if price_match:
    print(f'新人价: ¥{price_match.group(1)}.{price_match.group(2)}')

# 3. 起批数量
moq_match = re.search(r'(\d+)件起批', html1688)
if moq_match:
    print(f'起批数量: {moq_match.group(1)}件')

# 4. 运费
freight_match = re.search(r'运费<b>¥(\d+)</b>', html1688)
if freight_match:
    print(f'运费: ¥{freight_match.group(1)}起')

# 5. 发货时效
delivery_match = re.search(r'现在付款，预计([^<]+)达', html1688)
if delivery_match:
    print(f'发货时效: {delivery_match.group(1).strip()}')

# 6. 重量表格
print('\n--- 商品件重尺表格 ---')
pack_section = re.search(r'id="productPackInfo".*?</div></div></div>', html1688, re.DOTALL)
if pack_section:
    rows = re.findall(r'<tr><td class="field-value">(.*?)</td><td class="field-value">(.*?)</td></tr>', pack_section.group())
    for row in rows:
        print(f'  规格: {row[0].strip()}, 重量: {row[1].strip()}g')

# 7. 尺寸图片URL
print('\n--- 尺寸图片 ---')
dim_img = 'https://cbu01.alicdn.com/img/ibank/O1CN019cWBYQ1J2li89nAVA_!!2222193340971-0-cib.jpg'
print(f'尺寸图URL: {dim_img}')
# 检查是否在HTML中
if dim_img in html1688:
    print('  ✓ 在HTML中找到')
else:
    print('  ✗ 未在HTML中找到')

# 8. 月销量
sales_match = re.search(r'<span>全网销量</span><span>([^<]+)</span>', html1688)
if sales_match:
    print(f'全网销量: {sales_match.group(1)}')

# 9. 库存
stock_match = re.search(r'库存(\d+)件', html1688)
if stock_match:
    print(f'库存: {stock_match.group(1)}件')
