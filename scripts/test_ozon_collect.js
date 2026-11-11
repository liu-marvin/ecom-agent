const fs = require('fs');
const jsdom = require('jsdom');

const htmlFile = '/Users/marvin/Downloads/Товары из Китая — OZON.html';
const html = fs.readFileSync(htmlFile, 'utf-8');

const dom = new jsdom.JSDOM(html, {
  url: 'https://www.ozon.ru/',
});

const document = dom.window.document;

function num(s){ 
  return s ? parseFloat(String(s).replace(/[^\d.,]/g,'').replace(/\s/g,'').replace(',','.')) : 0; 
}

const container = document.querySelector('#contentScrollPaginator') || document.body;
const anchors = Array.from(container.querySelectorAll('a[href*="/product/"]'));
const seen = new Set();
const out = [];

function collectTexts(el) {
  const texts = [];
  const walker = document.createTreeWalker(el, dom.window.NodeFilter.SHOW_TEXT, null, false);
  while (walker.nextNode()) {
    const t = walker.currentNode.textContent.trim();
    if (t) texts.push(t);
  }
  return texts;
}

for (const a of anchors) {
  const href = a.href || '';
  const m = href.match(/\/product\/[^/]+-(\d+)/);
  const sku = m ? m[1] : null;
  if (!sku || seen.has(sku)) continue;

  let tile = a.closest('.tile-root');
  if (!tile) tile = a.closest('[data-widget="tile"]');
  if (!tile) tile = a.closest('div[class*="tile"]');
  if (!tile) tile = a.parentElement;

  const tileTexts = collectTexts(tile);

  let title = '';
  for (const t of tileTexts) {
    if (!t.includes('₽') && t.length >= 12 && t.length > title.length) {
      title = t;
    }
  }
  if (!title) continue;

  const imgEls = Array.from(tile.querySelectorAll('img'));
  const image = (imgEls[0] && (imgEls[0].src || imgEls[0].getAttribute('data-src') || imgEls[0].getAttribute('data-lazy-src'))) || '';

  const priceTexts = tileTexts.filter(t => t.includes('₽'));
  const priceNums = priceTexts.map(t => num(t)).filter(n => n > 0).sort((x, y) => x - y);
  const price = priceNums[0] || 0;

  seen.add(sku);
  out.push({
    sku: sku,
    title: title,
    url: href.indexOf('http') === 0 ? href : ('https://www.ozon.ru' + href),
    image: image,
    price: price > 0 ? String(price) : '',
  });
}

console.log(`测试结果：成功提取 ${out.length} 个商品`);
if (out.length > 0) {
  console.log('\n前5个商品示例：');
  for (let i = 0; i < Math.min(5, out.length); i++) {
    const item = out[i];
    console.log(`\n商品 ${i+1}:`);
    console.log(`  SKU: ${item.sku}`);
    console.log(`  标题: ${item.title.substring(0, 80)}${item.title.length > 80 ? '...' : ''}`);
    console.log(`  URL: ${item.url.substring(0, 100)}${item.url.length > 100 ? '...' : ''}`);
    console.log(`  价格: ${item.price}`);
  }
} else {
  console.log('\n警告：未提取到任何商品，请检查选择器是否正确');
  console.log(`\n调试信息：`);
  console.log(`- container选择器结果: ${container.id || container.tagName}`);
  console.log(`- 商品链接数量: ${anchors.length}`);
  
  if (anchors.length > 0) {
    console.log(`\n前3个链接示例：`);
    for (let i = 0; i < Math.min(3, anchors.length); i++) {
      const href = anchors[i].href;
      const m = href.match(/\/product\/[^/]+-(\d+)/);
      console.log(`  ${href} -> SKU: ${m ? m[1] : '未匹配'}`);
    }
  }
}