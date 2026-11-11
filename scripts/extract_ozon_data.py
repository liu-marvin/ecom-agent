#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
从Ozon商品列表页面提取产品数据和毛子ERP插件数据
"""
import re
import json
from bs4 import BeautifulSoup

def extract_ozon_data():
    """提取Ozon页面的产品数据和毛子ERP插件数据"""
    
    # 读取HTML文件
    with open('/Users/marvin/Downloads/Товары из Китая — OZON.html', 'r', encoding='utf-8') as f:
        html_content = f.read()
    
    soup = BeautifulSoup(html_content, 'html.parser')
    
    result = {
        'page_info': {
            'url': 'https://www.ozon.ru/highlight/tovary-iz-kitaya-935133/?category=14501',
            'title': 'Товары из Китая — OZON'
        },
        'products': [],
        'maozi_erp_data': {
            'detected': False,
            'products': []
        }
    }
    
    # 1. 提取产品链接和基本信息
    # 查找所有产品链接
    product_links = soup.find_all('a', href=re.compile(r'https://www\.ozon\.ru/product/'))
    
    seen_skus = set()
    for link in product_links:
        href = link.get('href', '')
        
        # 提取SKU
        sku_match = re.search(r'/product/[^/]+-(\d+)/', href)
        if not sku_match:
            continue
        
        sku = sku_match.group(1)
        if sku in seen_skus:
            continue
        seen_skus.add(sku)
        
        # 提取产品名称（从链接文本或周围元素）
        title = link.get_text(strip=True)
        if not title or len(title) < 10:
            # 尝试从父元素获取
            parent = link.parent
            if parent:
                title_text = parent.get_text(strip=True)
                if len(title_text) > 10:
                    title = title_text[:100]
        
        # 提取价格
        price = None
        price_parent = link.parent
        if price_parent:
            price_text = price_parent.get_text()
            price_match = re.search(r'(\d+)\s*₽', price_text)
            if price_match:
                price = f"{price_match.group(1)}₽"
        
        # 提取评分
        rating = None
        rating_match = re.search(r'(\d+\.\d+)\s*отзыв', html_content[html_content.find(href):html_content.find(href)+2000])
        if rating_match:
            rating = rating_match.group(1)
        
        product_data = {
            'sku': sku,
            'title': title if title and len(title) > 10 else f"Product {sku}",
            'url': href,
            'price': price,
            'rating': rating
        }
        
        result['products'].append(product_data)
        
        # 限制提取前10个产品
        if len(result['products']) >= 10:
            break
    
    # 2. 提取毛子ERP插件数据
    # 查找maozierp-ui元素
    maozi_elements = soup.find_all('maozierp-ui')
    
    if maozi_elements:
        result['maozi_erp_data']['detected'] = True
        
        for maozi_el in maozi_elements:
            # 获取Shadow DOM内容
            shadow_template = maozi_el.find('template', attrs={'shadowrootmode': 'open'})
            if shadow_template:
                shadow_content = shadow_template.get_text()
                
                # 提取关键数据
                erp_data = {
                    'category': None,
                    'commission_rfbs': None,
                    'commission_fbp': None,
                    'monthly_sales': None,
                    'sales_amount': None,
                    'turnover': None,
                    'ad_spend_ratio': None,
                    'dimensions': None,
                    'weight': None,
                    'sku': None
                }
                
                # 提取类目
                category_match = re.search(r'类目[：:]\s*([^₽\n]+)', shadow_content)
                if category_match:
                    erp_data['category'] = category_match.group(1).strip()
                
                # 提取rFBS佣金
                rfbs_match = re.search(r'rFBS佣金[：:]\s*(\d+%)', shadow_content)
                if rfbs_match:
                    erp_data['commission_rfbs'] = rfbs_match.group(1)
                
                # 提取FBP佣金
                fbp_match = re.search(r'FBP佣金[：:]\s*(\d+%)', shadow_content)
                if fbp_match:
                    erp_data['commission_fbp'] = fbp_match.group(1)
                
                # 提取月销量
                sales_match = re.search(r'月销量[：:]\s*(\d+)', shadow_content)
                if sales_match:
                    erp_data['monthly_sales'] = sales_match.group(1)
                
                # 提取销售额
                sales_amount_match = re.search(r'月销售额[：:]\s*([^₽]+₽)', shadow_content)
                if sales_amount_match:
                    erp_data['sales_amount'] = sales_amount_match.group(1).strip()
                
                # 提取周转
                turnover_match = re.search(r'月周转[：:]\s*([+\-]?\d+\.?\d*%)', shadow_content)
                if turnover_match:
                    erp_data['turnover'] = turnover_match.group(1)
                
                # 提取广告占比
                ad_match = re.search(r'广告占比[：:]\s*(\d+\.?\d*%)', shadow_content)
                if ad_match:
                    erp_data['ad_spend_ratio'] = ad_match.group(1)
                
                # 提取SKU
                sku_match = re.search(r'SKU[：:]\s*(\d+)', shadow_content)
                if sku_match:
                    erp_data['sku'] = sku_match.group(1)
                
                # 提取尺寸
                dimension_match = re.search(r'尺寸[：:]\s*([^₽\n]+)', shadow_content)
                if dimension_match:
                    erp_data['dimensions'] = dimension_match.group(1).strip()
                
                # 提取重量
                weight_match = re.search(r'重量[：:]\s*([^₽\n]+)', shadow_content)
                if weight_match:
                    erp_data['weight'] = weight_match.group(1).strip()
                
                # 只保存有数据的ERP记录
                if any(v is not None for v in erp_data.values()):
                    result['maozi_erp_data']['products'].append(erp_data)
    
    # 保存结果
    output_file = '/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/ozon_extracted_data.json'
    with open(output_file, 'w', encoding='utf-8') as f:
        json.dump(result, f, ensure_ascii=False, indent=2)
    
    print(f"✓ Ozon数据已保存到: {output_file}")
    print(f"\n提取的数据:")
    print(f"  产品数量: {len(result['products'])}")
    print(f"  毛子ERP插件: {'检测到' if result['maozi_erp_data']['detected'] else '未检测到'}")
    print(f"  ERP产品数据: {len(result['maozi_erp_data']['products'])} 条")
    
    if result['products']:
        print(f"\n前3个产品:")
        for i, p in enumerate(result['products'][:3], 1):
            print(f"  {i}. SKU: {p['sku']}, 价格: {p['price']}, 标题: {p['title'][:50]}...")
    
    if result['maozi_erp_data']['products']:
        print(f"\n毛子ERP插件数据示例:")
        for i, erp in enumerate(result['maozi_erp_data']['products'][:2], 1):
            print(f"  {i}. SKU: {erp.get('sku')}")
            print(f"     类目: {erp.get('category')}")
            print(f"     rFBS佣金: {erp.get('commission_rfbs')}")
            print(f"     FBP佣金: {erp.get('commission_fbp')}")
            print(f"     月销量: {erp.get('monthly_sales')}")
            print(f"     月销售额: {erp.get('sales_amount')}")
            print(f"     月周转: {erp.get('turnover')}")
            print(f"     广告占比: {erp.get('ad_spend_ratio')}")
    
    return result

if __name__ == '__main__':
    extract_ozon_data()
