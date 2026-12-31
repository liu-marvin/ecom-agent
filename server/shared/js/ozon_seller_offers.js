// APT_SELLER_ASYNC
// Ozon「其他卖家的优惠」弹层探针：在**已打开的商品详情页**内 fetch 弹层 composer
// widgetStates，取全部跟卖报价并按发货时效分类，供 P25 分位核价使用。
//
// 为什么必须在页面里跑：Rust 侧的 composer 重放常被 antibot 403 拦掉；而页面自己
// 的 fetch 带完整登录态 + 同源反爬 cookie，是「列表页毛子 ERP 拿不到就去详情页拿」
// 的可靠通道。全程不导航、不点开弹层，零额外页面加载。
//
// 端点：/api/composer-api.bx/page/json/v2?url=/modal/otherOffersFromSellers?product_id=<sku>&sort=price
//   widgetStates 里 key 含 webSellerList，值（可能是字符串化 JSON）含 sellers[]：
//     name、price.cardPrice.price、advantages[].iconKey
//       iconOrderPlane = ✈ 跨境直邮（中国发货）
//       iconOrderCar   = 本地仓 / 次日达
//     advantages[].contentRs.headRs[].content = 交货日期
//   实测 SKU 3740778074 一次返回 291 条，无需翻页。
//
// 返回：
//   { ok:true, source:'api-modal', sku, currency, count,
//     offers:[{price, scope:'cross_border'|'local'|'unknown', seller, delivery}],
//     rawSample:[前 2 个原始卖家节点] }
//   { ok:false, reason, diag }
//
// 测试钩子：
//   window.__OZON_SELLER_SKU__   = 3740778074        // 覆盖 URL 解析出的 SKU
//   window.__OZON_SELLER_FETCH__ = async (url, init) => ({ ok, json() })
(async function () {
  var DEBUG = false;
  try {
    DEBUG = !!(typeof window !== 'undefined' && window.__OZON_SELLER_OFFERS_DEBUG__);
  } catch (e) {}

  function parseLoose(v) {
    if (v === null || v === undefined) return null;
    if (typeof v === 'object') return v;
    if (typeof v !== 'string') return null;
    var s = v.trim();
    if (!s) return null;
    try { return JSON.parse(s); } catch (e) {}
    try { return JSON.parse(s.replace(/&quot;/g, '"').replace(/\\"/g, '"')); } catch (e) {}
    return null;
  }

  // 从商品页 URL 提取 SKU：/product/<slug>-3740778074/
  function skuFromHref(href) {
    var s = String(href || '');
    // slug 形如 "...-3740778074/"，数字前是连字符而非斜杠；用后视断言取末尾数字段。
    var m = s.match(/(\d{6,})(?=[\/\?]|$)/);
    if (m) return m[1];
    m = s.match(/[?&]product_id=(\d+)/);
    return m ? m[1] : '';
  }

  function currentSku() {
    try {
      if (typeof window !== 'undefined' && window.__OZON_SELLER_SKU__) {
        return String(window.__OZON_SELLER_SKU__);
      }
    } catch (e) {}
    try {
      if (typeof location !== 'undefined') return skuFromHref(location.pathname + (location.search || ''));
    } catch (e) {}
    return '';
  }

  function fetcher() {
    try {
      if (typeof window !== 'undefined' && typeof window.__OZON_SELLER_FETCH__ === 'function') {
        return window.__OZON_SELLER_FETCH__;
      }
    } catch (e) {}
    return typeof fetch === 'function' ? fetch : null;
  }

  // "601,5 ₽" / "1 242 ₽" / "12,97 ¥" → 数字。与 Rust parse_money 同口径。
  function money(v) {
    if (typeof v === 'number') return isFinite(v) && v > 0 ? v : null;
    if (typeof v !== 'string') return null;
    var s = v.replace(/\u00a0/g, ' ');
    var start = s.search(/\d/);
    if (start < 0) return null;
    var tail = '';
    for (var i = start; i < s.length; i++) {
      var c = s[i];
      if (/[\d\s,.]/.test(c)) tail += c;
      else break;
    }
    var raw = tail.replace(/\s/g, '');
    if (!raw) return null;
    var lastComma = raw.lastIndexOf(',');
    if (lastComma >= 0 && raw.length - lastComma - 1 <= 2 && raw.length - lastComma - 1 > 0) {
      raw = raw.slice(0, lastComma) + '.' + raw.slice(lastComma + 1);
    }
    raw = raw.replace(/,/g, '');
    var n = Number(raw);
    return isFinite(n) && n > 0 ? n : null;
  }

  function currencyOf(v) {
    if (typeof v !== 'string') return '';
    var s = v.toUpperCase();
    if (s.indexOf('₽') >= 0 || s.indexOf('RUB') >= 0 || s.indexOf('РУБ') >= 0) return 'RUB';
    if (s.indexOf('₸') >= 0 || s.indexOf('KZT') >= 0) return 'KZT';
    if (s.indexOf('¥') >= 0 || s.indexOf('CNY') >= 0) return 'CNY';
    if (s.indexOf('$') >= 0 || s.indexOf('USD') >= 0) return 'USD';
    if (s.indexOf('€') >= 0 || s.indexOf('EUR') >= 0) return 'EUR';
    return '';
  }

  // 递归找 sellers / offers / items / list 数组，避免写死层级。
  function collectSellers(v, out, depth) {
    if (!v || typeof v !== 'object' || depth > 6) return;
    if (Array.isArray(v)) {
      for (var i = 0; i < v.length; i++) {
        var it = v[i];
        if (it && typeof it === 'object' && !Array.isArray(it) && it.price !== undefined) out.push(it);
        else collectSellers(it, out, depth + 1);
      }
      return;
    }
    for (var k in v) {
      if (!Object.prototype.hasOwnProperty.call(v, k)) continue;
      var lk = k.toLowerCase();
      var val = v[k];
      if ((lk === 'sellers' || lk === 'offers' || lk === 'items' || lk === 'list') && Array.isArray(val)) {
        for (var j = 0; j < val.length; j++) {
          if (val[j] && typeof val[j] === 'object') out.push(val[j]);
        }
        continue;
      }
      collectSellers(val, out, depth + 1);
    }
  }

  // 优先取 Ozon 卡价 price.cardPrice.price（弹层里实际展示的到手价）。
  function priceOf(seller) {
    var p = seller.price !== undefined ? seller.price : seller;
    var candidates = [
      p && p.cardPrice && p.cardPrice.price,
      p && p.cardPrice,
      p && p.price,
      p && p.finalPrice,
      p && p.priceText,
      seller.cardPrice && seller.cardPrice.price,
      seller.priceText,
      typeof p === 'string' || typeof p === 'number' ? p : null,
    ];
    for (var i = 0; i < candidates.length; i++) {
      if (candidates[i] === null || candidates[i] === undefined) continue;
      var c = candidates[i];
      if (typeof c === 'object') {
        var nested = c.price !== undefined ? c.price : c.value;
        if (nested === undefined) continue;
        c = nested;
      }
      var n = money(c);
      if (n !== null) return { price: n, currency: currencyOf(typeof c === 'string' ? c : '') };
    }
    return null;
  }

  // 递归找图标名：iconOrderPlane → 跨境；iconOrderCar → 本地仓。
  function findIcon(v, depth) {
    if (!v || typeof v !== 'object' || depth > 6) return '';
    if (Array.isArray(v)) {
      for (var i = 0; i < v.length; i++) {
        var r = findIcon(v[i], depth + 1);
        if (r) return r;
      }
      return '';
    }
    var keys = ['iconKey', 'icon', 'iconName', 'iconType'];
    for (var a = 0; a < keys.length; a++) {
      var val = v[keys[a]];
      if (typeof val === 'string') {
        var l = val.toLowerCase();
        if (l.indexOf('plane') >= 0 || l.indexOf('car') >= 0 || l.indexOf('truck') >= 0) return val;
      }
    }
    for (var k in v) {
      if (!Object.prototype.hasOwnProperty.call(v, k)) continue;
      var got = findIcon(v[k], depth + 1);
      if (got) return got;
    }
    return '';
  }

  function scopeOf(seller) {
    var icon = findIcon(seller, 0);
    if (!icon) return 'unknown';
    var l = icon.toLowerCase();
    if (l.indexOf('plane') >= 0 || l.indexOf('air') >= 0) return 'cross_border';
    if (l.indexOf('car') >= 0 || l.indexOf('truck') >= 0 || l.indexOf('local') >= 0) return 'local';
    return 'unknown';
  }

  // 回传的诊断样本必须**扁平**：Electron 的 RPC 有嵌套深度守卫（阈值 6），
  // 直接把原始卖家节点放进响应会被判「响应嵌套过深」整包丢弃（实测事故 2026-11-08）。
  // 只保留标量字段，price 原文序列化成字符串，既够分诊又不增加层级。
  function sampleSummary(sellers) {
    return sellers.slice(0, 2).map(function (s) {
      var p = priceOf(s);
      var rawPrice = '';
      try { rawPrice = JSON.stringify(s.price === undefined ? s : s.price).slice(0, 300); } catch (e) {}
      return {
        name: String(s.name || s.sellerName || s.title || '').slice(0, 60),
        priceRaw: rawPrice,
        parsedPrice: p ? p.price : null,
        icon: findIcon(s, 0),
        scope: scopeOf(s),
      };
    });
  }

  function deliveryText(seller) {
    var parts = [];
    function walk(v, depth) {
      if (!v || typeof v !== 'object' || depth > 6 || parts.length >= 3) return;
      if (Array.isArray(v)) {
        for (var i = 0; i < v.length; i++) walk(v[i], depth + 1);
        return;
      }
      if (typeof v.content === 'string') {
        var t = v.content.trim();
        if (t && parts.indexOf(t) < 0) parts.push(t.slice(0, 60));
      }
      for (var k in v) {
        if (Object.prototype.hasOwnProperty.call(v, k)) walk(v[k], depth + 1);
      }
    }
    walk(seller, 0);
    return parts.join(' / ').slice(0, 120);
  }

  async function loadStates(url, doFetch) {
    var resp = await doFetch(url, {
      credentials: 'include',
      signal: typeof AbortSignal !== 'undefined' && AbortSignal.timeout ? AbortSignal.timeout(11000) : undefined,
      headers: { accept: 'application/json', 'x-o3-app-name': 'dweb_client' },
    });
    if (!resp || resp.ok === false) return { error: 'http-' + (resp && resp.status) };
    var json = await resp.json();
    if (!json) return { error: 'empty-body' };
    return { states: json.widgetStates || json.states || null,
      listInLayout: /webSellerList/i.test(JSON.stringify(json.layout || [])) };
  }

  async function main() {
    var sku = currentSku();
    if (!sku) return { ok: false, reason: 'no-sku' };
    var doFetch = fetcher();
    if (!doFetch) return { ok: false, reason: 'no-fetch' };

    var inner = '/modal/otherOffersFromSellers?product_id=' + encodeURIComponent(sku) + '&sort=price';
    var endpoints = [
      '/api/composer-api.bx/page/json/v2?url=' + encodeURIComponent(inner),
      '/api/entrypoint-api.bx/page/json/v2?url=' + encodeURIComponent(inner),
    ];
    var diag = { sku: sku, attempts: [] };
    var sellers = [];
    var emptyShells = 0;
    var verifiedShells = 0;
    var byDate = inner.replace('&sort=price', '&sort=date');

    for (var e = 0; e < endpoints.length; e++) {
      var started = Date.now();
      try {
        var r = await loadStates(endpoints[e], doFetch);
        if (r.error) {
          diag.attempts.push({ ep: e, error: r.error });
          if (/http-(401|403|429)/.test(r.error)) return { ok:false, reason:r.error, diag:diag };
          continue;
        }
        var states = r.states || {};
        var found = 0;
        for (var key in states) {
          if (!Object.prototype.hasOwnProperty.call(states, key)) continue;
          if (key.toLowerCase().indexOf('websellerlist') < 0) continue;
          var state = parseLoose(states[key]);
          if (!state) continue;
          var nodes = [];
          collectSellers(state, nodes, 0);
          found += nodes.length;
          for (var n = 0; n < nodes.length; n++) sellers.push(nodes[n]);
        }
        var sortKey = Object.keys(states).find(function(k){return /^webSellersSortSwitcher-/i.test(k);});
        var tabs = sortKey && (parseLoose(states[sortKey]) || {}).tabs;
        var expected = e === 2 ? byDate : inner;
        var verified = Array.isArray(tabs) && tabs.some(function(t) {
          return t && t.isActive === true && t.deeplink === expected;
        });
        if (Array.isArray(tabs) && tabs.some(function(t){return t && t.isActive && /product_id=/.test(t.deeplink);}) && !verified) {
          return {ok:false, reason:'unexpected-offer-target', diag:diag};
        }
        diag.attempts.push({ep:e, widgetNodes:found, verified:verified, list:r.listInLayout});
        if (sellers.length) break;
        // 排序控件不等于列表。两个端点都只返回空壳时，交给该 SKU 详情页再交叉核实。
        if (sortKey && !r.listInLayout && !Object.keys(states).some(function(k){return /webSellerList/i.test(k);})) {
          emptyShells++;
          if (verified) verifiedShells++;
          // 仅使用平台实际展示的另一排序链接；不把缺组件或失败当作无卖家。
          if (e === 1 && verifiedShells === 2 && tabs.some(function(t){return t && t.deeplink === byDate;})) {
            endpoints.push('/api/composer-api.bx/page/json/v2?url=' + encodeURIComponent(byDate));
          }
        }
      } catch (err) {
        var kind = err && err.name;
        diag.attempts.push({ep:e, error:kind === 'TimeoutError' || kind === 'AbortError' ? 'timeout' :
          kind === 'SyntaxError' ? 'invalid-json' : 'network-or-parse'});
      } finally {
        var last = diag.attempts[diag.attempts.length-1];
        if (last && last.ep === e) last.ms = Date.now()-started;
      }
    }

    if (!sellers.length) {
      if (verifiedShells === 3) return {ok:false, reason:'verified-empty-sorts', diag:diag};
      if (diag.attempts.some(function(a){return a.error;})) {
        return {ok:false, reason:diag.attempts.some(function(a){return a.error==='timeout';}) ? 'fetch-timeout' : 'fetch-error', diag:diag};
      }
      if (emptyShells === endpoints.length) {
        return { ok:false, reason:'empty-offer-shells', diag:diag };
      }
      return { ok: false, reason: diag.attempts.every(function(a){return !!a.error;}) ? 'fetch-error' : 'no-seller-widget', diag: diag };
    }

    var out = [];
    var currency = '';
    var seen = {};
    for (var i = 0; i < sellers.length; i++) {
      var s = sellers[i];
      var p = priceOf(s);
      if (!p) continue;
      if (currency && p.currency && currency !== p.currency) return {ok:false, reason:'mixed-currency', diag:diag};
      if (!currency && p.currency) currency = p.currency;
      var name = String(s.name || s.sellerName || s.title || '').slice(0, 80);
      var scope = scopeOf(s);
      var key = p.price.toFixed(2) + '|' + name + '|' + scope;
      if (seen[key]) continue;
      seen[key] = 1;
      out.push({
        price: p.price,
        scope: scope,
        seller: name,
        delivery: deliveryText(s),
      });
    }
    if (!out.length) {
      return { ok: false, reason: 'empty-parse', diag: diag, rawSample: sampleSummary(sellers) };
    }
    var result = {
      ok: true,
      source: 'api-modal',
      sku: sku,
      currency: currency,
      count: out.length,
      offers: out,
      rawSample: sampleSummary(sellers),
    };
    result.diag = diag;
    return result;
  }

  try {
    if (typeof window !== 'undefined' && window) {
      window.__OZON_SELLER_OFFERS__ = {
        money: money,
        scopeOf: scopeOf,
        priceOf: priceOf,
        skuFromHref: skuFromHref,
      };
    }
  } catch (e) {}

  return main();
})();
