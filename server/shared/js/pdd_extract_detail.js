/**
 * 拼多多批发站（pifa.pinduoduo.com）详情页抽取探针。
 *
 * 输出与 1688 的 `extract_detail.js` **完全同构**，因此 Rust 侧可以直接复用
 * `SourceProduct::from_detail_json` 解析（金额/克重/运费/起订量的解析器全部复用）。
 * 唯一差异：`platform` 由 Rust 侧在解析后覆写为 "pdd"。
 *
 * 关键约束（务必遵守，否则字段会被 Rust 解析器读歪）：
 * - `dims_text` 只允许出现三个尺寸数字。`parse_volume` 会把串里所有数字按顺序取前 3 个，
 *   混入重量/件数会导致长宽高整体错位。
 * - `weight_text` 必须带单位（g / kg），否则 `parse_grams`/`kg_capture` 都不认。
 * - 带「万 / 亿」的数量必须在这里归一成纯数字串，Rust 侧只做纯数字提取。
 *
 * 选择器沿用参考插件 `T.pdd` 的语义模糊匹配策略，应对拼多多编译后的 hash class。
 *
 * 执行环境：页面主世界（Electron pddWindow），异步 IIFE 表达式。
 */
(() => { return new Promise(async (resolve) => {
  const txt = (sel) => { const e = document.querySelector(sel); return e ? (e.textContent || '').trim() : ''; };
  const pick = (...sels) => { for (const s of sels) { const t = txt(s); if (t) return t; } return ''; };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  /** 取「可见文本」：优先 innerText（真实浏览器会忽略 <style>/<script>）；
   *  兜底 clone 后剔除 style/script 再读 textContent，避免把内嵌 CSS 揉进规格名。 */
  function vtext(el) {
    if (!el) return '';
    if (typeof el.innerText === 'string' && el.innerText.trim()) {
      return el.innerText.replace(/\s+/g, ' ').trim();
    }
    try {
      const clone = el.cloneNode(true);
      clone.querySelectorAll('style, script').forEach((n) => n.remove());
      return (clone.textContent || '').replace(/\s+/g, ' ').trim();
    } catch (_) {
      return (el.textContent || '').replace(/\s+/g, ' ').trim();
    }
  }

  const debug = {
    title_strategy: '', price_strategy: '', freight_strategy: '', weight_strategy: '',
    dims_strategy: '', moq_strategy: '', sales_strategy: '', stock_strategy: '',
    image_strategy: '', shipping_strategy: '',
    sku_strategy: '', sku_count: 0,
    raw_price_texts: [], raw_weight_texts: [], raw_dims_texts: [], raw_moq_texts: [],
    body_text_length: 0,
    /** 页面是否在不滚动的情况下就绪；scroll_fallback 为 true 表示走了兜底滚动。 */
    ready_without_scroll: false, scroll_fallback: false,
    url: location.href, errors: []
  };
  function logError(e, ctx) {
    try { debug.errors.push({ ctx, msg: String((e && e.message) || e) }); } catch (_) {}
  }

  // ---------------------------------------------------------------
  // 数值工具
  // ---------------------------------------------------------------

  /** 提取第一个数值，并把「1.2万 / 3亿 / 5万+」归一成完整数字。 */
  function firstNumber(raw, unitHint) {
    if (!raw) return '';
    const s = String(raw).replace(/,/g, '');
    const m = s.match(/(\d+(?:\.\d+)?)\s*(万|w|W|亿)?/);
    if (!m) return '';
    let n = parseFloat(m[1]);
    if (!isFinite(n)) return '';
    const unit = m[2];
    if (unit === '万' || unit === 'w' || unit === 'W') n = n * 10000;
    else if (unit === '亿') n = n * 100000000;
    if (unitHint === 'int') return String(Math.round(n));
    return String(n);
  }

  /** 在所有候选选择器里找到第一个含单位+数字的片段。 */
  function pickByUnits(sels, unitRe) {
    for (const s of sels) {
      let nodes = [];
      try { nodes = Array.from(document.querySelectorAll(s)); } catch (_) { continue; }
      for (const el of nodes) {
        const t = ((el.getAttribute && el.getAttribute('title')) || el.textContent || '').trim();
        if (t && unitRe.test(t)) return t;
      }
    }
    return '';
  }

  /** 整段正文里抓第一行命中的行（用于规格参数表格）。 */
  function lineFromBody(re, maxLines) {
    const body = (document.body && (document.body.innerText || document.body.textContent)) || '';
    const lines = String(body).split('\n').map((l) => l.trim()).filter(Boolean);
    for (let i = 0; i < lines.length && i < (maxLines || 400); i++) {
      if (re.test(lines[i])) return lines[i];
    }
    return '';
  }

  // ---------------------------------------------------------------
  // 频控 / 空态兜底页：必须在任何字段兜底之前截断。
  //
  // 2026-11-05 实机：高频进详情页后拼多多返回「操作太过频繁，请稍后再试！」+
  // 「该商品已售罄 / 去首页逛逛」的空壳页。旧探针继续走兜底，把 document.title
  // 当商品名、把空盒插图当主图、价格留空；Rust 侧 classify_image_search 的
  // Ok(sp) => Found(sp) 不校验有效性，于是 price=0 的空壳入库、利润率虚高。
  //
  // 判据刻意只用「特异文案」：RISK_RE 命中即判风控；EMPTY_RE 还要求正文很短，
  // 避免正常详情页的推荐位文案被误伤。三个 PDD 探针里的正则必须保持一致。
  // ---------------------------------------------------------------
  const RISK_RE = /操作[^，。！\s]{0,4}频繁|请稍后再试|访问[^，。！\s]{0,4}频繁|请求[^，。！\s]{0,4}频繁/;
  const EMPTY_RE = /该商品已售罄|商品已下架|商品已失效|去首页逛逛|页面无法访问/;

  // 滑块拼图验证是**页面内浮层**：背景商品页骨架、相机入口都还在，页面文本里
  // 既没有频控文案也没有售罄文案。旧探针因此把它当正常详情页继续兜底，
  // spec=站点标题、image=拼图插图、price 为空；Rust 侧只判 DetailExtractFailed
  // 不中断循环，剩余候选继续导航 → 验证反复弹出。三处探针的判据必须保持一致。
  const CAPTCHA_RE = /请向右滑块完成拼图|向右滑块|拖动滑块|滑动拼图|滑块验证|拼图验证|请完成安全验证|安全验证|安全校验/;
  const CAPTCHA_FRAME_RE = /verify|captcha|slider/i;

  // ---------------------------------------------------------------
  // 详情模块渲染等待：先等页面自行挂载，只有超时没渲染才滚一次兜底。
  //
  // 旧版无条件滚两屏（1/3 → 2/3 → 0，固定 900ms）。字段实际取自
  // body.innerText 与 img 的 data-src 属性，滚动不改变这些内容；滚动只在
  // 「模块靠 IntersectionObserver 进入视口才挂载」时才有意义。
  // 因此改成条件等待：关键模块出现即继续；页面没渲染完才滚一次触发。
  // 上限与旧版 900ms 对齐，正常页通常首轮（150ms 内）就命中。
  // ---------------------------------------------------------------
  const DETAIL_READY_MAX_MS = 900;
  const DETAIL_READY_TICK_MS = 150;

  /** 当前正文是否已出现兜底页文案。这类页面无需等详情模块，更不该再滚动打请求。 */
  function pageAlreadyBlocked() {
    const b = String((document.body && (document.body.innerText || document.body.textContent)) || '');
    if (CAPTCHA_RE.test(b) || RISK_RE.test(b)) return true;
    return EMPTY_RE.test(b) && b.length < 500;
  }

  /** 详情页关键模块是否已挂载（标题 + 价格/规格/参数任一）。 */
  function detailModulesReady() {
    const title = document.querySelector(
      'h1, .goods-name, [class*="goods"][class*="name"], [class*="goodsName"], [class*="title"]'
    );
    if (!title) return false;
    return !!document.querySelector(
      '[class*="sku"], [class*="spec"], [class*="info-row"], [class*="price"], [class*="param"], [class*="attr"]'
    );
  }

  async function waitForDetailReady(maxMs) {
    const ready = () => pageAlreadyBlocked() || detailModulesReady();
    const start = Date.now();
    while (Date.now() - start < maxMs) {
      if (ready()) return true;
      await sleep(DETAIL_READY_TICK_MS);
    }
    return ready();
  }

  debug.ready_without_scroll = await waitForDetailReady(DETAIL_READY_MAX_MS);
  if (!debug.ready_without_scroll) {
    // 页面确实没渲染出详情模块：滚一次触发懒加载，再让模块挂载。
    // 三段位置沿用旧版便于 A/B 对照；正常页与兜底页都不会走到这里。
    debug.scroll_fallback = true;
    try {
      window.scrollTo(0, document.body.scrollHeight / 3);
      await sleep(300);
      window.scrollTo(0, (document.body.scrollHeight * 2) / 3);
      await sleep(300);
      window.scrollTo(0, 0);
      await sleep(200);
    } catch (e) { logError(e, 'scroll-fallback'); }
  }

  const bodyFull = (document.body && (document.body.innerText || document.body.textContent)) || '';
  debug.body_text_length = bodyFull.length;

  /** 验证浮层线索：命中返回可进日志的短文本，未命中返回空串。 */
  function captchaHint() {
    const hit = CAPTCHA_RE.exec(String(bodyFull));
    if (hit) return hit[0];
    // iframe 内的验证文案取不到，只能靠组件地址兜底。
    try {
      const f = Array.from(document.querySelectorAll('iframe'))
        .map((x) => String(x.getAttribute('src') || ''))
        .find((src) => CAPTCHA_FRAME_RE.test(src));
      if (f) return 'iframe:' + f.slice(0, 80);
    } catch (_) {}
    // 弹层容器兜底：类名/id 带 captcha/verify 且内含滑块语义，避免「已验证商家」误伤。
    try {
      const t = Array.from(document.querySelectorAll(
        '[class*="captcha"], [class*="verify"], [id*="captcha"], [id*="verify"]'
      )).map((n) => String((n.innerText || n.textContent) || ''))
        .find((x) => /滑块|拼图|拖动/.test(x));
      if (t) return t.replace(/\s+/g, ' ').trim().slice(0, 80);
    } catch (_) {}
    return '';
  }

  /** 兜底页结果：契约字段全空 + 页面状态，Rust 侧据此直接判失败。 */
  function pageBlockedResult(state, hint) {
    return {
      spec: '', image: '', images: [], description: '',
      link: String(location.href || ''),
      price_text: '', monthly_sales_text: '', stock_text: '', moq_text: '',
      freight_text: '', weight_text: '', dims_text: '', shipping_time_text: '',
      reference_images: [], skus: [],
      page_state: state,
      page_hint: hint,
      debug: Object.assign({}, debug, { page_state: state, page_hint: hint }),
    };
  }

  // 验证码需要人工过一次才能解除，语义强于频控：优先于 RISK_RE / EMPTY_RE 判定。
  const capHit = captchaHint();
  if (capHit) { resolve(pageBlockedResult('captcha', capHit)); return; }
  const riskHit = RISK_RE.exec(String(bodyFull));
  if (riskHit) { resolve(pageBlockedResult('rate-limited', riskHit[0])); return; }
  const emptyHit = EMPTY_RE.exec(String(bodyFull));
  if (emptyHit && String(bodyFull).length < 500) {
    resolve(pageBlockedResult('sold-out', emptyHit[0]));
    return;
  }

  // ---------------------------------------------------------------
  // 标题
  // ---------------------------------------------------------------
  let spec = '';
  try {
    spec = pick(
      '.goods-name', 'h1',
      '[class*="goods"][class*="name"]', '[class*="goodsName"]', '[class*="GoodsName"]',
      '[class*="title"]', '[class*="Title"]'
    );
    if (spec) debug.title_strategy = 'selector';
    if (!spec) {
      const og = document.querySelector('meta[property="og:title"]');
      if (og && og.getAttribute('content')) {
        spec = og.getAttribute('content').trim();
        debug.title_strategy = 'og:title';
      }
    }
    if (!spec) { spec = (document.title || '').trim(); debug.title_strategy = 'document.title'; }
  } catch (e) { logError(e, 'title'); }

  // ---------------------------------------------------------------
  // 价格：拼多多常把整数/小数拆成多个 span，这里在容器内重新拼接
  // ---------------------------------------------------------------
  let price_text = '';
  try {
    const priceSels = ['.current-price', '.sku-price', '[class*="price"]', '[class*="Price"]'];
    const raws = [];
    for (const s of priceSels) {
      let nodes = [];
      try { nodes = Array.from(document.querySelectorAll(s)); } catch (_) { continue; }
      for (const el of nodes) {
        const t = (el.textContent || '').trim();
        if (t) raws.push(t);
      }
      if (raws.length > 0) break;
    }
    debug.raw_price_texts = raws.slice(0, 5);
    if (raws.length > 0) {
      // 优先取带 ¥ 的完整片段，否则自己拼一个 "¥12.5"
      const withSym = raws.find((t) => /[¥￥]/.test(t));
      const num = firstNumber(withSym || raws[0]);
      if (num) {
        price_text = '¥' + num;
        debug.price_strategy = withSym ? 'selector-with-symbol' : 'selector-assembled';
      }
    }
    if (!price_text) {
      const line = lineFromBody(/[¥￥]\s*\d/, 200);
      if (line) { price_text = line; debug.price_strategy = 'body-line'; }
    }
  } catch (e) { logError(e, 'price'); }

  // ---------------------------------------------------------------
  // 月销 / 库存（必须先归一「万」）
  // ---------------------------------------------------------------
  let monthly_sales_text = '';
  try {
    let line = lineFromBody(/(已售|销量|月销|累计销量|已拼)/, 400);
    if (line) {
      monthly_sales_text = firstNumber(line, 'int');
      debug.sales_strategy = monthly_sales_text ? 'body-line' : 'no-number';
    }
    if (!monthly_sales_text) {
      const s = pick('[class*="sales"]', '[class*="Sales"]', '[class*="sold"]');
      if (s) { monthly_sales_text = firstNumber(s, 'int'); debug.sales_strategy = 'selector'; }
    }
  } catch (e) { logError(e, 'sales'); }

  let stock_text = '';
  try {
    let line = lineFromBody(/(库存|剩余|现货)/, 400);
    if (line) { stock_text = firstNumber(line, 'int'); debug.stock_strategy = stock_text ? 'body-line' : 'no-number'; }
  } catch (e) { logError(e, 'stock'); }

  // ---------------------------------------------------------------
  // 起订量：必须保留「起订/起批」字样，Rust 侧靠关键词判断是否为真实 MOQ
  // ---------------------------------------------------------------
  let moq_text = '';
  try {
    // 拼多多批发站「起批量」常写在 info-row（标签+数值同节点，如 "起批量2件"），
    // 也分布在 批发规则（≥2件9折）、全店服务（全店2件起批）等处。直接按「关键字紧贴数字」
    // 的正则抓取，避免把批发价/销量里的数字误当起批量。
    const nodes = Array.from(document.querySelectorAll(
      '[class*="info-row"], [class*="moq"], [class*="Moq"], [class*="MOQ"], [class*="batch"], [class*="minimum"], [class*="rule"], [class*="service"]'
    ));
    const parts = nodes.map((el) => vtext(el));
    parts.push(document.body ? (document.body.innerText || '') : '');
    const hay = parts.join('\n');
    debug.raw_moq_texts = parts.filter((p) => /起批|起订|件/i.test(p)).slice(0, 5);
    // 每个模式带一个「关键字」(起批/起订)，输出时把数字紧贴到关键字之后，
    // 保证 Rust parse_moq 能稳定读到（数字必须紧跟关键字，中间不能有「量/件」）。
    const moqPairs = [
      [/起批量?\s*(\d+)\s*件?/, '起批'],
      [/起订(?:购|买)?\s*(\d+)\s*件?/, '起订'],
      [/最小起订\s*(\d+)/, '起订'],
      [/最少购买\s*(\d+)/, '起订'],
      [/(\d+)\s*件\s*起批/, '起批'],
      [/全店\s*(\d+)\s*件\s*起批/, '起批'],
      [/(\d+)\s*件\s*起订/, '起订'],
    ];
    for (const [p, kw] of moqPairs) {
      const m = hay.match(p);
      if (m) { moq_text = kw + m[1]; debug.moq_strategy = 'keyword-near-number'; break; }
    }
  } catch (e) { logError(e, 'moq'); }

  // ---------------------------------------------------------------
  // 运费：包邮记 0，未提及则留空（留空 Rust 侧按 0 处理）
  // ---------------------------------------------------------------
  let freight_text = '';
  try {
    if (/包邮|免运费|免邮/.test(bodyFull)) {
      freight_text = '包邮';
      debug.freight_strategy = 'free-shipping';
    } else {
      // 优先抓配送/物流面板里带明确数字的「运费 ¥X / 运费X元」片段（避免把
      // 「48小时发货」之类噪声里的数字误当运费）。
      const panel = pickByUnits(
        ['[class*="freight"]', '[class*="Freight"]', '[class*="shipping"]', '[class*="logistics"]',
         '[class*="delivery"]', '[class*="配送"]', '[class*="运费"]'],
        /(运费|快递费|物流费)[^，。\n]{0,10}([¥￥]?\s*\d+(?:\.\d+)?\s*元?)/
      );
      if (panel) { freight_text = panel; debug.freight_strategy = 'panel'; }
      else {
        const line = lineFromBody(/(运费|快递费|物流费)/, 400);
        if (line) { freight_text = line; debug.freight_strategy = 'body-line'; }
      }
    }
  } catch (e) { logError(e, 'freight'); }

  // ---------------------------------------------------------------
  // 发货时间
  // ---------------------------------------------------------------
  let shipping_time_text = '';
  try {
    const line = lineFromBody(/(发货|发货时间|发货期限)/, 400);
    if (line) {
      const m = line.match(/(\d+\s*(?:小时|天|日)\s*内?发货|当日发货|当天发货|24小时发货|48小时发货|72小时发货)/);
      shipping_time_text = m ? m[1] : line.slice(0, 20);
      debug.shipping_strategy = 'body-line';
    }
  } catch (e) { logError(e, 'shipping'); }

  // ---------------------------------------------------------------
  // 重量：必须带 g / kg 单位
  //
  // 2026-11-12 补强：拼多多批发站详情页常不把重量放在 weight/gross/net 类节点，
  // 而是藏在「商品参数 / 规格」表里（单元格形如「重量 500g」）。旧选择器只能抓到
  // 极少数页面，导致本轮 58 条 PDD 详情重量全为 0 → 国际运费/物流分档被算成 0、
  // 利润被系统性高估。这里补三档兜底：参数表单元格 → 正文行 → 200g 保守包装下限。
  // ---------------------------------------------------------------
  let weight_text = '';
  try {
    // 策略1：带 weight/gross/net 类的节点
    let t = pickByUnits(
      ['[class*="weight"]', '[class*="Weight"]', '[class*="gross"]', '[class*="net"]',
       '[class*="param"]', '[class*="attr"]', '[class*="prop"]', '[class*="spec"]'],
      /(kg|KG|Kg|千克|克|g\b)/i
    );
    // 策略2：商品参数 / 规格表单元格（PDD 批发页常把重量放在参数表里）
    if (!t) {
      const cells = Array.from(document.querySelectorAll(
        '[class*="param"] *, [class*="attr"] *, [class*="prop"] *, [class*="spec"] *, table td, table th'
      ));
      for (const el of cells) {
        const txt = (el.textContent || '').trim();
        if (/(毛重|净重|重量|单件重|商品重量|克重)/.test(txt) && /(kg|千克|克|g\b)/i.test(txt)) {
          t = txt;
          break;
        }
      }
    }
    // 策略3：正文行
    if (!t) t = lineFromBody(/(毛重|净重|重量|单件重|商品重量)/, 600);
    debug.raw_weight_texts = [t].filter(Boolean);
    if (t) {
      const m = t.match(/(\d+(?:\.\d+)?)\s*(kg|KG|Kg|千克|公斤|g|克)/);
      if (m) {
        const unitIsKg = /kg|千克|公斤/i.test(m[2]);
        // Rust：含 kg 走 kg_capture，含 克/g 走 parse_grams。两种形态各保留原单位。
        weight_text = unitIsKg ? (m[1] + 'kg') : (m[1] + 'g');
        debug.weight_strategy = unitIsKg ? 'unit-kg' : 'unit-gram';
      }
    }
    // 兜底：把「10万克」这类异常文本止损掉，避免错误换算
    if (weight_text && /万/.test(t)) weight_text = '';
    // 注意：PDD 批发详情页（pifa.pinduoduo.com）通常不暴露重量/尺寸，抽取落空时
    // 这里保持空串（不伪造）。缺值由后端 process_product_sources 用 Ozon 商品数据回填，
    // 避免国际运费/物流分档被系统性低估（2026-11-12 修复：改由 Ozon 回填替代 200g 假兜底）。
  } catch (e) { logError(e, 'weight'); }

  // ---------------------------------------------------------------
  // 尺寸：只能输出纯三元组，例如 "30x20x10"
  // ---------------------------------------------------------------
  let dims_text = '';
  try {
    let src = lineFromBody(/(尺寸|规格尺寸|外形尺寸|长宽高|产品尺寸|包装尺寸)/, 600);
    if (!src) {
      // 规格/参数表单元格：PDD 批发页常把尺寸放在参数表里
      const cells = Array.from(document.querySelectorAll(
        '[class*="param"] *, [class*="attr"] *, [class*="prop"] *, [class*="spec"] *, table td, table th'
      ));
      for (const el of cells) {
        const txt = (el.textContent || '').trim();
        if (/(尺寸|长宽高|包装尺寸)/.test(txt) && /\d/.test(txt)) { src = txt; break; }
      }
    }
    if (!src) {
      src = pickByUnits(['[class*="size"]', '[class*="Size"]', '[class*="dimension"]'],
        /(\d+\s*[*xX×]\s*\d+)/);
    }
    debug.raw_dims_texts = [src].filter(Boolean);
    if (src) {
      // 优先取明确的三元组 a x b x c
      const tri = src.match(/(\d+(?:\.\d+)?)\s*(?:[*xX×]|cm|厘米)\s*(\d+(?:\.\d+)?)\s*(?:[*xX×]|cm|厘米)\s*(\d+(?:\.\d+)?)/);
      if (tri) {
        dims_text = tri[1] + 'x' + tri[2] + 'x' + tri[3];
        debug.dims_strategy = 'triple';
      } else {
        // 退化：长/宽/高 分行写法，逐个取数
        const nums = (src.match(/\d+(?:\.\d+)?/g) || []).slice(0, 3);
        if (nums.length === 3) {
          dims_text = nums.join('x');
          debug.dims_strategy = 'loose-three-numbers';
        }
      }
      // cm 单位校验：没提到 cm/厘米/尺寸的文案不认，避免把「件数」当尺寸
      if (dims_text && !/(尺寸|长宽高|cm|厘米)/i.test(src)) {
        dims_text = '';
        debug.dims_strategy = 'rejected-no-unit-context';
      }
    }
  } catch (e) { logError(e, 'dims'); }

  // ---------------------------------------------------------------
  // 图片：只认拼多多系 CDN，过滤占位图/图标/头像
  // ---------------------------------------------------------------
  const IMAGE_HOST_RE = /pddpic\.com|pinduoduo\.com|t\d+img\.yangkeduo\.com|yangkeduo\.com/i;
  const IMAGE_REJECT_RE = /(?:placeholder|loading|grey|gray|spaceball|avatar|logo|sprite|default)(?:[._/?#-]|$)|(?:[._/?#-])icon(?:[._/?#-]|$)/i;

  function normalizeImageUrl(u) {
    if (!u) return '';
    let s = String(u).trim();
    if (s.startsWith('//')) s = 'https:' + s;
    if (s.startsWith('/')) s = 'https://pifa.pinduoduo.com' + s;
    // 去掉尺寸后缀，拿原图
    s = s.replace(/\.(\d+x\d+|\d+)_\d+\.(jpg|jpeg|png|webp|gif)/i, '.$2');
    if (!/^https?:\/\//i.test(s)) return '';
    if (!IMAGE_HOST_RE.test(s)) return '';
    if (IMAGE_REJECT_RE.test(s)) return '';
    return s;
  }

  function collectImgs(root) {
    const urls = [];
    const seen = new Set();
    const push = (raw) => {
      const u = normalizeImageUrl(raw);
      if (!u || seen.has(u)) return;
      seen.add(u);
      urls.push(u);
    };
    let imgs = [];
    try { imgs = Array.from(root.querySelectorAll('img')); } catch (_) {}
    imgs.forEach((img) => {
      push(img.getAttribute('data-src') || img.getAttribute('data-lazy-src') || img.getAttribute('data-origin') || img.src);
    });
    return urls;
  }

  const allImages = collectImgs(document).slice(0, 15);
  let image = allImages[0] || '';
  if (image) debug.image_strategy = 'img-scan';
  if (!image) {
    const og = document.querySelector('meta[property="og:image"]');
    const c = og && og.getAttribute('content');
    const u = normalizeImageUrl(c);
    if (u) { image = u; debug.image_strategy = 'og:image'; }
  }

  // SKU/规格参考图
  const referenceImages = (() => {
    const urls = new Set();
    const add = (raw) => { const u = normalizeImageUrl(raw); if (u) urls.add(u); };
    let nodes = [];
    try {
      nodes = Array.from(document.querySelectorAll(
        '[class*="sku"] img, [class*="Sku"] img, [class*="spec"] img, [class*="Spec"] img, [class*="thumb"] img'
      ));
    } catch (_) {}
    nodes.forEach((img) => add(img.getAttribute('data-src') || img.src));
    return Array.from(urls).slice(0, 20);
  })();

  // ---------------------------------------------------------------
  // 链接：统一规范成 /goods/detail/?gid=<id> 形式，便于去重与溯源
  // 旧形态 goods.html?goods_id=<id> 已被拼多多废弃（打开即 404 兜底页），
  // 若这里再输出旧形态，用户点「查看货源」会直接看到「页面无法访问」。
  // ---------------------------------------------------------------
  let link = '';
  try {
    const u = new URL(location.href);
    const gid = u.searchParams.get('goods_id') || u.searchParams.get('goodsId') || u.searchParams.get('gid') || '';
    link = /^\d+$/.test(gid) ? 'https://pifa.pinduoduo.com/goods/detail/?gid=' + gid : location.href;
  } catch (_) { link = location.href || ''; }

  let description = '';
  try {
    description = pick('[class*="desc"]', '[class*="Desc"]', '[class*="detail"]');
  } catch (e) { logError(e, 'description'); }

  // ===================== SKU 明细提取（每个规格的具体价格与起批数） =====================
  // 拼多多批发站详情页 SKU 区常以「规格 + 价格」逐项呈现（如 大号 ¥30 / 中号 ¥25 ...），
  // 部分新版页面 SKU 仅存于 JS 全局数据。目标：把每一项拆成 { spec, price, moq }，
  // 便于核算分规格采购价与起批量（与 1688 probe 同构，Rust 侧 from_detail_json 直接复用）。
  // 多策略：先扫 SKU DOM 项（A）/ 可定价维度选项（B），再回退到页面全局/脚本内嵌 JSON（C）。
  function extractSkus() {
    const skus = [];
    const seen = new Set();
    const pushSku = (spec, price, moq, rowText = '', rawStock = null) => {
      // 不用整页总库存推断某个颜色可售，不用阶梯最低价代替单件价。
      const count = rowText.match(/库存\s*[:：]?\s*([\d,]+)|([\d,]+)\s*(?:件|台|个|套)?\s*可售/);
      const stock = /缺货|售罄|无货|库存不足|已抢光|新人价|定金|[¥￥][\d,.\s]+[-~～至起]|[¥￥][\s\S]*[¥￥]/.test(rowText)
        ? 0 : count ? Number((count[1] || count[2]).replace(/,/g,'')) : rawStock;
      const min = rowText.match(/(\d+)\s*(?:个|件|套|台|箱)?\s*(?:起批|起订)/);
      if (min) moq = Math.max(moq || 0, Number(min[1]));
      if (!spec || !(price > 0)) return;
      const key = spec + '|' + price;
      if (seen.has(key)) {
        // 冲突时不让另一份重复 DOM 的库存覆盖缺货标记。
        const prev = skus.find(s => s.spec === spec.trim() && s.price === price);
        if (prev) {
          prev.moq = Math.max(prev.moq, moq || 0);
          if (stock === 0 || prev.stock == null) prev.stock = stock;
        }
        return;
      }
      seen.add(key);
      skus.push({ spec: spec.trim(), price: price, moq: moq || 0, stock });
    };
    const priceRe = /[¥￥]\s*([\d,]+(?:\.\d{1,2})?)/;

    // 策略 A0：拼多多批发站「SKU 明细表」——每行一个规格组合 + 价格
    // 结构：div.sku-list-row > div.info-area > (div.sku-title 规格名, div.sku-price ¥价格)
    // 注意 sku-title 内嵌 <style>，用 vtext（innerText）避免把 CSS 文本揉进规格名。
    const n0 = skus.length;
    try {
      const skuRows = Array.from(document.querySelectorAll(
        '[class*="sku-list-row"], [class*="sku-list"] [class*="sku"], [class*="skuTable"] [class*="row"], [class*="sku-table"] tr'
      ));
      for (const row of skuRows) {
        const titleEl = row.querySelector('[class*="sku-title"], [class*="title"], [class*="sku-name"], [class*="name"]');
        const priceEl = row.querySelector('[class*="sku-price"], [class*="price"], [class*="amount"]');
        if (!priceEl) continue;
        const spec = vtext(titleEl).replace(/;|；/g, ' ').replace(/\s+/g, ' ').trim();
        const priceText = vtext(priceEl);
        const pm = priceText.match(priceRe);
        if (!pm) continue;
        const price = parseFloat(pm[1].replace(/,/g, ''));
        if (!(price > 0)) continue;
        if (!spec) continue;
        pushSku(spec, price, 0, vtext(row));
      }
    } catch (e) { logError(e, 'sku-list-row'); }
    if (skus.length > n0) debug.sku_strategy = 'sku-list-row';

    // 是否「容器节点」：直接子元素里还有带价格的 SKU 项（如 <ul class="sku-items">
    // 包着多个 <li class="sku-item">）。这种节点要把它跳过，否则会把它整段文本
    // 当成一个 SKU，把多个规格的价格揉进同一条。
    const isSkuContainer = (row) => {
      for (const c of Array.from(row.children || [])) {
        if (c.matches && (c.matches('[class*="item"]') || c.matches('li') || c.matches('[class*="sku"]'))) {
          return true;
        }
      }
      return false;
    };

    // 策略 A：DOM 行/项（拼多多 SKU 选项常是带价格的 li / item / button）
    const nA = skus.length;
    const rowSels = [
      '[class*="sku"] li', '[class*="sku"] [class*="item"]', '[class*="sku-item"]',
      '[class*="skuItem"]', '[class*="spec"] [class*="item"]', '[class*="goods-sku"] [class*="item"]',
      '[data-sku]', '[class*="skuSelector"] [class*="item"]',
      '.sku-list .sku-item', '[class*="norm"] li', '[class*="model"] li'
    ];
    for (const sel of rowSels) {
      try {
        const rows = Array.from(document.querySelectorAll(sel));
        for (const row of rows) {
          if (isSkuContainer(row)) continue; // 跳过包裹多个 SKU 的容器节点
          const t = (row.textContent || '').replace(/\s+/g, ' ').trim();
          const pm = t.match(priceRe);
          if (!pm) continue;
          const price = parseFloat(pm[1].replace(/,/g, ''));
          if (!(price > 0)) continue;
          // 规格名 = 去掉价格与起批噪声后的文本
          let spec = t
            .replace(priceRe, '')
            .replace(/起批\s*\d+\s*[个件]?/g, '')
            .replace(/^\s*[:：]\s*/, '')
            .replace(/采购的?x?\d*\s*个?/g, '')
            .trim();
          if (!spec) continue;
          const moqM = t.match(
            /(\d+)\s*[个件]\s*起批|起批\s*(\d+)\s*[个件]|(\d+)\s*[个件]\s*起订|最小起订\s*(\d+)/
          );
          const moq = moqM
            ? parseInt(moqM[1] || moqM[2] || moqM[3] || moqM[4], 10)
            : 0;
          pushSku(spec, price, moq, t);
        }
      } catch (e) { logError(e, 'sku-rows:' + sel); }
    }
    if (skus.length > nA) debug.sku_strategy = 'sku-dom';

    // 策略 B（DOM 可定价维度）：价格不是嵌在 li 文本里，而是单独的价格元素，
    // 需组合「标签 + 价格」（如「红色」+「¥25」拼成 红色 ¥25）。
    if (skus.length === 0) {
      try {
        const containers = Array.from(document.querySelectorAll(
          '[class*="sku"], [class*="spec"], [class*="norm"], [class*="model"], [class*="goods-sku"]'
        ));
        for (const c of containers) {
          const options = Array.from(c.querySelectorAll('[class*="item"], li, button, [class*="option"]'));
          if (options.length < 2) continue;
          for (const opt of options) {
            const labelEl = opt.querySelector('[class*="label"], [class*="name"], [class*="text"]') || opt;
            const spec = (labelEl.getAttribute('title') || labelEl.textContent || '').replace(/\s+/g, ' ').trim();
            if (!spec) continue;
            let price = 0;
            const priceEls = Array.from(opt.querySelectorAll('[class*="price"], [class*="Price"], [class*="amount"]'));
            for (const pe of priceEls) {
              const m = (pe.textContent || '').match(priceRe);
              if (m) { price = parseFloat(m[1].replace(/,/g, '')); if (price > 0) break; }
            }
            if (price > 0) pushSku(spec, price, 0, vtext(opt));
          }
        }
        if (skus.length) debug.sku_strategy = 'sku-dom-options';
      } catch (e) { logError(e, 'sku-dom-options'); }
    }

    // 策略 C：全局数据 / <script> 内嵌 JSON（兜底，部分页面 SKU 仅存于 JS）。
    // 拼多多数据常存于 window 全局或 <script> 文本，价格字段多为「分」（需 /100）。
    if (skus.length === 0) {
      try {
        const centKeys = new Set([
          'price', 'singlePrice', 'groupPrice', 'minGroupPrice', 'maxGroupPrice',
          'marketPrice', 'skuPrice', 'priceCent', 'normalPrice'
        ]);
        const blobParts = [];
        // window 全局（只扫明显与商品/SKU 相关的键，避免无谓大对象序列化）
        for (const k of Object.keys(window)) {
          try {
            if (/sku|goods|detail|product|offer/i.test(k)) {
              const v = window[k];
              if (v && typeof v === 'object') {
                const s = JSON.stringify(v);
                if (s.length > 50 && s.length < 2000000) blobParts.push(s);
              }
            }
          } catch (_) {}
        }
        // <script> 文本
        document.querySelectorAll('script').forEach((s) => {
          const t = s.textContent || '';
          if (t.length > 50 && t.length < 2000000 && /sku/i.test(t)) blobParts.push(t);
        });
        const blob = blobParts.join('\n');
        // 匹配含 sku 列表的对象块
        const arrM = blob.match(
          /"((?:skuList|skuInfos|skuInfoList|goodsSkuVOList|skuVOList|skus|skuMap))"\s*:\s*(\[[\s\S]*?\])\s*[,}]/
        );
        if (arrM) {
          let arr = null;
          try { arr = JSON.parse(arrM[2]); } catch (_) { arr = null; }
          if (Array.isArray(arr)) {
            for (const item of arr) {
              if (!item || typeof item !== 'object') continue;
              const spec = item.skuName || item.specValue || item.spec || item.name || item.skuNameStr || '';
              if (!spec) continue;
              // 优先人类可读价格串（避免分/元的歧义）
              let price = 0;
              const strField = item.priceStr || item.priceText || item.priceFormat || item.groupPriceStr;
              if (strField) {
                const m = String(strField).match(priceRe);
                if (m) price = parseFloat(m[1].replace(/,/g, ''));
              }
              // 数值字段：拼多多多为「分」，命中分字段集合才换算
              if (!(price > 0)) {
                for (const k of Array.from(centKeys)) {
                  const v = item[k];
                  if (typeof v === 'number' && v > 0) {
                    price = centKeys.has(k) ? v / 100 : v;
                    break;
                  }
                }
              }
              if (!(price > 0)) continue;
              const moq = item.minOrderQuantity || item.beginAmount || item.moq || item.batchNum || 0;
              pushSku(String(spec), Number(price), Number(moq) || 0, "", item.stock ?? item.canBookCount ?? null);
            }
          }
        }
        if (skus.length) debug.sku_strategy = 'sku-global';
      } catch (e) { logError(e, 'sku-global'); }
    }

    return skus;
  }

  const skus = extractSkus();
  debug.sku_count = skus.length;

  resolve({
    spec: spec,
    image: image,
    images: allImages,
    description: description,
    link: link,
    price_text: price_text,
    monthly_sales_text: monthly_sales_text,
    stock_text: stock_text,
    moq_text: moq_text,
    freight_text: freight_text,
    weight_text: weight_text,
    dims_text: dims_text,
    shipping_time_text: shipping_time_text,
    reference_images: referenceImages,
    skus: skus,
    page_state: 'ok',
    page_hint: '',
    debug: debug
  });
})})()
