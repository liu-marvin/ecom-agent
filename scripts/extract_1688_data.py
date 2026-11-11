#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
从1688产品详情页面提取数据
"""
import re
import json
from bs4 import BeautifulSoup

def extract_1688_data():
    """提取1688详情页面的关键数据"""
    
    # 读取HTML文件
    with open('/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html', 'r', encoding='utf-8') as f:
        html_content = f.read()
    
    soup = BeautifulSoup(html_content, 'html.parser')
    
    result = {
        'page_info': {
            'url': 'https://detail.1688.com/offer/1054996137474.html',
            'title': '鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器'
        },
        'product_data': {
            'price': None,
            'weight': None,
            'dimensions': None,
            'shipping_fee': None,
            'delivery_time': None,
            'moq': None,
            'stock': None,
            'monthly_sales': None
        },
        'attributes': {},
        'sku_info': []
    }
    
    # 1. 提取价格
    # 查找价格信息：新人价 ¥2.64起，老客价 ¥3.64/¥3.77
    price_section = soup.find('div', id='mainPrice')
    if price_section:
        price_text = price_section.get_text()
        # 提取新人价
        new_customer_match = re.search(r'新人价\s*¥(\d+)\.(\d+)', price_text)
        if new_customer_match:
            result['product_data']['price'] = f"¥{new_customer_match.group(1)}.{new_customer_match.group(2)}"
        
        # 提取老客价
        old_customer_match = re.search(r'(\d+)件起批.*?¥(\d+)\.(\d+)', price_text, re.DOTALL)
        if old_customer_match:
            result['product_data']['price'] = f"¥{old_customer_match.group(2)}.{old_customer_match.group(3)}"
    
    # 2. 提取重量（从包装信息部分）
    # 查找"包装信息"区域
    pack_info_section = soup.find('div', id='productPackInfo')
    if pack_info_section:
        # 查找包含重量的表格
        weight_table = pack_info_section.find('table')
        if weight_table:
            rows = weight_table.find_all('tr')
            for row in rows:
                cells = row.find_all('td', class_='field-value')
                if len(cells) >= 2:
                    spec = cells[0].get_text(strip=True)
                    weight = cells[1].get_text(strip=True)
                    if weight and weight.isdigit():
                        result['product_data']['weight'] = f"{weight}g"
                        break
    
    # 3. 提取尺寸（从商品属性部分）
    # 查找"商品属性"区域
    attr_section = soup.find('div', id='productAttributes')
    if attr_section:
        # 查找所有属性行
        attr_rows = attr_section.find_all('tr', class_='ant-descriptions-row')
        for row in attr_rows:
            labels = row.find_all('th', class_='ant-descriptions-item-label')
            values = row.find_all('td', class_='ant-descriptions-item-content')
            
            for i in range(min(len(labels), len(values))):
                label = labels[i].get_text(strip=True)
                value = values[i].get_text(strip=True)
                
                # 保存所有属性
                result['attributes'][label] = value
                
                # 特别提取尺寸信息
                if '规格' in label or '尺寸' in label:
                    result['product_data']['dimensions'] = value
    
    # 4. 提取运费和发货时效
    shipping_section = soup.find('div', id='shippingServices')
    if shipping_section:
        shipping_text = shipping_section.get_text()
        
        # 提取运费
        shipping_fee_match = re.search(r'运费.*?¥(\d+)', shipping_text)
        if shipping_fee_match:
            result['product_data']['shipping_fee'] = f"¥{shipping_fee_match.group(1)}"
        
        # 提取发货时效
        delivery_match = re.search(r'现在付款，预计(\S+达)', shipping_text)
        if delivery_match:
            result['product_data']['delivery_time'] = delivery_match.group(1)
    
    # 5. 提取起批数量
    if price_section:
        price_text = price_section.get_text()
        moq_match = re.search(r'(\d+)件起批', price_text)
        if moq_match:
            result['product_data']['moq'] = f"{moq_match.group(1)}件"
    
    # 6. 提取库存和销量
    # 查找库存信息
    stock_matches = re.findall(r'库存(\d+)件', html_content)
    if stock_matches:
        total_stock = sum(int(s) for s in stock_matches)
        result['product_data']['stock'] = f"{total_stock}件"
    
    # 提取销量
    sales_section = soup.find('div', class_='sold-count')
    if sales_section:
        sales_text = sales_section.get_text()
        # 全网销量 9.3万+件
        sales_match = re.search(r'全网销量\s*(\d+\.?\d*)万', sales_text)
        if sales_match:
            result['product_data']['monthly_sales'] = f"{sales_match.group(1)}万件"
        else:
            # 已售 1000+件
            sold_match = re.search(r'已售\s*(\d+)\+', sales_text)
            if sold_match:
                result['product_data']['monthly_sales'] = f"{sold_match.group(1)}+件"
    
    # 7. 提取SKU信息
    sku_section = soup.find('div', class_='expand-view-list')
    if sku_section:
        sku_items = sku_section.find_all('div', class_='expand-view-item')
        for item in sku_items:
            sku_info = {}
            
            # SKU名称
            label = item.find('span', class_='item-label')
            if label:
                sku_info['name'] = label.get('title', label.get_text(strip=True))
            
            # SKU价格
            price = item.find('span', class_='item-price-stock')
            if price:
                price_text = price.get_text()
                price_match = re.search(r'¥(\d+\.\d+)', price_text)
                if price_match:
                    sku_info['price'] = f"¥{price_match.group(1)}"
            
            # SKU库存
            stock_text = item.get_text()
            stock_match = re.search(r'库存(\d+)件', stock_text)
            if stock_match:
                sku_info['stock'] = f"{stock_match.group(1)}件"
            
            if sku_info:
                result['sku_info'].append(sku_info)
    
    # 保存结果
    output_file = '/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/1688_extracted_data.json'
    with open(output_file, 'w', encoding='utf-8') as f:
        json.dump(result, f, ensure_ascii=False, indent=2)
    
    print(f"✓ 1688数据已保存到: {output_file}")
    print(f"\n提取的数据:")
    print(f"  价格: {result['product_data']['price']}")
    print(f"  重量: {result['product_data']['weight']}")
    print(f"  运费: {result['product_data']['shipping_fee']}")
    print(f"  发货时效: {result['product_data']['delivery_time']}")
    print(f"  起批数量: {result['product_data']['moq']}")
    print(f"  库存: {result['product_data']['stock']}")
    print(f"  月销量: {result['product_data']['monthly_sales']}")
    print(f"  SKU数量: {len(result['sku_info'])}")
    
    return result

if __name__ == '__main__':
    extract_1688_data()
