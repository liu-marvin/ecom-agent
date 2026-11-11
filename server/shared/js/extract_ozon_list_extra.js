// Ozon 列表页「补充字段」探针：在列表页执行，按 SKU 补齐卡片级缺失字段。
//
// 与 stage1_collect.js 的关系：
//   - stage1_collect.js 内置在 Electron app 里，改它必须重新打包 Electron 应用；
//   - 本探针由 Rust 侧经 `evaluate` 传入执行，**改它不需要重打包**，因此新增的
//     列表页字段走这里，而不是去动 stage1_collect.js。
//
// 补齐内容：
//   - 划线价 old_price：卡片内带删除线的价格（CSS text-decoration 或 <s>/<del>）
//   - 库存 stock：列表页卡片通常不渲染库存，仅在页面确实给出文案时才返回非 -1
//   - 变体提示 has_variants：卡片是否存在多图轮播 / 画廊
//
// 踩过的坑（改动前务必先读，避免再次踩回）：
//   1) 旧版用 [data-widget="searchResultsOldPrice"] / [data-widget="oldPrice"] /
//      [data-widget="searchResultsPrice"] / [data-widget="webPrice"] 定位划线价。
//      全仓库检索确认：这些是 **PDP** 的 widget 名（webPrice / webGallery 属 PDP
//      的 data-state），列表页并不存在；列表页唯一实测存在的 data-widget 是 "tile"。
//      于是只剩 `s, del` 兜底，而 Ozon 列表页的划线价是 CSS `text-decoration:
//      line-through` 而非 <s> 标签 → old_price 恒为 0。
//      现象：日志「划线价 0 个，探针共 N 条」，N 看着正常但全是空值。
//      修法：不依赖类名 / widget 名，改用 TreeWalker 取卡片内所有含 ₽/₸ 的叶子文本，
//      再用计算样式判删除线 —— 与 stage1_collect.js 同源。
//   2) "N ед осталось" 是 **PDP** 文案（见 extract_ozon_pdp_fields.js 库存段，
//      读的是 PDP 的 document.body），列表页卡片没有 → stock 恒为 -1。
//      库存的主来源应是 PDP 的 webAddToCart.firstButton.freeRest，本探针只在列表页
//      确实给出了文案时才回填，并用 stock_source 标明来源，便于日志区分。
//   3) 划线价必须高于现价，否则下游发布校验会判非法（对齐 listing_draft_service.rs
//      的 ozon_old_price_string）。因此取到候选值后要与现价比较，不高于现价就丢弃。
//
// 返回：{ ok, items: [{ sku, price, old_price, stock, stock_text, stock_source, has_variants }] }
(function () {
  try {
    function num(s) {
      if (!s) return 0;
      var m = String(s).replace(/\u00a0/g, ' ').match(/\d[\d\s]*(?:[.,]\d+)?/);
      if (!m) return 0;
      var raw = m[0].replace(/[\s\u00a0]/g, '');
      if (/,\d{1,2}$/.test(raw)) raw = raw.replace(',', '.');
      else raw = raw.replace(/,/g, '');
      var n = parseFloat(raw);
      return isFinite(n) ? n : 0;
    }

    // 币种符号全集：Ozon 按访问者地区展示价格，中国区会直接给人民币（"12,97 ¥"）。
    // 只把 ₽ 当币种会让整批价格采不到（线上事故：修复面板污染后采集价全 0）。
    var CURRENCY = /[₽₸¥$€]/;

    // 「长得像价格」：纯数字（可含千分位空格/小数点）+ 可选币种符号。
    // 挡掉标题里的型号数字（"Игрушка WX2316"）、"−81%"、"1 077 ед осталось"。
    function isPriceShaped(text) {
      var t = String(text || '').replace(/[\u00a0\u202f\u2009]/g, ' ').trim();
      return /^\d[\d\s.,]*\s*[₽₸¥$€]?$/.test(t);
    }

    function currencyOf(text) {
      var t = text || '';
      if (/₽/.test(t)) return 'RUB';
      if (/₸/.test(t)) return 'KZT';
      if (/¥/.test(t)) return 'CNY';
      if (/\$/.test(t)) return 'USD';
      if (/€/.test(t)) return 'EUR';
      return '';
    }

    // 毛子 ERP 插件面板判定：面板注入在卡片内部，文案形如「月销售额 ₽7553.7 ≈ ¥619.4」。
    // 这些节点既不是商品价格也不是划线价，必须整体排除（线上事故：面板月销售额被当成采集价）。
    function inMaoziPanel(el) {
      return !!(el && el.closest && el.closest('[id^="mz-insertion-"], [data-mz-widget]'));
    }

    // 多币种换算文案（"₽7553.7 ≈ ¥619.4"）不是价格。
    function isConvertedText(text) {
      // 只认「A ≈ B」这类双币种换算文案；¥/$/€ 本身是合法展示币种，不能当噪音。
      return /≈|~/.test(text || '');
    }

    // 单位价指示符（如 "1.71 ₽/г"）。Ozon 会把数值与 "/г" 拆进不同节点，
    // 因此判断要基于父元素文本而非单个文本节点（stage1_collect.js 的 G5 修复同理）。
    function hasUnitIndicator(text) {
      return /\/(шт|г|мл|кг|м|шт\.|грамм|литр)/i.test(text) ||
             /\s(грамм|литр|мл|кг)\b/i.test(text);
    }

    var STRUCK_TAGS = { S: 1, DEL: 1, STRIKE: 1 };

    // 判断价格元素是否为「划线价」。
    // Ozon 用 CSS text-decoration 而非 <s> 标签，且删除线常加在父级容器上，
    // 故需同时检查内联样式、计算样式和语义标签，并沿祖先向上查几层。
    function isStruck(el) {
      var node = el;
      for (var depth = 0; node && node.nodeType === 1 && depth < 4; depth++) {
        if (STRUCK_TAGS[node.tagName]) return true;
        var inline = node.getAttribute ? node.getAttribute('style') : null;
        if (inline && /line-through/.test(inline)) return true;
        if (window.getComputedStyle) {
          var cs = window.getComputedStyle(node);
          if (cs) {
            var dec = cs.textDecorationLine || cs.textDecoration || '';
            if (/line-through/.test(dec)) return true;
          }
        }
        node = node.parentElement;
      }
      return false;
    }

    // 库存文案：列表页基本没有，保留这几条仅为兼容确实渲染了库存的布局。
    var STOCK_PATTERNS = [
      /(\d[\d\s]{0,12})\s*(?:ед|шт)\.?\s*(?:осталось|в\s+наличии)/i,
      /осталось\s*:?\s*(\d[\d\s]{0,12})/i,
      /остаток\s*:?\s*(\d[\d\s]{0,12})/i,
      /в\s+наличии\s*:?\s*(\d[\d\s]{0,12})/i
    ];

    var container = document.querySelector('#contentScrollPaginator') || document.body;
    var anchors = Array.from(container.querySelectorAll('a[href*="/product/"]'));
    var seen = {};
    var out = [];

    for (var i = 0; i < anchors.length; i++) {
      var a = anchors[i];
      var href = a.href || '';
      var m = href.match(/\/product\/[^/]+-(\d+)/);
      var sku = m ? m[1] : null;
      if (!sku || seen[sku]) continue;

      var tile = a.closest('.tile-root') || a.closest('[data-widget="tile"]')
        || a.closest('div[class*="tile"]') || a.parentElement;
      if (!tile) continue;

      // —— 价格候选：取卡片内所有价格文本，不依赖任何类名 ——
      // 币种符号可能被拆到兄弟节点（"2 649" + "₽"），因此以「父元素文本」判定币种，
      // 父元素过宽时退回文本自身；同时排除 ERP 面板节点与多币种换算文案。
      var struckVals = [];
      var plainVals = [];
      var currency = '';
      var walker = document.createTreeWalker(tile, NodeFilter.SHOW_TEXT, null, false);
      while (walker.nextNode()) {
        var tn = walker.currentNode;
        var text = (tn.textContent || '').replace(/\u00a0/g, ' ').trim();
        if (!text) continue;
        var el = tn.parentElement;
        if (!el || inMaoziPanel(el)) continue;
        if (hasUnitIndicator(text) || !isPriceShaped(text)) continue;
        // 币种符号常被拆成同容器内的兄弟节点（"318" + "₽"），因此自身没有币种时
        // 逐层上溯；一旦遇到「A ≈ B」双币种文案就停止，否则会借插件面板的 ¥ 认错币种。
        var cur = currencyOf(text);
        var host = el;
        for (var d = 0; !cur && d < 6 && host && host !== tile; d++) {
          host = host.parentElement;
          if (!host) break;
          var up = (host.textContent || '').replace(/\u00a0/g, ' ');
          if (isConvertedText(up) || up.length > 120) break;
          cur = currencyOf(up);
        }
        if (!cur) continue;
        var v = num(text);
        if (!(v > 0) || v >= 1000000) continue;
        if (!currency) currency = cur;
        if (isStruck(el)) struckVals.push(v);
        else plainVals.push(v);
      }

      // —— 现价：与 stage1_collect.js 方法1 同源（渐变背景 / tsHeadline500Medium）——
      var price = 0;
      var mainEl = Array.prototype.slice
        .call(tile.querySelectorAll('span[style*="background-image:linear-gradient"], .tsHeadline500Medium'))
        .filter(function (x) { return !inMaoziPanel(x); })[0];
      if (mainEl) {
        var mt = (mainEl.textContent || '').replace(/\u00a0/g, ' ');
        var mctx = ((mainEl.parentElement || mainEl).textContent || '').replace(/\u00a0/g, ' ');
        if (!isConvertedText(mctx) && !hasUnitIndicator(mctx) && (CURRENCY.test(mt) || CURRENCY.test(mctx))) {
          price = num(mt);
          if (!currency) currency = currencyOf(mt) || currencyOf(mctx);
        }
      }
      if (!(price > 0) && plainVals.length > 0) {
        price = plainVals.slice().sort(function (x, y) { return x - y; })[0];
      }

      // —— 划线价：优先删除线标记，否则退回「卡片里两个价取大者」启发式 ——
      var oldPrice = 0;
      if (struckVals.length > 0) {
        struckVals.sort(function (x, y) { return x - y; });
        oldPrice = struckVals[struckVals.length - 1];
      } else if (plainVals.length >= 2) {
        var sorted = plainVals.slice().sort(function (x, y) { return x - y; });
        var hi = sorted[sorted.length - 1];
        if (hi > sorted[0]) oldPrice = hi;
      }
      // 业务约束：划线价必须高于现价，否则视为没采到（防止把「Ozon 卡价 / 单位价」误当原价）。
      if (oldPrice > 0 && price > 0 && oldPrice <= price) oldPrice = 0;

      // —— 库存：列表页通常没有，仅在页面确实给出文案时回填 ——
      var stock = -1;
      var stockText = '';
      var stockSource = '';
      var tileText = (tile.innerText || tile.textContent || '').replace(/\u00a0/g, ' ');
      for (var pi = 0; pi < STOCK_PATTERNS.length && stock < 0; pi++) {
        var sm = tileText.match(STOCK_PATTERNS[pi]);
        if (sm) {
          var n = parseInt(String(sm[1]).replace(/[\s\u00a0]/g, ''), 10);
          if (!isNaN(n)) {
            stock = n;
            stockText = sm[0].trim();
            stockSource = 'list_text';
          }
        }
      }

      // 变体提示：卡片存在轮播分页或画廊，通常意味着该商品有多规格。
      var hasVariants =
        !!tile.querySelector('.swiper-pagination, .swiper-pagination-bullet') ||
        !!tile.querySelector('[class*="carousel"], [class*="gallery"]') ||
        Array.from(tile.querySelectorAll('[aria-label]')).some(function (e) {
          return /slide|слайд/i.test(e.getAttribute('aria-label') || '');
        });

      seen[sku] = true;
      out.push({
        sku: Number(sku),
        price: price,
        old_price: oldPrice,
        // 页面展示币种（₽/¥/$ ...）；Rust 侧据此折算成卢布再入比对。
        price_currency: currency,
        stock: stock,
        stock_text: stockText,
        stock_source: stockSource,
        has_variants: hasVariants
      });
    }

    return { ok: true, items: out };
  } catch (e) {
    return { ok: false, reason: 'structure', detail: String((e && e.message) || e) };
  }
})();
