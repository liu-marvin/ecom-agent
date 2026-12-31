// Ozon 商品详情页「结构化商业字段」探针：补齐选品缺失的商业数据。
//
// 与 extract_ozon_detail.js 的分工：
//   - extract_ozon_detail.js 负责「素材」：主图 / SKU 图 / 描述 / 特性（DOM 兜底）。
//   - 本探针负责「商业数据」：价格体系、卖家、库存、发货模式、跟卖、销售统计、
//     面包屑、变体、主题标签、富文本描述、视频封面。二者互不覆盖。
//
// 数据源（关键认知）：Ozon PDP 会把 80+ 个 widget 的 JSON 以内联节点
//   <script data-state="state-webPrice">{...}</script>
// 或把 JSON 直接写在元素的 data-state 属性上，两种形态都要兼容。因此主体是同步读 DOM，
// 不额外发网络请求（页面内密集 fetch 会触发 Ozon 限流 403）。
// Electron 端 executeJavaScript(script, true) 会 await 返回值，故后续如需异步兜底可直接改造。
//
// 返回契约：
//   { ok, sku, title, price{}, seller{}, stock{}, shippingMode, follow{}, sales{},
//     breadcrumbs[], variants[], variantDimensions[], hashtags[], rich{}, videos[{url,cover}], diag{} }
(function () {
  try {
    // ================= 通用工具 =================

    // 安全 JSON 解析：失败返回 null。
    function parseMaybe(s) {
      if (!s || typeof s !== 'string') return null;
      try {
        var v = JSON.parse(s);
        return v == null ? null : v;
      } catch (e) {
        return null;
      }
    }

    // 递归取「像文本」的值：按 Ozon 常见承载键优先级依次尝试。
    function deepText(v, depth) {
      if (v == null) return '';
      if (typeof v === 'string') return v.replace(/\s+/g, ' ').trim();
      if (typeof v === 'number' || typeof v === 'boolean') return String(v);
      depth = depth || 0;
      if (depth > 8) return '';
      if (Array.isArray(v)) {
        var parts = [];
        for (var i = 0; i < v.length && parts.length < 20; i++) {
          var t = deepText(v[i], depth + 1);
          if (t) parts.push(t);
        }
        return parts.join(' ').replace(/\s+/g, ' ').trim();
      }
      if (typeof v !== 'object') return '';
      var keys = ['text', 'content', 'value', 'title', 'name', 'shortValue', 'textRs', 'textRich'];
      for (var k = 0; k < keys.length; k++) {
        if (v[keys[k]] != null) {
          var t2 = deepText(v[keys[k]], depth + 1);
          if (t2) return t2.replace(/\s+/g, ' ').trim();
        }
      }
      return '';
    }

    // 从 "12 261 ₽" / "820₽" 之类文本取数值。Ozon 用常规/不换行空格做千分位，需一并剔除。
    function money(v) {
      if (v == null) return null;
      if (typeof v === 'number') return isFinite(v) && v > 0 ? v : null;
      if (typeof v === 'object') {
        var inner = null;
        if (v.units != null) {
          var u = parseFloat(v.units);
          var ns = parseFloat(v.nanos);
          inner = isFinite(u) ? (isFinite(ns) && ns !== 0 ? u + ns / 1e9 : u) : null;
        }
        if (inner == null && v.price != null) inner = money(v.price);
        if (inner == null && v.value != null) inner = money(v.value);
        if (inner == null && v.text != null) inner = money(v.text);
        return inner;
      }
      var s = String(v).replace(/\u00a0/g, ' ').trim();
      if (!s) return null;
      var m = s.match(/\d[\d\s\u00a0]*(?:[.,]\d+)?/);
      if (!m) return null;
      var raw = m[0].replace(/[\s\u00a0]/g, '');
      // 逗号后仅 1-2 位 → 视作小数分隔符；否则视作千分位
      if (/,\d{1,2}$/.test(raw)) raw = raw.replace(',', '.');
      else raw = raw.replace(/,/g, '');
      var n = parseFloat(raw);
      return isFinite(n) && n > 0 ? n : null;
    }

    // 币种探测：显式字段 → 符号 → 域名兜底。
    function detectCurrency(v) {
      if (v && typeof v === 'object') {
        var c = v.currency_code || v.currencyCode || v.currency || v.price_currency || v.priceCurrency;
        if (c) return String(c).trim().toUpperCase();
        var inner = v.price != null ? v.price : v.text != null ? v.text : null;
        return inner != null ? detectCurrency(inner) : null;
      }
      var s = String(v == null ? '' : v).toUpperCase();
      if (!s) return null;
      if (/₽|RUB|RUR|РУБ/.test(s)) return 'RUB';
      if (/₸|KZT|(^|\s)ТГ(\s|$)/.test(s)) return 'KZT';
      if (/¥|￥|CNY|RMB|人民币/.test(s)) return 'CNY';
      if (/\$|USD/.test(s)) return 'USD';
      return null;
    }

    function defaultPageCurrency() {
      var h = String(window.location.hostname || '').toLowerCase();
      if (h === 'ozon.kz' || h.indexOf('.ozon.kz') >= 0) return 'KZT';
      if (h === 'ozon.ru' || h.indexOf('.ozon.ru') >= 0) return 'RUB';
      return '';
    }

    function firstNonEmpty() {
      for (var i = 0; i < arguments.length; i++) {
        var v = arguments[i];
        if (v != null && v !== '') return v;
      }
      return null;
    }

    // 判断一段文本是否「像商品标题」：与列表页探针（stage1_collect.js）同源的守卫，
    // 用于深度采集的 h1 兜底，避免把尺寸（如 "600 x 400 x 100mm"）、区块名、UI 文案
    // 当成商品标题。要求至少含 3 个字母（西里尔 / 拉丁 / 汉字）——Ozon 真实标题必然满足。
    function isTitleLike(t) {
      if (!t) return false;
      t = String(t).replace(/\s+/g, ' ').trim();
      if (t.length < 6) return false;
      if (/[₽₸]/.test(t)) return false;
      if (/отзыв|купить|в\s+корзин|подробнее|скачать|смотреть|магазин|продавец|в\s+наличии/i.test(t)) return false;
      // 纯尺寸 / 纯数字（数字 + x/×/*/空格 + 可选尺寸单位），如 "600 x 400 x 100mm"
      if (/^[\d.,\s×xX*]+(\s*(mm|cm|см|мм|м|kg|кг|г|g)\b)?$/i.test(t)) return false;
      var letters = (t.match(/[A-Za-zА-Яа-яЁё\u4e00-\u9fff]/g) || []).length;
      if (letters < 3) return false;
      return true;
    }

    // ================= 1) 采集页面内嵌 widget 状态 =================
    // byKey：带 widget 名的对象；pool：全部对象（用于「按字段名找对象」兜底）。
    function collectStates() {
      var byKey = {};
      var pool = [];
      var nodes = document.querySelectorAll('[data-state]');
      for (var i = 0; i < nodes.length; i++) {
        var el = nodes[i];
        var attr = el.getAttribute('data-state') || '';
        // 形态 A：属性值是 JSON 字符串（字段级对象，无 widget 名）
        if (attr.length >= 10 && attr.charAt(0) === '{') {
          var fromAttr = parseMaybe(attr);
          if (fromAttr && typeof fromAttr === 'object') pool.push(fromAttr);
        }
        // 形态 B：属性是键名，节点内容承载 JSON（widget 级对象）
        if (attr.length >= 4 && attr.charAt(0) !== '{') {
          var fromText = parseMaybe(el.textContent);
          if (fromText && typeof fromText === 'object') {
            if (!byKey[attr]) byKey[attr] = fromText;
            pool.push(fromText);
          }
        }
      }
      // 兜底：hydration 后挂在 window 上的全局状态
      var globals = ['__NUXT__', '__NUXT', '__INITIAL_STATE__', '__PRELOADED_STATE__', '__STATE__'];
      for (var g = 0; g < globals.length; g++) {
        try {
          if (window[globals[g]] != null) pool.push(window[globals[g]]);
        } catch (e) {}
      }
      return { byKey: byKey, pool: pool, nodeCount: nodes.length };
    }

    var S = collectStates();

    // 页面尚未 hydrate（无任何 data-state）：判 empty，交由调用方重试，
    // 而不是返回一个「全空但 ok:true」的结果把缺数当成「确实没有」。
    // 例外：JSON-LD 是同步可得的结构化数据，若已能拿到商品描述/图片，则不判 empty，
    // 避免「页面 data-state 尚未就位但 JSON-LD 已有数据」时被误判为空白页。
    if (S.pool.length === 0 && Object.keys(S.byKey).length === 0) {
      var hasJsonLdProduct = false;
      try {
        var ldPre = document.querySelectorAll('script[type="application/ld+json"]');
        for (var ldp = 0; ldp < ldPre.length; ldp++) {
          try {
            var ldPreData = JSON.parse(ldPre[ldp].textContent || '');
            var ldPreNodes = Array.isArray(ldPreData) ? ldPreData : [ldPreData];
            for (var ldpn = 0; ldpn < ldPreNodes.length; ldpn++) {
              if (ldPreNodes[ldpn] && ldPreNodes[ldpn]['@type'] === 'Product') { hasJsonLdProduct = true; break; }
            }
          } catch (e) {}
          if (hasJsonLdProduct) break;
        }
      } catch (e) {}
      if (!hasJsonLdProduct) {
        return { ok: false, reason: 'empty', diag: { stage: 'empty', stateNodes: S.nodeCount } };
      }
    }

    // 按 widget 名取对象：data-state 键名精确 → 去 state- 前缀后前缀匹配。
    function pickWidget(name) {
      var keys = Object.keys(S.byKey);
      var i, k;
      for (i = 0; i < keys.length; i++) {
        k = keys[i];
        if (k === name || k === 'state-' + name) return S.byKey[k];
      }
      for (i = 0; i < keys.length; i++) {
        k = keys[i].replace(/^state-/, '');
        if (k.indexOf(name) === 0) return S.byKey[keys[i]];
      }
      return null;
    }

    // 递归下钻找「同时含全部指定字段」的对象（widget 名不稳定时的兜底）。
    function findInObject(obj, keys, depth) {
      if (!obj || typeof obj !== 'object' || depth > 4) return null;
      for (var k in obj) {
        if (!Object.prototype.hasOwnProperty.call(obj, k)) continue;
        var v = obj[k];
        if (!v || typeof v !== 'object' || Array.isArray(v)) continue;
        var ok = true;
        for (var i = 0; i < keys.length; i++) {
          if (!(keys[i] in v)) { ok = false; break; }
        }
        if (ok) return v;
        var nested = findInObject(v, keys, depth + 1);
        if (nested) return nested;
      }
      return null;
    }

    function findByKeys(keys) {
      for (var i = 0; i < S.pool.length; i++) {
        var o = S.pool[i];
        if (!o || typeof o !== 'object' || Array.isArray(o)) continue;
        var ok = true;
        for (var k = 0; k < keys.length; k++) {
          if (!(keys[k] in o)) { ok = false; break; }
        }
        if (ok) return o;
        var found = findInObject(o, keys, 0);
        if (found) return found;
      }
      return null;
    }

    var W = {};
    var WIDGETS = [
      'webPrice', 'webGallery', 'webAspects', 'webCurrentSeller', 'webStickyProducts',
      'webReviewProductScore', 'webSingleProductScore', 'webDetailSKU', 'webBrand',
      'webProductHeading', 'webShortCharacteristics', 'webCharacteristics',
      'webAddToCart', 'webSale', 'webDescription', 'webHashtags', 'webBestSeller', 'webOzon',
      'webRichContent', 'webDetailAttributes', 'webUzCharacteristic'
    ];
    for (var wi = 0; wi < WIDGETS.length; wi++) W[WIDGETS[wi]] = pickWidget(WIDGETS[wi]);

    // ================= 2) 标识：SKU / 标题 =================
    var pathname = window.location.pathname || '';
    var skuFromUrl = (pathname.match(/\/product\/.*-(\d+)/) || [])[1] || '';
    var sku =
      String(firstNonEmpty(W.webGallery && W.webGallery.sku, skuFromUrl) || '') ||
      String(firstNonEmpty(W.webDetailSKU && W.webDetailSKU.sku, W.webDetailSKU && W.webDetailSKU.itemId) || '') ||
      skuFromUrl;

    var headingTitle = deepText(W.webProductHeading && W.webProductHeading.title);
    var title = headingTitle || '';
    // h1 兜底需校验：Ozon 页面可能含多个 h1（面包屑 / 区块），首个 h1 未必是商品标题，
    // 直接取会采到尺寸 / 区块名等（与列表页同一类错误）。优先取「像标题」的 h1；
    // 仅在 webProductHeading.title 缺失时才需要 h1 兜底。
    if (!isTitleLike(title)) {
      var h1Els = document.querySelectorAll('h1');
      var h1Fallback = '';
      for (var hi = 0; hi < h1Els.length; hi++) {
        var h1t = (h1Els[hi].innerText || h1Els[hi].textContent || '').replace(/\s+/g, ' ').trim();
        if (isTitleLike(h1t)) { h1Fallback = h1t; break; }
      }
      title = h1Fallback || title;
    }

    // ================= 3) 价格体系 =================
    // black=常规售价(webPrice.price) / green=Ozon 卡价(webPrice.cardPrice) /
    // wallet=钱包价 / original=划线价。
    var priceState = W.webPrice || findByKeys(['price', 'isAvailable']) || findByKeys(['cardPrice']) || null;

    // 依次尝试候选字段名，返回 { value, currency }。
    function readPrice(keys) {
      var sources = [priceState, W.webPrice, W.webGallery].filter(Boolean);
      var i, s, raw;
      for (i = 0; i < keys.length; i++) {
        for (s = 0; s < sources.length; s++) {
          raw = sources[s][keys[i]];
          if (raw != null) {
            var n = money(raw);
            if (n != null) {
              return { value: n, currency: detectCurrency(raw) || defaultPageCurrency() };
            }
          }
        }
      }
      // 兜底：池里任意含首个候选字段的对象
      for (i = 0; i < S.pool.length; i++) {
        var o = S.pool[i];
        if (o && typeof o === 'object' && o[keys[0]] != null) {
          var n2 = money(o[keys[0]]);
          if (n2 != null) return { value: n2, currency: detectCurrency(o[keys[0]]) || defaultPageCurrency() };
        }
      }
      return null;
    }

    var black = readPrice(['price', 'marketingPrice', 'blackPrice', 'black_price']);
    var green = readPrice(['cardPrice', 'card_price', 'greenPrice']);
    var wallet = readPrice(['walletPrice', 'wallet_price']);
    var original = readPrice([
      'originalPrice', 'oldPrice', 'previousPrice',
      'crossedPrice', 'strikethroughPrice', 'basePrice'
    ]);

    // 可见价兜底：[data-widget="webPrice"] 文本常同时含黑/绿两价，同币种下 大=黑 小=绿。
    if (!black || !green) {
      try {
        var pw = document.querySelector('[data-widget="webPrice"], [data-widget="searchResultsPrice"]');
        if (pw) {
          var pwText = (pw.innerText || pw.textContent || '').replace(/\u00a0/g, ' ');
          var found = pwText.match(/\d[\d\s]*(?:[.,]\d+)?\s*[₽₸¥￥]/g) || [];
          var vals = [];
          var cur = null;
          for (var fi = 0; fi < found.length && vals.length < 6; fi++) {
            var mv = money(found[fi]);
            if (mv == null) continue;
            var mc = detectCurrency(found[fi]);
            if (!cur) cur = mc;
            if (mc && cur && mc === cur) vals.push(mv);
          }
          if (vals.length >= 2) {
            if (!black) black = { value: Math.max.apply(null, vals), currency: cur || defaultPageCurrency() };
            if (!green) green = { value: Math.min.apply(null, vals), currency: cur || defaultPageCurrency() };
          } else if (vals.length === 1 && !black) {
            black = { value: vals[0], currency: cur || defaultPageCurrency() };
          }
        }
      } catch (e) {}
    }

    // 黑价缺失但有绿价 → 用绿价补齐（绿价是真实数据，不算推断）。
    if (!black && green) black = { value: green.value, currency: green.currency };

    // 推断绿价：绿价缺失或异常高于黑价时，用黑价补齐并打标记。
    // 与极掌插件同策略，便于下游区分「页面真有绿价」与「我们补的值」。
    var greenInferred = false;
    if (black && (!green || green.value > black.value)) {
      green = { value: black.value, currency: (green && green.currency) || black.currency };
      greenInferred = true;
    }

    var isAvailable = null;
    if (priceState && priceState.isAvailable != null) {
      isAvailable = priceState.isAvailable === true || priceState.isAvailable === 'true';
    }
    if (isAvailable == null && W.webSale && W.webSale.isAvailable != null) {
      isAvailable = W.webSale.isAvailable === true || W.webSale.isAvailable === 'true';
    }

    // ================= 4) 卖家 =================
    // 主源 webCurrentSeller.sellerCell；次源 webStickyProducts.seller。
    var seller = { name: '', link: '', id: 0 };
    // 「商店 / Магазин / 去商店」等是 UI 标题而非卖家名，必须排除，
    // 否则会把页面文案当成卖家名存库。
    var GENERIC_SELLER_NAME = /^(商店|магазин|продавец|seller|shop|去商店|перейти\s+в\s+магазин)$/i;
    function fillSeller(obj) {
      if (!obj) return false;
      var cell = obj.sellerCell || obj;
      var name =
        deepText(cell.centerBlock && cell.centerBlock.title) ||
        deepText(cell.header && cell.header.title) ||
        deepText(cell.title) ||
        deepText(cell.name);
      if (GENERIC_SELLER_NAME.test(String(name).trim())) name = '';
      var link =
        (cell.common && cell.common.action && cell.common.action.link) ||
        (cell.centerBlock && cell.centerBlock.title && cell.centerBlock.title.link) ||
        (cell.header && cell.header.title && cell.header.title.link) ||
        cell.link || '';
      var id = 0;
      try {
        if (obj.params && obj.params.sellerId) id = parseInt(obj.params.sellerId, 10) || 0;
        if (!id && cell.sellerId) id = parseInt(cell.sellerId, 10) || 0;
      } catch (e) {}
      if (name || link) {
        seller = { name: name, link: link, id: id };
        return !!(name && name.trim());
      }
      return false;
    }
    // 取值顺序按真机实测结果排：webStickyProducts.seller 才是真实卖家名与店铺链接，
    // 而 webCurrentSeller 的 header.title 通常是「商店」这类 UI 标题。
    if (!(W.webStickyProducts && fillSeller(W.webStickyProducts.seller))) {
      if (!fillSeller(W.webCurrentSeller)) {
        fillSeller(findByKeys(['sellerCell']));
      }
    }
    if (!seller.name) {
      try {
        var sellerA = document.querySelector('[data-widget="webCurrentSeller"] a, [data-widget="sellerInfo"] a');
        if (sellerA) seller = { name: (sellerA.innerText || sellerA.textContent || '').trim(), link: sellerA.href || '', id: 0 };
      } catch (e) {}
    }

    // ================= 4.5) 品牌（Ozon 属性 ID 85，跨类目固定） =================
    // 结构源：webBrand.content.title.text[].content；链接 /brand/<slug>-<id>/ 里带品牌实体 ID。
    //
    // ★ 为什么要校验 description：webBrand 是通用 widget，某些页面会复用它渲染
    //   「Оригинал」「官方」这类非品牌内容（真实样例里 params.title 就是 "Оригинал"）。
    //   只有 content.description 是「品牌 / Бренд」时才认定这是品牌名，
    //   否则会把 UI 文案当成品牌值一路带到 /v3/product/import。
    var brand = { name: '', link: '', id: 0 };
    try {
      var bw = W.webBrand || findByKeys(['brand']) || null;
      if (bw) {
        var descText = deepText(bw.content && bw.content.description).toLowerCase();
        var isBrandBlock = !descText || descText.indexOf('品牌') >= 0 || descText.indexOf('бренд') >= 0 || descText.indexOf('brand') >= 0;
        var bName = deepText(bw.content && bw.content.title);
        var bLink = bw.link || '';
        if (!bLink) {
          var bt = bw.content && bw.content.title && bw.content.title.text;
          if (Array.isArray(bt)) {
            for (var bi = 0; bi < bt.length; bi++) {
              if (bt[bi] && bt[bi].href) { bLink = bt[bi].href; break; }
            }
          }
        }
        if (isBrandBlock && bName) brand = { name: bName, link: bLink, id: 0 };
        if (brand.link) {
          var bm = brand.link.match(/\/brand\/[^\/]*?-(\d+)/);
          if (bm) brand.id = parseInt(bm[1], 10) || 0;
        }
      }
    } catch (e) {}
    // 兜底：详情页特性里的「品牌 / 服装和鞋类品牌」键（部分类目不渲染 webBrand）。
    if (!brand.name) {
      try {
        var chState = W.webShortCharacteristics || W.webCharacteristics || null;
        var chList = chState ? (chState.characteristics || chState.items || chState.list) : null;
        if (Array.isArray(chList)) {
          for (var ki = 0; ki < chList.length; ki++) {
            var cName = deepText(chList[ki] && (chList[ki].name || chList[ki].title || chList[ki].key));
            if (/^(品牌|服装和鞋类品牌|бренд)$/i.test(cName)) {
              brand.name = deepText(chList[ki].value || chList[ki].values);
              break;
            }
          }
        }
      } catch (e2) {}
    }

    // ================= 5) 库存 =================
    // 结构源：webAddToCart.firstButton.freeRest；文本源：页面 "N ед осталось"。
    var stock = { freeRest: -1, text: '' };
    try {
      var cart = findByKeys(['isInCart', 'toCart']) || W.webAddToCart || findByKeys(['freeRest']);
      var fr = cart ? firstNonEmpty(cart.firstButton && cart.firstButton.freeRest, cart.freeRest) : null;
      if (fr != null) {
        var frNum = parseInt(String(fr).replace(/[^\d]/g, ''), 10);
        if (!isNaN(frNum)) stock.freeRest = frNum;
      }
    } catch (e) {}
    try {
      var bodyText = (document.body.innerText || document.body.textContent || '').replace(/\u00a0/g, ' ');
      var mRest = bodyText.match(/(\d[\d\s]{0,12})\s*(?:ед|шт)\.?\s*осталось/i);
      if (mRest) {
        var restNum = parseInt(String(mRest[1]).replace(/[\s\u00a0]/g, ''), 10);
        if (!isNaN(restNum)) {
          if (stock.freeRest < 0) stock.freeRest = restNum;
          stock.text = mRest[0].trim();
        }
      }
    } catch (e) {}

    // ================= 6) 发货模式 =================
    // 前台无结构化字段，只能对全页 data-state 文本做 FBO > rFBS > FBS 优先级正则。
    var shippingMode = '';
    try {
      var allStateText = '';
      var stateNodes = document.querySelectorAll('[data-state]');
      for (var ni = 0; ni < stateNodes.length && allStateText.length < 2000000; ni++) {
        var stAttr = stateNodes[ni].getAttribute('data-state') || '';
        var stText = stateNodes[ni].textContent || '';
        if (stAttr.length > 20 && stAttr.length < 20000) allStateText += stAttr + ' ';
        if (stText.length > 20 && stText.length < 20000) allStateText += stText + ' ';
      }
      if (/\bFBO\b/.test(allStateText)) shippingMode = 'FBO';
      else if (/\brFBS\b/i.test(allStateText)) shippingMode = 'rFBS';
      else if (/\bFBS\b/.test(allStateText)) shippingMode = 'FBS';
    } catch (e) {}

    // ================= 7) 跟卖 =================
    var follow = { count: -1, minPrice: null, minPriceCurrency: '', text: '' };
    try {
      var followState = W.webBestSeller || findByKeys(['modalLink', 'count']) || null;
      if (followState && followState !== W.webBestSeller && !/otherOffersFromSellers/i.test(followState.modalLink || '')) followState = null;
      if (followState) {
        if (followState.count != null) {
          var fc = parseInt(String(followState.count).replace(/[^\d]/g, ''), 10);
          if (!isNaN(fc)) follow.count = fc;
        }
        // 只取带币种的报价，不能把卖家人数当作价格
        var texts = followState.textRs || [];
        for (var ti = 0; ti < texts.length; ti++) {
          var tt = texts[ti] && texts[ti].content ? texts[ti].content : String(texts[ti] || '');
          if (tt && /\d/.test(tt) && detectCurrency(tt)) {
            var fmp = money(tt);
            if (fmp != null) {
              follow.minPrice = fmp;
              follow.minPriceCurrency = detectCurrency(tt) || defaultPageCurrency();
              follow.text = String(tt).trim();
              break;
            }
          }
        }
      }
    } catch (e) {}

    // 当前 SKU 的「其他卖家」可见入口。不能从整页抓数字或把卖家计数当成价格。
    try {
      var other = document.querySelector('[data-widget="webBestSeller"]');
      var label = other && (other.innerText || other.textContent || '');
      follow.entryVisible = !!other;
      var from = label && label.match(/(?:^|\s)от\s+(\d[\d\s\u00a0\u2009\u202f]*(?:[.,]\d+)?)\s*₽/i);
      if (from && /дешевле|продавц|предложени/i.test(label)) {
        var low = money(from[1]);
        if (low > 0) {
          follow.minPrice = low;
          follow.minPriceCurrency = 'RUB';
          follow.visibleMin = true;
        }
      }
    } catch (e) {}

    // ================= 8) 销售统计 =================
    // 来自 state-paginator.detail_info（前台可得，无需 Premium 登录）。
    var sales = {
      soldCount: null, soldSum: null, gmvSum: null, avgPrice: null,
      views: null, sessionCount: null, convToCart: null, convToOrder: null,
      discount: null, monthOverMonth: null, createDate: '', lunchDate: ''
    };
    try {
      var paginator = pickWidget('paginator') || findByKeys(['detail_info']) || null;
      var detailInfo = paginator ? paginator.detail_info : null;
      if (detailInfo && typeof detailInfo === 'object') {
        var d = detailInfo;
        sales.soldCount = d.sold_count != null ? money(d.sold_count) : null;
        sales.soldSum = d.sold_sum != null ? money(d.sold_sum) : null;
        sales.gmvSum = d.gmv_sum != null ? money(d.gmv_sum) : null;
        sales.avgPrice = d.avg_price != null ? money(d.avg_price) : null;
        sales.views = d.views != null ? money(d.views) : null;
        sales.sessionCount = d.session_count != null ? money(d.session_count) : null;
        sales.convToCart = d.conv_to_cart_pdp != null ? money(d.conv_to_cart_pdp) : null;
        sales.convToOrder = d.conv_view_to_order != null ? money(d.conv_view_to_order) : null;
        sales.discount = d.discount != null ? money(d.discount) : null;
        sales.monthOverMonth = d.month_over_month != null ? money(d.month_over_month) : null;
        sales.createDate = String(d.create_date != null ? d.create_date : '');
        sales.lunchDate = String(d.lunch_date != null ? d.lunch_date : '');
      }
    } catch (e) {}

    // ================= 9) 面包屑 =================
    var breadcrumbs = [];
    try {
      var bcState = pickWidget('breadCrumbs') || pickWidget('webBreadcrumbs') || findByKeys(['breadcrumbs']) || null;
      var list = bcState ? (bcState.breadcrumbs || bcState.breadCrumbs || bcState.items) : null;
      if (list && Array.isArray(list)) {
        for (var bi = 0; bi < list.length; bi++) {
          var item = list[bi];
          if (!item) continue;
          var bcTitle = String(item.text || item.title || item.name || '').trim();
          if (!bcTitle || bcTitle === 'Ozon' || bcTitle === 'Главная') continue;
          var bcLink = String(item.link || item.href || item.url || item.path || '');
          var bcId = 0;
          if (item.categoryId != null) bcId = parseInt(item.categoryId, 10) || 0;
          if (!bcId && bcLink) {
            var idMatch = bcLink.match(/\/category\/[^/?#]*?-(\d+)(?:[/?#]|$)/);
            if (idMatch) bcId = parseInt(idMatch[1], 10) || 0;
          }
          breadcrumbs.push({ title: bcTitle, link: bcLink, categoryId: bcId });
        }
      }
    } catch (e) {}
    // 兜底：页面所有类目链接（ breadCrumbs widget 缺失时）
    if (breadcrumbs.length === 0) {
      try {
        var catLinks = document.querySelectorAll('a[href*="/category/"]');
        for (var ci = 0; ci < catLinks.length && breadcrumbs.length < 12; ci++) {
          var cText = (catLinks[ci].innerText || catLinks[ci].textContent || '').trim();
          if (!cText || cText.length > 80) continue;
          breadcrumbs.push({ title: cText, link: catLinks[ci].href || '', categoryId: 0 });
        }
      } catch (e) {}
    }

    // 变体价格：按主商品同一优先级读 data 里的字段，返回数值（未采到为 null）。
    function variantPrice(obj, keys) {
      if (!obj || typeof obj !== 'object') return null;
      for (var i = 0; i < keys.length; i++) {
        var raw = obj[keys[i]];
        if (raw != null) {
          var n = money(raw);
          if (n != null) return n;
        }
      }
      return null;
    }

    // 带单位字符串 → 克 / 毫米；纯数值按克 / 毫米处理。
    function variantWeightG(v) {
      if (v == null) return null;
      var s = String(v).replace(/,/g, '.').toLowerCase();
      var m = s.match(/(\d+(?:\.\d+)?)\s*(кг|kg|г|g)?/);
      if (!m) return null;
      var n = parseFloat(m[1]);
      if (!isFinite(n) || n <= 0) return null;
      if (m[2] === 'кг' || m[2] === 'kg') return Math.round(n * 1000);
      return Math.round(n);
    }

    function variantLengthMm(v) {
      if (v == null) return null;
      var s = String(v).replace(/,/g, '.').toLowerCase();
      var m = s.match(/(\d+(?:\.\d+)?)\s*(см|cm|мм|mm|м|m)?/);
      if (!m) return null;
      var n = parseFloat(m[1]);
      if (!isFinite(n) || n <= 0) return null;
      var u = m[2];
      if (u === 'см' || u === 'cm') return Math.round(n * 10);
      if (u === 'м' || u === 'm') return Math.round(n * 1000);
      return Math.round(n);
    }

    // 变体规格：webAspects.data 可能直接带 weight/length/width/height，
    // 或带 "12 x 15 x 11 см" 三维串与 "1.2 кг" 重量串；未下发返回 null，
    // 由 Rust 侧逐子 SKU 页面补采兜底。
    function variantSpecs(data, vr) {
      var out = { weightG: null, lengthMm: null, widthMm: null, heightMm: null };
      var sources = [data, vr];
      for (var si = 0; si < sources.length; si++) {
        var src = sources[si];
        if (!src || typeof src !== 'object') continue;
        var dim = src.dimensions || src.size || src['габариты'] || src['размер'];
        if (dim && out.lengthMm == null) {
          var dimText = String(dim);
          var dm = dimText.match(/(\d+(?:[.,]\d+)?)\s*[x×х*]\s*(\d+(?:[.,]\d+)?)\s*[x×х*]\s*(\d+(?:[.,]\d+)?)/i);
          var du = (dimText.match(/(см|cm|мм|mm|м|m)/i) || [''])[0];
          if (dm) {
            out.lengthMm = variantLengthMm(dm[1] + du);
            out.widthMm = variantLengthMm(dm[2] + du);
            out.heightMm = variantLengthMm(dm[3] + du);
          }
        }
        if (out.weightG == null) {
          out.weightG = variantWeightG(
            firstNonEmpty(src.weightG, src.weight_g, src.weight, src['вес'], src['масса'])
          );
        }
        if (out.lengthMm == null) {
          out.lengthMm = variantLengthMm(firstNonEmpty(src.lengthMm, src.length_mm, src.length, src['длина']));
        }
        if (out.widthMm == null) {
          out.widthMm = variantLengthMm(firstNonEmpty(src.widthMm, src.width_mm, src.width, src['ширина']));
        }
        if (out.heightMm == null) {
          out.heightMm = variantLengthMm(firstNonEmpty(src.heightMm, src.height_mm, src.height, src['высота']));
        }
      }
      return out;
    }

    // ================= 10) 变体 =================
    // webAspects.aspects[]：每个维度含 aspectName + variants[]；
    // 同一 SKU 会横跨多个维度，需按 sku 去重并聚合 aspectValues。
    var variants = [];
    var variantDimensions = [];
    var declaredVariantTotal = -1;
    try {
      var aspectsState =
        W.webAspects ||
        findByKeys(['aspects']) ||
        (function () {
          try {
            var el = document.querySelector('[data-widget="webAspects"], [data-widget="aspects"]');
            return el ? parseMaybe(el.getAttribute('data-state')) : null;
          } catch (e) { return null; }
        })();
      var aspects = aspectsState && Array.isArray(aspectsState.aspects) ? aspectsState.aspects : null;
      if (aspects && aspects.length > 0) {
        var seenSku = {};
        for (var ai = 0; ai < aspects.length; ai++) {
          var aspect = aspects[ai] || {};
          var aspectName = String(aspect.aspectName || aspect.name || '').trim();
          var vlist = aspect.variants || aspect.items || [];
          var dimValues = [];
          for (var vi = 0; vi < vlist.length; vi++) {
            var vr = vlist[vi] || {};
            var vsku = String(vr.sku || (vr.data && vr.data.sku) || '').trim();
            if (!vsku) continue;
            var data = vr.data || {};
            var vBlack = variantPrice(data, ['blackPrice', 'marketingPrice']);
            var vCard = variantPrice(data, ['cardPrice', 'greenPrice']);
            // 只有同时下发独立卡价，且展示价更高时才能将其识别为常规价。
            if (vBlack == null && vCard != null && money(data.price) > vCard) vBlack = money(data.price);
            var vOriginal = variantPrice(data, ['originalPrice', 'oldPrice', 'previousPrice', 'crossedPrice']);
            var vPrice = vBlack != null ? vBlack : (data.price != null ? money(data.price) : null);
            var specs = variantSpecs(data, vr);
            var vCover = String(data.coverImage || data.image || '').trim();
            if (vCover.indexOf('ir.ozone.ru') >= 0) vCover = vCover.replace(/\/wc\d+\//, '/wc1000/');
            var vText =
              String(data.searchableText || '') ||
              (Array.isArray(data.textRs) ? data.textRs.map(function (x) { return x && x.content ? x.content : ''; }).join('') : '') ||
              String(data.title || '');
            var vAvailability = String(vr.availability || data.availability || '');
            var vLink = String(vr.link || '');
            if (vLink && vLink.charAt(0) === '/') vLink = 'https://www.ozon.ru' + vLink;
            if (!seenSku[vsku]) {
              seenSku[vsku] = true;
              variants.push({
                sku: vsku,
                name: String(data.title || '').trim(),
                // 三价口径与用户确认一致：black=常规售价、card=实际售价(Ozon 卡价)、original=划线价。
                // price 仅作展示参考；未标价格类型时不可假定为黑标。
                price: vPrice,
                blackPrice: vBlack,
                cardPrice: vCard,
                originalPrice: vOriginal,
                weightG: specs.weightG,
                lengthMm: specs.lengthMm,
                widthMm: specs.widthMm,
                heightMm: specs.heightMm,
                coverImage: vCover,
                images: [],
                availability: vAvailability,
                active: vr.active === true,
                link: vLink,
                aspectValues: {}
              });
            }
            if (aspectName && vText) {
              var rec = null;
              for (var ri = 0; ri < variants.length; ri++) {
                if (variants[ri].sku === vsku) { rec = variants[ri]; break; }
              }
              if (rec) rec.aspectValues[aspectName] = vText.trim();
              if (dimValues.indexOf(vText.trim()) < 0) dimValues.push(vText.trim());
            }
          }
          if (aspectName) variantDimensions.push({ name: aspectName, values: dimValues });
        }
        // 声明总数：realNumberOfVariants（实测 Ozon 当前已不下发，缺失保持 -1）
        try {
          var rnv = null;
          for (var mi = 0; mi < S.pool.length && rnv == null; mi++) {
            if (S.pool[mi] && typeof S.pool[mi].realNumberOfVariants !== 'undefined') {
              rnv = S.pool[mi].realNumberOfVariants;
            }
          }
          if (rnv != null) declaredVariantTotal = parseInt(rnv, 10) || -1;
        } catch (e) {}
      }
    } catch (e) {}

    // ================= 11) 主题标签 =================
    var hashtags = [];
    try {
      var seenTag = {};
      var tagLinks = document.querySelectorAll('a[href*="hashtag"], a[href*="/tag/"]');
      for (var hi = 0; hi < tagLinks.length && hashtags.length < 30; hi++) {
        var tagRaw = (tagLinks[hi].innerText || tagLinks[hi].textContent || '').trim();
        if (!tagRaw) continue;
        var tag = tagRaw.replace(/^#/, '').trim();
        if (!tag || seenTag[tag]) continue;
        seenTag[tag] = 1;
        hashtags.push(tag);
      }
    } catch (e) {}

    // ================= 12) 富文本描述（attr 11254） =================
    // Ozon 富文本以 { content: [{widgetName:...}] } 结构存在于 widgetStates；
    // 打分发（参照极掌 Bn()）挑选信息量最大的那份。
    var rich = { blocksJson: '', text: '' };
    try {
      var candidates = [];
      var seenRich = {};
      function isRich(v) {
        return v && typeof v === 'object' && !Array.isArray(v) && Array.isArray(v.content) && v.content.length > 0;
      }
      function richTextLen(v) {
        var total = 0;
        function walk(o, depth) {
          if (!o || depth > 12) return;
          if (typeof o === 'string') { total += o.length; return; }
          if (Array.isArray(o)) { for (var i = 0; i < o.length; i++) walk(o[i], depth + 1); return; }
          if (typeof o !== 'object') return;
          var ignore = { widgetName: 1, align: 1, size: 1, color: 1, type: 1, src: 1, url: 1, link: 1 };
          for (var k in o) {
            if (!Object.prototype.hasOwnProperty.call(o, k) || ignore[k]) continue;
            walk(o[k], depth + 1);
          }
        }
        walk(v, 0);
        return total;
      }
      function addCandidate(obj) {
        if (!isRich(obj)) return;
        var json = JSON.stringify(obj);
        if (seenRich[json]) return;
        seenRich[json] = 1;
        candidates.push({ json: json, score: richTextLen(obj) + obj.content.length * 40 });
      }
      // 直接在 widgetStates 里找富文本结构
      for (var pi = 0; pi < S.pool.length; pi++) {
        var root = S.pool[pi];
        if (!root || typeof root !== 'object') continue;
        if (isRich(root)) addCandidate(root);
        for (var wk in root) {
          if (!Object.prototype.hasOwnProperty.call(root, wk)) continue;
          var vv = root[wk];
          if (typeof vv === 'string' && vv.indexOf('content') >= 0) {
            var parsed = parseMaybe(vv);
            if (parsed) addCandidate(parsed);
          } else if (vv && typeof vv === 'object') {
            if (isRich(vv)) addCandidate(vv);
            // richAnnotationJson 是 Ozon 富文本的常见承载键
            if (typeof vv.richAnnotationJson === 'string') {
              var wrapped = parseMaybe(vv.richAnnotationJson);
              if (wrapped) addCandidate(wrapped);
            }
          }
        }
      }
      if (candidates.length > 0) {
        candidates.sort(function (a, b) { return b.score - a.score; });
        var best = candidates[0];
        rich.blocksJson = best.json;
        // 纯文本版本供展示/AI 使用
        try {
          var plain = [];
          (function walkText(o, depth) {
            if (!o || depth > 12) return;
            if (typeof o === 'string') { if (o.trim()) plain.push(o.trim()); return; }
            if (Array.isArray(o)) { for (var i = 0; i < o.length; i++) walkText(o[i], depth + 1); return; }
            if (typeof o !== 'object') return;
            if (o.text != null && typeof o.text === 'string') plain.push(o.text.trim());
            if (o.content != null) walkText(o.content, depth + 1);
          })(JSON.parse(best.json), 0);
          rich.text = plain.filter(function (x) { return x; }).join('\n').slice(0, 20000);
        } catch (e2) {}
      }
    } catch (e) {}

    // 描述位置的「伪文本」判定：链接 / JSON 配置 / Ozon 营销文案都不是描述。
    //
    // 背景：Ozon 的 states 里大量 widget 带 `text` 字段（分享按钮、锚点、SEO 文案），
    // 其中分享/跳转类的 `text` 就是商品自身的绝对 URL 或页面 <title>。
    // `findByKeys(['description'])` 这类兜底一旦命中，description 就会被写成
    // URL / widget JSON /「…купить на OZON по низкой цене (sku)」。
    function isUrlLike(s) {
      var t = String(s == null ? '' : s).trim();
      if (!t) return true;
      if (/^https?:\/\//i.test(t)) return true;
      if (/^www\./i.test(t)) return true;
      if (/^(mailto|tel):/i.test(t)) return true;
      if (t.indexOf(' ') < 0 && /^\/[a-z0-9\-_\/]+$/i.test(t)) return true;
      if (t.indexOf(' ') < 0 && /(ozon\.ru|ozon\.com|ozonstatic|ozonusercontent|ozon\.kz|ozon\.by)/i.test(t)) return true;
      return false;
    }

    function isNoiseText(s) {
      var t = String(s == null ? '' : s).trim();
      if (isUrlLike(t)) return true;
      if (/купить на ozon|по низкой цене|купить по низкой|наведите камеру|скачайте бесплатное приложение/i.test(t)) return true;
      // Ozon 类目 SEO 横幅：`Товары для <类目> из Китая/<面包屑路径>`
      var tl = t.toLowerCase();
      if (tl.indexOf('товары для ') === 0 && tl.indexOf('из китая/') > 0) return true;
      if (/^[\{\[]/.test(t)) {
        try { JSON.parse(t); return true; } catch (e) {}
      }
      return false;
    }

    // ================= 12.5) 商品描述（详细描述 / 富文本纯文本） =================
    // 数据源优先级：webDescription widget → JSON-LD Product.description → DOM 描述区块。
    // 目标：填「详细描述 / JSON 描述 / Bullet」三个此前一直缺失的字段。
    var description = '';
    try {
      // 1) webDescription widget（Ozon 描述正文）。
      var descState = W.webDescription || findByKeys(['description']) || null;
      if (descState) {
        var dText = deepText(descState.description) || deepText(descState);
        if (dText) description = dText;
      }
      // 2) JSON-LD Product.description（俄文长文描述，扩展 ozon-jsonld-description.js 同源思路）。
      if (!description) {
        var ldScripts = document.querySelectorAll('script[type="application/ld+json"]');
        for (var ldi = 0; ldi < ldScripts.length && !description; ldi++) {
          var ldTxt = (ldScripts[ldi].textContent || '').trim();
          if (!ldTxt) continue;
          try {
            var ld = JSON.parse(ldTxt);
            var nodes = Array.isArray(ld) ? ld : [ld];
            for (var lni = 0; lni < nodes.length; lni++) {
              var node = nodes[lni];
              if (!node || node['@type'] !== 'Product') continue;
              if (typeof node.description === 'string' && node.description.trim().length > 40) {
                description = node.description.trim();
                break;
              }
            }
          } catch (e2) {}
        }
      }
      // 3) DOM 描述区块兜底。
      if (!description) {
        var descEl = document.querySelector('[data-widget="webDescription" i], #section-description, #description');
        if (descEl) {
          var dtxt = (descEl.innerText || descEl.textContent || '').replace(/\s+/g, ' ').trim();
          if (dtxt.length > 10) description = dtxt;
        }
      }
    } catch (e) {}

    // 最后一关：整段就是链接（分享按钮 / 锚点 widget 的 text），宁可留空也不当描述。
    if (isNoiseText(description)) description = '';

    // ================= 12.6) 商品特性（Характеристики / characteristics） =================
    // webCharacteristics / webShortCharacteristics 的 characteristics[]，逐条解析成 { name, value }。
    // 同时从特性里识别 type_id / vat / 重量与尺寸单位（扩展 sku-collect 同源思路）。
    var characteristics = [];
    var typeId = 0;
    var vat = '';
    var weightUnit = '';
    var dimensionUnit = '';
    try {
      var chState = W.webCharacteristics || W.webShortCharacteristics || W.webUzCharacteristic || null;
      var chList = chState ? (chState.characteristics || chState.items || chState.list) : null;
      if (!Array.isArray(chList)) {
        // 兜底：池内找含 characteristics 数组的对象
        var chObj = findByKeys(['characteristics']);
        if (chObj && Array.isArray(chObj.characteristics)) chList = chObj.characteristics;
      }
      if (Array.isArray(chList)) {
        var seenCh = {};
        for (var ci = 0; ci < chList.length; ci++) {
          var c = chList[ci];
          if (!c || typeof c !== 'object') continue;
          var cName = deepText(c.name || c.title || c.key);
          var cVal = deepText(c.value || c.values);
          if (!cName) continue;
          if (seenCh[cName]) continue;
          seenCh[cName] = true;
          characteristics.push({ name: cName, value: cVal });
          // 识别 type_id：Ozon 特性里常见「类型」「Type」「Тип」对应 type_id
          var lcName = cName.toLowerCase();
          if (!typeId && /тип|type|类型/.test(lcName)) {
            var tid = parseInt(String(cVal).replace(/[^\d]/g, ''), 10);
            if (!isNaN(tid) && tid > 0) typeId = tid;
          }
          // 识别 VAT / НДС
          if (!vat && /ндс|vat|НДС/.test(lcName)) vat = cVal;
          // 识别重量单位 / 尺寸单位（g/kg/mm/cm）
          if (!weightUnit && /вес|重量|weight/.test(lcName)) {
            if (/kg|кг|千克/i.test(cVal)) weightUnit = 'kg';
            else if (/g|г|克/i.test(cVal)) weightUnit = 'g';
          }
          if (!dimensionUnit && /размер|габарит|尺寸|размеры/i.test(lcName)) {
            if (/см|cm/i.test(cVal)) dimensionUnit = 'cm';
            else if (/мм|mm/i.test(cVal)) dimensionUnit = 'mm';
          }
        }
      }
    } catch (e) {}

    // ================= 13) 视频与封面 =================
    var videos = [];
    try {
      var galleryState = W.webGallery || findByKeys(['images', 'coverImage']) || findByKeys(['videos']) || null;
      var vlist = galleryState && Array.isArray(galleryState.videos) ? galleryState.videos : [];
      for (var si = 0; si < vlist.length && videos.length < 5; si++) {
        var v = vlist[si];
        if (!v) continue;
        var vUrl = '';
        var vCover = '';
        if (typeof v === 'string') {
          vUrl = v;
        } else if (typeof v === 'object') {
          vUrl = String(v.url || v.src || v.playUrl || v.contentUrl || '');
          vCover = String(
            v.previewUrl || v.preview_url || v.cover || v.coverUrl ||
            v.poster || v.posterUrl || v.thumbnail || v.image || ''
          );
        }
        if (!vUrl) continue;
        if (vCover.indexOf('ir.ozone.ru') >= 0) vCover = vCover.replace(/\/wc\d+\//, '/wc1000/');
        videos.push({ url: vUrl, cover: vCover });
      }
      // 封面缺失时，用 gallery 首图补；仍缺则用 DOM video poster
      if (videos.length > 0 && !videos[0].cover) {
        try {
          var domVideo = document.querySelector('video-player[poster], video[poster]');
          if (domVideo) videos[0].cover = domVideo.getAttribute('poster') || '';
        } catch (e3) {}
      }
    } catch (e) {}

    // ================= 结果 =================
    return {
      ok: true,
      sku: sku,
      title: title,
      price: {
        black: black ? black.value : null,
        blackCurrency: black ? black.currency : '',
        green: green ? green.value : null,
        greenCurrency: green ? green.currency : '',
        wallet: wallet ? wallet.value : null,
        walletCurrency: wallet ? wallet.currency : '',
        original: original ? original.value : null,
        originalCurrency: original ? original.currency : '',
        greenInferred: greenInferred,
        isAvailable: isAvailable
      },
      seller: seller,
      brand: brand,
      stock: stock,
      shippingMode: shippingMode,
      follow: follow,
      sales: sales,
      breadcrumbs: breadcrumbs,
      variants: variants,
      variantDimensions: variantDimensions,
      declaredVariantTotal: declaredVariantTotal,
      hashtags: hashtags,
      rich: rich,
      description: description,
      characteristics: characteristics,
      typeId: typeId,
      vat: vat,
      weightUnit: weightUnit,
      dimensionUnit: dimensionUnit,
      videos: videos,
      diag: {
        stage: 'ok',
        stateNodes: S.nodeCount,
        stateWidgets: Object.keys(S.byKey).length,
        poolSize: S.pool.length,
        hasPriceWidget: !!W.webPrice,
        hasAspectsWidget: !!W.webAspects,
        hasPaginatorWidget: !!(pickWidget('paginator') || findByKeys(['detail_info'])),
        hasGalleryWidget: !!W.webGallery,
        hasSellerWidget: !!W.webCurrentSeller,
        variantCount: variants.length,
        richLen: rich.blocksJson.length,
        descriptionLen: description.length,
        characteristicsCount: characteristics.length
      }
    };
  } catch (e) {
    return { ok: false, reason: 'structure', detail: String((e && e.message) || e) };
  }
})();
