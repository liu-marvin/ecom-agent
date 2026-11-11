// 回归测试：1688 图搜结果页探针必须随卡片链接带回商品主图。
//
// 背景：结果页只返回 href，主图 100% 依赖详情页探针；详情页撞反爬或选择器
// 退化时，货源记录 image 为空，前端显示渐变占位方块。结果页图片作为兜底，
// 必须按详情链接索引、补齐协议、且过滤懒加载占位图。
//
// 运行：node server/shared/js/test/parse_result.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(path.join(__dirname, '..', 'parse_result.js'), 'utf8');

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) { passed++; }
  else { failed++; fails.push(msg); console.error('  x ' + msg); }
}

function run(html) {
  const dom = new JSDOM(html, {
    runScripts: 'outside-only',
    url: 'https://air.1688.com/kapp/1688-search/pc-image-search/?imageAddress=x'
  });
  return dom.window.eval(SRC);
}

console.log('# 1688 结果页主图兜底');

const href = 'https://detail.1688.com/offer/123456789.html';
const probe = run(`
<div class="searchOfferWrapper">
  <a href="${href}">
    <img src="//s.alicdn.com/tps-placeholder.gif"
         data-src="//cbu01.alicdn.com/img/ibank/O1CN01abc.jpg_.webp">
  </a>
</div>`);

assert(probe.count >= 1, '应解析到结果卡片');
assert(!!probe.imageByHref, '结果页应返回 imageByHref（当前未实现主图兜底）');
if (probe.imageByHref) {
  const img = probe.imageByHref[href];
  assert(!!img, 'imageByHref 应能按详情链接取到主图');
  assert(!!img && img.startsWith('https://'), '协议相对图片 URL 应补齐 https:');
  assert(!!img && !img.includes('tps-'), '不得把懒加载占位图当成商品主图');
  assert(!!img && img.includes('cbu01.alicdn.com'), '应优先取 data-src 的真实商品图');
}

const placeholderOnly = run(`
<div class="searchOfferWrapper">
  <a href="https://detail.1688.com/offer/987654321.html">
    <img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">
  </a>
</div>`);
assert(
  !!placeholderOnly.imageByHref && Object.keys(placeholderOnly.imageByHref).length === 0,
  '只有占位图时 imageByHref 应为空'
);

console.log(`\n${passed} passed / ${failed} failed`);
if (failed > 0) {
  fails.forEach((f) => console.error('  - ' + f));
  process.exit(1);
}
