// 在 Node + jsdom 下运行拼多多探针的 fixture 测试（无需启动浏览器、无需登录态）。
//
// 覆盖三条探针的核心判定：
//  1. pdd_parse_result   —— 结果卡片解析 / 链接规范化 / 无结果识别 / 排除非商品链接
//  2. pdd_extract_detail —— 标题/价格/尺寸/重量/起订/销量 的抽取与「可被 Rust 解析器读取」约束
//  3. pdd_image_search   —— 模拟 file input 上传的成功与失败路径
//
// 运行：node server/shared/js/test/pdd_probe.test.js
const fs = require('fs');
const path = require('path');
const { JSDOM, VirtualConsole } = require('jsdom');

const PARSE_SRC = fs.readFileSync(path.join(__dirname, '..', 'pdd_parse_result.js'), 'utf8');
const DETAIL_SRC = fs.readFileSync(path.join(__dirname, '..', 'pdd_extract_detail.js'), 'utf8');
const IMG_SRC = fs.readFileSync(path.join(__dirname, '..', 'pdd_image_search.js'), 'utf8');
const PAGE_STATE_SRC = fs.readFileSync(path.join(__dirname, '..', 'pdd_page_state.js'), 'utf8');
const CHECK_LOGIN_SRC = fs.readFileSync(path.join(__dirname, '..', 'pdd_check_login.js'), 'utf8');
const PDD_LOGIN_SRC = fs.readFileSync(path.join(__dirname, '..', 'pdd_login.js'), 'utf8');

/**
 * 测试里把「入口水合等待」压到 300ms，避免用例真等 12s。
 * 生产默认 12000ms，由探针内部常量决定。
 */
const TEST_ENTRY_WAIT_MS = 300;

let passed = 0;
let failed = 0;
const fails = [];

function assert(cond, msg) {
  if (cond) { passed++; }
  else { failed++; fails.push(msg); console.error('  ✗ ' + msg); }
}
function section(name) { console.log('\n# ' + name); }

/** 构造一个拼多多域下的 jsdom 环境，并屏蔽 jsdom 未实现的噪声（scrollTo 等）。 */
function makeDom(html, setup) {
  const vc = new VirtualConsole();
  vc.on('jsdomError', () => {}); // 忽略 "Not implemented: window.scrollTo"
  const dom = new JSDOM(html, {
    runScripts: 'outside-only',
    url: 'https://pifa.pinduoduo.com/search',
    virtualConsole: vc,
  });
  // 探测脚本里有 scrollTo 懒加载滚动；jsdom 未实现，桩掉以免污染结果。
  dom.window.scrollTo = () => {};
  if (setup) setup(dom.window);
  return dom;
}

function runParse(html) {
  const dom = makeDom(html);
  return dom.window.eval(PARSE_SRC); // 同步 IIFE -> 直接返回对象
}
async function runDetail(html, setup) {
  const dom = makeDom(html, setup);
  return dom.window.eval(DETAIL_SRC); // async IIFE -> Promise
}
async function runImageSearch(html, setup) {
  const { r } = await runImageSearchWithWin(html, setup);
  return r;
}

/** 同 runImageSearch，但额外把 window 交回来，便于断言「点了哪个元素」。 */
async function runImageSearchWithWin(html, setup) {
  const dom = makeDom(html, (w) => {
    // jsdom 未实现 DataTransfer 构造器（Chromium 里有），这里做最小桩。
    w.DataTransfer = function DataTransferStub() {
      this.files = [];
      this.items = { add: (f) => { this.files.push(f); } };
    };
    // jsdom 的 input.files setter 会做 FileList 品牌校验，上面桩出来的是普通数组，
    // 会被拒绝（真实 Chromium 接受的正是 DataTransfer.files 这个 FileList）。
    // 这里把原型上的 files 访问器换成可写 own property，仅用于让测试跑通，
    // 不改变生产行为。
    Object.defineProperty(w.HTMLInputElement.prototype, 'files', {
      get() { return this.__jzcFiles || null; },
      set(v) { this.__jzcFiles = v; },
      configurable: true,
    });
    // 入口等待窗口对生产是 12s；测试里压到 300ms，否则失败路径用例要跑满 12 秒。
    w.__JZC_PDD_ENTRY_WAIT_MS__ = TEST_ENTRY_WAIT_MS;
    if (setup) setup(w);
    // 真实页面在 dropzone 收到图片后会立刻挂出 `.uploading`（探针靠它判断「注入已生效」）。
    // 默认给所有用例装上这个反应；需要验证「无反应 ⇒ 失败」的用例把
    // __JZC_TEST_AUTO_ACCEPT__ 置 false 即可。
    if (w.__JZC_TEST_AUTO_ACCEPT__ !== false) {
      w.document.addEventListener('change', (e) => {
        const t = e.target;
        if (!t || t.type !== 'file') return;
        if (w.document.querySelector('.uploading')) return;
        const d = w.document.createElement('div');
        d.className = 'uploading';
        w.document.body.appendChild(d);
      }, true);
    }
  });
  const r = await dom.window.eval(IMG_SRC);
  return { r, w: dom.window };
}

async function main() {
  // =====================================================================
  section('parse: 正常结果页 —— 解析卡片并规范成 /goods/detail/?gid=');
  {
    const html = `
    <ul>
      <li class="goods-item-xY7d">
        <a href="https://pifa.pinduoduo.com/goods.html?goods_id=111222333&source=isearch">
          <div class="goods-name">黄金吊坠 A</div>
        </a>
      </li>
      <li class="goods-item-xY7d">
        <a href="https://pifa.pinduoduo.com/goods.html?goods_id=444555666">
          <div class="goods-name">黄金吊坠 B</div>
        </a>
      </li>
      <li class="goods-item-xY7d">
        <a href="/goods.html?goods_id=777888999">
          <div class="goods-name">黄金吊坠 C（相对路径）</div>
        </a>
      </li>
    </ul>`;
    const r = runParse(html);
    assert(r.count === 3, '应解析出 3 个结果，实际 ' + r.count);
    assert(
      r.firstHref === 'https://pifa.pinduoduo.com/goods/detail/?gid=111222333',
      'firstHref 应为规范后的第一条链接，实际 ' + r.firstHref
    );
    assert(r.firstFewHrefs.length === 3, 'firstFewHrefs 应有 3 条，实际 ' + r.firstFewHrefs.length);
    assert(
      r.firstFewHrefs[2] === 'https://pifa.pinduoduo.com/goods/detail/?gid=777888999',
      '相对路径应补全域名，实际 ' + r.firstFewHrefs[2]
    );
    assert(r.noResult === false, '有结果时 noResult 应为 false');
    assert(r.url.indexOf('pifa.pinduoduo.com') >= 0, 'url 字段应带上当前地址');
  }

  // =====================================================================
  section('parse: 必须排除店铺/客服/登录等非商品链接');
  {
    const html = `
    <ul>
      <li class="goods-item">
        <a href="https://pifa.pinduoduo.com/mall.html?mall_id=1">某某旗舰店</a>
      </li>
      <li class="goods-item">
        <a href="https://pifa.pinduoduo.com/goods.html?goods_id=555666777">真商品</a>
      </li>
      <li class="goods-item">
        <a href="https://login.pinduoduo.com/">登录</a>
      </li>
    </ul>`;
    const r = runParse(html);
    assert(r.count === 1, '只应保留 1 条真实商品链接，实际 ' + r.count);
    assert(r.firstHref.indexOf('gid=555666777') >= 0, '保留的应是商品链接，实际 ' + r.firstHref);
  }

  // =====================================================================
  section('parse: 无果页 —— noResult=true 且 count=0');
  {
    const html = `
    <div class="empty-wrap">
      <p>抱歉，没有找到相关商品，换个关键词试试吧</p>
    </div>`;
    const r = runParse(html);
    assert(r.count === 0, '无结果时 count 应为 0，实际 ' + r.count);
    assert(r.noResult === true, '命中无结果文案应置 noResult=true');
    assert(r.firstHref === '', '无结果时 firstHref 应为空串');
    assert(r.firstFewHrefs.length === 0, '无结果时 firstFewHrefs 应为空数组');
  }

  // =====================================================================
  section('parse: 容器类名改版 —— 整页兜底扫描仍能命中');
  {
    // 全部卡片容器class都换掉，只能靠锚点扫出来了
    const html = `
    <div>
      <a href="https://pifa.pinduoduo.com/goods.html?goods_id=123123123">A</a>
      <a href="https://pifa.pinduoduo.com/goods.html?goods_id=456456456">B</a>
    </div>`;
    const r = runParse(html);
    assert(r.count === 2, '兜底扫描应命中 2 条，实际 ' + r.count);
    assert(r.stage === 'document-fallback', '应走 document-fallback 阶段，实际 ' + r.stage);
  }

  // =====================================================================
  section('parse: 重复的同一商品按 href 去重');
  {
    const html = `
    <div>
      <a href="https://pifa.pinduoduo.com/goods.html?goods_id=999888777">A</a>
      <a href="https://pifa.pinduoduo.com/goods.html?goods_id=999888777&from=list">A 重复</a>
    </div>`;
    const r = runParse(html);
    assert(r.count === 1, '同一 goods_id 应去重为 1 条，实际 ' + r.count);
  }

  // =====================================================================
  section('parse: 结果页应带回卡片主图，供详情页空图时兜底');
  {
    const html = `
    <div class="goods-item">
      <a href="https://pifa.pinduoduo.com/goods.html?goods_id=123456789">
        <img src="data:image/gif;base64,R0lGODlhAQABAAAAACw="
             data-src="https://img.pddpic.com/mms-material-img/goods-abc.jpg">
      </a>
    </div>`;
    const r = runParse(html);
    assert(!!r.imageByHref, '结果页应返回 imageByHref');
    const key = 'https://pifa.pinduoduo.com/goods/detail/?gid=123456789';
    const img = r.imageByHref && r.imageByHref[key];
    assert(!!img, '应能按规范化后的详情链接取到主图，实际 ' + JSON.stringify(r.imageByHref));
    assert(!!img && img.includes('img.pddpic.com'), '应优先取 data-src 的真实商品图');
  }

  // =====================================================================
  section('detail: 标题/价格/本月销/起订 —— 输出符合 Rust 解析器契约');
  {
    const html = `
    <div class="goods-main">
      <h1 class="goods-name-pLo">足金999吊坠富贵的象征</h1>
      <div class="price-wrap"><span class="current-price">¥1,280.50</span></div>
      <div class="sales-line">已售1.2万件</div>
      <div class="moq-line">2件起订</div>
      <div class="stock-line">现货库存3200</div>
      <div class="ship-line">48小时发货</div>
      <div class="free-line">全场包邮</div>
      <img class="main-img" src="https://img.pddpic.com/pdd/abc123.jpg">
      <img class="sub-img" data-src="https://t01img.yangkeduo.com/pdd/def456.jpg">
    </div>`;
    const r = await runDetail(html);
    assert(r.spec.indexOf('足金999吊坠') >= 0, '标题应抽到，实际 ' + r.spec);

    // price_text 必须是「¥ + 数字」形态，parse_price 才能命中
    assert(/^¥/.test(r.price_text), 'price_text 应以 ¥ 开头，实际 ' + r.price_text);
    assert(r.price_text.indexOf('1280.5') >= 0, '应保留小数并去掉千分位，实际 ' + r.price_text);

    // 「1.2万」必须在探针内归一为纯数字，否则 Rust 侧只会读到 1
    assert(r.monthly_sales_text === '12000', '月销应归一为 12000，实际 ' + r.monthly_sales_text);
    assert(r.stock_text === '3200', '库存应为 3200，实际 ' + r.stock_text);

    // moq_text 必须保留「起订」关键字，否则 parse_moq 判定为未取到
    assert(/起订/.test(r.moq_text), 'moq_text 应含「起订」关键字，实际 ' + r.moq_text);

    assert(r.freight_text === '包邮', '包邮应被识别，实际 ' + r.freight_text);
    assert(/48小时发货/.test(r.shipping_time_text), '应抽到发货时间，实际 ' + r.shipping_time_text);
    assert(r.link.indexOf('goods_id=') >= 0 || r.link.indexOf('pinduoduo.com') >= 0,
      'link 应回传当前详情页地址，实际 ' + r.link);
    assert(r.images.length >= 1, '应至少抽到 1 张图，实际 ' + r.images.length);
    assert(r.images.every((u) => /pddpic\.com|yangkeduo\.com|pinduoduo\.com/.test(u)),
      '图片必须来自拼多多系 CDN，实际 ' + JSON.stringify(r.images));
  }

  // =====================================================================
  section('detail: 尺寸必须是纯三元组（parse_volume 会取前 3 个数字）');
  {
    const html = `
    <div class="goods-main">
      <h1 class="goods-name">银手镯</h1>
      <div class="param-row"><span>尺寸</span><span>25x20x10cm</span></div>
    </div>`;
    const r = await runDetail(html);
    assert(r.dims_text === '25x20x10', 'dims_text 应为纯三元组 "25x20x10"，实际 ' + JSON.stringify(r.dims_text));
  }

  // =====================================================================
  section('detail: 无尺寸上下文的数字不得被当成尺寸');
  {
    // 「3件装」里只有一个数字且没有尺寸语境，不应产出 dims_text
    const html = `
    <div class="goods-main">
      <h1 class="goods-name">银手镯</h1>
      <div class="pack-row">3件装特惠</div>
    </div>`;
    const r = await runDetail(html);
    assert(r.dims_text === '', '缺少尺寸语境时 dims_text 应为空，实际 ' + JSON.stringify(r.dims_text));
  }

  // =====================================================================
  section('detail: 重量必须带单位（kg / g）');
  {
    const htmlKg = `
    <div class="goods-main">
      <h1 class="goods-name">足金摆件</h1>
      <div class="param-row"><span>毛重</span><span>0.5kg</span></div>
    </div>`;
    const rKg = await runDetail(htmlKg);
    assert(rKg.weight_text === '0.5kg', 'kg 形态应保留 kg 单位，实际 ' + JSON.stringify(rKg.weight_text));

    const htmlG = `
    <div class="goods-main">
      <h1 class="goods-name">足金豆子</h1>
      <div class="param-row"><span>净重</span><span>500克</span></div>
    </div>`;
    const rG = await runDetail(htmlG);
    assert(rG.weight_text === '500g', '克形态应归一为 g 单位，实际 ' + JSON.stringify(rG.weight_text));
  }

  // =====================================================================
  section('detail: 图片过滤 —— 只留拼多多 CDN，排除占位图/图标/第三方图');
  {
    const html = `
    <div class="goods-main">
      <h1 class="goods-name">黄金转运珠</h1>
      <img src="https://img.pddpic.com/pdd/real1.jpg">
      <img src="https://cdn-third-party.com/other.jpg">
      <img src="https://img.pddpic.com/pic/placeholder-default.png">
      <img data-src="https://img.pddpic.com/pdd/real2.jpg">
    </div>`;
    const r = await runDetail(html);
    assert(r.images.some((u) => /real1\.jpg/.test(u)), '应保留真实主图 real1.jpg');
    assert(r.images.some((u) => /real2\.jpg/.test(u)), '应保留懒加载图 real2.jpg（data-src）');
    assert(!r.images.some((u) => /third-party/.test(u)), '第三方域名的图必须排除');
    assert(!r.images.some((u) => /placeholder-default/.test(u)), '占位图必须排除');
    assert(/^https?:\/\//.test(r.image), 'image 必须是绝对地址，实际 ' + r.image);
  }

  // =====================================================================
  section('detail: 空页面不得崩溃，返回结构化空值');
  {
    const r = await runDetail('<html><body></body></html>');
    assert(r && typeof r === 'object', '空页面应返回对象而非抛错');
    assert(typeof r.spec === 'string', 'spec 应为字符串');
    assert(typeof r.price_text === 'string', 'price_text 应为字符串');
    assert(Array.isArray(r.images), 'images 应为数组');
    assert(Array.isArray(r.reference_images), 'reference_images 应为数组');
    assert(r.debug && Array.isArray(r.debug.errors), 'debug.errors 应为数组便于排障');
  }

  // =====================================================================
  section('detail: SKU 明细 —— 逐规格价格/起批数应被抽到 skus 数组');
  {
    // 拼多多批发站详情页常把每个规格的「规格名 + 价格」列在 sku 容器里
    const html = `
    <div class="goods-main">
      <h1 class="goods-name">不锈钢多士炉</h1>
      <div class="sku-list">
        <ul class="sku-items">
          <li class="sku-item">不锈钢/2片 ¥140</li>
          <li class="sku-item">不锈钢/4片 ¥200</li>
          <li class="sku-item">不锈钢/6片 ¥320</li>
        </ul>
      </div>
      <div class="moq-line">1台起批</div>
      <div class="free-line">全场包邮</div>
    </div>`;
    const r = await runDetail(html);
    assert(Array.isArray(r.skus), 'skus 应为数组，实际 ' + JSON.stringify(r.skus));
    assert(r.skus.length === 3, '应解析到 3 个 SKU，实际 ' + r.skus.length);
    assert(r.skus[0].spec === '不锈钢/2片', '首个 SKU 规格应为「不锈钢/2片」，实际 ' + r.skus[0].spec);
    assert(r.skus[2].price === 320, '第三个 SKU 价格应为 320，实际 ' + r.skus[2].price);
    assert(r.debug.sku_strategy === 'sku-dom', 'sku_strategy 应为 sku-dom，实际 ' + r.debug.sku_strategy);
    assert(r.debug.sku_count === 3, 'sku_count 应为 3，实际 ' + r.debug.sku_count);
    // 聚合 price 应取最低 SKU 价（供利润核算），freight 仍由 freight_text 解析
    assert(r.freight_text === '包邮', '运费仍应被识别，实际 ' + r.freight_text);
  }

  // =====================================================================
  // 回归（2026-11-05）：拼多多批发站「SKU 明细表」是 div.sku-list-row 结构
  // （每行 = 一个规格组合 + div.sku-price），与旧版假设的 ul/li 完全不同；
  // 且起批量写在 div.info-row（标签+数值同节点 "起批量2件"）。
  // 真实页面 sku-title 内嵌 <style>，vtext 必须剔除之，否则规格名会混入 CSS。
  section('detail: 批发站 sku-list-row 明细表 + info-row 起批量（真实结构）');
  {
    const html = `
    <div class="goodsHeadInfoR">
      <div class="sc-fBWQRz">
        <div class="list-wrapper"><div class="sc-bbSZdi">
          <div class="sku-list-row"><div class="info-area">
            <div class="sku-title"><style>.beast-core-ellipsis-1{color:red}</style><div><div class="elli">珍珠白AAA材质【专业采耳神器-边看边掏】；顶配-豪华款【9900W带盖】小孩大人通用</div></div></div>
            <div class="sku-price">¥23.05</div>
          </div></div>
          <div class="sku-list-row"><div class="info-area">
            <div class="sku-title"><div><div class="elli">珍珠白AAA材质【专业采耳神器-边看边掏】；高配-升级款【3600W吴盖】小孩大人通用</div></div></div>
            <div class="sku-price">¥22.13</div>
          </div></div>
          <div class="sku-list-row"><div class="info-area">
            <div class="sku-title"><div><div class="elli">珍珠白AAA材质【专业采耳神器-边看边掏】；仅苹果用【76w简像素】无配件</div></div></div>
            <div class="sku-price">¥18.81</div>
          </div></div>
          <div class="sku-list-row"><div class="info-area">
            <div class="sku-title"><div><div class="elli">经典黑AAA材质【专业采耳神器-边看边掏】；顶配-豪华款【9900W带盖】小孩大人通用</div></div></div>
            <div class="sku-price">¥23.05</div>
          </div></div>
        </div></div>
      </div>
      <div class="info-row">起批量2件</div>
      <div class="info-row">已售6536件</div>
      <div class="info-row">全店2件起批全场包邮</div>
    </div>`;
    const r = await runDetail(html);
    assert(Array.isArray(r.skus), 'sku-list-row 场景下 skus 应为数组');
    assert(r.skus.length === 4, '应解析 4 个 SKU，实际 ' + r.skus.length);
    assert(r.debug.sku_strategy === 'sku-list-row', '策略应为 sku-list-row，实际 ' + r.debug.sku_strategy);
    // 规格名不得混入 <style> 的 CSS 文本
    assert(!r.skus[0].spec.includes('beast-core-ellipsis'), '规格名不得混入内嵌 CSS，实际 ' + r.skus[0].spec);
    assert(r.skus[0].spec.includes('珍珠白AAA材质') && r.skus[0].spec.includes('顶配-豪华款'), '规格名应拼接款式+型号，实际 ' + r.skus[0].spec);
    assert(r.skus.some((s) => s.price === 23.05) && r.skus.some((s) => s.price === 18.81), '应出现 23.05 与 18.81 两种规格价');
    // 起批量：info-row "起批量2件" → moq_text 必须含关键字且数字紧贴，Rust parse_moq 才读得到
    assert(r.moq_text === '起批2', 'moq_text 应为「起批2」(数字紧贴关键字)，实际 ' + JSON.stringify(r.moq_text));
    assert(r.debug.moq_strategy === 'keyword-near-number', 'moq 策略应为 keyword-near-number，实际 ' + r.debug.moq_strategy);
  }

  // =====================================================================
  section('detail: SKU 价格带千分位/小数也应正确解析');
  {
    const html = `
    <div class="goods-main">
      <h1 class="goods-name">金项链</h1>
      <div class="sku-list">
        <li class="sku-item">细款 ¥1,280.50</li>
        <li class="sku-item">粗款 ¥2,560.00</li>
      </div>
    </div>`;
    const r = await runDetail(html);
    assert(r.skus.length === 2, '应解析到 2 个 SKU，实际 ' + r.skus.length);
    assert(r.skus[0].price === 1280.5, '千分位+小数应正确解析为 1280.5，实际 ' + r.skus[0].price);
    assert(r.skus[1].price === 2560, '第二个 SKU 价格应为 2560，实际 ' + r.skus[1].price);
  }

  // =====================================================================
  section('detail: 运费带具体金额应被抽到（非包邮场景）');
  {
    const html = `
    <div class="goods-main">
      <h1 class="goods-name">银手镯</h1>
      <div class="price-wrap"><span class="current-price">¥88.00</span></div>
      <div class="freight-panel">运费 ¥10</div>
    </div>`;
    const r = await runDetail(html);
    assert(r.freight_text.indexOf('运费') >= 0, '应抽到运费文案，实际 ' + r.freight_text);
    assert(r.debug.freight_strategy === 'panel', '应命中 panel 策略，实际 ' + r.debug.freight_strategy);
  }

  // =====================================================================
  // 回归（2026-10-31）：页面上「本来就有」的隐藏 file input 不是上传目标。
  // 旧版一进来就 findInput() 命中它 → 相机从没被点 → 注入后页面毫无反应，
  // 探针却回 ok=true，上层白等 30s 才报「未跳转到结果页」。
  section('image_search: 游离的隐藏 file input 不得被当作上传目标');
  {
    const html = `<input type="file" accept=".jpg,.jpeg,.png" style="display:none">`;
    const r = await runImageSearch(html, (w) => {
      // 最小 jpeg data URL（真实链路由 Electron 主进程下载后写入）
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      // 该 input 本身不可见（display:none 在 jsdom 里量不到尺寸）
    });
    assert(r.ok === false, '没有可点的相机入口时必须失败，实际 ' + JSON.stringify(r));
    assert(r.inputFound === false, '不得把游离 file input 当上传目标，实际 inputFound=' + r.inputFound);
    assert(r.size > 0, '图片仍应被构造成 File（失败发生在寻找上传层阶段）');
  }

  // =====================================================================
  section('image_search: 上传层已打开时直接使用层内 input');
  {
    const html = `
      <div class="drag-area">
        <input type="file" accept=".jpg,.jpeg,.png" style="display:none">
      </div>`;
    const r = await runImageSearch(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 400, height: 200, right: 400, bottom: 200 };
      };
    });
    assert(r.ok === true, '层已开时应直接注入成功，实际 ' + JSON.stringify(r));
    assert(r.inputFound === true, '应找到层内 input');
    assert(r.stage === 'layer-already-open', 'stage 应为 layer-already-open，实际 ' + r.stage);
  }

  // =====================================================================
  section('image_search: 页面完全没有 input 时应明确失败而非静默');
  {
    const html = `<div class="search-box">没有上传入口</div>`;
    const r = await runImageSearch(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
    });
    assert(r.ok === false, '无 input 时应返回 ok=false');
    assert(r.inputFound === false, 'inputFound 应为 false');
    assert(typeof r.reason === 'string' && r.reason.length > 0, '应给出失败原因，实际 ' + JSON.stringify(r.reason));
  }

  // =====================================================================
  // 回归（2026-10-31）：页面原有隐藏 input + 点相机才挂出上传层。
  // 必须真的点相机，且注入到「层内新出现的 input」，不能注入原有那个隐藏 input。
  section('image_search: 页面已有隐藏 file input 时仍必须点相机并向层内 input 注入');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon search-icon"></span>
          <span class="beast-icon img-icon"></span>
          <input value="">
        </div>
      </div>
      <input id="stray" type="file" accept=".jpg,.jpeg,.png" style="display:none">`;
    let clickedImg = false;
    let injectedInto = '';
    const { r } = await runImageSearchWithWin(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
      w.document.querySelector('#stray').addEventListener('change', () => { injectedInto = 'stray'; });
      w.document.querySelector('.img-icon').addEventListener('click', () => {
        clickedImg = true;
        if (w.document.querySelector('.drag-area')) return;
        const layer = w.document.createElement('div');
        layer.className = 'drag-area';
        const inp = w.document.createElement('input');
        inp.type = 'file';
        inp.setAttribute('accept', '.jpg,.jpeg,.png');
        inp.style.display = 'none';
        inp.addEventListener('change', () => { injectedInto = 'layer'; });
        layer.appendChild(inp);
        w.document.querySelector('.input-container').appendChild(layer);
      });
    });
    assert(clickedImg === true, '必须点击相机打开上传层');
    assert(r.ok === true && r.inputFound === true, '应向层内 input 注入并成功，实际 ' + JSON.stringify(r));
    assert(injectedInto === 'layer', '必须注入上传层内的 input，实际注入了 ' + (injectedInto || '无'));
  }

  // =====================================================================
  // 回归（2026-10-31）：注入后毫无反应时必须明确失败。
  // 旧版把「观察不到反应」当成功，上层于是白等 30s 才报「未跳转到结果页」。
  section('image_search: 注入后页面毫无反应时应判失败，不得假成功');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon img-icon"></span>
          <input value="">
        </div>
      </div>`;
    const r = await runImageSearch(html, (w) => {
      w.__JZC_TEST_AUTO_ACCEPT__ = false;      // 页面不产生 .uploading
      w.__JZC_PDD_INJECT_OBSERVE_MS__ = 400;   // 别真等 6s
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
      // 点相机确实会挂出上传层，但注入后毫无反馈
      w.document.querySelector('.img-icon').addEventListener('click', () => {
        if (w.document.querySelector('.drag-area')) return;
        const layer = w.document.createElement('div');
        layer.className = 'drag-area';
        layer.innerHTML = '<input type="file" accept=".jpg,.jpeg,.png" style="display:none">';
        w.document.querySelector('.input-container').appendChild(layer);
      });
    });
    assert(r.ok === false, '无反应时必须 ok=false，实际 ' + JSON.stringify(r));
    assert(r.observed === 'no-visible-reaction', 'observed 应为 no-visible-reaction，实际 ' + r.observed);
    assert(/无任何反应/.test(r.reason), '原因应说明页面无反应，实际 ' + r.reason);
  }

  // =====================================================================
  section('image_search: 未提供图片数据时应明确失败');
  {
    const html = `<input type="file" accept=".jpg">`;
    const r = await runImageSearch(html); // 不设置 __JZC_PDD_IMAGE_DATA_URL__
    assert(r.ok === false, '缺图片数据时应 ok=false');
    assert(/缺失/.test(r.reason), '原因应说明数据缺失，实际 ' + r.reason);
  }

  // =====================================================================
  // 回归：线上真实结构是「放大镜 .search-icon 在前、相机 .img-icon 在后」。
  // 旧实现把候选拼成一个选择器再取第一个可见项，必然点中放大镜 → 永远等不到上传层。
  section('image_search: 放大镜与相机共存时必须点相机（.search-icon 不得抢先命中）');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon search-icon"></span>
          <span class="beast-icon img-icon"></span>
          <input value="">
        </div>
      </div>`;
    let clickedSearch = false;
    let clickedImg = false;
    const { r } = await runImageSearchWithWin(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
      w.document.querySelector('.search-icon').addEventListener('click', () => { clickedSearch = true; });
      // 只有相机点击会挂出上传层（模拟真实 SPA 行为）
      w.document.querySelector('.img-icon').addEventListener('click', () => {
        clickedImg = true;
        if (w.document.querySelector('.drag-area')) return;
        const layer = w.document.createElement('div');
        layer.className = 'drag-area';
        layer.innerHTML = '<input type="file" accept=".jpg,.jpeg,.png" style="display:none">';
        w.document.querySelector('.input-container').appendChild(layer);
      });
    });
    assert(clickedImg === true, '必须点到相机 .img-icon');
    assert(clickedSearch === false, '不得点中放大镜 .search-icon');
    assert(r.entrySelector === '.input-container .img-icon', '入口选择器应为精确的 .input-container .img-icon，实际 ' + r.entrySelector);
    assert(r.ok === true && r.inputFound === true, '应找到上传层 input 并注入成功，实际 ' + JSON.stringify(r));
  }

  // =====================================================================
  // 回归：相机是受控 Popover 的触发器，缺 hover 直接 click 会被 onVisibleChange
  // 把状态覆盖成「历史搜索」层。要求点击前必须已派发 mouseover。
  section('image_search: 点击相机前必须先派发鼠标移入（否则弹层被覆盖成历史搜索）');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon search-icon"></span>
          <span class="beast-icon img-icon"></span>
          <input value="">
        </div>
      </div>`;
    let hovered = false;
    let hoverBeforeClick = null;
    const { r } = await runImageSearchWithWin(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
      const icon = w.document.querySelector('.img-icon');
      icon.addEventListener('mouseover', () => { hovered = true; });
      icon.addEventListener('click', () => {
        hoverBeforeClick = hovered;
        const layer = w.document.createElement('div');
        layer.className = 'drag-area';
        layer.innerHTML = '<input type="file" accept=".jpg,.jpeg,.png" style="display:none">';
        w.document.querySelector('.input-container').appendChild(layer);
      });
    });
    assert(hoverBeforeClick === true, 'click 触发时 mouseover 必须已经发生过，实际 ' + hoverBeforeClick);
    assert(r.ok === true, '应注入成功，实际 ' + JSON.stringify(r));
  }

  // =====================================================================
  // 回归：相机点击是 toggle（`2===d ? f(0) : f(2)`）。第一次点开出的是别的层时，
  // 必须能重试并在第二轮成功，而不是直接判定失败。
  section('image_search: 首次点击只开出历史层时应重试并成功');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon search-icon"></span>
          <span class="beast-icon img-icon"></span>
          <input value="">
        </div>
      </div>`;
    let clicks = 0;
    const { r } = await runImageSearchWithWin(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
      w.document.querySelector('.img-icon').addEventListener('click', () => {
        clicks += 1;
        const box = w.document.querySelector('.input-container');
        const old = w.document.querySelector('.history, .drag-area');
        if (old) old.remove();
        if (clicks === 1) {
          const history = w.document.createElement('div');
          history.className = 'history';
          box.appendChild(history);
        } else {
          const layer = w.document.createElement('div');
          layer.className = 'drag-area';
          layer.innerHTML = '<input type="file" accept=".jpg,.jpeg,.png" style="display:none">';
          box.appendChild(layer);
        }
      });
    });
    assert(clicks >= 2, '应在首轮失败后再次点击，实际点击 ' + clicks + ' 次');
    assert(r.ok === true && r.inputFound === true, '重试后应注入成功，实际 ' + JSON.stringify(r));
    assert(r.attempts >= 2, 'attempts 应反映真实点击轮次，实际 ' + r.attempts);
  }

  // =====================================================================
  // 回归（2026-10-30）：批发站是 SPA，readyState=complete 不等于 header 已渲染。
  // 旧版发现入口不存在就立刻返回 entry-not-found，把「页面还没画出来」误判成
  // 「页面结构变了」，线上 100% 失败且日志看不出原因。
  section('image_search: 入口延迟渲染时应等待，不得立刻放弃');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon search-icon"></span>
          <input value="">
        </div>
      </div>`;
    const { r } = await runImageSearchWithWin(html, (w) => {
      w.__JZC_PDD_ENTRY_WAIT_MS__ = 2500; // 本用例需要真实等待窗口
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
      // 模拟 SPA 水合：400ms 后才把相机图标挂上
      setTimeout(() => {
        const icon = w.document.createElement('span');
        icon.className = 'beast-icon img-icon';
        icon.addEventListener('click', () => {
          const layer = w.document.createElement('div');
          layer.className = 'drag-area';
          layer.innerHTML = '<input type="file" accept=".jpg,.jpeg,.png" style="display:none">';
          w.document.querySelector('.input-container').appendChild(layer);
        });
        w.document.querySelector('.sc-esYiGF').insertBefore(
          icon, w.document.querySelector('input')
        );
      }, 400);
    });
    assert(r.ok === true, '延迟出现的入口应被等到并上传成功，实际 ' + JSON.stringify(r));
    assert(r.inputFound === true, '应找到上传层 input');
    assert(r.waitedMs >= 300, 'waitedMs 应记录真实等待时长，实际 ' + r.waitedMs);
  }

  // =====================================================================
  // 回归（2026-10-30）：失败必须带回现场。以前只回传 stage，日志里看不出是
  // 登录墙 / 风控验证 / 白屏 / 导错域名，只能靠猜页面结构。
  section('image_search: 失败必须回传页面现场快照');
  {
    const html = `<div class="empty">批发站首页</div>`;
    const r = await runImageSearch(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
    });
    assert(r.ok === false, '应失败');
    assert(r.page && typeof r.page === 'object', '应回传 page 快照，实际 ' + JSON.stringify(r.page));
    assert(typeof r.page.url === 'string' && r.page.url.length > 0, '快照应带 url');
    assert(typeof r.page.bodyLen === 'number', '快照应带 bodyLen');
    assert(r.stage === 'blank-page' || r.stage === 'entry-not-found',
      'stage 应为 blank-page 或 entry-not-found，实际 ' + r.stage);
    assert(/stage=/.test(r.reason), '失败原因应带上 stage，实际 ' + r.reason);
    assert(/url=/.test(r.reason), '失败原因应带上页面 url，实际 ' + r.reason);
  }

  // =====================================================================
  section('image_search: 登录墙应分级为 login-wall（不得笼统报 entry-not-found）');
  {
    const html = `<div class="page">请先登录后再搜索</div>`;
    const r = await runImageSearch(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
      w.document.title = '登录 - 拼多多批发';
    });
    assert(r.ok === false, '应失败');
    assert(r.stage === 'login-wall', '应分级为 login-wall，实际 ' + r.stage);
  }

  // =====================================================================
  section('image_search: 风控验证页应分级为 captcha');
  {
    const html = `<div class="page">请完成滑块验证后继续访问</div>`;
    const r = await runImageSearch(html, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
    });
    assert(r.ok === false, '应失败');
    assert(r.stage === 'captcha', '应分级为 captcha，实际 ' + r.stage);
  }

  // =====================================================================
  section('page_state: 现场探针应能识别相机入口是否已渲染');
  {
    const html = `
      <div class="input-container">
        <div class="sc-esYiGF LjvDl">
          <span class="beast-icon search-icon"></span>
          <span class="beast-icon img-icon"></span>
          <input value="">
        </div>
      </div>`;
    const dom = makeDom(html, (w) => {
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 24, height: 24, right: 24, bottom: 24 };
      };
    });
    const s = dom.window.eval(PAGE_STATE_SRC);
    assert(s.host === 'pifa.pinduoduo.com', 'host 应为 pifa.pinduoduo.com，实际 ' + s.host);
    assert(s.hasCamera === true, '应识别到相机入口');
    assert(s.cameraSelector === '.input-container .img-icon',
      '应命中精确选择器，实际 ' + s.cameraSelector);
    assert(s.inputs === 1, '应统计到 1 个 input，实际 ' + s.inputs);
    assert(s.fileInputs === 0, '未开弹层时 file input 应为 0');
  }

  // =====================================================================
  section('page_state: 无相机入口时 hasCamera=false（供 Rust 侧判定首页未就绪）');
  {
    const dom = makeDom('<div class="page">批发站首页</div>');
    const s = dom.window.eval(PAGE_STATE_SRC);
    assert(s.hasCamera === false, '无相机入口时 hasCamera 应为 false');
    assert(s.cameraSelector === '', '无相机入口时 cameraSelector 应为空');
  }

  // =====================================================================
  // 登录态判定（pdd_check_login）：未配置凭据时不清空人工登录态，
  // 配置了才自动登录，所以「判定是否可信」是这条链路的地基。
  section('check_login: 未登录首页应判定 guest 并给出登录入口');
  {
    const html = `
      <div class="header"><a href="https://mms.pinduoduo.com/login/sso">登录/注册</a></div>
      <div class="side">游客身份</div>
      <div class="card">Hi~ 欢迎来到拼多多批发！</div>`;
    const s = makeDom(html).window.eval(CHECK_LOGIN_SRC);
    assert(s.guest === true, '未登录首页 guest 应为 true，实际 ' + JSON.stringify(s));
    assert(s.loggedIn === false, '未登录首页 loggedIn 应为 false');
    assert(s.hasLoginLink === true, '应识别出「登录/注册」入口');
    assert(/login/i.test(s.loginHref), 'loginHref 应为登录地址，实际 ' + s.loginHref);
  }

  section('check_login: 已登录首页应判定 loggedIn');
  {
    const html = `
      <div class="header"><span class="user-name">张三</span></div>
      <div class="menu">我的订单 我的收藏 退出登录</div>
      <div class="page">批发站首页商品</div>`;
    const s = makeDom(html).window.eval(CHECK_LOGIN_SRC);
    assert(s.guest === false, '已登录首页 guest 应为 false，实际 ' + JSON.stringify(s));
    assert(s.loggedIn === true, '已登录首页 loggedIn 应为 true，实际 ' + JSON.stringify(s));
    assert(s.hasLoginLink === false, '已登录首页不应再有登录入口');
  }

  section('check_login: 商品详情页带「登录/注册」字样时不得误判为已登录');
  {
    const html = `
      <div class="header"><a href="/login/sso">登录/注册</a></div>
      <div class="detail">商品标题 价格 ¥12.00</div>`;
    const s = makeDom(html).window.eval(CHECK_LOGIN_SRC);
    assert(s.hasLoginLink === true, '应识别出登录入口');
    assert(s.loggedIn === false, '有登录入口且无用户标记时不得判为已登录');
    assert(s.guest === true, '「登录/注册」是明确游客证据，应判 Guest');
  }

  // =====================================================================
  // 回归（2026-11-09）：旧 GUEST_RE 含「欢迎来到拼多多批发」「Hi~ 欢迎来到」，
  // 这两句是站点通用欢迎 banner，已登录页残留即把整条拼多多通道误杀成游客态，
  // 所有 SKU 一次图搜都不发（用户看到「完全不执行采集」）。
  section('check_login: 仅残留欢迎 banner 不得判为游客（2026-11-09 故障）');
  {
    const cases = [
      '<div class="header">欢迎来到拼多多批发</div><main>批发站商品</main>',
      '<div class="card">Hi~ 欢迎来到拼多多批发！</div><main>批发站商品</main>',
    ];
    for (const html of cases) {
      const s = makeDom(html).window.eval(CHECK_LOGIN_SRC);
      assert(s.guest === false, '仅欢迎语不得判游客，实际 ' + JSON.stringify(s));
      assert(s.loggedIn === true, '仅欢迎语应放行，实际 ' + JSON.stringify(s));
      assert(s.guestReason === '', '无游客证据时 guestReason 应为空');
      assert(s.onLoginPage === false, '批发站搜索页不是登录页');
    }
  }

  section('check_login: 站点改版去掉用户标记但残留登录入口时仍须放行 (U8a2)');
  {
    const html = `
      <div class="header">欢迎来到拼多多批发</div>
      <div class="footer"><a href="/merchant/login">商家登录</a></div>
      <main>批发站商品</main>`;
    const s = makeDom(html).window.eval(CHECK_LOGIN_SRC);
    assert(s.hasLoginLink === true, '应识别到残留的登录入口');
    assert(s.userMarker === false, '此 fixture 刻意不带任何用户标记');
    assert(s.guest === false, '残留登录入口不能单独定游客，实际 ' + JSON.stringify(s));
    assert(s.loggedIn === true, '已登录页残留登录入口仍须放行，实际 ' + JSON.stringify(s));
  }

  section('check_login: 明确游客文案应给出 guestReason 供日志分诊');
  {
    const html = '<div class="header">欢迎来到拼多多批发，请先 登录/注册</div>';
    const s = makeDom(html).window.eval(CHECK_LOGIN_SRC);
    assert(s.guest === true, '明确游客文案应判 Guest');
    assert(s.loggedIn === false, '游客态不得放行');
    assert(s.guestReason.length > 0, '应回传游客证据，实际 ' + JSON.stringify(s));
  }

  section('check_login: 登录页 guest 必须为 false，否则人工登录轮询必超时 (U12)');
  {
    const html = '<div class="header">请先 登录/注册</div><form><input type="tel"><button>登录</button></form>';
    const dom = makeDom(html);
    dom.reconfigure({ url: 'https://mms.pinduoduo.com/login/sso?from=pifa' });
    const s = dom.window.eval(CHECK_LOGIN_SRC);
    assert(s.onLoginPage === true, '应识别登录页');
    assert(s.loggedIn === false, '登录页 loggedIn 恒 false');
    assert(s.guest === false, '登录页 guest 必须 false，否则 !guest 判据永远不成立');
  }

  // page_state 的 NO_RESULT_RE 与 pdd_parse_result 的 NO_RESULT_PHRASES 同口径：
  // 两边对同一批空结果文案必须同时命中，否则「不复用空结果页」会漏判。
  section('page_state / parse_result: 空结果短语口径一致 (U9)');
  {
    const phrases = ['抱歉，没有找到相关商品', '暂无相关商品', '没有搜索到', '无搜索结果'];
    for (const phrase of phrases) {
      const dom = makeDom(`<main><p>${phrase}</p></main>`);
      const state = dom.window.eval(PAGE_STATE_SRC);
      const parsed = dom.window.eval(PARSE_SRC);
      assert(state.noResult === true, `page_state 应识别「${phrase}」，实际 ` + JSON.stringify(state));
      assert(parsed.noResult === true, `parse_result 应识别「${phrase}」，实际 ` + JSON.stringify(parsed));
    }
  }

  // =====================================================================
  // 自动登录（pdd_login）：能填就填，填不了必须如实回 smsOnly/captcha，
  // 绝不假装成功 —— 否则后面每个 SKU 都会在图搜处白等 30s。
  section('login: 账号+密码表单应填表并提交成功');
  {
    const html = `
      <form>
        <input type="text" name="username" placeholder="请输入手机号">
        <input type="password" name="password" placeholder="请输入密码">
        <button type="button">登录</button>
      </form>`;
    const dom = makeDom(html, (w) => {
      w.__JZC_PDD_LOGIN__ = { phone: '13800138000', password: 'pdd-pass-123' };
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 200, height: 32, right: 200, bottom: 32 };
      };
    });
    const r = await dom.window.eval(PDD_LOGIN_SRC);
    assert(r.ok === true, '应填表提交成功，实际 ' + JSON.stringify(r));
    assert(r.filledPhone === true && r.filledPassword === true, '账号密码都应填入');
    assert(r.submitted === true, '应点击登录按钮');
  }

  section('login: 只有短信验证码时必须回 smsOnly 且不算成功');
  {
    const html = `
      <form>
        <input type="tel" placeholder="请输入手机号">
        <span>获取验证码</span>
        <button type="button">登录</button>
      </form>`;
    const dom = makeDom(html, (w) => {
      w.__JZC_PDD_LOGIN__ = { phone: '13800138000', password: 'pdd-pass-123' };
      w.Element.prototype.getBoundingClientRect = function () {
        return { left: 0, top: 0, width: 200, height: 32, right: 200, bottom: 32 };
      };
    });
    const r = await dom.window.eval(PDD_LOGIN_SRC);
    assert(r.ok === false, '短信验证码登录不得判为成功，实际 ' + JSON.stringify(r));
    assert(r.hasPasswordField === false, '应识别到没有密码框');
    assert(r.smsOnly === true, '应回报 smsOnly=true，实际 ' + JSON.stringify(r));
    assert(/验证码/.test(r.reason), '原因应说明需要验证码，实际 ' + r.reason);
  }

  section('login: 未注入凭据时应明确失败');
  {
    const dom = makeDom('<form><input type="text" name="u"></form>');
    const r = await dom.window.eval(PDD_LOGIN_SRC);
    assert(r.ok === false && r.stage === 'no-credential', '无凭据应失败，实际 ' + JSON.stringify(r));
  }

  // =====================================================================
  // 回归（2026-11-05）：拼多多频控兜底页「操作太过频繁 / 该商品已售罄」。
  // 旧探针把它当正常详情页：spec=document.title、image=空盒插图、price 为空，
  // Rust 侧 classify_image_search 直接判 Found —— 空壳货源入库、利润虚高，
  // 且循环继续高频导航剩余详情页，限流越采越深。
  const RISK_HTML = `<!doctype html><html lang="zh-CN"><head>
    <title>拼多多批发 - 拼多多官方采购批发平台，多多批发</title></head><body>
    <header>拼多多批发首页 我是供货商 购物车(0) 已购买(0) 帐大叔叔店58
      <input type="text" value=""></header>
    <div class="toast">操作太过频繁，请稍后再试！</div>
    <main class="empty"><img src="https://pifa.pinduoduo.com/assets/empty-box.png" alt="">
      <p>该商品已售罄</p><button>去首页逛逛</button></main>
    <footer>Copyright 2015-2026 pinduoduo.com 版权所有</footer>
  </body></html>`;

  const SOLD_OUT_HTML = `<!doctype html><html lang="zh-CN"><head>
    <title>拼多多批发 - 拼多多官方采购批发平台，多多批发</title></head><body>
    <header>拼多多批发首页 <input type="text" value=""></header>
    <main class="empty"><p>该商品已售罄</p><button>去首页逛逛</button></main>
  </body></html>`;

  section('风控兜底页：详情探针应回报 rate-limited 且不产出空壳货源');
  {
    const r = await runDetail(RISK_HTML);
    assert(r.page_state === 'rate-limited', '应回报 rate-limited，实际 ' + JSON.stringify(r.page_state));
    assert(/操作太过频繁/.test(r.page_hint || ''), 'page_hint 应带命中文案，实际 ' + r.page_hint);
    assert(r.spec === '', '风控页不得把 document.title 当商品名，实际 ' + r.spec);
    assert(r.price_text === '', '风控页不得产出价格，实际 ' + r.price_text);
    assert(r.image === '', '风控页不得把空盒插图当主图，实际 ' + r.image);
    assert(Array.isArray(r.skus) && r.skus.length === 0, '风控页不应产出 SKU');
  }

  section('售罄兜底页：无频控文案时应回报 sold-out，同样不产出货源');
  {
    const r = await runDetail(SOLD_OUT_HTML);
    assert(r.page_state === 'sold-out', '应回报 sold-out，实际 ' + JSON.stringify(r.page_state));
    assert(r.spec === '' && r.price_text === '' && r.image === '', '售罄页不得产出商品字段');
  }

  section('正常详情页不得被风控/售罄判定误伤');
  {
    const html = `<div class="goods-name">纯银手镯 999</div>
      <div class="current-price">¥25.8</div>
      <img src="https://img.pddpic.com/goods.jpg" alt="">`;
    const r = await runDetail(html);
    assert(r.page_state === 'ok', '正常页 page_state 应为 ok，实际 ' + r.page_state);
    assert(/纯银手镯/.test(r.spec), '正常页标题仍应抽到，实际 ' + r.spec);
    assert(r.price_text !== '', '正常页价格仍应抽到');
  }

  section('page_state: 风控页应带 riskLimited 标志');
  {
    const dom = makeDom(RISK_HTML);
    const s = dom.window.eval(PAGE_STATE_SRC);
    assert(s.riskLimited === true, 'riskLimited 应为 true，实际 ' + JSON.stringify(s.riskLimited));
    assert(/操作太过频繁/.test(s.riskText || ''), 'riskText 应带命中文案，实际 ' + s.riskText);
  }

  section('image_search: 风控页应分级为 rate-limited（不得误报 entry-not-found）');
  {
    const r = await runImageSearch(RISK_HTML, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
    });
    assert(r.ok === false, '风控页上图搜应失败');
    assert(r.stage === 'rate-limited', '应分级为 rate-limited，实际 ' + r.stage);
  }

  // =====================================================================
  // 回归（2026-11-06）：拼多多滑块拼图验证是**页面内浮层**，背景商品页骨架仍在。
  // 旧探针三处判据都只认「操作太过频繁」，于是验证页被当成正常详情页：
  // page_state=ok、spec=站点标题、image=拼图插图、price 为空；Rust 侧只判
  // DetailExtractFailed 而不中断循环，剩余候选继续打请求 → 验证反复弹出。
  const CAPTCHA_HTML = `<!doctype html><html lang="zh-CN"><head>
    <title>拼多多批发 - 拼多多官方采购批发平台，多多批发</title></head><body>
    <header>拼多多批发首页 我是供货商 购物车 意见反馈 帐大叔叔店58
      <div class="input-container"><input type="text" value=""><span class="img-icon"></span></div>
    </header>
    <main class="goods-skeleton"><div class="sk"></div></main>
    <div class="verify-mask"><div class="verify-dialog">
      <button class="close">×</button>
      <img src="https://pifa.pinduoduo.com/verify/puzzle.jpg" alt="">
      <div class="slider-bar">请向右滑块完成拼图</div>
      <button class="refresh">刷新</button>
    </div></div>
  </body></html>`;

  section('滑块验证页：详情探针应回报 captcha 且契约字段全空');
  {
    const r = await runDetail(CAPTCHA_HTML);
    assert(r.page_state === 'captcha', '应回报 captcha，实际 ' + JSON.stringify(r.page_state));
    assert(/滑块|拼图/.test(r.page_hint || ''), 'page_hint 应带命中文案，实际 ' + r.page_hint);
    assert(r.spec === '', '验证页不得把 document.title 当商品名，实际 ' + r.spec);
    assert(r.price_text === '', '验证页不得产出价格，实际 ' + r.price_text);
    assert(r.image === '', '验证页不得把拼图插图当主图，实际 ' + r.image);
    assert(Array.isArray(r.skus) && r.skus.length === 0, '验证页不应产出 SKU');
  }

  section('滑块验证页：页面现场探针应带 captchaPresent');
  {
    const s = makeDom(CAPTCHA_HTML).window.eval(PAGE_STATE_SRC);
    assert(s.captchaPresent === true, 'captchaPresent 应为 true，实际 ' + JSON.stringify(s.captchaPresent));
    assert(/滑块|拼图/.test(s.captchaText || ''), 'captchaText 应带命中文案，实际 ' + s.captchaText);
  }

  section('image_search: 验证浮层在场时必须在点击相机前停下');
  {
    const r = await runImageSearch(CAPTCHA_HTML, (w) => {
      w.__JZC_PDD_IMAGE_DATA_URL__ = 'data:image/jpeg;base64,/9j/4AAQSkZJRg==';
    });
    assert(r.ok === false, '验证未通过时图搜应失败');
    assert(r.stage === 'captcha', '应分级为 captcha，实际 ' + r.stage);
    assert(/滑块|拼图|验证/.test(r.reason || ''), '原因应说明是验证拦截，而不是入口找不到，实际 ' + r.reason);
    assert(r.page && r.page.captchaPresent === true, '现场快照应带 captchaPresent，实际 ' + JSON.stringify(r.page));
    assert((r.attempts || 0) === 0, '不得在验证浮层上点击相机/重试，实际点击轮次 ' + r.attempts);
  }

  section('iframe 形态验证：正文无文案时也应识别 captcha');
  {
    const html = `<div class="goods-name">纯银手镯</div>
      <iframe src="https://verify.pinduoduo.com/slider?token=abc"></iframe>`;
    const r = await runDetail(html);
    assert(r.page_state === 'captcha', 'iframe 验证应回报 captcha，实际 ' + JSON.stringify(r.page_state));
    const s = makeDom(html).window.eval(PAGE_STATE_SRC);
    assert(s.captchaPresent === true, 'iframe 验证应带 captchaPresent');
  }

  section('正常页不得被 captcha 判定误伤');
  {
    const html = `<div class="goods-name">纯银手镯 999</div>
      <div class="current-price">¥25.8</div>
      <img src="https://img.pddpic.com/goods.jpg" alt="">`;
    const r = await runDetail(html);
    assert(r.page_state === 'ok', '正常页 page_state 应为 ok，实际 ' + r.page_state);
    const s = makeDom(html).window.eval(PAGE_STATE_SRC);
    assert(s.captchaPresent === false, '正常页 captchaPresent 必须显式为 false，实际 ' + JSON.stringify(s.captchaPresent));
  }
}

main().then(() => {
  console.log('\n========================================');
  console.log(`PASSED: ${passed}  FAILED: ${failed}`);
  if (failed > 0) {
    console.log('失败用例:');
    fails.forEach((f) => console.log(' - ' + f));
    process.exit(1);
  } else {
    console.log('全部通过 ✅');
    process.exit(0);
  }
}).catch((e) => {
  console.error('测试运行异常:', e);
  process.exit(1);
});
