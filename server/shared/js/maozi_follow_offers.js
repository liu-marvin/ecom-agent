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
(async () => {
  const widgets = Array.from(document.querySelectorAll('[data-mz-widget]'));
  const seen = Object.create(null);
  const skus = [];
  for (const w of widgets) {
    const sku = w.getAttribute('data-mz-widget');
    if (sku && /^\d+$/.test(sku) && !seen[sku]) { seen[sku] = 1; skus.push(sku); }
  }
  const out = {};
  if (skus.length === 0) return out;

  const win = window;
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

  function withTimeout(p, ms) {
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('follow offers timeout')), ms);
    });
    return Promise.race([p, timeout]).finally(() => clearTimeout(timer));
  }

  const endpoint = win.location.origin +
    '/api/entrypoint-api.bx/page/json/v2?url=/modal/otherOffersFromSellers?product_id=';
  // 采集一屏可能几十个卡片：限制总量 + 并发 + 总时限，避免拖慢主采集。
  const pending = skus.slice(0, 40);
  const deadline = Date.now() + 10000;

  for (let i = 0; i < pending.length; i += 5) {
    if (Date.now() > deadline) break;
    await Promise.all(pending.slice(i, i + 5).map(async (sku) => {
      if (cache[sku]) { out[sku] = cache[sku]; return; }
      try {
        const resp = await withTimeout(
          fetchImpl(endpoint + encodeURIComponent(sku), { credentials: 'include' }),
          2500
        );
        if (!resp || resp.ok === false) return;
        const data = await resp.json();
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
