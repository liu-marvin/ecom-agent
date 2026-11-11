#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
检查新的OZON HTML文件是否包含完整的ERP数据
"""

import re

html_file = "/Users/marvin/Downloads/Товары из Китая — OZON.html"

with open(html_file, 'r', encoding='utf-8') as f:
    html = f.read()

print(f"HTML文件大小: {len(html)} 字符")

# 查找maozierp-ui元素
maozi_pattern = r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>'
maozi_matches = re.findall(maozi_pattern, html, re.DOTALL)

print(f"\n找到 {len(maozi_matches)} 个 maozierp-ui 元素")

for i, content in enumerate(maozi_matches[:3]):  # 只检查前3个
    print(f"\n=== maozierp-ui #{i+1} ===")
    print(f"内容长度: {len(content)} 字符")
    
    # 检查是否包含关键ERP字段
    erp_fields = ['类目', 'rFBS佣金', 'FBP佣金', 'SKU', '品牌', '月销量', '月销售额', 
                  '月周转动态', '广告费占比', '长宽高', '重量', '发货模式']
    
    found_fields = []
    missing_fields = []
    
    for field in erp_fields:
        if field in content:
            found_fields.append(field)
        else:
            missing_fields.append(field)
    
    print(f"找到的字段 ({len(found_fields)}): {', '.join(found_fields)}")
    print(f"缺失的字段 ({len(missing_fields)}): {', '.join(missing_fields)}")
    
    # 检查template标签
    template_pattern = r'<template[^>]*shadowrootmode="open"[^>]*>(.*?)</template>'
    template_matches = re.findall(template_pattern, content, re.DOTALL)
    
    print(f"\n找到 {len(template_matches)} 个 template 标签")
    
    if template_matches:
        template_content = template_matches[0]
        print(f"Template内容长度: {len(template_content)} 字符")
        
        # 在template中查找ERP字段
        template_found = []
        template_missing = []
        
        for field in erp_fields:
            if field in template_content:
                template_found.append(field)
            else:
                template_missing.append(field)
        
        print(f"Template中找到的字段 ({len(template_found)}): {', '.join(template_found)}")
        print(f"Template中缺失的字段 ({len(template_missing)}): {', '.join(template_missing)}")
        
        # 如果找到了类目，提取示例
        if '类目' in template_content:
            category_pattern = r'<div[^>]*>\s*<span[^>]*>类目：</span>\s*<span[^>]*>(.*?)</span>'
            category_matches = re.findall(category_pattern, template_content, re.DOTALL)
            if category_matches:
                print(f"\n类目示例: {category_matches[0][:100]}")
        
        # 如果找到了rFBS佣金，提取示例
        if 'rFBS佣金' in template_content:
            rfbs_pattern = r'<div[^>]*>\s*<span[^>]*>rFBS佣金：</span>\s*<span[^>]*>(.*?)</span>'
            rfbs_matches = re.findall(rfbs_pattern, template_content, re.DOTALL)
            if rfbs_matches:
                print(f"rFBS佣金示例: {rfbs_matches[0][:200]}")
    
    # 检查是否有其他数据容器
    if not template_matches or len(template_found) == 0:
        print("\n检查是否在template外部有数据...")
        outside_template = content
        
        # 移除template部分
        if template_matches:
            outside_template = re.sub(template_pattern, '', content, flags=re.DOTALL)
        
        print(f"Template外部内容长度: {len(outside_template)} 字符")
        
        # 在外部查找ERP字段
        outside_found = []
        for field in erp_fields:
            if field in outside_template:
                outside_found.append(field)
        
        if outside_found:
            print(f"Template外部找到的字段 ({len(outside_found)}): {', '.join(outside_found)}")
            
            # 提取类目的示例结构
            if '类目' in outside_template:
                idx = outside_template.find('类目：')
                if idx != -1:
                    start = max(0, idx - 200)
                    end = min(len(outside_template), idx + 500)
                    print(f"\n类目周围HTML结构:\n{outside_template[start:end]}")

print("\n=== 总结 ===")
if len(maozi_matches) > 0 and len(found_fields) > 0:
    print("✓ HTML文件包含ERP数据")
else:
    print("✗ HTML文件未包含完整ERP数据")
