/**
 * 拼多多批发站（pifa.pinduoduo.com）图搜结果页解析探针。
 *
 * 与 1688 的 `parse_result.js` 同契约（返回 ImageSearchProbe 所需的键），
 * 便于 Rust 侧 `parse_image_search_probe` 直接复用。
 *
 * 设计取舍：拼多多的 class 是编译后产物（hash 类名），但保留了 goods / goodsItem /
 * list / card 等语义片段，因此选择器统一用 `[class*=xxx]` 模糊匹配，
 * 并以「能否解析出 goodsId」作为最终判据，而不是依赖某个具体容器类名。
 *
 * 执行环境：页面主世界（Electron sourceWindow），同步 IIFE 表达式。
 */
(() => {
  // ---- 结果卡片候选容器（按可信度从高到低） ----
  const cardSelectors = [
    '[class*="goods-item"]', '[class*="goodsItem"]', '[class*="GoodsItem"]',
    '[class*="goods-card"]', '[class*="goodsCard"]', '[class*="GoodsCard"]',
    '[class*="search-item"]', '[class*="SearchItem"]',
    '[class*="result-item"]', '[class*="ResultItem"]',
    '[class*="list-item"]', '[class*="ListItem"]',
    '[class*="card"]', '[class*="Card"]'
  ];

  // ---- 详情页链接形态 ----
  // 拼多多批发站详情页地址（2026-10 线上实测）：
  //   https://pifa.pinduoduo.com/goods/detail/?gid=<id>
  // 旧地址 `goods.html?goods_id=<id>` 已被拼多多废弃，直接打开会落到
  // 「抱歉！页面无法访问 / 网址有错误」的兜底页，因此不要再改回去。
  const GOODS_DETAIL = 'https://pifa.pinduoduo.com/goods/detail/?gid=';

  const linkSelectors = [
    'a[href*="goods.html"]',
    'a[href*="goods_id"]',
    'a[href*="/goods/"]',
    'a[href*="pinduoduo.com"]',
    'a[data-goods-id]', 'a[data-goodsid]',
    'a'
  ];

  const NO_RESULT_PHRASES = [
    '没有找到相关', '没有找到', '未找到相关', '未找到',
    '暂无相关', '暂无商品', '暂无结果', '没有搜索到',
    '换一个关键词', '换个关键词', '试试其他关键词', '无搜索结果'
  ];

  function toAbsUrl(href) {
    if (!href) return '';
    let h;
    try {
      h = new URL(href, location.href).href;
    } catch (_) {
      h = String(href).trim();
    }
    if (!h) return '';
    if (h.startsWith('//')) return 'https:' + h;
    if (h.startsWith('/')) return 'https://pifa.pinduoduo.com' + h;
    return h;
  }

  // 结果页卡片图是主图的兜底来源：详情页撞风控或图片抽取失败时，
  // 至少还能拿到一张真实商品图，避免货源记录 image 为空。
  // 批发站图片 URL 常不带扩展名，故只排除占位图、不强求后缀。
  function extractCardImage(root) {
    if (!root || !root.querySelectorAll) return '';
    const imgs = Array.from(root.querySelectorAll('img'));
    for (const img of imgs) {
      const candidates = [
        img.getAttribute('data-src'),
        img.getAttribute('data-lazy-src'),
        img.getAttribute('data-original'),
        img.getAttribute('src'),
        (img.getAttribute('srcset') || '').split(',')[0].trim().split(/\s+/)[0]
      ];
      for (const raw of candidates) {
        let u = String(raw || '').trim();
        if (!u) continue;
        if (u.startsWith('//')) u = 'https:' + u;
        const lower = u.toLowerCase();
        if (lower.startsWith('data:')) continue;
        if (lower.includes('.svg') || /1x1|pixel|blank|placeholder|loading|default/i.test(lower)) continue;
        if (!/^https?:\/\//i.test(u)) continue;
        return u;
      }
    }
    return '';
  }

  /**
   * 从 URL / 哈希 / 路径中提取 goodsId。
   * 判据放宽为「>=6 位数字」而不是固定位数，避免过长/过短 SKU 被误杀。
   */
  function goodsIdFromUrl(href) {
    if (!href) return '';
    try {
      const u = new URL(href, location.href);
      const direct = u.searchParams.get('goods_id')
        || u.searchParams.get('goodsId')
        || u.searchParams.get('gid')
        || u.searchParams.get('spuId')
        || '';
      if (direct && /^\d+$/.test(direct)) return direct;
      // 移动端/活动页常见把参数塞进 hash：#?goods_id=123
      if (u.hash && u.hash.indexOf('?') >= 0) {
        const hs = new URLSearchParams(u.hash.slice(u.hash.indexOf('?') + 1));
        const fromHash = hs.get('goods_id') || hs.get('goodsId') || hs.get('gid') || '';
        if (fromHash && /^\d+$/.test(fromHash)) return fromHash;
      }
      const m = u.pathname.match(/(\d{6,})/);
      if (m) return m[1];
    } catch (_) {}
    return '';
  }

  /**
   * 链接打分：只有能解析出 goodsId 的才是真正可进详情页的结果，
   * 其余（店铺、客服、活动、推荐位）一律低分淘汰。
   */
  function scoreUrl(href, el) {
    const id = goodsIdFromUrl(href);
    if (id) return 100;
    if (el) {
      const attrId = el.getAttribute && (el.getAttribute('data-goods-id') || el.getAttribute('data-goodsid') || '');
      if (attrId && /^\d+$/.test(attrId)) return 95;
    }
    const lower = String(href || '').toLowerCase();
    if (lower.includes('goods.html')) return 60;
    if (lower.includes('/goods/')) return 50;
    // 明显非商品链接
    if (lower.includes('mall') || lower.includes('chat') || lower.includes('login')) return -1;
    return 0;
  }

  function collectFrom(root) {
    const found = [];
    const seen = new Set();
    const consider = (href, el) => {
      const abs = toAbsUrl(href);
      if (!abs) return;
      const score = scoreUrl(abs, el);
      if (score < 50) return;
      const id = goodsIdFromUrl(abs) || (el && el.getAttribute && (el.getAttribute('data-goods-id') || el.getAttribute('data-goodsid'))) || '';
      const canonical = /^\d+$/.test(String(id)) ? GOODS_DETAIL + id : abs;
      if (seen.has(canonical)) return;
      seen.add(canonical);
      found.push({
        href: canonical,
        score: score,
        image: extractCardImage((el && el.parentElement) || el)
      });
    };

    for (const ls of linkSelectors) {
      let nodes = [];
      try { nodes = Array.from(root.querySelectorAll(ls)); } catch (_) {}
      for (const a of nodes) {
        consider(a.getAttribute('href') || a.href, a);
      }
      if (found.length > 0) break; // 命中高优先级选择器即用
    }
    return found;
  }

  let stage = 'container';
  let items = [];

  // ① 按容器层级找卡片
  for (const cs of cardSelectors) {
    let cards = [];
    try { cards = Array.from(document.querySelectorAll(cs)); } catch (_) { continue; }
    if (cards.length === 0) continue;
    for (const card of cards) {
      const got = collectFrom(card);
      if (got.length > 0) items.push(got[0]);
    }
    if (items.length > 0) break;
  }

  // ② 整页兜底：直接扫所有锚点（容器类名改版时的最后防线）
  if (items.length === 0) {
    stage = 'document-fallback';
    items = collectFrom(document);
  }

  // 去重后按分数排序
  const unique = [];
  const seen = new Set();
  for (const c of items) {
    if (seen.has(c.href)) continue;
    seen.add(c.href);
    unique.push(c);
  }
  unique.sort((a, b) => b.score - a.score);

  // 与 1688 同口径放宽到 40：top_x 是最终入库条数，闸门过滤前需留足候选。
  const firstFewHrefs = unique.slice(0, 40).map((c) => c.href);
  // 与 firstFewHrefs 同源、按链接索引；Rust 侧在详情页空图时按当前 href 取兜底。
  const imageByHref = {};
  for (const c of unique.slice(0, 40)) {
    if (c.href && c.image) imageByHref[c.href] = c.image;
  }

  const sampleEls = Array.from(document.querySelectorAll('[class*="goods"], [class*="Goods"]')).slice(0, 5);
  const sampleClasses = sampleEls.map((e) => {
    const cn = typeof e.className === 'string' ? e.className : '';
    return cn.split(/\s+/).slice(0, 3).join(' ');
  });

  const bodyText = (document.body && (document.body.innerText || document.body.textContent)) || '';
  const noResult = NO_RESULT_PHRASES.some((p) => bodyText.includes(p));
  // 游客/未登录态：批发站首页会显示「游客身份 / 请先 登录/注册」。
  // 游客态图搜上传后不会跳转到结果页，页面上的商品卡片只是首页固定推荐位，
  // 绝不能被当成图搜结果。guest 仅用于「未跳转到结果页」时的分诊提示。
  const guest = /游客身份|请先\s*登录|请先登录|欢迎来到拼多多批发|登录\/注册|未登录/.test(bodyText);

  return {
    count: unique.length,
    firstHref: unique.length > 0 ? unique[0].href : '',
    firstFewHrefs: firstFewHrefs,
    imageByHref: imageByHref,
    sampleClasses: sampleClasses,
    stage: stage,
    noResult: noResult,
    guest: guest,
    bodyTextLength: bodyText.length,
    title: document.title || '',
    url: (location && location.href) || ''
  };
})()
