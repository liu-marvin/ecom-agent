(() => {
  // 诊断脚本：提取 Ozon 商品卡片中所有价格相关元素的结构
  const container = document.querySelector('#contentScrollPaginator') || document.body;
  const anchors = Array.from(container.querySelectorAll('a[href*="/product/"]'));
  const results = [];
  
  for (const a of anchors) {
    const href = a.href || '';
    const m = href.match(/\/product\/[^/]+-(\d+)/);
    const sku = m ? m[1] : null;
    if (!sku) continue;
    
    // 只诊断目标 SKU
    if (sku !== '4473683757') continue;
    
    let tile = a.closest('.tile-root');
    if (!tile) tile = a.closest('[data-widget="tile"]');
    if (!tile) tile = a.closest('div[class*="tile"]');
    if (!tile) tile = a.parentElement;
    
    // 收集所有包含 ₽ 的文本节点及其父元素信息
    const priceElements = [];
    const walker = document.createTreeWalker(tile, NodeFilter.SHOW_TEXT, null, false);
    while (walker.nextNode()) {
      const text = walker.currentNode.textContent.trim();
      if (text.includes('₽')) {
        const parent = walker.currentNode.parentElement;
        priceElements.push({
          text: text,
          tagName: parent.tagName,
          className: parent.className || '',
          id: parent.id || '',
          style: parent.getAttribute('style') || '',
          parentClass: parent.parentElement ? (parent.parentElement.className || '') : '',
          outerHTML: parent.outerHTML.slice(0, 300) // 截取前300字符
        });
      }
    }
    
    // 尝试查找方法1的目标元素
    const method1 = tile.querySelector('span[style*="background-image:linear-gradient"], .tsHeadline500Medium');
    
    // 尝试查找方法2的目标容器
    const method2 = tile.querySelector('.c35_5_0-a0');
    
    // 尝试查找所有可能的价格容器
    const allPriceContainers = Array.from(tile.querySelectorAll('[class*="price"], [class*="Price"]')).slice(0, 5);
    
    results.push({
      sku: sku,
      tileClasses: tile.className || '',
      priceElements: priceElements,
      method1Found: !!method1,
      method1Text: method1 ? method1.textContent.trim() : null,
      method1Classes: method1 ? (method1.className || '') : null,
      method2Found: !!method2,
      method2HTML: method2 ? method2.outerHTML.slice(0, 500) : null,
      priceContainers: allPriceContainers.map(el => ({
        tag: el.tagName,
        class: el.className || '',
        text: el.textContent.trim().slice(0, 100)
      }))
    });
    
    break; // 只诊断第一个匹配的商品
  }
  
  return results;
})()
