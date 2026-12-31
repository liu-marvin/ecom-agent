/**
 * Ozon 列表游标接口探针（A1 发现层）。
 *
 * 通过 `window.fetch` 在已登录页面上下文请求 Ozon 前端真实列表 JSON 接口：
 *   /api/entrypoint-api.bx/page/json/v2?url=<encodeURIComponent(path)>
 * 从 `widgetStates.tileGridDesktop-*` 解析商品 SKU/标题/价格/评分，
 * 并从顶层 `nextPage`（或首屏 infiniteVirtualPaginator.nextPage）取出下一页游标。
 *
 * 全程不滚动、不渲染列表 DOM，因此 JS 堆不随采集量累积。
 * 输入：`window.__APT_API_PATH__`（由桥接器在求值前注入）。
 * 输出：`{ ok, items, nextPage, error }`，items 字段与 `stage1_collect.js` 兼容。
 */
(() => {
  const API_BASE = "https://www.ozon.ru/api/entrypoint-api.bx/page/json/v2?url=";
  // 桥接层在同一文档内分段等待，不再受单次 evaluate 的 15 秒限制。
  const FETCH_TIMEOUT_MS = 35000;

  function num(s) {
    if (s === null || s === undefined) return 0;
    const t = String(s).replace(/[\u00a0\u202f\u2009]/g, " ");
    const m = t.match(/\d[\d\s]*(?:[.,]\d{1,2})?/);
    if (!m) return 0;
    let raw = m[0].replace(/\s/g, "");
    if (/,\d{1,2}$/.test(raw)) raw = raw.replace(",", ".");
    else raw = raw.replace(/,/g, "");
    const n = parseFloat(raw);
    return isFinite(n) ? n : 0;
  }

  function currencyOf(s) {
    const t = String(s || "");
    if (t.includes("₽") || /RUB/i.test(t)) return "RUB";
    if (t.includes("¥") || /CNY/i.test(t)) return "CNY";
    if (t.includes("$") || /USD/i.test(t)) return "USD";
    if (t.includes("€") || /EUR/i.test(t)) return "EUR";
    return "";
  }

  function parsePrice(mainState) {
    const block = (mainState || []).find(m => m.type === "priceV2");
    const rows = (block && block.priceV2 && block.priceV2.price) || [];
    let price = 0, oldPrice = 0, currency = "";
    for (const r of rows) {
      const n = num(r.text);
      if (r.textStyle === "PRICE" && n > 0) {
        price = n;
        currency = currencyOf(r.text);
      } else if (r.textStyle === "ORIGINAL_PRICE" && n > 0) {
        oldPrice = n;
      }
    }
    if (oldPrice > 0 && oldPrice <= price) oldPrice = 0;
    return { price, oldPrice, currency };
  }

  function parseTitle(mainState) {
    for (const m of (mainState || [])) {
      if (m.type === "textDS" && m.textDS && m.textDS.text && m.id === "name") {
        return String(m.textDS.text).trim();
      }
    }
    return "";
  }

  function parseRating(mainState) {
    const block = (mainState || []).find(
      m => m.type === "labelListV2" && m.labelListV2 && m.labelListV2.items &&
           (m.labelListV2.testInfo || {}).automatizationId === "tile-list-rating"
    );
    const items = (block && block.labelListV2.items) || [];
    let rating = 0, reviewCount = 0;
    for (let i = 0; i < items.length; i++) {
      const it = items[i];
      if (it.type !== "text" || !it.text) continue;
      const txt = String(it.text.text || "");
      if (/^\d[.,]\d$/.test(txt)) rating = parseFloat(txt.replace(",", "."));
      else if (/отзыв/i.test(txt)) reviewCount = num(txt);
    }
    return { rating, reviewCount };
  }

  function parseImages(tileImage) {
    if (!tileImage) return [];
    const rows = Array.isArray(tileImage.items) ? tileImage.items : [tileImage];
    return rows
      .map(r => r && r.image && r.image.link)
      .filter(u => typeof u === "string" && u.length > 0);
  }

  function parseItem(raw) {
    const sku = Number(raw.sku || raw.id || 0);
    if (!sku) return null;
    const link = (raw.action && raw.action.link) || "";
    const seoUrl = link.indexOf("/product/") >= 0 ? link : "";
    const { price, oldPrice, currency } = parsePrice(raw.mainState);
    const { rating, reviewCount } = parseRating(raw.mainState);
    const images = parseImages(raw.tileImage);
    return {
      sku,
      title: parseTitle(raw.mainState),
      url: link.indexOf("http") === 0 ? link : ("https://www.ozon.ru" + link),
      seo_url: seoUrl,
      image_url: images[0] || "",
      images,
      price,
      old_price: oldPrice,
      price_currency: currency || "RUB",
      rating,
      review_count: reviewCount,
      has_list_carousel: images.length > 1,
      delivery_scope: "unknown",
      origin_country: "",
      delivery_text: "",
    };
  }

  return (async () => {
    const path = typeof window.__APT_API_PATH__ === "string" ? window.__APT_API_PATH__ : "";
    if (!path) return { ok: false, items: [], nextPage: null, error: "未提供列表游标路径" };
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    const timer = controller ? setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS) : null;
    try {
      const resp = await window.fetch(API_BASE + encodeURIComponent(path), {
        headers: { "Accept": "application/json" },
        credentials: "include",
        ...(controller ? { signal: controller.signal } : {}),
      });
      if (!resp.ok) {
        return { ok: false, items: [], nextPage: null, error: "列表接口返回 HTTP " + resp.status };
      }
      const data = await resp.json();
      const states = data.widgetStates || {};
      const items = [];
      for (const key of Object.keys(states)) {
        if (!key.startsWith("tileGridDesktop-")) continue;
        let parsed;
        try { parsed = typeof states[key] === 'string' ? JSON.parse(states[key]) : states[key]; } catch (e) { continue; }
        if (!Array.isArray(parsed?.items)) continue;
        for (const row of (parsed.items || [])) {
          const item = parseItem(row);
          if (item) items.push(item);
        }
      }
      let nextPage = data.nextPage || null;
      const pagKey = Object.keys(states).find(k => k.startsWith("infiniteVirtualPaginator"));
      if (!nextPage && pagKey) {
        try { const p = states[pagKey]; nextPage = (typeof p === 'string' ? JSON.parse(p) : p)?.nextPage || null; } catch (e) {}
      }
      return { ok: true, items, nextPage, error: "" };
    } catch (e) {
      const aborted = !!(controller && controller.signal.aborted);
      return {
        ok: false,
        items: [],
        nextPage: null,
        error: aborted ? `列表接口请求超时（${FETCH_TIMEOUT_MS}ms）` : String(e && e.message || e),
      };
    } finally {
      if (timer) clearTimeout(timer);
    }
  })();
})()
