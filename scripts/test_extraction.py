#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
验证Ozon和1688页面的数据提取逻辑
"""
import re
import json

def test_ozon_extraction():
    """测试Ozon页面的产品数据和毛子ERP插件数据提取"""
    print("=" * 60)
    print("测试1: Ozon商品列表页面数据提取")
    print("=" * 60)
    
    with open('/Users/marvin/Downloads/Товары из Китая — OZON.html', 'r', encoding='utf-8') as f:
        html = f.read()
    
    # 1. 检查商品链接
    product_links = re.findall(r'href="(https://www\.ozon\.ru/product/[^"]+)"', html)
    print(f"\n✓ 找到 {len(product_links)} 个商品链接")
    if product_links:
        print(f"  示例链接: {product_links[0]}")
    
    # 2. 检查毛子ERP插件DOM
    maozi_elements = re.findall(r'<maozierp-ui[^>]*>', html)
    print(f"\n✓ 找到 {len(maozi_elements)} 个毛子ERP插件元素")
    
    # 3. 检查插件数据属性
    data_nz_widget = re.findall(r'data-nz-widget="([^"]+)"', html)
    data_sku = re.findall(r'data-sku="([^"]+)"', html)
    print(f"\n✓ data-nz-widget属性: {len(data_nz_widget)} 个")
    print(f"✓ data-sku属性: {len(data_sku)} 个")
    
    # 4. 检查ERP面板内容
    erp_panel = re.search(r'<maozierp-ui[^>]*>(.*?)</maozierp-ui>', html, re.DOTALL)
    if erp_panel:
        panel_content = erp_panel.group(1)
        print(f"\n✓ ERP面板内容长度: {len(panel_content)} 字符")
        
        # 检查关键字段
        fields = ['类目', '佣金', '月销', '销售额', '周转', '广告', '尺寸', '重量']
        for field in fields:
            if field in panel_content:
                print(f"  ✓ 包含字段: {field}")
    
    # 5. 检查Shadow DOM
    shadow_root = 'data-wxt-shadow-root' in html
    print(f"\n✓ Shadow DOM支持: {shadow_root}")
    
    return len(product_links) > 0 and len(maozi_elements) > 0


def test_1688_extraction():
    """测试1688详情页面的数据提取"""
    print("\n" + "=" * 60)
    print("测试2: 1688产品详情页面数据提取")
    print("=" * 60)
    
    with open('/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html', 'r', encoding='utf-8') as f:
        html = f.read()
    
    # 1. 价格
    price_patterns = [
        r'class="price-integer"[^>]*>([^<]+)',
        r'class="price"[^>]*>([^<]+)',
        r'data-current-price="([^"]+)"',
    ]
    price = None
    for pattern in price_patterns:
        match = re.search(pattern, html)
        if match:
            price = match.group(1).strip()
            break
    print(f"\n✓ 价格: {price if price else '未找到'}")
    
    # 2. 月销量
    sales_patterns = [
        r'class="sold-count"[^>]*>([^<]+)',
        r'class="sales-num"[^>]*>([^<]+)',
        r'class="month-sales"[^>]*>([^<]+)',
    ]
    sales = None
    for pattern in sales_patterns:
        match = re.search(pattern, html)
        if match:
            sales = match.group(1).strip()
            break
    print(f"✓ 月销量: {sales if sales else '未找到'}")
    
    # 3. 重量和尺寸 - 检查ant-descriptions结构
    print(f"\n✓ 检查属性结构:")
    has_ant_descriptions = 'ant-descriptions' in html
    has_field_value = 'field-value' in html
    print(f"  - ant-descriptions组件: {has_ant_descriptions}")
    print(f"  - field-value类名: {has_field_value}")
    
    # 提取重量信息
    weight_patterns = [
        r'重量\(g\).*?<td class="field-value">(\d+)</td>',
        r'重量.*?(\d+)\s*g',
        r'净重.*?(\d+)\s*g',
    ]
    weight = None
    for pattern in weight_patterns:
        match = re.search(pattern, html, re.DOTALL)
        if match:
            weight = match.group(1)
            break
    print(f"✓ 重量: {weight + 'g' if weight else '未找到'}")
    
    # 提取尺寸信息
    dims_patterns = [
        r'尺寸.*?(\d+)\s*[xX×]\s*(\d+)\s*[xX×]\s*(\d+)',
        r'长宽高.*?(\d+)\s*[xX×]\s*(\d+)\s*[xX×]\s*(\d+)',
    ]
    dims = None
    for pattern in dims_patterns:
        match = re.search(pattern, html)
        if match:
            dims = f"{match.group(1)}x{match.group(2)}x{match.group(3)}"
            break
    print(f"✓ 尺寸: {dims if dims else '未找到'}")
    
    # 4. 运费
    freight_patterns = [
        r'运费.*?包邮',
        r'快递.*?(\d+\.?\d*)\s*元',
        r'class="freight[^"]*"[^>]*>([^<]+)',
    ]
    freight = None
    for pattern in freight_patterns:
        match = re.search(pattern, html)
        if match:
            freight = match.group(0) if '包邮' in match.group(0) else match.group(1)
            break
    print(f"✓ 运费: {freight if freight else '未找到'}")
    
    # 5. 起批数量
    moq_patterns = [
        r'起批数量.*?(\d+)',
        r'起订量.*?(\d+)',
        r'(\d+)\s*件起批',
    ]
    moq = None
    for pattern in moq_patterns:
        match = re.search(pattern, html)
        if match:
            moq = match.group(1)
            break
    print(f"✓ 起批数量: {moq + '件' if moq else '未找到'}")
    
    # 6. 发货时效
    delivery_patterns = [
        r'发货时效.*?(\d+).*?小时',
        r'(\d+).*?小时内发货',
    ]
    delivery = None
    for pattern in delivery_patterns:
        match = re.search(pattern, html)
        if match:
            delivery = match.group(1)
            break
    print(f"✓ 发货时效: {delivery + '小时' if delivery else '未找到'}")
    
    # 7. 检查props-item和offer-attr-item
    props_item = len(re.findall(r'class="props-item"', html))
    offer_attr = len(re.findall(r'class="offer-attr-item"', html))
    print(f"\n✓ props-item元素: {props_item} 个")
    print(f"✓ offer-attr-item元素: {offer_attr} 个")
    
    return price is not None


if __name__ == '__main__':
    ozon_ok = test_ozon_extraction()
    print(f"\n{'=' * 60}")
    print(f"Ozon测试: {'✓ 通过' if ozon_ok else '✗ 失败'}")
    print(f"{'=' * 60}")
    
    alibaba_ok = test_1688_extraction()
    print(f"\n{'=' * 60}")
    print(f"1688测试: {'✓ 通过' if alibaba_ok else '✗ 失败'}")
    print(f"{'=' * 60}")
