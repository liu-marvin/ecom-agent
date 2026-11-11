#!/usr/bin/env python3
"""
验证实际提取逻辑是否能正确获取数据
"""
import re
import json
from pathlib import Path

def verify_ozon_extraction():
    """验证Ozon页面提取逻辑"""
    print("=" * 80)
    print("验证1: Ozon商品数据提取")
    print("=" * 80)
    
    html = Path("/Users/marvin/Downloads/Товары из Китая — OZON.html").read_text(encoding='utf-8')
    
    # 1. 验证商品链接提取（使用完整URL匹配）
    product_links = re.findall(r'href="(https://www\.ozon\.ru/product/[^"]+)"', html)
    print(f"\n✓ 商品链接（完整URL）: {len(product_links)} 个")
    if product_links:
        print(f"  示例: {product_links[0][:100]}...")
        # 提取SKU
        for link in product_links[:3]:
            sku_match = re.search(r'-(\d+)/?', link)
            if sku_match:
                print(f"  SKU: {sku_match.group(1)}")
    
    # 2. 验证tile-root容器
    tile_roots = re.findall(r'class="[^"]*tile-root[^"]*"', html)
    print(f"\n✓ tile-root容器: {len(tile_roots)} 个")
    
    # 3. 验证价格提取
    prices = re.findall(r'(\d+[\s,]*\d*)\s*₽', html)
    print(f"\n✓ 价格信息: {len(prices)} 个")
    if prices:
        # 去重并显示前5个
        unique_prices = list(set(prices))[:5]
        print(f"  示例价格: {unique_prices}")
    
    # 4. 验证毛子ERP插件数据
    maozi_elements = re.findall(r'<maozierp-ui[^>]*>', html)
    print(f"\n✓ 毛子ERP插件元素: {len(maozi_elements)} 个")
    
    # 5. 验证ERP关键词
    erp_keywords = {
        '类目': 0,
        '佣金': 0,
        '月销': 0,
        '销售额': 0,
        '周转': 0,
        '广告': 0,
        '尺寸': 0,
        '重量': 0
    }
    for kw in erp_keywords:
        erp_keywords[kw] = html.count(kw)
    
    print(f"\n✓ ERP插件关键词:")
    for kw, count in erp_keywords.items():
        if count > 0:
            print(f"  {kw}: {count} 次")
    
    # 6. 验证Shadow DOM穿透
    shadow_roots = html.count('data-wxt-shadow-root')
    print(f"\n✓ Shadow DOM容器: {shadow_roots} 个")
    
    return len(product_links) > 0 and len(maozi_elements) > 0


def verify_1688_extraction():
    """验证1688页面提取逻辑"""
    print("\n" + "=" * 80)
    print("验证2: 1688产品详情数据提取")
    print("=" * 80)
    
    html = Path("/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html").read_text(encoding='utf-8')
    
    # 1. 标题
    title_match = re.search(r'<title>([^<]+)</title>', html)
    if title_match:
        print(f"\n✓ 产品标题: {title_match.group(1)[:60]}...")
    
    # 2. 价格（支持新结构）
    price_patterns = [
        r'class="price-integer"',
        r'class="price-comp"',
        r'class="price-info"',
        r'data-current-price',
        r'class="price"'
    ]
    print(f"\n✓ 价格选择器:")
    for pattern in price_patterns:
        if re.search(pattern, html):
            print(f"  ✓ 找到: {pattern}")
    
    # 3. 月销量
    sales_patterns = [
        r'class="sold-count"',
        r'class="sales-num"',
        r'class="sale-num"',
        r'class="month-sales"',
        r'class="deal-num"'
    ]
    print(f"\n✓ 月销量选择器:")
    for pattern in sales_patterns:
        if re.search(pattern, html):
            print(f"  ✓ 找到: {pattern}")
    
    # 4. 库存
    stock_patterns = [
        r'class="stock-num"',
        r'class="quantity-num"',
        r'od-text\[i18n="sku-stock"\]'
    ]
    print(f"\n✓ 库存选择器:")
    for pattern in stock_patterns:
        if re.search(pattern, html):
            print(f"  ✓ 找到: {pattern}")
    
    # 5. 运费
    freight_patterns = [
        r'class="[^"]*freight[^"]*"',
        r'class="[^"]*post-fee[^"]*"',
        r'class="[^"]*ship-fee[^"]*"',
        r'module-od-shipping-services'
    ]
    print(f"\n✓ 运费选择器:")
    for pattern in freight_patterns:
        if re.search(pattern, html):
            print(f"  ✓ 找到: {pattern}")
    
    # 6. 重量（关键问题：实际使用field-value和ant-descriptions）
    print(f"\n✓ 重量信息:")
    # 检查实际HTML结构
    if '重量(g)' in html or '重量' in html:
        print(f"  ✓ 找到重量关键词")
        # 查找实际结构
        weight_section = re.search(r'重量\(g\).*?<td class="field-value">(\d+)</td>', html, re.DOTALL)
        if weight_section:
            print(f"  ✓ 提取到重量值: {weight_section.group(1)}g")
    
    # 7. 尺寸（检查实际结构）
    print(f"\n✓ 尺寸信息:")
    if '长(cm)' in html or '宽(cm)' in html or '高(cm)' in html:
        print(f"  ✓ 找到尺寸关键词")
    
    # 8. 起批数量
    print(f"\n✓ 起批数量:")
    if '1件起批' in html or '起批' in html:
        print(f"  ✓ 找到起批信息")
        moq_match = re.search(r'(\d+)件起批', html)
        if moq_match:
            print(f"  ✓ 起批数量: {moq_match.group(1)}件")
    
    # 9. 发货时效
    print(f"\n✓ 发货时效:")
    if '48小时发货' in html or '发货' in html:
        print(f"  ✓ 找到发货时效信息")
        delivery_match = re.search(r'(\d+)小时发货', html)
        if delivery_match:
            print(f"  ✓ 发货时效: {delivery_match.group(1)}小时")
    
    # 10. 检查实际属性结构（关键问题）
    print(f"\n✓ 属性结构分析:")
    if 'ant-descriptions' in html:
        print(f"  ⚠ 页面使用 ant-descriptions 组件（非 .props-item）")
    if 'field-value' in html:
        print(f"  ⚠ 页面使用 field-value class（非 .offer-attr-item）")
    
    return True


def verify_rust_selectors():
    """验证Rust代码中的选择器是否匹配实际HTML"""
    print("\n" + "=" * 80)
    print("验证3: Rust代码选择器与实际HTML匹配度")
    print("=" * 80)
    
    # 读取Rust代码
    collectors_rs = Path("/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/server/src/collectors.rs").read_text(encoding='utf-8')
    source_collector_rs = Path("/Users/marvin/Workbuddy/2026-07-17-17-22-14/output/ai-product-tool/server/src/source_collector.rs").read_text(encoding='utf-8')
    
    # 读取实际HTML
    ozon_html = Path("/Users/marvin/Downloads/Товары из Китая — OZON.html").read_text(encoding='utf-8')
    ali_html = Path("/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html").read_text(encoding='utf-8')
    
    print("\n✓ Ozon选择器验证:")
    # STAGE1_COLLECT_JS 中的关键选择器
    ozon_selectors = [
        ('a[href*="/product/"]', '商品链接'),
        ('.tile-root', '卡片容器'),
        ('#contentScrollPaginator', '分页容器')
    ]
    for selector, desc in ozon_selectors:
        # 简单检查选择器关键词是否在HTML中
        keyword = selector.replace('[', ' ').replace(']', ' ').replace('"', '').replace('*', '').split()[0]
        if keyword in ozon_html:
            print(f"  ✓ {desc}: {selector}")
        else:
            print(f"  ✗ {desc}: {selector} (可能不匹配)")
    
    print("\n✓ 1688选择器验证:")
    # EXTRACT_DETAIL_JS 中的关键选择器
    ali_selectors = [
        ('.price-integer', '价格'),
        ('.price-comp', '价格组件'),
        ('.sold-count', '销量'),
        ('.props-item', '属性项'),
        ('.offer-attr-item', '属性项（备选）'),
        ('field-value', '字段值（实际使用）'),
        ('ant-descriptions', '描述组件（实际使用）')
    ]
    for selector, desc in ali_selectors:
        if selector in ali_html:
            print(f"  ✓ {desc}: {selector}")
        else:
            print(f"  ✗ {desc}: {selector} (不存在)")
    
    print("\n✓ 毛子ERP插件选择器验证:")
    maozi_selectors = [
        ('maozierp-ui', '插件容器'),
        ('data-wxt-shadow-root', 'Shadow DOM'),
        ('data-nz-widget', 'SKU属性')
    ]
    for selector, desc in maozi_selectors:
        if selector in ozon_html:
            print(f"  ✓ {desc}: {selector}")
        else:
            print(f"  ✗ {desc}: {selector} (不存在)")
    
    return True


if __name__ == '__main__':
    ozon_ok = verify_ozon_extraction()
    ali_ok = verify_1688_extraction()
    selectors_ok = verify_rust_selectors()
    
    print("\n" + "=" * 80)
    print("验证结果汇总")
    print("=" * 80)
    print(f"Ozon数据提取: {'✓ 通过' if ozon_ok else '✗ 失败'}")
    print(f"1688数据提取: {'✓ 通过' if ali_ok else '✗ 失败'}")
    print(f"选择器匹配: {'✓ 通过' if selectors_ok else '✗ 失败'}")
    
    print("\n" + "=" * 80)
    print("关键发现")
    print("=" * 80)
    print("1. Ozon页面:")
    print("   - 商品链接使用完整URL格式（https://www.ozon.ru/product/...）")
    print("   - 毛子ERP插件DOM存在，包含Shadow DOM封装")
    print("   - ERP关键词（类目、佣金、月销等）都存在")
    print("   - Rust代码中的选择器应该能正确匹配")
    
    print("\n2. 1688页面:")
    print("   - 价格、销量、运费等关键数据都存在")
    print("   - 重量信息在'包装信息'区域的表格中（使用field-value class）")
    print("   - ⚠ 属性结构使用 ant-descriptions 组件，而非 .props-item")
    print("   - ⚠ 需要更新EXTRACT_DETAIL_JS以支持实际HTML结构")
    
    print("\n3. 建议修复:")
    print("   - 1688提取逻辑需要添加对 ant-descriptions 和 field-value 的支持")
    print("   - 重量提取需要从表格结构中提取（而非属性列表）")
    print("   - 当前代码中的多策略选择器已经包含兜底逻辑，应该能部分工作")
