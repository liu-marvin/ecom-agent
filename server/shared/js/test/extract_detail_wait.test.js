// 1688 详情探针：等待策略改造的行为回归（Node + jsdom，无需浏览器、无需登录态）。
//
// 运行：node server/shared/js/test/extract_detail_wait.test.js
//
// 口径说明：jsdom 的 el.offsetParent 恒为 null，旧探针里「批量点展开 / Tab」循环在
// 测试环境不会命中，故此处测到的基线耗时远小于线上 9.3s。本文件只断言「行为 +
// 相对响应上限」，线上真实耗时必须以 server/tmp/run.log 的
// [耗时] 阶段=1688-详情抽取 埋点 A/B 为准。
//
// 断言纪律：只断言「返回什么 / 多久返回」，不检查 sleep、tick、函数名、点击次数等实现细节。
const fs = require('fs');
const path = require('path');
const { JSDOM, VirtualConsole } = require('jsdom');

const SRC = fs.readFileSync(path.join(__dirname, '..', 'extract_detail.js'), 'utf8');

// 返回契约快照：改造前在真实探针上执行固定 DOM 夹具、捕获 resolve 实际返回对象所得。
// 只比字段名集合与 JSON 类型，不比值；debug 内部结构允许变化。
const SCHEMA_KEYS = [
  'spec', 'image', 'images', 'description', 'link', 'price_text',
  'monthly_sales_text', 'stock_text', 'moq_text', 'freight_text',
  'weight_text', 'dims_text', 'shipping_time_text', 'description_html',
  'reference_images', 'skus', 'unit_attributes', 'debug',
];
const SCHEMA_TYPES = {
  spec: 'string', image: 'string', images: 'array', description: 'string',
  link: 'string', price_text: 'string', monthly_sales_text: 'string',
  stock_text: 'string', moq_text: 'string', freight_text: 'string',
  weight_text: 'string', dims_text: 'string', shipping_time_text: 'string',
  description_html: 'string', reference_images: 'array', skus: 'array', unit_attributes: 'string', debug: 'object',
};

// TC01/TC02：就绪页与字段延迟页的响应上限。
const READY_BUDGET_MS = 1500;
// TC03：空态 / 风控页不得再耗满原 waitForElement(8s) + waitForGallery(6s)。
// 取 4s 是因为改造后各段硬上限叠加的理论最坏约 3.2s；线上「>3s 即退化」针对
// 正常详情页长尾，空态属需逐条归因的离群点。
const BLOCKED_BUDGET_MS = 4000;
// TC04/TC05 是防回退护栏（改造前后都应绿），给足预算只验行为。
const GUARD_BUDGET_MS = 10000;

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) { passed++; }
  else { failed++; fails.push(msg); console.error('  x ' + msg); }
}
function section(name) { console.log('\n# ' + name); }

function makeDom(html, setup) {
  const vc = new VirtualConsole();
  vc.on('jsdomError', () => {}); // 忽略 jsdom 未实现的 scrollTo 等噪声
  const dom = new JSDOM(html, {
    runScripts: 'outside-only',
    url: 'https://detail.1688.com/offer/123.html',
    virtualConsole: vc,
  });
  dom.window.scrollTo = () => {};
  // 真实 Chromium 有 scrollIntoView；jsdom 没有，桩掉以免探针的点击闭环被异常打断。
  dom.window.Element.prototype.scrollIntoView = () => {};
  if (setup) setup(dom.window);
  return dom;
}

/** 在预算内等探针返回；超时即关闭窗口取消剩余定时器，并标记 timedOut。 */
async function runProbe(html, budgetMs, setup) {
  const dom = makeDom(html, setup);
  const started = Date.now();
  let timer;
  const timeout = new Promise((r) => {
    timer = setTimeout(() => r({ timedOut: true, elapsedMs: Date.now() - started }), budgetMs);
  });
  const result = dom.window.eval(SRC);
  const outcome = await Promise.race([
    Promise.resolve(result).then(
      (r) => ({ timedOut: false, result: r, elapsedMs: Date.now() - started }),
      (e) => ({
        timedOut: false,
        rejected: String((e && e.message) || e),
        elapsedMs: Date.now() - started,
      })
    ),
    timeout,
  ]);
  clearTimeout(timer);
  dom.window.close();
  return outcome;
}

function typeOf(v) {
  if (Array.isArray(v)) return 'array';
  if (v === null) return 'null';
  return typeof v;
}

function assertSchema(r, label) {
  if (!r || typeof r !== 'object') { assert(false, label + ': 探针必须返回对象'); return; }
  const keys = Object.keys(r).sort();
  assert(
    JSON.stringify(keys) === JSON.stringify([...SCHEMA_KEYS].sort()),
    label + ': 字段名集合与契约快照不一致，实际 ' + JSON.stringify(keys)
  );
  for (const k of SCHEMA_KEYS) {
    assert(typeOf(r[k]) === SCHEMA_TYPES[k],
      label + ': 字段 ' + k + ' 类型应为 ' + SCHEMA_TYPES[k] + '，实际 ' + typeOf(r[k]));
  }
}

const READY_HTML = `<!doctype html><html><head>
<meta property="og:image" content="https://cbu01.alicdn.com/img/main.jpg">
<meta property="og:title" content="测试商品 批发 源头厂家 现货">
<title>测试商品</title></head><body>
<h1 class="title-text">测试商品 批发 源头厂家 现货供应</h1>
<div class="module-od-main-price"><div class="price-comp"><div class="price-component"><span class="currency">¥</span><span class="price-integer">12</span><span class="price-decimal">50</span></div></div></div>
<div class="module-od-main-sku"><div class="sku-item">45cm <span class="item-price-stock">¥30</span></div></div>
<div class="offer-attr-item">重量 500g</div>
<div class="detail-gallery"><img src="https://cbu01.alicdn.com/img/g1.jpg"></div>
</body></html>`;

// 关键字段（价格区）延迟 300ms 挂载，主图 og:image 一开始就在。
const DELAY_HTML = `<!doctype html><html><head>
<meta property="og:image" content="https://cbu01.alicdn.com/img/main.jpg">
<title>测试商品</title></head><body>
<h1 class="title-text">测试商品 批发 源头厂家 现货供应</h1>
<div id="late"></div>
<div class="detail-gallery"><img src="https://cbu01.alicdn.com/img/g1.jpg"></div>
</body></html>`;

// 空壳 / 兜底页：无标题、无价格、无主图，但没有明确的反爬拒绝对话。
const BLOCKED_HTML = `<!doctype html><html><head><title>页面无法访问</title></head>
<body><div>页面无法访问</div></body></html>`;

// 阿里系 IP / 会话风控页（2026-11-12 线上截图）：标题是「淘宝网 - 淘！我喜欢」，
// 正文「亲，访问被拒绝 / 请检查是否使用了代理软件或 VPN」。无商品模块、无价格区。
// 线上实测该页被当成商品抽取，spec 变成网站名，且每段条件等待全部跑满 ≈3.2s。
const ALI_BLOCK_HTML = `<!doctype html><html><head><title>淘宝网 - 淘！我喜欢</title></head>
<body><div class="logo">淘宝网</div>
<h3>亲，访问被拒绝</h3>
<p>可能因为：</p><p>请检查是否使用了代理软件或 VPN 哦~</p>
<p>点我反馈 &gt; 淘宝首页 | 我的淘宝 | 搜宝贝/店铺</p>
<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">
</body></html>`;

// 点击闭环：主图大图 src 与 SKU 阶梯价都要在点击之后才写入 DOM。
const CLICK_HTML = `<!doctype html><html><head><title>测试商品</title></head><body>
<h1 class="title-text">测试商品 批发 源头厂家 现货供应</h1>
<div class="price-comp"><div class="price-component"><span class="currency">¥</span><span class="price-integer">12</span></div></div>
<div class="detail-gallery"><div class="thumb-list"><img id="thumb" src="data:image/gif;base64,R0lGODlhAQABAAAAACw="></div></div>
<div class="module-od-main-sku"><div class="sku-item" id="sku">45cm</div></div>
</body></html>`;

async function main() {
  section('TC01 关键字段首屏就绪：预算内返回且契约同构');
  {
    const o = await runProbe(READY_HTML, READY_BUDGET_MS);
    assert(!o.timedOut, 'TC01 就绪页未在 ' + READY_BUDGET_MS + 'ms 内返回（旧探针为无条件固定等待）');
    if (!o.timedOut) {
      assert(o.elapsedMs <= READY_BUDGET_MS, 'TC01 耗时 ' + o.elapsedMs + 'ms 超过预算');
      assertSchema(o.result, 'TC01');
    }
    console.log('  elapsed=' + o.elapsedMs + 'ms timedOut=' + o.timedOut);
  }

  section('TC02 字段延迟出现：返回时该字段已填充');
  {
    const o = await runProbe(DELAY_HTML, READY_BUDGET_MS, (w) => {
      w.setTimeout(() => {
        const late = w.document.getElementById('late');
        late.className = 'module-od-main-price';
        late.innerHTML = '<div class="price-comp"><div class="price-component"><span class="currency">¥</span><span class="price-integer">12</span><span class="price-decimal">50</span></div></div>';
      }, 300);
    });
    assert(!o.timedOut, 'TC02 延迟页未在 ' + READY_BUDGET_MS + 'ms 内返回');
    if (!o.timedOut) {
      assert(!!o.result.price_text, 'TC02 返回时 price_text 必须已填充（不早于字段出现返回）');
      assertSchema(o.result, 'TC02');
    }
    console.log('  elapsed=' + o.elapsedMs + 'ms timedOut=' + o.timedOut);
  }

  section('TC03 风控 / 空态：不得耗满原 8s + 6s 等待，且返回可判定状态');
  {
    const o = await runProbe(BLOCKED_HTML, BLOCKED_BUDGET_MS);
    assert(!o.timedOut, 'TC03 空态页未在 ' + BLOCKED_BUDGET_MS + 'ms 内返回（仍耗满条件等待上限）');
    if (!o.timedOut) {
      assertSchema(o.result, 'TC03');
      assert(!o.result.price_text && !o.result.image,
        'TC03 空态页核心字段应为空 / 兜底值，交下游填充率守卫判定');
    }
    console.log('  elapsed=' + o.elapsedMs + 'ms timedOut=' + o.timedOut);
  }

  section('TC04 契约 schema 快照（防回退护栏）');
  {
    const o = await runProbe(READY_HTML, GUARD_BUDGET_MS);
    assert(!o.timedOut, 'TC04 探针必须能返回');
    if (!o.timedOut) assertSchema(o.result, 'TC04');
    console.log('  elapsed=' + o.elapsedMs + 'ms');
  }

  section('TC05 点击闭环：SKU 阶梯价 / 大图 src 在条件点击后仍取到（防回退护栏）');
  {
    const o = await runProbe(CLICK_HTML, GUARD_BUDGET_MS, (w) => {
      const d = w.document;
      d.getElementById('thumb').addEventListener('click', () => {
        w.setTimeout(() => {
          const img = d.createElement('img');
          img.src = 'https://cbu01.alicdn.com/img/big.jpg';
          d.querySelector('.detail-gallery').appendChild(img);
        }, 100);
      });
      d.getElementById('sku').addEventListener('click', () => {
        w.setTimeout(() => {
          const row = d.createElement('div');
          row.className = 'sku-item';
          row.textContent = '45cm ¥30 2件起批';
          d.querySelector('.module-od-main-sku').appendChild(row);
        }, 100);
      });
    });
    assert(!o.timedOut, 'TC05 探针必须能返回');
    if (!o.timedOut) {
      const imgs = o.result.images || [];
      assert(imgs.some((u) => /big\.jpg/.test(String(u))),
        'TC05 点击缩略图后写入的大图 src 必须被收集到 images');
      assert((o.result.skus || []).some((s) => s && s.price > 0),
        'TC05 点击 SKU 后写入的阶梯价必须被解析为 skus');
      assertSchema(o.result, 'TC05');
    }
    console.log('  elapsed=' + o.elapsedMs + 'ms');
  }

  section('TC06 阿里风控页：走错误通道，不得当成商品返回 / 不得耗满等待');
  {
    const o = await runProbe(ALI_BLOCK_HTML, READY_BUDGET_MS);
    assert(!o.timedOut, 'TC06 风控页未在 ' + READY_BUDGET_MS + 'ms 内返回（仍耗满 3.2s 条件等待上限）');
    if (!o.timedOut) {
      assert(!!o.rejected,
        'TC06 风控页必须走错误通道而非 resolve 成商品对象；实际 spec=' +
        JSON.stringify(o.result && o.result.spec));
      assert(o.elapsedMs <= READY_BUDGET_MS,
        'TC06 耗时 ' + o.elapsedMs + 'ms 超过预算（被拦后仍在白等会持续抬高风控分）');
    }
    console.log('  elapsed=' + o.elapsedMs + 'ms rejected=' + (o.rejected || 'no'));
  }

  section('TC07 SKU 价格与库存无空格相邻时不粘连（防百万级假价回归）');
  {
    const SKU_CONCAT_HTML = `<!doctype html><html><head>
<meta property="og:image" content="https://cbu01.alicdn.com/img/main.jpg">
<title>360°转向手持工业内窥镜 批发</title></head><body>
<h1 class="title-text">360°转向手持工业内窥镜 批发</h1>
<div class="module-od-main-price">¥145.00</div>
<div class="module-od-sku-selection">
  <div class="sku-filter-button active"><span class="label-name">单镜头</span></div>
  <div class="expand-view-item">
    <div class="item-label" title="2米线">2米线</div>
    <div class="item-price-stock"><span>¥165</span><span>9627件可售</span></div>
  </div>
  <div class="expand-view-item">
    <div class="item-label" title="3.5米线">3.5米线</div>
    <div class="item-price-stock"><span class="sku-price"><span>¥</span><span>145</span><span>.50</span></span><span class="sku-stock">9999件可售</span></div>
  </div>
</div>
<div class="detail-gallery"><img src="https://cbu01.alicdn.com/img/g1.jpg"></div>
</body></html>`;
    const o1 = await runProbe(SKU_CONCAT_HTML, READY_BUDGET_MS);
    assert(!o1.timedOut && !o1.rejected, 'TC07-B 探针应正常完成');
    if (o1.result) {
      assertSchema(o1.result, 'TC07-B');
      const skus = o1.result.skus || [];
      assert(skus.length === 2, 'TC07-B 应提取到 2 个 SKU，实际 ' + skus.length);
      assert(skus[0]?.stock === 9627 && skus[1]?.stock === 9999, '逐规格库存必须与价格独立解析');
      assert(skus[0] && skus[0].price === 165,
        'TC07-B ¥165 紧贴 9627件可售 不得粘连，实际 ' + JSON.stringify(skus[0]));
      assert(skus[1] && Math.abs(skus[1].price - 145.5) < 1e-6,
        'TC07-B 拆分小数 span 应精确拼成 145.5，实际 ' + JSON.stringify(skus[1]));
    }

    const TABLE_CONCAT_HTML = `<!doctype html><html><head>
<meta property="og:image" content="https://cbu01.alicdn.com/img/main.jpg">
<title>工业内窥镜表格SKU 批发</title></head><body>
<h1 class="title-text">工业内窥镜表格SKU 批发</h1>
<div class="module-od-main-price">¥160.00</div>
<table class="sku-table">
  <tr><td>标准款</td><td>¥220</td><td>10000件可售</td></tr>
</table>
<div class="detail-gallery"><img src="https://cbu01.alicdn.com/img/g1.jpg"></div>
</body></html>`;
    const o2 = await runProbe(TABLE_CONCAT_HTML, READY_BUDGET_MS);
    assert(!o2.timedOut && !o2.rejected, 'TC07-A 探针应正常完成');
    if (o2.result) {
      assertSchema(o2.result, 'TC07-A');
      const skus = o2.result.skus || [];
      assert(skus.length === 1, 'TC07-A 应提取到 1 个表格 SKU，实际 ' + skus.length);
      assert(skus[0] && skus[0].price === 220,
        'TC07-A 表格 ¥220 紧贴 10000件可售 不得粘连，实际 ' + JSON.stringify(skus[0]));
      assert(skus[0] && skus[0].spec === '标准款',
        'TC07-A 规格名应清洗库存噪声，实际 ' + JSON.stringify(skus[0]));
    }
  }

  section('TC08 R36T：按当前颜色读取真实价格、库存与起批数');
  const fixture = `<html><head><title>R36T 掌机</title>
    <meta property="og:image" content="https://cbu01.alicdn.com/img/main.jpg"></head><body>
    <h1 class="title-text">R36T 掌机</h1>
    <div class="module-od-main-price">¥70.56</div><div>10台起批</div>
    <div class="module-od-sku-selection">
      <div class="sku-filter-button"><span class="label-name">白色</span></div>
      <div class="sku-filter-button active"><span class="label-name">黑色</span></div>
      <div class="expand-view-item"><div class="item-label">64G</div>
        <div class="item-price-stock"><span>¥83.16</span><span>库存不足</span></div></div>
      <div class="expand-view-item"><div class="item-label">128G</div>
        <div class="item-price-stock"><span>¥89.47</span><span>库存200台</span></div></div>
    </div><div class="detail-gallery"><img src="https://cbu01.alicdn.com/img/g1.jpg"></div></body></html>`;
  const r = (await runProbe(fixture, GUARD_BUDGET_MS)).result;
  assert(r?.moq_text.includes('10台起批'), '必须保留整页10台起批限制');
  assert(r?.skus[0]?.spec === '黑色/64G' && r.skus[0].price === 83.16 &&
    r.skus[0].stock === 0 && r.skus[1]?.stock === 200, '禁止跨规格借用库存或最低价');

  const shipping = fixture.replace('10台起批', '商品评价 1件起批 送至 广东惠州 运费¥3起 退货包运费');
  const ship = (await runProbe(shipping, GUARD_BUDGET_MS)).result;
  assert(ship?.freight_text === '运费3元' && ship.debug.freight_lower_bound, '运费起价不得当作包邮');
  console.log('\n========================================');
  console.log('passed=' + passed + ' failed=' + failed);
  if (failed) {
    console.log('\n失败项：');
    for (const f of fails) console.log('  - ' + f);
    process.exit(1);
  }
  console.log('ALL PASS');
}

main().catch((e) => { console.error(e); process.exit(1); });
