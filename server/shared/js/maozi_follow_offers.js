// 列表页毛子 ERP 跟卖报价探针（异步 IIFE，由 Rust `ElectronDriver::evaluate` 执行）。
//
// 实证来源：maozi-plugin-3.0.9/content-scripts/content.js 的 z(sku) —— 插件在
// Ozon 列表页直接 fetch 下面这个 composer 端点，读 widgetStates["webSellerList-*"]
// 的完整 sellers[]，渲染成「头像/卖家/地区/SKU/价格↓/评分/评论数」hover 浮层。
// 也就是说列表页浮层与详情页弹层是同一份数据，且原始 JSON 带
// advantages[].iconKey（iconOrderPlane=跨境直邮 / iconOrderCar=本地仓），
// 不需要模拟 hover、不需要解析表格 DOM，也不需要用「地区」猜配送类型。
//
// 输出：{ "<商品SKU>": [ { price, scope, seller, delivery }, ... ] }
// price 统一为卢布数值；scope 为 cross_border / local / unknown。
// 失败按 SKU 隔离，任何异常都只让该 SKU 缺失，不影响面板其它字段。
//
// SKU 白名单（window.__MZ_SKUS_ONLY__）：由 Rust 侧在 evaluate 前注入「本屏 tiles」
// 的 SKU 数组，限定探针只处理当前这一屏的卡片，而不是整页 DOM 里残留的历史/懒加载
// 卡片；统一转字符串比较，读取后立即 delete，避免污染页面与后续 evaluate。
//
// 为什么仍是「每屏一次 evaluate、批量跑 SKU」而不是按 SKU 拆分：每次 evaluate 都是
// 一次跨进程 JSON-RPC，拆成 N 次会把 N 个往返叠到主采集关键路径上，并且丢掉页面内
// __mzFollowOffersCache 的去重收益。批量 + 5 个一批 + 单请求 2.5s 超时 + 10s 总时限，
// 是「每屏只付一次 RPC」前提下的止损上界，不是耗时。
(async () => {
  const win = window;
  const widgets = Array.from(document.querySelectorAll('[data-mz-widget]'));
  const seen = Object.create(null);
  let skus = [];
  for (const w of widgets) {
    const sku = w.getAttribute('data-mz-widget');
    if (sku && /^\d+$/.test(sku) && !seen[sku]) { seen[sku] = 1; skus.push(sku); }
  }
  // 只保留本屏 tiles 的 SKU；无论是否命中都立刻清掉注入的全局变量。
  const skusOnly = win.__MZ_SKUS_ONLY__;
  try { delete win.__MZ_SKUS_ONLY__; } catch (e) {}
  if (Array.isArray(skusOnly)) {
    const allow = new Set(skusOnly.map(String));
    skus = skus.filter(s => allow.has(String(s)));
  }
  const out = {};
  if (skus.length === 0) return out;

  const fetchImpl = win.__MAOZI_FOLLOW_FETCH__ ||
    (typeof win.fetch === 'function' ? win.fetch.bind(win) : null);
  if (!fetchImpl) return out;

  // 同一页面滚动采集会多次调用本探针，缓存已取到的 SKU，避免重复请求。
  const cache = win.__mzFollowOffersCache || (win.__mzFollowOffersCache = Object.create(null));

  function parsePrice(v) {
    if (typeof v === 'number') return isFinite(v) && v > 0 ? v : 0;
    let s = String(v == null ? '' : v).replace(/[\u00a0\s]/g, '').replace(/[^\d.,]/g, '');
    if (!s) return 0;
    // 俄区：空格千分位、逗号小数点；同时出现逗号与点则逗号视为千分位。
    if (s.indexOf(',') >= 0 && s.indexOf('.') >= 0) s = s.replace(/,/g, '');
    else s = s.replace(',', '.');
    const n = parseFloat(s);
    return isFinite(n) && n > 0 ? n : 0;
  }

  function collectIcons(node, out, depth) {
    if (!node || typeof node !== 'object' || depth > 6) return;
    if (Array.isArray(node)) {
      for (const x of node) collectIcons(x, out, depth + 1);
      return;
    }
    if (typeof node.iconKey === 'string') out.push(node.iconKey);
    for (const k in node) {
      if (k !== 'iconKey' && typeof node[k] === 'object') collectIcons(node[k], out, depth + 1);
    }
  }

  function scopeOf(s) {
    const icons = [];
    const src = s.advantages || s.advantagesRs || s.deliveryInfo || s;
    collectIcons(src, icons, 0);
    if (icons.indexOf('iconOrderPlane') >= 0) return 'cross_border';
    if (icons.indexOf('iconOrderCar') >= 0) return 'local';
    return 'unknown';
  }

  // 单请求超时同时覆盖 fetch 与 resp.json()；超时通过 AbortController 取消底层请求，
  // 避免慢请求在后台堆积拖垮渲染进程。
  async function fetchJsonWithin(url, ms) {
    const controller = typeof AbortController === 'function' ? new AbortController() : null;
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => {
        if (controller) controller.abort();
        reject(new Error('follow offers timeout'));
      }, ms);
    });
    const task = (async () => {
      const init = { credentials: 'include' };
      if (controller) init.signal = controller.signal;
      const resp = await fetchImpl(url, init);
      if (!resp || resp.ok === false) return null;
      return await resp.json();
    })();
    try {
      return await Promise.race([task, timeout]);
    } finally {
      clearTimeout(timer);
    }
  }

  const endpoint = win.location.origin +
    '/api/entrypoint-api.bx/page/json/v2?url=/modal/otherOffersFromSellers?product_id=';
  // 采集一屏可能几十个卡片：限制总量 + 并发 + 总时限，远低于 EgoLite SDK 15s evaluate 硬超时，避免拖垮主采集。
  const pending = skus.slice(0, 24);
  const deadline = Date.now() + 7500;

  for (let i = 0; i < pending.length; i += 5) {
    if (Date.now() > deadline) break;
    await Promise.all(pending.slice(i, i + 5).map(async (sku) => {
      if (cache[sku]) { out[sku] = cache[sku]; return; }
      try {
        const data = await fetchJsonWithin(endpoint + encodeURIComponent(sku), 2000);
        if (!data) return;
        const states = (data && data.widgetStates) || {};
        const key = Object.keys(states).find(k => k.indexOf('webSellerList-') === 0);
        if (!key) return;
        const raw = states[key];
        const st = typeof raw === 'string' ? JSON.parse(raw) : raw;
        const sellers = (st && Array.isArray(st.sellers)) ? st.sellers : [];
        const offers = [];
        for (const s of sellers) {
          if (!s || typeof s !== 'object') continue;
          const p = s.price || {};
          const card = p.cardPrice || {};
          const price = parsePrice(card.price != null ? card.price : p.price);
          if (price <= 0) continue;
          offers.push({
            price: price,
            scope: scopeOf(s),
            seller: String(s.name || ''),
            delivery: '',
          });
        }
        if (offers.length > 0) {
          cache[sku] = offers;
          out[sku] = offers;
        }
      } catch (e) {
        // 单 SKU 失败（403 / antibot / 超时 / JSON 损坏）静默跳过，由 Rust 侧回退。
      }
    }));
  }
  return out;
})()
