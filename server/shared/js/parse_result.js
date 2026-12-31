
(() => {
  const fineCardSelectors = [
    '[class*="searchOfferWrapper"]',
    '[class*="searchOfferItem"]',
    '[class*="offerImgWrapper"]',
    '[class*="offerIngWrapper"]',
    '[class*="offerHoverWrapper"]',
    '[class*="sm-offer-item"]',
    '.sm-offer-item'
  ];
  const fallbackCardSelectors = [
    '.image-search-item',
    '.image-search-offer-item',
    '.image-search-result-item',
    '.image-search-item-card',
    '.offer-item',
    '.offer-list-item',
    '.common-offer-item',
    '.gallery-offer-item',
    '.search-offer-item',
    '.waterfall-item',
    '.image-waterfall-item',
    '.organic-gallery-offer-outwrap',
    '.suspect-item',
    '.goods-item',
    '.gallery-item',
    '.card',
    '.main-picture-item',
    '.search-item-card',
    '.offer-card',
    '.product-item',
    '.search-item',
    '.result-item',
    '[data-offer]',
    '[data-spm*="image-search"]',
    '[class*="offerListLayoutWrapper"]',
    '[class*="pageOfferList"]',
    '[class*="offerListContainer"]'
  ];

  const linkSelectors = [
    'a[href*="/offer/"]',
    'a[href*="detail.1688"]',
    'a[data-offer-id]',
    'a[data-offerid]',
    'a[data-url]',
    'a[data-page-url]',
    'a[data-spm*="offer"]',
    'a[data-spm*="detail"]',
    '.title a',
    '.offer-title a',
    '.image-title a',
    '.item-title a',
    '.offer-image a',
    'a'
  ];

  const BLACKLIST_PATHS = [
    'tnc_web_tnc', 'oms-fusion-components', 'oms', 'def_tnc', 'tnc',
    'chat', 'im.', 'message', 'contact',
    'seller', 'shop', 'store',
    'work.1688.com', 'buyer.1688.com',
    'air.1688.com/apps/home', 'air.1688.com/kapp/1688-search',
    's.1688.com',
    'login.1688.com', 'passport.1688.com',
    'javascript:', '#', 'about:blank'
  ];

  function normalizeUrl(href) {
    if (!href) return '';
    href = href.toString().trim();
    if (href.startsWith('//')) return 'https:' + href;
    if (href.startsWith('/')) return 'https://www.1688.com' + href;
    return href;
  }

  // 结果页卡片图是主图的兜底来源：详情页撞反爬或图片选择器退化时，
  // 至少还能拿到一张真实商品图，而不是让货源记录 image 为空。
  // 懒加载页面里 src 常是 tps-/1x1 占位图，真图在 data-src，故按此顺序取。
  function normalizeCardImageUrl(url) {
    if (!url) return '';
    const u = String(url).trim();
    return u.startsWith('//') ? 'https:' + u : u;
  }

  function isValidCardImage(url) {
    if (!url) return false;
    const lower = url.toLowerCase();
    if (lower.startsWith('data:')) return false;
    if (lower.includes('.svg') || lower.includes('tps-')) return false;
    if (/1x1|pixel|blank|placeholder|loading|default/i.test(lower)) return false;
    if (!/^https?:\/\//i.test(url)) return false;
    return /\.(jpg|jpeg|png|webp|gif|bmp)(\?.*)?$/i.test(url);
  }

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
        const url = normalizeCardImageUrl(raw || '');
        if (isValidCardImage(url)) return url;
      }
    }
    return '';
  }

  // O5：结果页卡片标题与价格，供 Rust 侧在进详情页之前做粗预筛。
  // 只用于「同源可比」的价格量级 / 品类冲突判定，不做跨语言文本相似度否决。
  function extractCardTitle(root) {
    if (!root || !root.querySelectorAll) return '';
    const selectors = [
      '[class*="title"]', '.title', '[class*="subject"]',
      '[class*="name"]', 'a[title]', 'img[alt]'
    ];
    for (const sel of selectors) {
      const els = Array.from(root.querySelectorAll(sel));
      for (const el of els) {
        const t = (el.getAttribute('title') || el.getAttribute('alt') ||
                   el.innerText || el.textContent || '').trim();
        if (t.length >= 4 && t.length <= 200) return t.slice(0, 160);
      }
    }
    return '';
  }

  function extractCardPrice(root) {
    if (!root || !root.querySelectorAll) return 0;
    const els = Array.from(root.querySelectorAll('[class*="price"], [class*="Price"], .price'));
    for (const el of els) {
      const raw = (el.innerText || el.textContent || '').trim();
      const m = raw.match(/(\d+(?:[.,]\d{1,2})?)/);
      if (!m) continue;
      const p = parseFloat(m[1].replace(',', '.'));
      if (p > 0 && p < 1000000) return p;
    }
    return 0;
  }

  function makeCard(href, score, root) {
    return {
      href: href,
      score: score,
      image: extractCardImage(root),
      title: extractCardTitle(root),
      price: extractCardPrice(root)
    };
  }

  function extractOfferIdFromUrl(href) {
    if (!href) return '';
    try {
      // 兼容绝对路径和完整 URL：先找 ? 后 offerId= 再取数字。
      const m = href.match(/[?&]offerId=(\d+)/);
      if (m) return m[1];
      // 兜底：URL 路径中 /offer/123456.html 形式。
      const m2 = href.match(/\/offer\/(\d+)\.html?/);
      if (m2) return m2[1];
    } catch (e) {}
    return '';
  }

  function toDetailUrl(href) {
    const offerId = extractOfferIdFromUrl(href);
    if (/^\d+$/.test(offerId)) {
      return 'https://detail.1688.com/offer/' + offerId + '.html';
    }
    return normalizeUrl(href);
  }

  function isBlacklisted(href) {
    if (!href) return true;
    // 若链接虽命中黑名单但携带 offerId，则允许继续提取（旺旺聊天链接场景）。
    if (/^\d+$/.test(extractOfferIdFromUrl(href))) return false;
    const lower = href.toLowerCase();
    for (const p of BLACKLIST_PATHS) {
      if (lower.includes(p.toLowerCase())) return true;
    }
    return false;
  }

  function scoreUrl(href, a) {
    const offerId = extractOfferIdFromUrl(href);
    if (/^\d+$/.test(offerId)) return 100;
    if (isBlacklisted(href)) return -1;
    const lower = href.toLowerCase();
    if (a) {
      const oid = (a.getAttribute('data-offer-id') || a.getAttribute('data-offerid') || '').trim();
      if (/^\d+$/.test(oid)) return 100;
    }
    if (lower.includes('detail.1688.com/offer/')) return 90;
    if (lower.includes('detail.1688.com')) return 80;
    if (lower.includes('/offer/')) return 70;
    if (a) {
      const spm = a.getAttribute('data-spm') || '';
      if (/offer|detail/.test(spm)) return 60;
    }
    if (lower.startsWith('http://') || lower.startsWith('https://')) return 10;
    return 0;
  }

  function getBestLinks(card) {
    const candidates = [];
    const seen = new Set();
    const addCandidate = (href, el) => {
      const normalized = normalizeUrl(href);
      if (!normalized || seen.has(normalized)) return;
      seen.add(normalized);
      const score = scoreUrl(normalized, el);
      if (score >= 0) candidates.push({ href: toDetailUrl(normalized), score: score });
    };

    for (const ls of linkSelectors) {
      const as = Array.from(card.querySelectorAll(ls));
      for (const a of as) {
        addCandidate(a.href || a.getAttribute('href'), a);
      }
    }

    const elements = Array.from(card.querySelectorAll('*'));
    for (const el of elements) {
      const oid = (el.getAttribute('data-offer-id') || el.getAttribute('data-offerid') || '').trim();
      if (/^\d+$/.test(oid)) {
        addCandidate('https://detail.1688.com/offer/' + oid + '.html', el);
      }
      const durl = el.getAttribute('data-url') || el.getAttribute('data-page-url') || '';
      addCandidate(durl, el);
    }

    if (card.tagName === 'A') {
      addCandidate(card.href || card.getAttribute('href'), card);
    }
    const cardOid = (card.getAttribute('data-offer-id') || card.getAttribute('data-offerid') || '').trim();
    if (/^\d+$/.test(cardOid)) {
      addCandidate('https://detail.1688.com/offer/' + cardOid + '.html', card);
    }
    addCandidate(card.getAttribute('data-url') || card.getAttribute('data-page-url'), card);

    candidates.sort((a, b) => b.score - a.score);
    return candidates.filter(c => c.score >= 70);
  }

  function extractCards(selectors) {
    const cards = [];
    for (const cs of selectors) {
      const els = Array.from(document.querySelectorAll(cs));
      if (els.length === 0) continue;
      for (const card of els) {
        if (!card || card.nodeType !== 1) continue;
        const best = getBestLinks(card);
        if (best.length > 0) {
          cards.push(makeCard(best[0].href, best[0].score, card));
        }
      }
      if (cards.length > 0) break;
    }
    return cards;
  }

  let stage = 'stage1';
  let cards = extractCards(fineCardSelectors);

  if (cards.length === 0) {
    stage = 'stage2';
    cards = extractCards(fallbackCardSelectors);
  }

  if (cards.length === 0) {
    const allLinks = Array.from(document.querySelectorAll('a[href*="/offer/"], a[href*="detail.1688.com"], a[data-offer-id], a[data-offerid]'));
    for (const a of allLinks) {
      const href = normalizeUrl(a.href || a.getAttribute('href'));
      const score = scoreUrl(href, a);
      if (score >= 70) {
        cards.push(makeCard(href, score, a.parentElement || a));
      }
    }
    const allOfferIds = Array.from(document.querySelectorAll('[data-offer-id], [data-offerid]'));
    for (const el of allOfferIds) {
      const oid = (el.getAttribute('data-offer-id') || el.getAttribute('data-offerid') || '').trim();
      if (/^\d+$/.test(oid)) {
        cards.push(makeCard(
          'https://detail.1688.com/offer/' + oid + '.html',
          100,
          el.parentElement || el
        ));
      }
    }
  }

  cards.sort((a, b) => b.score - a.score);
  const uniqueCards = [];
  const seen = new Set();
  for (const c of cards) {
    if (seen.has(c.href)) continue;
    seen.add(c.href);
    uniqueCards.push(c);
  }

  const firstHref = uniqueCards.length > 0 ? uniqueCards[0].href : '';
  // 召回上限放宽到 100：top_x 语义是「最终入库 N 条合格货源」，
  // 相关性闸门会淘汰错配货源，必须先留出足够候选，过滤后再取前 N 条。
  const firstFewHrefs = uniqueCards.slice(0, 100).map(c => c.href);
  // 与 firstFewHrefs 同源、按链接索引；Rust 侧在详情页空图时按当前 href 取兜底。
  const imageByHref = {};
  const cardTitleByHref = {};
  const cardPriceByHref = {};
  for (const c of uniqueCards.slice(0, 100)) {
    if (c.href && c.image) imageByHref[c.href] = c.image;
    if (c.href && c.title) cardTitleByHref[c.href] = c.title;
    if (c.href && c.price > 0) cardPriceByHref[c.href] = c.price;
  }

  const sampleEls = Array.from(document.querySelectorAll('[class*="searchOfferWrapper"], [class*="searchOfferItem"], [class*="offerImgWrapper"]')).slice(0, 5);
  const sampleClasses = sampleEls.map(e => (e.className || '').split(' ').slice(0, 3).join(' '));

  const bodyText = (document.body && (document.body.innerText || document.body.textContent)) || '';
  const noResultPhrases = [
    '抱歉，没有找到',
    '没有找到相关',
    '暂无相关',
    '未找到',
    '没有搜到',
    '无同款',
    '暂无结果',
    '没有找到符合条件的商品'
  ];
  const noResult = noResultPhrases.some(p => bodyText.includes(p));

  return {
    count: uniqueCards.length,
    firstHref: firstHref,
    firstFewHrefs: firstFewHrefs,
    imageByHref: imageByHref,
    cardTitleByHref: cardTitleByHref,
    cardPriceByHref: cardPriceByHref,
    sampleClasses: sampleClasses,
    stage: stage,
    noResult: noResult,
    bodyTextLength: bodyText.length,
    title: document.title || '',
    url: location.href || ''
  };
})()
