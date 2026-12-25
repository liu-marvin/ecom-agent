// 在 Node + jsdom 下运行阶段1采集探针（stage1_collect.js）的图片过滤 fixture 测试。
// 通过 dom.window.eval(probeSource) 在页面上下文执行同步 IIFE，验证 Bug 1 修复：
// 毛子 ERP 插件注入的 chrome-extension:// 图标不应混入 images / image_url。
//
// 运行：node server/shared/js/test/stage1_collect.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const SRC = fs.readFileSync(path.join(__dirname, '..', 'stage1_collect.js'), 'utf8');

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) {
    passed++;
  } else {
    failed++;
    fails.push(msg);
    console.error('  ✗ ' + msg);
  }
}
function section(name) {
  console.log('\n# ' + name);
}
function eq(actual, expected, msg) {
  assert(actual === expected, `${msg}（期望 ${JSON.stringify(expected)}，实际 ${JSON.stringify(actual)}）`);
}

function runCollect(html) {
  const dom = new JSDOM(html, { runScripts: 'outside-only', url: 'https://www.ozon.ru/' });
  // 同步 IIFE，eval 直接返回 out 数组。
  return dom.window.eval(SRC);
}

function main() {
  section('stage1: 过滤插件图标，仅保留 Ozon 图片');
  {
    const html = `
      <a href="https://www.ozon.ru/product/sample-123456/">
        <div class="tile-root">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg">
          <img src="chrome-extension://kifocjelffhjimimdnjohjldolickjaa/assets/logo-mz.png">
          <img src="chrome-extension://kifocjelffhjimimdnjohjldolickjaa/assets/favorite.png">
          <span>A Long Enough Product Title For Stage1 Test</span>
          <span>1 234 ₽</span>
        </div>
      </a>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    const item = out[0];
    assert(Array.isArray(item.images), 'images 应为数组');
    assert(item.images.length === 1, 'images 仅保留 1 张 Ozon 图片，实际=' + JSON.stringify(item.images));
    assert(
      item.images[0] === 'https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg',
      'images[0] 应为 Ozon CDN 图'
    );
    assert(
      item.image_url === 'https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg',
      'image_url 应为 Ozon 图'
    );
    assert(!item.images.some(u => u.startsWith('chrome-extension')), 'images 不得含 chrome-extension 图标');
  }

  section('stage1: 全部为插件图标时 images 为空、image_url 为空串');
  {
    const html = `
      <a href="https://www.ozon.ru/product/other-654321/">
        <div class="tile-root">
          <img src="chrome-extension://kifocjelffhjimimdnjohjldolickjaa/assets/logo-mz.png">
          <img src="chrome-extension://kifocjelffhjimimdnjohjldolickjaa/assets/favorite.png">
          <span>Another Long Enough Product Title For Test</span>
        </div>
      </a>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    const item = out[0];
    assert(
      Array.isArray(item.images) && item.images.length === 0,
      'images 应为空数组，实际=' + JSON.stringify(item.images)
    );
    assert(item.image_url === '', 'image_url 应为空串，实际=' + JSON.stringify(item.image_url));
  }

  section('stage1: ozon.ru /images/ 与 ozonusercontent 图也应保留，data: 资源应排除');
  {
    const html = `
      <a href="https://www.ozon.ru/product/mix-111222/">
        <div class="tile-root">
          <img src="https://www.ozon.ru/images/products/abc.png">
          <img src="https://ozonusercontent.com/s3/marketplace/def.webp">
          <img src="data:image/png;base64,AAAA">
          <span>Mixed Source Valid Ozon Images Title Here</span>
        </div>
      </a>`;
    const out = runCollect(html);
    const item = out[0];
    assert(item.images.length === 2, '应保留 2 张有效 Ozon 图，实际=' + JSON.stringify(item.images));
    assert(!item.images.some(u => u.startsWith('data:')), 'images 不得含 data: 资源');
  }

  section('stage1: 标题必须从 tsBody 元素取，不能取卡片内更长的尺寸/描述文本（曾采到 "600 x 400 x 100mm" 这类尺寸文本作为标题）');
  {
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/box-999001/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg">
          <div class="tsBody500Medium">Пластиковая коробка для хранения</div>
          <div class="some-desc">600 x 400 x 100mm вместительная и лёгкая, подходит для одежды и обуви</div>
          <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)"><span>1 234 ₽</span></span>
        </a>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    const item = out[0];
    eq(item.title, 'Пластиковая коробка для хранения', '标题应来自 tsBody 元素，而非更长的尺寸/描述文本');
  }

  section('stage1: 标题不在 tsBody 元素内时，应从全卡文本兜底取最长且像标题的文本');
  {
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/buty-555/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg">
          <span>Зимние ботинки на меху</span>
          <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)"><span>2 500 ₽</span></span>
        </a>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    eq(out[0].title, 'Зимние ботинки на меху', '标题应来自全卡文本兜底');
  }

  section('stage1: 卡片内只有纯尺寸文本、无有效标题时，应丢弃该卡片（不把 "600 x 400 x 100mm" 当标题入库）');
  {
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/box-999002/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg">
          <div class="promo">600 x 400 x 100mm</div>
          <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)"><span>1 234 ₽</span></span>
        </a>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 0, '纯尺寸文本不应作为标题入库，卡片应被丢弃');
  }

  section('采集价：卡内注入的毛子 ERP 面板「月销售额 ₽7553.7 ≈ ¥619.4」不得被当成售价（旧 num 会拼成 7553.7619）');
  {
    // 真实结构：Ozon 现价被拆成两个文本节点（"299" + "₽"），插件面板注入在 tile 内部，
    // 面板是卡里唯一「₽ 与数字在同一文本节点」的地方 —— 旧逻辑正是这样把月销售额当售价。
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/igrushka-pod-elku-5800058840/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063850.jpg">
          <div class="tsBody500Medium">Игрушка под елку WX2316 белая</div>
          <div class="c35_5_0-a0">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#f00,#00f)"><span>299</span><span>₽</span></span>
          </div>
          <div class="c35_5_0-a0"><span>318</span><span>₽</span></div>
        </a>
        <div id="mz-insertion-1-5800058840">
          <div data-mz-widget="5800058840">
            <div class="ant-row"><span>月销售额</span><span><span>₽7553.7 ≈ ¥619.4</span></span></div>
            <div class="ant-row"><span>月销量</span><span>6</span></div>
          </div>
        </div>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    const item = out[0];
    eq(item.price, 299, '采集价应为页面现价 299，而不是面板月销售额');
    // 划线价由「列表页补充字段」探针按删除线补齐，这里只守一条红线：不许出现面板月销售额量级。
    assert(item.old_price < 1000, '划线价不得取到面板月销售额量级，实际=' + item.old_price);
  }

  section('采集价：卡片里除了面板换算文案没有任何可识别价格时，price 必须为 0（不许拿月销售额兜底）');
  {
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/no-price-777888/">
          <div class="tsBody500Medium">Наволочка декоративная 45x45</div>
        </a>
        <div id="mz-insertion-2-777888">
          <div data-mz-widget="777888">
            <div><span>月销售额</span><span><span>₽9408.92 ≈ ¥771.53</span></span></div>
          </div>
        </div>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    eq(out[0].price, 0, '面板换算文案不得当作采集价');
  }

  section('采集价：ERP 面板标签不得污染标题与评分');
  {
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/title-guard-121212/">
          <div class="tsBody500Medium">Елочная игрушка шар серебристый</div>
          <div class="c35_5_0-a0"><span class="tsHeadline500Medium"><span>1 250</span><span>₽</span></span></div>
        </a>
        <div id="mz-insertion-3-121212">
          <div data-mz-widget="121212"><div>Светильник-проектор новогодний настенный большой</div></div>
        </div>
      </div>`;
    const out = runCollect(html);
    eq(out[0].title, 'Елочная игрушка шар серебристый', '标题必须来自商品卡，不能来自插件面板');
    eq(out[0].price, 1250, '千分位空格价格应解析为 1250');
  }

  section('采集价回归：真实事故 SKU 5866193069（页面 299₽ / 常规 318₽，面板月销售额 ₽230 ≈ ¥18.86 → 曾入库 23018.86）');
  {
    // 该 fixture 按线上真实卡片还原：
    //   - Ozon 卡价 299 ₽ 是渐变高亮 span，价格数字与 ₽ 分属两个文本节点；
    //   - 常规价 318 ₽（С другими банками）用较小字号，同一价格容器内；
    //   - 插件面板注入在 tile 内，含 "月销售额 ₽230 ≈ ¥18.86"（月销量 2 件）。
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/ukrashenie-na-prazdnik-novogodnee-1-sht-zelenyy-5866193069/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8612345678.jpg">
          <div class="tsBody500Medium">Украшение на праздник новогоднее 1 шт зеленый</div>
          <div class="c35_7_0-a0">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#0a0,#080)"><span>299</span><span>₽</span></span>
            <span class="tsHeadline450Medium"><span>318</span><span>₽</span></span>
          </div>
        </a>
        <div id="mz-insertion-7-5866193069">
          <div data-mz-widget="5866193069">
            <div class="ant-row"><span>月销售额</span><span><span>₽230 ≈ ¥18.86</span></span></div>
            <div class="ant-row"><span>月销量</span><span>2</span></div>
          </div>
        </div>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    const item = out[0];
    eq(item.price, 299, '采集价必须是页面卡价 299₽');
    // 划线价由「列表页补充字段」探针按删除线补齐（见 list_extra.test.js 同款 fixture），
    // 这里只守红线：要么没取到，要么必须是 318 这一量级的真实价格。
    assert(item.old_price === 0 || item.old_price === 318, '划线价只允许 0 或真实常规价 318，实际=' + item.old_price);
    assert(item.price !== 23018.86, '采集价不得是面板月销售额拼接值 23018.86');
    assert(item.price < 1000, '采集价量级必须落在真实售价区间，实际=' + item.price);
  }

  section('币种回归：Ozon 中国区把价格显示成人民币（12,97 ¥），不得被当成「插件换算文案」丢弃');
  {
    // 该 fixture 逐字取自 2026-11-04 真实页面 DOM（Electron 实测导出）：
    //   - 现价 span 内文本是 "12,97 ¥"（逗号小数，人民币标价）；
    //   - 划线价 "68,96 ¥" 是兄弟节点，带删除线；
    //   - 插件面板在 tile 内，给的是 "₽2508 ≈ ¥205.66"（月销售额，双币种文案）。
    // 上一版把 ¥ 当噪音整段丢弃 → 采集价全 0。
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/elochka-5952739648/">
          <img src="https://ir-20.ozonstatic.cn/s3/multimedia-1-2/wc500/8530063851.jpg">
          <div class="tsBody500Medium">Елочная игрушка 1 см ёлка разноцветный 100 шт</div>
          <div class="s2g_22 s3g_22 c35_6_3-a c35_6_3-c4">
            <div class="c35_6_3-a0">
              <span class="c35_6_3-a1 tsHeadline500Medium" style="background-image:linear-gradient(225deg, #F1117E 0%, #F1117E 100%);">12,97 ¥</span>
              <span class="c35_6_3-a1 tsBodyControl400Small"><span><span style="text-decoration:line-through">68,96 ¥</span></span></span>
              <span class="tsBodyControl400Small">−81%</span>
            </div>
          </div>
        </a>
        <div id="mz-insertion-1-5952739648">
          <div data-mz-widget="5952739648">
            <div class="ant-row"><span>月销售额</span><span><span>₽2508 ≈ ¥205.66</span></span></div>
            <div class="ant-row"><span>月销量</span><span>15</span></div>
          </div>
        </div>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    const item = out[0];
    eq(item.price, 12.97, '人民币标价必须能采到（12,97 ¥ → 12.97）');
    eq(item.price_currency, 'CNY', '必须回传币种 CNY，供 Rust 侧折算成卢布');
    assert(item.old_price === 0 || item.old_price === 68.96, '划线价只允许 0 或 68.96，实际=' + item.old_price);
    assert(item.price !== 205.66, '不得把面板的 ¥ 换算值当月销售额价格');
  }

  section('评价数回归：真实卡片文本 "4.8 496 отзывов" 曾被拼成 8496（评分小数位并入评价数）');
  {
    // fixture 逐字取自 2026-11-08 Electron 实测 SKU 3740778074 的列表卡片 innerText：
    //   "Цена что надо 1 242 ₽ <标题> 4.8 496 отзывов Завтра"
    // 旧正则 /(\d[\d\s]*)\s*отзыв/ 从评分的小数位「8」起吞掉空格和「496」→ review_count=8496。
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/radiokonstruktor-fm-radio-3740778074/">
          <div class="tsBody500Medium">Радиоконструктор FM радио DIY набор</div>
          <div class="c35_6_4-a0">
            <span class="tsHeadline500Medium" style="background-image:linear-gradient(90deg,#0a0,#080)"><span>1 242</span><span>₽</span></span>
          </div>
          <div class="tsBody400Small">Цена что надо</div>
          <div class="tsBodyControl400Small">4.8 496 отзывов</div>
        </a>
      </div>`;
    const out = runCollect(html);
    assert(Array.isArray(out) && out.length === 1, '应解析出 1 个商品');
    eq(out[0].price, 1242, '采集价应为卡片挂牌价 1242');
    eq(out[0].rating, 4.8, '评分应为 4.8');
    eq(out[0].review_count, 496, '评价数必须是 496，不得把评分尾数字拼进来（8496）');
  }

  section('评价数回归：千分位评价数 "12 345 отзывов" 仍要正确解析');
  {
    const html = `
      <div class="tile-root">
        <a href="https://www.ozon.ru/product/big-reviews-777777/">
          <div class="tsBody500Medium">Популярный товар для дома и дачи</div>
          <div class="c35_6_4-a0"><span class="tsHeadline500Medium"><span>1 999</span><span>₽</span></span></div>
          <div class="tsBodyControl400Small">4.9 12 345 отзывов</div>
        </a>
      </div>`;
    const out = runCollect(html);
    eq(out[0].rating, 4.9, '评分应为 4.9');
    eq(out[0].review_count, 12345, '评价数应为 12345');
  }

  console.log(`\n=== stage1_collect.test.js: ${passed} passed, ${failed} failed ===`);
  if (failed > 0) {
    console.error('FAILURES:\n' + fails.map(m => ' - ' + m).join('\n'));
    process.exit(1);
  }
}

try {
  main();
} catch (e) {
  console.error(e);
  process.exit(1);
}
