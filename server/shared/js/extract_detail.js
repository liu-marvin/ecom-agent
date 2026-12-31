(() => { return new Promise(async (resolve, reject) => {
  // ===================== 工具函数 =====================
  const txt = (sel) => { const e = document.querySelector(sel); return e ? (e.textContent || '').trim() : ''; };
  const pick = (...sels) => { for (const s of sels) { const t = txt(s); if (t) return t; } return ''; };
  const safeText = (el) => el ? (el.getAttribute('title') || el.textContent || '').trim() : '';
  const sleep = (ms) => new Promise(r => setTimeout(r, ms));

  // 调试追踪：记录每个字段命中的策略和原始文本
  const debug = {
    title_strategy: '',
    image_strategy: '',
    price_strategy: '',
    freight_strategy: '',
    weight_strategy: '',
    dims_strategy: '',
    moq_strategy: '',
    sku_count: 0,
    sku_strategy: '',
    raw_title_candidates: [],
    raw_weight_texts: [],
    raw_dims_texts: [],
    raw_moq_texts: [],
    raw_price_texts: [],
    raw_freight_texts: [],
    image_candidates: [],
    body_text_length: 0,
    url: location.href,
    errors: []
  };

  function logError(e, ctx) {
    try {
      debug.errors.push({ ctx: ctx, msg: String(e && e.message || e), stack: String(e && e.stack || '').slice(0, 500) });
    } catch (_) {}
  }

  // ===================== 反爬拦截页：最早判定，走错误通道 =====================
  // 2026-11-12 线上：详情提速后请求频率约 3.8×，约 20 分钟后触发阿里 IP/会话风控，
  // 返回「亲，访问被拒绝 / 请检查是否使用了代理软件或 VPN」。旧探针把它当商品页：
  // 各段条件等待全部跑满（≈3.2s），标题被抽成「淘宝网 - 淘！我喜欢」，
  // 再被结果页卡片图补上空 image 绕过 classify_image_search 的静态分诊 → 空壳入库，
  // 且继续逐条打请求越撞越深。这里 reject 经 wrapSharedJs 的 ok:false 通道
  // 落到 Rust 的 DetailExtractFailed / PageError，由编排层停机并冷却。
  function blockedPage() {
    const title = document.title || '';
    const body = (document.body && (document.body.innerText || document.body.textContent)) || '';
    const text = (title + ' ' + body).slice(0, 4000).toLowerCase();
    const marks = [
      '访问被拒绝', '请检查是否使用了代理软件', '使用了代理软件或 vpn',
      '操作过于频繁', '操作太过频繁', '访问受限', '安全验证', '滑块验证',
      '验证码', 'captcha'
    ];
    const hit = marks.find((m) => text.indexOf(m) >= 0);
    if (!hit) return '';
    // 正常商品页正文里也可能出现这些词（如 VPN 路由器），此时商品模块必然已挂载。
    const hasTitle = !!document.querySelector('h1, .title-text, .d-title, meta[property="og:title"]');
    const hasModule = !!document.querySelector(
      '.price-comp, .module-od-main-price, [class*="offer-attr"], [class*="detail-attr"], [data-spm="offerImage"], .detail-gallery'
    );
    return (hasTitle && hasModule) ? '' : hit;
  }
  const blockedReason = blockedPage();
  if (blockedReason) {
    reject(new Error('1688 反爬拦截页：' + blockedReason));
    return;
  }

  // ===================== 详情就绪：条件等待 + 未命中才滚一次兜底 =====================
  // 旧版无条件「滚底 800 + 滚顶 500 + 批量点展开 10×300 + 批量点 Tab 8×400 + 滚回顶 500」
  // ≈ 9.3s 全是固定 sleep；批量点击既注入点击流，切 Tab 还会污染后续读取的 DOM。
  // 改为与 pdd_extract_detail.js 同构：关键模块出现即继续，页面没渲染完才滚一次触发。
  const DETAIL_READY_MAX_MS = 200;
  const DETAIL_READY_TICK_MS = 150;

  const MODULE_SELECTORS = [
    '[class*="spec"]', '[class*="attribute"]', '[class*="parameter"]', '[class*="props"]',
    '[class*="detail-attr"]', '[class*="offer-attr"]', '[class*="purchase-attribute"]',
    '.ant-descriptions', '.module-od-purchase-attribute', '[data-spm="pdp-sku-property"]',
    '[class*="sku"]', '[class*="price"]', '[class*="pack-info"]', '[class*="shipping"]',
    '[class*="gallery"]', '[class*="mainImage"]', '[data-spm="offerImage"]',
    '.offer-pack-info-list', '.price-comp', '.module-od-main-price'
  ];
  const PRICE_SELECTORS = [
    '.price-comp .price-component', '.price-integer', '.module-od-main-price', '.price-component'
  ];
  const GALLERY_SELECTORS = [
    '[data-spm="offerImage"]', '[data-spm="mainImage"]', '.main-image', '.detail-gallery',
    '.img-gallery', '.offer-image', '[class*="gallery"]', '[class*="mainImage"]',
    '[class*="primary-image"]', '.module-pdp-gallery', '.module-od-gallery'
  ];

  function hasSelector(selectors) {
    for (const s of selectors) {
      try { if (document.querySelector(s)) return true; } catch (e) { logError(e, 'ready-selector'); }
    }
    return false;
  }

  /** 标题 + 任一关键模块：与 PDD 探针的 detailModulesReady 同构。 */
  function detailModulesReady() {
    return hasSelector(['h1', '.title-text', '.d-title', 'meta[property="og:title"]']) &&
      hasSelector(MODULE_SELECTORS);
  }

  /** 价格区与主图区都就绪才继续（等价旧版两段 waitFor，命中即返回）。 */
  function coreAreasReady() {
    return hasSelector(PRICE_SELECTORS) &&
      (hasSelector(GALLERY_SELECTORS) || !!document.querySelector('meta[property="og:image"]'));
  }

  /** SKU 阶梯价行已写入 DOM：点击后的异步渲染完成才继续，避免明细被提前读取。 */
  function skuTierPriceReady() {
    const rows = document.querySelectorAll(
      '[class*="sku"] tr, [class*="sku"] li, [class*="sku-item"], [class*="prop-item"], .module-od-main-sku [class*="item"]'
    );
    for (const row of rows) {
      if (/[¥￥]\s*([\d,]+(?:\.\d{1,2})?)/.test(row.textContent || '')) return true;
    }
    return false;
  }

  /** 通用条件等待：首轮命中即返回，超时用已抓字段继续，不抛错不阻塞。 */
  async function waitForField(predicate, maxMs, tickMs) {
    const start = Date.now();
    while (Date.now() - start < maxMs) {
      try { if (predicate()) return true; } catch (e) { logError(e, 'wait-for-field'); }
      await sleep(tickMs);
    }
    try { return predicate(); } catch (e) { logError(e, 'wait-for-field-final'); return false; }
  }

  /** 仅当模块始终未挂载时滚一次触发懒加载，三段位置与 PDD 对齐便于 A/B 对照。 */
  async function fallbackScrollOnce() {
    const h = document.documentElement.scrollHeight || document.body.scrollHeight || 2000;
    const steps = [h / 3, (h * 2) / 3, 0];
    const waits = [200, 200, 100];
    for (let i = 0; i < steps.length; i++) {
      try { window.scrollTo(0, steps[i]); } catch (e) { logError(e, 'scroll-fallback'); }
      if (detailModulesReady()) return;
      await sleep(waits[i]);
    }
  }

  const readyWithoutScroll = await waitForField(
    detailModulesReady, DETAIL_READY_MAX_MS, DETAIL_READY_TICK_MS
  );
  if (!readyWithoutScroll) await fallbackScrollOnce();

  // 价格区 / 主图区：旧版两段各自 8s / 6s 上限、300ms tick，与模块就绪等待重复且
  // 叠加可逼近 30s。合并为单一条件等待，上限 1.5s、tick 150ms，等不到用已抓字段返回。
  await waitForField(coreAreasReady, 500, DETAIL_READY_TICK_MS);

  // 激活首张缩略图：仅在 og:image 缺失（主图无法直接取用）时才点击，
  // 点击后改为「大图 src 出现即返回」的条件等待，不再固定 sleep 500ms。
  function galleryHasProductImage() {
    const sels = [
      '[data-spm="offerImage"] img', '[data-spm="mainImage"] img', '.detail-gallery img',
      '[class*="gallery"] img', '.main-image img', '.thumb-list img'
    ];
    for (const s of sels) {
      try {
        const els = Array.from(document.querySelectorAll(s));
        for (const el of els) {
          const u = el.getAttribute('data-src') || el.getAttribute('data-lazy-src') || el.getAttribute('src') || '';
          if (/^https?:\/\/.*\.(jpg|jpeg|png|webp|gif)(\?.*)?$/i.test(u)) return true;
        }
      } catch (e) { logError(e, 'gallery-has-image'); }
    }
    return false;
  }

  async function activateFirstThumbnail() {
    if (document.querySelector('meta[property="og:image"]')) return false;
    try {
      const thumbSelectors = [
        '.vertical-img-list img', '.thumb-list img', '.image-list img',
        '[class*="gallery"] [class*="thumb"] img', '[class*="gallery"] [class*="item"] img',
        '[data-spm="offerImage"] [class*="thumb"] img', '[data-spm="offerImage"] [class*="item"] img',
        '.detail-gallery [class*="thumb"] img', '.detail-gallery [class*="item"] img'
      ];
      for (const s of thumbSelectors) {
        const thumbs = Array.from(document.querySelectorAll(s));
        if (thumbs.length > 0) {
          const first = thumbs[0];
          try { first.scrollIntoView({ behavior: 'instant', block: 'center' }); } catch (e) { logError(e, 'thumb-scroll'); }
          first.click();
          await waitForField(galleryHasProductImage, 500, DETAIL_READY_TICK_MS);
          return true;
        }
      }
    } catch (e) { logError(e, 'activate-thumbnail'); }
    return false;
  }
  await activateFirstThumbnail();

  // ===================== 标题提取 =====================
  let spec = '';
  const titleSelectors = [
    '.title-text',
    '.d-title',
    'h1.title',
    '[data-spm="sku"] h1',
    '.module-pdp-title h1',
    '.module-od-title h1',
    '.product-title h1',
    '.offer-title h1',
    '[class*="pdp-title"] h1',
    '[class*="od-title"] h1',
    '[class*="detail-title"] h1',
    '[class*="product-title"]',
    '[class*="offer-title"]',
    '[data-spm="offerSlogan"]',
    '[class*="main-title"]',
    '[class*="item-title"]',
    'h1'
  ];
  const companySuffixRe = /[\u4e00-\u9fa5]{2,}(公司|工厂|商行|有限公司|厂|店|店铺|企业|集团|商行)$/;
  for (const s of titleSelectors) {
    try {
      const el = document.querySelector(s);
      if (!el) continue;
      const t = safeText(el);
      if (t && t.length >= 5 && !companySuffixRe.test(t)) {
        spec = t;
        debug.title_strategy = `selector:${s}`;
        break;
      }
    } catch (e) { logError(e, 'title-selector'); }
  }
  if (!spec) {
    try {
      const ogTitle = document.querySelector('meta[property="og:title"]');
      if (ogTitle) {
        const t = (ogTitle.getAttribute('content') || '').trim();
        if (t && t.length >= 5 && !companySuffixRe.test(t)) {
          spec = t;
          debug.title_strategy = 'og:title';
        }
      }
    } catch (e) { logError(e, 'og-title'); }
  }
  if (!spec) {
    const dt = pick('.title-text', '.d-title');
    if (dt) {
      spec = dt;
      debug.title_strategy = 'pick:title-text|d-title';
    } else {
      spec = document.title.replace(/\s*[-—|]\s*阿里巴巴.*$/i, '').trim();
      debug.title_strategy = 'document.title';
    }
  }
  if (!spec || companySuffixRe.test(spec)) {
    try {
      const body = document.body.innerText || '';
      const lines = body.split('\n').map(s => s.trim()).filter(s => s.length >= 10 && s.length <= 120 && !companySuffixRe.test(s));
      debug.raw_title_candidates = lines.slice(0, 10);
      const productWords = /(批发|供应|厂家|源头|现货|新款|定制|代发|一件|包邮|sku|SKU|产品|商品)/;
      const candidates = lines.filter(s => productWords.test(s));
      if (candidates.length) {
        spec = candidates.sort((a, b) => b.length - a.length)[0];
        debug.title_strategy = 'body-text-product';
      } else if (lines.length) {
        spec = lines.sort((a, b) => b.length - a.length)[0];
        debug.title_strategy = 'body-text-longest';
      }
    } catch (e) { logError(e, 'body-title'); }
  }

  // ===================== 主图 =====================
  // 辅助：判断URL是否为有效商品图片（排除SVG图标、占位图、过小图片）
  function isValidProductImage(url) {
    if (!url || typeof url !== 'string') return false;
    const lower = url.toLowerCase();
    // 排除 SVG 图标（1688 页面中的小图标通常是 SVG 格式）
    if (lower.includes('.svg')) return false;
    // 排除包含 tps- 的URL（这是1688的小图标/占位图，如 tps-15-8.svg）
    if (lower.includes('tps-')) return false;
    // 排除过小的占位图URL（如 1x1 像素的透明图）
    if (lower.includes('1x1') || lower.includes('pixel') || lower.includes('blank') || lower.includes('placeholder')) return false;
    // 排除 data URI（通常是占位符）
    if (url.startsWith('data:')) return false;
    // 排除常见非商品图域名/路径
    if (/\.(alicdn|tbcdn)\.com.*icon/i.test(url)) return false;
    // 必须是 http/https/协议相对
    if (!url.startsWith('http://') && !url.startsWith('https://') && !url.startsWith('//')) return false;
    // 必须有合法图片扩展名
    if (!/\.(jpg|jpeg|png|webp|gif|bmp)(\?.*)?$/i.test(url)) return false;
    return true;
  }

  // 辅助：规范图片URL（协议相对补齐、去首尾空格）
  function normalizeImageUrl(url) {
    if (!url || typeof url !== 'string') return '';
    let u = url.trim();
    if (u.startsWith('//')) u = 'https:' + u;
    return u;
  }

  // 辅助：记录候选图片URL，便于调试
  function recordCandidate(url, source) {
    try {
      if (url && debug.image_candidates.length < 20) {
        debug.image_candidates.push({ url: String(url).slice(0, 300), source, valid: isValidProductImage(url) });
      }
    } catch (e) { logError(e, 'record-candidate'); }
  }

  // 辅助：从 srcset 中提取最佳图片URL（优先取最大尺寸）
  function getBestSrcset(srcset) {
    if (!srcset) return '';
    const candidates = srcset.split(',').map(s => s.trim()).filter(Boolean);
    if (candidates.length === 0) return '';
    // 解析每个候选的URL和尺寸，取最大尺寸
    let best = '';
    let maxSize = 0;
    for (const c of candidates) {
      const parts = c.split(/\s+/);
      const url = normalizeImageUrl(parts[0]);
      const sizeMatch = parts[1] ? parts[1].match(/(\d+)w/) : null;
      const size = sizeMatch ? parseInt(sizeMatch[1]) : 0;
      if (isValidProductImage(url) && size > maxSize) {
        best = url;
        maxSize = size;
      }
    }
    return best;
  }

  // 辅助：从元素中提取可能的图片URL（src / data-src / srcset / background-image）
  function extractImageFromElement(el) {
    if (!el) return '';
    const src = el.getAttribute('data-src') || el.getAttribute('data-lazy-src') || el.getAttribute('src') || '';
    if (isValidProductImage(src)) return normalizeImageUrl(src);
    const srcset = el.getAttribute('srcset') || '';
    const best = getBestSrcset(srcset);
    if (best) return best;
    // 某些 gallery 用 div 背景图
    try {
      const style = window.getComputedStyle(el);
      const bg = style.backgroundImage || el.style.backgroundImage || '';
      const m = bg.match(/url\(["']?(.*?)["']?\)/);
      if (m && m[1]) {
        const bgUrl = normalizeImageUrl(m[1]);
        if (isValidProductImage(bgUrl)) return bgUrl;
      }
    } catch (e) { logError(e, 'bg-image'); }
    return '';
  }

  // 收集详情页全部有效商品图片（去重，最多 15 张），用于 Ozon 上架多图。
  function collectAllProductImages() {
    const out = [];
    const seen = new Set();
    const pushUnique = (u) => {
      if (!u) return;
      const nu = normalizeImageUrl(u);
      if (!isValidProductImage(nu)) return;
      if (seen.has(nu)) return;
      seen.add(nu);
      out.push(nu);
    };
    // (1) 遍历所有图库选择器，收集每个匹配元素的有效图片
    for (const s of imgSelectors) {
      if (s.startsWith('meta[')) continue;
      try {
        const els = Array.from(document.querySelectorAll(s));
        for (const el of els) {
          const c = extractImageFromElement(el);
          if (c) pushUnique(c);
        }
      } catch (e) { logError(e, 'collect-all:' + s); }
    }
    // (2) og:image 兜底
    try {
      const og = document.querySelector('meta[property="og:image"]');
      if (og) pushUnique(og.getAttribute('content') || '');
    } catch (e) { logError(e, 'collect-all:og'); }
    // (3) 全局变量扫描（与策略3 同域名正则）
    try {
      const globalVars = [
        window.__INITIAL_STATE__, window.__GLOBAL_DATA__, window.g_data, window.iDetailData,
        window.offerDetails, window.__OFFER_DETAILS__, window._OFFER_DETAILS_, window.__OFFER_DATA__,
        window._DATA_, window._INITDATA_, window.__INIT_DATA__, window.initialState, window.detailData, window.offerData
      ].filter(Boolean);
      const imgPatterns = [
        /https?:\/\/[a-z0-9]+\.alicdn\.com\/[^\s"\\]+?\.(?:jpg|jpeg|png|webp|gif)/gi,
        /\/\/[a-z0-9]+\.alicdn\.com\/[^\s"\\]+?\.(?:jpg|jpeg|png|webp|gif)/gi
      ];
      for (const g of globalVars) {
        if (!g) continue;
        const json = JSON.stringify(g);
        if (json.length < 50 || json.length > 1000000) continue;
        for (const re of imgPatterns) {
          const matches = json.match(re) || [];
          for (const m of matches) pushUnique(m);
        }
      }
    } catch (e) { logError(e, 'collect-all:global'); }
    return out.slice(0, 15);
  }

  // 商品描述：已停用（产品决策 2026-10-30：去掉 1688 详情描述采集，避免 1688 文案
  // 污染 collected_products.description / product_sources.description）。
  // 价格/运费/重量/尺寸/图片等其余字段不受影响。恢复采集时还原本函数原实现即可。
  function extractDescription() {
    return '';
  }

  const imgSelectors = [
    // 高优先级：1688 标准商品图选择器
    '[data-spm="offerImage"] img',
    '[data-spm="mainImage"] img',
    '[data-spm="image"] img',
    '.main-image img',
    '#imgBid .img-wrap img',
    '.detail-gallery img',
    '.vertical-img img',
    '.img-gallery img',
    '.offer-image img',
    '.module-pdp-gallery img',
    '.module-od-gallery img',
    '.pdp-gallery img',
    '.offer-gallery img',
    '.gallery-wrap img',
    '.image-list img',
    '.thumb-list img',
    '.preview-wrap img',
    '[class*="gallery"] [class*="active"] img',
    '[class*="gallery"] [class*="selected"] img',
    '[class*="gallery"] img',
    '[class*="mainImage"] img',
    '[class*="primary-image"] img',
    '[class*="product-image"] img',
    '[class*="sku-image"] img',
    '[class*="image-wrap"] img',
    '[class*="img-wrap"] img',
    '.tab-content img',
    '.og-image',
    // 主图区域 div 背景图兜底
    '.main-image',
    '.detail-gallery',
    '[class*="gallery"]',
    '[class*="mainImage"]'
  ];
  let image = '';

  // 策略0：优先从 meta[property="og:image"] 获取（最可靠的商品主图）
  if (!image) {
    try {
      const ogImage = document.querySelector('meta[property="og:image"]');
      if (ogImage) {
        const ogUrl = normalizeImageUrl(ogImage.getAttribute('content') || '');
        recordCandidate(ogUrl, 'og:image');
        if (isValidProductImage(ogUrl)) {
          image = ogUrl;
          debug.image_strategy = 'og:image';
        }
      }
    } catch (e) { logError(e, 'og-image'); }
  }

  // 策略1：遍历选择器，使用 querySelectorAll 取所有匹配元素中的第一个有效图片
  if (!image) {
    for (const s of imgSelectors) {
      // 跳过 meta 标签（已在策略0处理）
      if (s.startsWith('meta[')) continue;
      try {
        const els = Array.from(document.querySelectorAll(s));
        for (const el of els) {
          const candidate = extractImageFromElement(el);
          recordCandidate(candidate, `selector:${s}`);
          if (candidate) {
            image = candidate;
            debug.image_strategy = `selector:${s}`;
            break;
          }
        }
        if (image) break;
      } catch (e) { logError(e, 'image-selector'); }
    }
  }

  // 策略3：从页面全局变量中提取商品图片URL
  if (!image) {
    try {
      const globalVars = [
        window.__INITIAL_STATE__,
        window.__GLOBAL_DATA__,
        window.g_data,
        window.iDetailData,
        window.offerDetails,
        window.__OFFER_DETAILS__,
        window._OFFER_DETAILS_,
        window.__OFFER_DATA__,
        window._DATA_,
        window._INITDATA_,
        window.__INIT_DATA__,
        window.initialState,
        window.detailData,
        window.offerData
      ].filter(Boolean);

      for (const g of globalVars) {
        if (!g) continue;
        const json = JSON.stringify(g);
        if (json.length < 50 || json.length > 1000000) continue;

        // 1688 商品图常见域名：img.alicdn.com/imgextra、cbu01.alicdn.com/img/ibank 等
        const imgPatterns = [
          /https?:\/\/[a-z0-9]+\.alicdn\.com\/[^\s"\\]+?\.(?:jpg|jpeg|png|webp|gif)/gi,
          /\/\/[a-z0-9]+\.alicdn\.com\/[^\s"\\]+?\.(?:jpg|jpeg|png|webp|gif)/gi
        ];
        let found = [];
        for (const re of imgPatterns) {
          const matches = json.match(re) || [];
          found = found.concat(matches);
        }
        if (found.length > 0) {
          const validImgs = found
            .map(normalizeImageUrl)
            .filter(isValidProductImage)
            .filter((v, i, a) => a.indexOf(v) === i); // 去重
          if (validImgs.length > 0) {
            image = validImgs[0];
            debug.image_strategy = 'global-data-img';
            debug.image_candidates = debug.image_candidates.concat(
              validImgs.slice(0, 5).map(u => ({ url: u, source: 'global-data-img', valid: true }))
            );
            break;
          }
        }
      }
    } catch (e) { logError(e, 'global-data-img'); }
  }

  // 策略3：扫描页面中所有 img 标签与背景图，找到尺寸最大的有效商品图片
  if (!image) {
    try {
      const allImgs = Array.from(document.querySelectorAll('img'));
      let bestImg = '';
      let bestArea = 0;

      for (const img of allImgs) {
        const candidate = extractImageFromElement(img);
        recordCandidate(candidate, 'largest-scan');
        if (!candidate) continue;

        // 检查图片尺寸（自然尺寸或显示尺寸）
        const width = img.naturalWidth || img.width || 0;
        const height = img.naturalHeight || img.height || 0;
        const area = width * height;

        // 只考虑尺寸合理的图片（至少 100x100 像素）
        if (width >= 100 && height >= 100 && area > bestArea) {
          bestArea = area;
          bestImg = candidate;
        }
      }

      // 同时扫描带背景图的元素兜底
      if (!bestImg) {
        const bgEls = Array.from(document.querySelectorAll('div, span, a, li'));
        for (const el of bgEls) {
          const candidate = extractImageFromElement(el);
          if (candidate) {
            bestImg = candidate;
            break;
          }
        }
      }

      if (bestImg) {
        image = bestImg;
        debug.image_strategy = 'largest-valid-img';
      }
    } catch (e) { logError(e, 'largest-img'); }
  }

  // 策略4：JSON-LD 结构化数据兜底
  if (!image) {
    try {
      const ldScripts = Array.from(document.querySelectorAll('script[type="application/ld+json"]'));
      for (const sc of ldScripts) {
        const text = sc.textContent || '';
        const m = text.match(/"image"\s*:\s*"(https?:\/\/[^"]+)"/);
        if (m && m[1]) {
          const candidate = normalizeImageUrl(m[1]);
          recordCandidate(candidate, 'json-ld');
          if (isValidProductImage(candidate)) {
            image = candidate;
            debug.image_strategy = 'json-ld';
            break;
          }
        }
      }
    } catch (e) { logError(e, 'json-ld-image'); }
  }

  if (!image) {
    debug.image_strategy = 'none';
  }

  let images = collectAllProductImages();
  // 保证 images 至少包含已解析出的主图（backward compat）
  if (images.length === 0 && image) {
    images = [image];
  }

  const description = extractDescription();

  // ===================== 价格提取 =====================
  let price_text = '';

  // 策略0：先选中一个 SKU/库存，然后从"商品价格"标签后的 strong 元素提取
  // 1688 新版 DOM 结构：<span>商品价格：</span><strong>"10""10""00"</strong>
  // strong 内有多个文本节点，需要正确解析
  if (!price_text) {
    try {
      // 第一步：点击第一个可用的 SKU/规格选项，确保价格已更新为选中 SKU 的价格
      const skuSelectors = [
        '[class*="sku"] [class*="item"]:not([class*="disabled"])',
        '[class*="sku-item"]:not([class*="disabled"])',
        '[class*="prop-item"]:not([class*="disabled"])',
        '[data-spm="sku"] [class*="item"]:not([class*="disabled"])',
        '.module-od-main-sku [class*="item"]:not([class*="disabled"])',
        '[class*="sku"] [class*="value"]:not([class*="disabled"])'
      ];
      for (const s of skuSelectors) {
        const firstSku = document.querySelector(s);
        if (firstSku) {
          try { firstSku.scrollIntoView({ behavior: 'instant', block: 'center' }); } catch (e) { logError(e, 'sku-scroll'); }
          firstSku.click();
          // 阶梯价行写入 DOM 即返回，不再固定 sleep 800ms；
          // 判据不能用「价格区有数字」——点击前就成立，等于没等，会丢 SKU 明细。
          await waitForField(skuTierPriceReady, 800, DETAIL_READY_TICK_MS);
          break;
        }
      }

      // 第二步：查找"商品价格"标签，提取相邻 strong 元素的值
      const allSpans = Array.from(document.querySelectorAll('span, div, p'));
      for (const span of allSpans) {
        const text = (span.textContent || '').trim();
        if (text === '商品价格：' || text === '商品价格') {
          // 找到相邻的 strong 元素
          let strong = null;
          // 尝试多种查找方式
          strong = span.parentElement?.querySelector('strong');
          if (!strong) strong = span.nextElementSibling?.querySelector('strong');
          if (!strong) strong = span.parentElement?.nextElementSibling?.querySelector('strong');
          if (!strong) strong = span.nextElementSibling;
          if (!strong || strong.tagName !== 'STRONG') {
            // 继续查找下一个兄弟元素
            let sibling = span.nextElementSibling;
            while (sibling) {
              if (sibling.tagName === 'STRONG') { strong = sibling; break; }
              sibling = sibling.nextElementSibling;
            }
          }

          if (strong) {
            // 提取所有直接文本节点（排除子元素）
            const textNodes = Array.from(strong.childNodes)
              .filter(node => node.nodeType === 3)  // 只取文本节点
              .map(node => (node.textContent || '').trim())
              .filter(t => t && /\d/.test(t));  // 只保留包含数字的

            if (textNodes.length >= 2) {
              // 多个文本节点：第一个是整数部分，最后一个是小数部分
              const intPart = textNodes[0];
              const decPart = textNodes[textNodes.length - 1];
              price_text = `¥${intPart}.${decPart}`;
              debug.price_strategy = 'product-price-strong-multi';
              break;
            } else if (textNodes.length === 1) {
              price_text = `¥${textNodes[0]}`;
              debug.price_strategy = 'product-price-strong-single';
              break;
            }
          }
        }
      }
    } catch (e) { logError(e, 'product-price-strong'); }
  }

  // 策略1：直接提取页面顶部主价格显示区域（¥XX.XX 格式）
  if (!price_text) {
    try {
      const mainPriceArea = document.querySelector('.module-od-main-price, .price-comp, .module-pdp-price');
      if (mainPriceArea) {
        const priceText = mainPriceArea.textContent || '';
        // 匹配 ¥XX.XX 或 ¥XX 格式
        const priceMatch = priceText.match(/[¥￥]\s*([\d,]+(?:\.\d{1,2})?)/);
        if (priceMatch) {
          price_text = priceMatch[0];
          debug.price_strategy = 'main-price-area';
        }
      }
    } catch (e) { logError(e, 'main-price-area'); }
  }

  // 策略2：1688 新版价格结构（.price-component > .currency + .price-integer + .price-decimal）
  // 注意：.price 是容器元素（包含 .price-integer 和 .price-decimal），不能用它的 textContent
  if (!price_text) {
    try {
      const priceComponents = document.querySelectorAll('.price-component');
      if (priceComponents.length > 0) {
        const firstComp = priceComponents[0];
        const currency = firstComp.querySelector('.currency');
        // 优先用叶子选择器 .price-integer，避免命中容器 .price
        const intEl = firstComp.querySelector('.price-integer');
        const decimalEl = firstComp.querySelector('.price-decimal');

        const symbol = currency ? (currency.textContent || '').trim() : '¥';
        // 如果 .price-integer 不存在，回退到 .price 但只取直接文本节点（排除子元素）
        let intPart = '';
        if (intEl) {
          intPart = (intEl.textContent || '').trim().replace(/[^\d]/g, '');
        } else {
          const priceEl = firstComp.querySelector('.price');
          if (priceEl) {
            // 只取直接文本节点，不取子元素的 textContent
            let directText = '';
            for (const node of priceEl.childNodes) {
              if (node.nodeType === 3) directText += node.textContent || '';
            }
            intPart = directText.trim().replace(/[^\d]/g, '');
          }
        }
        const decPart = decimalEl ? (decimalEl.textContent || '').trim().replace(/[^\d]/g, '') : '';

        if (intPart) {
          price_text = decPart ? `${symbol}${intPart}.${decPart}` : `${symbol}${intPart}`;
          debug.price_strategy = 'price-component-structure';
        }
      }
    } catch (e) { logError(e, 'price-component-structure'); }
  }

  // 策略3：组合价格元素（1688 常见结构：整数部分 + 小数部分 + 货币符号）
  if (!price_text) {
    try {
      const priceIntEl = document.querySelector('.price-integer, [class*="price"] [class*="integer"], [class*="price"] [class*="number"]');
      const priceDecEl = document.querySelector('.price-decimal, [class*="price"] [class*="decimal"]');
      const priceSymbolEl = document.querySelector('.price-symbol, [class*="price"] [class*="symbol"]');

      if (priceIntEl) {
        const intPart = (priceIntEl.textContent || '').trim().replace(/[^\d]/g, '');
        const decPart = priceDecEl ? (priceDecEl.textContent || '').trim().replace(/[^\d]/g, '') : '';
        const symbol = priceSymbolEl ? (priceSymbolEl.textContent || '').trim() : '¥';

        if (intPart) {
          price_text = decPart ? `${symbol}${intPart}.${decPart}` : `${symbol}${intPart}`;
          debug.price_strategy = 'composed-price-elements';
        }
      }
    } catch (e) { logError(e, 'composed-price'); }
  }

  // 策略4：精确提取第一个价格组件（.price-component 的子元素），避免抓取整段促销文本
  // 注意：.price 是容器元素（包含 .price-integer 和 .price-decimal），必须优先用叶子选择器
  if (!price_text) {
    try {
      const firstPriceComp = document.querySelector('.price-component, .module-od-main-price .price-comp');
      if (firstPriceComp) {
        const currency = firstPriceComp.querySelector('.currency, .offer-price-symbol, .price-prefix');
        // 优先用叶子选择器 .price-integer，避免命中容器 .price
        const intEl = firstPriceComp.querySelector('.price-integer, .offer-price, [class*="price"] span:nth-child(2)');
        const decEl = firstPriceComp.querySelector('.price-decimal, .offer-price-decimal, [class*="price"] span:nth-child(3)');

        const sym = currency ? (currency.textContent || '').trim() : '¥';
        // 如果叶子选择器没命中，回退到 .price 但只取直接文本节点
        let intPart = '';
        if (intEl) {
          intPart = (intEl.textContent || '').trim().replace(/[^\d]/g, '');
        } else {
          const priceEl = firstPriceComp.querySelector('.price');
          if (priceEl) {
            let directText = '';
            for (const node of priceEl.childNodes) {
              if (node.nodeType === 3) directText += node.textContent || '';
            }
            intPart = directText.trim().replace(/[^\d]/g, '');
          }
        }
        const decPart = decEl ? (decEl.textContent || '').trim().replace(/[^\d]/g, '') : '';

        if (intPart) {
          price_text = decPart ? `${sym}${intPart}.${decPart}` : `${sym}${intPart}`;
          debug.price_strategy = 'first-price-component-exact';
        }
      }
    } catch (e) { logError(e, 'first-price-component'); }
  }

  // 策略2b：从价格容器中只提取第一个 ¥XX.XX 模式（避免整段文本）
  if (!price_text) {
    try {
      const priceContainers = document.querySelectorAll('.module-od-main-price, .price-comp, .module-pdp-price');
      for (const container of priceContainers) {
        const t = (container.textContent || '').trim();
        if (t && /[\d¥￥]/.test(t)) {
          const m = t.match(/[¥￥]\s*([\d,]+(?:\.\d{1,2})?)/);
          if (m) {
            price_text = m[0];
            debug.price_strategy = 'first-price-pattern-in-container';
            break;
          }
        }
      }
    } catch (e) { logError(e, 'price-container-first-match'); }
  }

  // 策略2c：直接选择器（排除会命中整段容器的宽泛选择器）
  if (!price_text) {
    const priceSelectors = [
      '.price-integer',
      '.price',
      '.unit-price',
      '[data-current-price]',
      '[class*="price"] [class*="integer"]',
      '[class*="price"] [class*="number"]',
      '[class*="sale-price"]',
      '[class*="current-price"]',
      '[class*="offer-price"]',
      '[class*="price-now"]',
      '[data-spm="price"]',
      '[class*="pdp-price"]',
      '[class*="unitPrice"]',
      '[class*="priceValue"]',
      '[class*="price-current"]',
      '.module-od-main-price .price-info',
      '.price-comp .price-info',
      '.module-pdp-price .price-info'
    ];
    for (const s of priceSelectors) {
      try {
        const t = txt(s);
        // 只接受短文本（<30字符），避免命中整段容器
        if (t && /[\d¥￥]/.test(t) && t.length < 30) { price_text = t; debug.price_strategy = `selector:${s}`; break; }
      } catch (e) { logError(e, 'price-selector'); }
    }
  }

  // 策略4：全文正则（兜底）
  if (!price_text) {
    try {
      const body = document.body.innerText || '';
      const patterns = [
        /[¥￥]\s*([\d,]+(?:\.\d{1,2})?)\s*[元￥]?/,
        /(?:价格|售价|单价|批发价|折后价|成交价|参考价|订货量|实时报价)[：:\s]\s*([\d,]+(?:\.\d{1,2})?)\s*[元￥]?/i,
        /(?:￥|¥)\s*([\d,]+)/,
        /([\d,]+(?:\.\d{1,2})?)\s*元\s*(?:\/|每|起)/,
        /(?:市场价|原价)[：:\s]\s*([\d,]+(?:\.\d{1,2})?)/i,
        /(?:参考价格|实时报价)[：:\s]*([\d,]+(?:\.\d{1,2})?)/i
      ];
      for (const re of patterns) {
        const m = body.match(re);
        if (m) { price_text = m[0]; debug.price_strategy = 'body-regex'; break; }
      }
    } catch (e) { logError(e, 'price-body-regex'); }
  }

  if (price_text) debug.raw_price_texts.push(price_text);

  // ===================== 月销量 =====================
  let monthly_sales_text = pick('.sales-num', '.sale-num', '.month-sales', '.deal-num');
  if (!monthly_sales_text) {
    try {
      const salesEl = document.querySelector('.sold-count .slick-slide, .sold-count');
      if (salesEl) monthly_sales_text = salesEl.textContent.trim();
    } catch (e) { logError(e, 'monthly-sales-selector'); }
  }
  if (!monthly_sales_text) {
    try {
      const body = document.body.innerText || '';
      const m = body.match(new RegExp('(?:月销|月销量|已售|成交|总销量|累计销量)[\s\：\:]*([\d\s,]+)'));
      if (m) monthly_sales_text = m[0];
    } catch (e) { logError(e, 'monthly-sales-regex'); }
  }

  // ===================== 库存 =====================
  let stock_text = pick('.stock-num', '.quantity-num');
  if (!stock_text) {
    try {
      const stockEl = document.querySelector('od-text[i18n="sku-stock"]');
      if (stockEl) stock_text = stockEl.textContent || '';
    } catch (e) { logError(e, 'stock-selector'); }
  }

  // ===================== 运费提取 =====================
  let freight_text = '';

  // 策略0：精确提取运费金额（只取数字，避免"48小时"等干扰）
  if (!freight_text) {
    try {
      // 1688 新版：运费通常在 .total-freight-fee 或含"运费"关键字的元素中
      const body = document.body.innerText || '';
      // 优先匹配"运费¥X"或"运费X元"模式（X是纯数字）
      const precisePatterns = [
        /运费\s*[¥￥]\s*([\d.]+)\s*(?:起)?/,   // 运费¥3起 → 3
        /运费\s*([¥￥]\s*[\d.]+)\s*(?:起)?/,     // 运费 ¥3 → ¥3
        /另需运费\s*[¥￥]?\s*([\d.]+)/,          // 另需运费(预估): ¥3 → 3
        /运费[：:\s]*([¥￥]?\s*[\d.]+)\s*元?/,   // 运费: ¥3元 → 3
      ];
      for (const re of precisePatterns) {
        const m = body.match(re);
        if (m && m[1]) {
          // 清理货币符号，只保留数字
          const num = m[1].replace(/[¥￥\s]/g, '');
          if (num && /\d/.test(num)) {
            freight_text = `运费${num}元`;
            debug.freight_strategy = 'precise-freight-pattern';
            break;
          }
        }
      }
    } catch (e) { logError(e, 'precise-freight'); }
  }

  // 策略1：如果上面未命中，尝试从运费相关元素中提取
  if (!freight_text) {
    try {
      const freightEls = Array.from(document.querySelectorAll('[class*="freight"], [class*="shipping"], .module-od-shipping-services, [data-spm*="freight"]'));
      for (const e of freightEls) {
        const t = (e.textContent || '').trim();
        if (t && /运费/.test(t)) {
          // 只提取该元素内的第一个数字（避免"48小时"干扰）
          const m = t.match(/运费\s*[¥￥]?\s*([\d.]+)/);
          if (m && m[1]) {
            freight_text = `运费${m[1]}元`;
            debug.freight_strategy = 'freight-element-exact';
            break;
          }
        }
      }
    } catch (e) { logError(e, 'freight-element-exact'); }
  }

  // 策略2：兜底 - 全文正则
  if (!freight_text) {
    try {
      const body = document.body.innerText || '';
      if (/(?:^|\n)\s*(?:1件)?包邮\s*(?:\n|$)/.test(body)) {
        freight_text = '包邮';
        debug.freight_strategy = 'body-包邮';
      }
    } catch (e) { logError(e, 'freight-free'); }
  }
  if (freight_text) debug.raw_freight_texts.push(freight_text);

  // ===================== 重量 / 尺寸 / MOQ / 发货时间 提取 =====================
  let weight_text = '';
  let dims_text = '';
  let moq_text = '';
  let shipping_time_text = '';

  // 辅助：迭代在任意 JS 对象中搜索匹配正则的字符串（避免递归栈溢出）
  function deepSearch(obj, patterns, visited, maxDepth) {
    // 使用显式栈替代递归，避免调用栈溢出
    const stack = [{ obj, depth: maxDepth }];
    const results = [];

    while (stack.length > 0) {
      const { obj: current, depth } = stack.pop();

      if (depth <= 0 || visited.has(current)) continue;

      if (typeof current === 'string') {
        for (const re of patterns) {
          const m = current.match(re);
          if (m) { results.push(m[0]); }
        }
        continue;
      }

      if (typeof current !== 'object' || current === null) continue;

      visited.add(current);

      try {
        const keys = Object.keys(current);
        // 限制每次遍历的键数量，避免超大对象
        const limitedKeys = keys.slice(0, 100);
        for (const k of limitedKeys) {
          try {
            stack.push({ obj: current[k], depth: depth - 1 });
          } catch (e) {}
        }
      } catch (e) {}
    }

    return results;
  }

  // 策略-1：1688 新版 .offer-pack-info-list 包装信息表格
  // 表格结构：列头含 长(cm)、宽(cm)、高(cm)、体积(cm³)、重量(g)
  // 注意：表格有多行（每个SKU一行），需要取选中SKU对应行
  if (!weight_text || !dims_text) {
    try {
      const packTable = document.querySelector('.offer-pack-info-list');
      if (packTable) {
        // 先获取表头，判断列位置
        const headerRow = packTable.querySelector('tr');
        const headers = headerRow ? Array.from(headerRow.querySelectorAll('th, td')).map(c => (c.textContent || '').trim()) : [];
        let lenIdx = -1, widIdx = -1, hgtIdx = -1, wgtIdx = -1;
        for (let i = 0; i < headers.length; i++) {
          const h = headers[i];
          if (/长\s*\(?cm\)?/i.test(h)) lenIdx = i;
          if (/宽\s*\(?cm\)?/i.test(h)) widIdx = i;
          if (/高\s*\(?cm\)?/i.test(h)) hgtIdx = i;
          if (/重量|重\s*量|g/i.test(h)) wgtIdx = i;
        }

        if (lenIdx >= 0 || wgtIdx >= 0) {
          const rows = packTable.querySelectorAll('tr');
          // 先尝试找选中行（有 .selected / .active / .current 类名的行）
          let selectedRow = null;
          for (const row of rows) {
            if (row === headerRow) continue;
            if (row.matches('.selected, .active, .current, [class*="selected"], [class*="active"]')) {
              selectedRow = row;
              break;
            }
          }

          // 如果没找到选中行，取第一行数据行（跳过表头）
          if (!selectedRow) {
            for (const row of rows) {
              if (row === headerRow) continue;
              selectedRow = row;
              break;
            }
          }

          if (selectedRow) {
            const cells = Array.from(selectedRow.querySelectorAll('td, th'));
            const cellTexts = cells.map(c => (c.textContent || '').trim());

            if (!dims_text && lenIdx >= 0 && widIdx >= 0 && hgtIdx >= 0) {
              const l = cellTexts[lenIdx] || '';
              const w = cellTexts[widIdx] || '';
              const h = cellTexts[hgtIdx] || '';
              if (l && w && h && /\d/.test(l)) {
                dims_text = `${l}x${w}x${h}cm`;
                debug.dims_strategy = 'offer-pack-info-list';
              }
            }

            if (!weight_text && wgtIdx >= 0) {
              const wgt = cellTexts[wgtIdx] || '';
              if (wgt && /\d/.test(wgt)) {
                weight_text = `${wgt}g`;
                debug.weight_strategy = 'offer-pack-info-list';
              }
            }
          }
        }
      }
    } catch (e) { logError(e, 'offer-pack-info-list'); }
  }

  // 策略0：从页面全局变量中深度搜索（1688 很多数据存在 window.__INITIAL_STATE__ / _INITDATA_ 等）
  function tryGlobalData() {
    try {
      const candidates = [
        window.__INITIAL_STATE__,
        window.__GLOBAL_DATA__,
        window.g_data,
        window.iDetailData,
        window.offerDetails,
        window.__OFFER_DETAILS__,
        window._OFFER_DETAILS_,
        window.__OFFER_DATA__,
        window._DATA_,
        window._INITDATA_,
        window.__INIT_DATA__,
        window.initialState,
        window.detailData,
        window.offerData
      ].filter(Boolean);

      for (const g of candidates) {
        if (!g) continue;
        const json = JSON.stringify(g);
        if (json.length < 50 || json.length > 1000000) continue;

        if (!weight_text) {
          const found = deepSearch(g, [
            /(?:weight|重量|净重|毛重|重\s*量|产品重量|包装重量|单品重量|商品重量)["']?\s*[:=]\s*["']?([\d.,]+)\s*(?:kg|g|千克|克|公斤|斤)?/i
          ], new WeakSet(), 12);
          if (found.length) { weight_text = found[0]; debug.weight_strategy = 'window-global-deep'; }
        }
        if (!dims_text) {
          const found = deepSearch(g, [
            /(?:size|dimension|dimensions|尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积|长\s*宽\s*高)["']?\s*[:=]\s*["']?([\d.,]+\s*[xX×*\s]+[\d.,]+\s*[xX×*\s]+[\d.,]+)/i,
            /(?:size|dimension|dimensions|尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积)["']?\s*[:=]\s*["']?([\d.,]+\s*[xX×*\s]+[\d.,]+)/i
          ], new WeakSet(), 12);
          if (found.length) { dims_text = found[0]; debug.dims_strategy = 'window-global-deep'; }
        }
        if (!moq_text) {
          const found = deepSearch(g, [
            /(?:moq|minOrder|beginAmount|startAmount|起订量|起批量|最小起订量)["']?\s*[:=]\s*["']?(\d+)/i
          ], new WeakSet(), 12);
          if (found.length) { moq_text = found[0]; debug.moq_strategy = 'window-global-deep'; }
        }
        if (weight_text && dims_text && moq_text) break;
      }
    } catch (e) { logError(e, 'global-data-deep'); }
  }
  tryGlobalData();

  // 策略1：Ant Design / 1688 新版 field-value 结构
  if (!weight_text || !dims_text || !moq_text) {
    try {
      const descItems = Array.from(document.querySelectorAll('.ant-descriptions-item, .field-value, [class*="descriptions"] [class*="item"], [class*="detail-attr"] [class*="value"], [class*="offer-attr"] [class*="value"], [class*="props-item"] [class*="value"], [class*="attribute"] [class*="value"], [class*="parameter"] [class*="value"], [class*="offer-attr-item"] [class*="value"], [class*="detail-attr-item"] [class*="value"]'));
      for (const item of descItems) {
        const prev = item.previousElementSibling;
        const label = prev ? (prev.textContent || '').trim() : '';
        const value = (item.textContent || '').trim();
        const fullText = label + ' ' + value;

        if (!weight_text && /(重量|净重|毛重|Weight|重\s*量)/i.test(fullText)) { weight_text = fullText; debug.weight_strategy = 'ant-field-value'; }
        if (!dims_text && /(尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积|Dimension|长\s*宽\s*高)/i.test(fullText)) { dims_text = fullText; debug.dims_strategy = 'ant-field-value'; }
        if (!moq_text && /(起批数量|起订量|最小起订量|起批量|件起批|MOQ|moq|起订)/i.test(fullText)) { moq_text = fullText; debug.moq_strategy = 'ant-field-value'; }
      }
    } catch (e) { logError(e, 'ant-field-value'); }
  }

  // 策略2：遍历所有带 label:value 结构的元素（dl/dt/dd, 表格行, prop-item 等）
  if (!weight_text || !dims_text || !moq_text) {
    try {
      const attrSelectors = '.props-item, .offer-attr-item, .table-tr, .prop, .detail-attr-item, .purchase-attribute-item, .module-od-purchase-attribute p, .module-od-main-sku p, .price-comp p, .module-od-main-price p, [class*="attr"] p, [class*="parameter"] p, [class*="spec"] p, [class*="property"] p, [class*="info"] p, dl dt, dl dd, .detail-info td, .detail-info th, [class*="goods-spec"] td, [class*="goods-spec"] th, [class*="product-parameter"] td, [class*="product-parameter"] th, [class*="offer-params"] td, [class*="offer-params"] th, [class*="detail-attrs"] td, [class*="detail-attrs"] th';
      const attrEls = Array.from(document.querySelectorAll(attrSelectors));
      for (const e of attrEls) {
        const t = (e.textContent || '').replace(/\s+/g, ' ').trim();
        if (!weight_text && /(重量|净重|毛重|重\s*量)/.test(t)) { weight_text = t; debug.weight_strategy = 'attr-els'; }
        if (!dims_text && /(尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积|长\s*宽\s*高)/.test(t)) { dims_text = t; debug.dims_strategy = 'attr-els'; }
        if (!moq_text && /(起批数量|起订量|最小起订量|起批量|件起批|MOQ|moq|起订)/.test(t)) { moq_text = t; debug.moq_strategy = 'attr-els'; }
      }
    } catch (e) { logError(e, 'attr-els'); }
  }

  // 策略3：表格结构（td.field-value / th+td）
  if (!weight_text || !dims_text || !moq_text) {
    try {
      const rows = Array.from(document.querySelectorAll('tr, .ant-descriptions-row, [class*="table-row"], [class*="info-row"], [class*="param-row"]'));
      for (const row of rows) {
        const cells = Array.from(row.querySelectorAll('td, th, [class*="cell"], [class*="label"], [class*="value"]'));
        for (let i = 0; i < cells.length; i++) {
          const cellText = (cells[i].textContent || '').trim();
          const prevText = cells[i - 1] ? (cells[i - 1].textContent || '').trim() : '';
          const fullText = prevText + ' ' + cellText;
          if (!weight_text && /(重量|净重|毛重|Weight|重\s*量)/i.test(fullText)) { weight_text = fullText; debug.weight_strategy = 'table-row'; }
          if (!dims_text && /(尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积|Dimension|长\s*宽\s*高)/i.test(fullText)) { dims_text = fullText; debug.dims_strategy = 'table-row'; }
          if (!moq_text && /(起批数量|起订量|最小起订量|起批量|件起批|MOQ|moq|起订)/i.test(fullText)) { moq_text = fullText; debug.moq_strategy = 'table-row'; }
        }
      }
    } catch (e) { logError(e, 'table-row'); }
  }

  // 策略4：SKU 表格/属性列表（1688 新版把规格参数放在 sku 表格里）
  if (!weight_text || !dims_text || !moq_text) {
    try {
      const skuSelectors = [
        '[class*="sku"] [class*="row"]',
        '[class*="sku"] [class*="item"]',
        '[class*="sku-table"] tr',
        '[class*="offer-sku"] tr',
        '[class*="sku-info"]',
        '[data-spm="pdp-sku-property"] [class*="row"]',
        '[data-spm="pdp-sku-property"] [class*="item"]'
      ];
      for (const sel of skuSelectors) {
        const els = Array.from(document.querySelectorAll(sel));
        for (const e of els) {
          const t = (e.textContent || '').replace(/\s+/g, ' ').trim();
          if (!weight_text && /(重量|净重|毛重)/.test(t)) { weight_text = t; debug.weight_strategy = 'sku-table'; }
          if (!dims_text && /(尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积)/.test(t)) { dims_text = t; debug.dims_strategy = 'sku-table'; }
          if (!moq_text && /(起批|起订|MOQ|moq)/.test(t)) { moq_text = t; debug.moq_strategy = 'sku-table'; }
        }
      }
    } catch (e) { logError(e, 'sku-table'); }
  }

  // 策略5：全文正则兜底（最关键：1688 新版很多字段以自由文本存在）
  const fullBody = (document.body.innerText || document.body.textContent || '').replace(/\u00a0/g, ' ').replace(/\s+/g, ' ');
  debug.body_text_length = fullBody.length;

  // 补充MOQ提取：匹配 "N个起批" 模式（1688 新版常见）
  if (!moq_text) {
    try {
      const moqPatterns = [
        /(\d+)\s*个起批/,
        /(\d+)\s*件起批/,
        /(\d+)\s*件起订/,
        /(\d+)\s*个起订/,
        /起批\s*(\d+)\s*[个件]/,
        /起订\s*(\d+)\s*[个件]/
      ];
      for (const re of moqPatterns) {
        const mm = fullBody.match(re);
        if (mm) { moq_text = mm[0]; debug.moq_strategy = 'body-regex-qip'; break; }
      }
    } catch (e) { logError(e, 'moq-body-regex-qip'); }
  }

  if (!weight_text) {
    try {
      const patterns = [
        /(?:重量|净重|毛重|产品重量|总重|重\s*量|包装重量|货物重量|单品重量|商品重量)\s*[：:\s]\s*([\d.,]+)\s*(?:kg|g|千克|克|公斤|斤)?/i,
        /(?:重量|净重|毛重)\s*([\d.,]+)\s*(?:kg|g|千克|克|公斤|斤)/i,
        /([\d.,]+)\s*(?:kg|千克|公斤)\s*(?:重量|净重|毛重)?/i,
        /([\d.,]+)\s*(?:g|克)\s*(?:重量|净重|毛重)?/i,
        /(?:weight)\s*[：:\s]\s*([\d.,]+)\s*(?:kg|g)/i,
        /(?:约)?([\d.,]+)\s*(?:kg|千克|公斤)(?:\s*重)?/i,
        /(?:约)?([\d.,]+)\s*(?:g|克)(?:\s*重)?/i
      ];
      for (const re of patterns) {
        const wm = fullBody.match(re);
        if (wm) { weight_text = wm[0]; debug.weight_strategy = 'body-regex'; break; }
      }
    } catch (e) { logError(e, 'weight-body-regex'); }
  }

  if (!dims_text) {
    try {
      const patterns = [
        /(?:尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积|长\s*宽\s*高)\s*[：:\s]\s*([\d.,]+\s*[xX×*\s]+[\d.,]+\s*[xX×*\s]+[\d.,]+)/i,
        /(?:尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积)\s*[：:\s]\s*([\d.,]+\s*[xX×*\s]+[\d.,]+)/i,
        /([\d.,]+)\s*(?:cm|厘米|mm|毫米|m|米)\s*[xX×*\s]+([\d.,]+)\s*(?:cm|厘米|mm|毫米|m|米)?\s*[xX×*\s]+([\d.,]+)/i,
        /(?:长|宽|高)\s*[：:\s]\s*([\d.,]+\s*(?:cm|厘米|mm|毫米|m|米)?)/i,
        /(?:尺寸|规格)[：:\s]\s*([\d.,]+\*[\d.,]+\*[\d.,]+)/i,
        /([\d.,]+)\s*(?:cm|厘米)\s*\*\s*([\d.,]+)\s*(?:cm|厘米)\s*\*\s*([\d.,]+)/i
      ];
      for (const re of patterns) {
        const dm = fullBody.match(re);
        if (dm) { dims_text = dm[0]; debug.dims_strategy = 'body-regex'; break; }
      }
    } catch (e) { logError(e, 'dims-body-regex'); }
  }

  if (!moq_text) {
    try {
      const patterns = [
        /(?:起批数量|起订量|最小起订量|起批量|MOQ|moq|起订)[\s]*[：:\s]\s*(\d+)/i,
        /(\d+)\s*件起批/,
        /起批量\s*(\d+)/,
        /起订量\s*(\d+)/,
        /(\d+)\s*件起订/,
        /(?:起批量|起订量|最小起订)[：:\s]\s*(\d+)/,
        /(?:起批量|起订量)[：:\s]\s*(\d+)/,
        /(?:最少|最小)\s*(\d+)\s*件/,
        /(?:批发|采购)\s*(\d+)\s*件起/,
        /(?:订货量|订购量)\s*(\d+)/,
        /(\d+)(?:件|个|套|台)\s*起(?:批|订|卖)/
      ];
      for (const re of patterns) {
        const mm = fullBody.match(re);
        if (mm) { moq_text = mm[0]; debug.moq_strategy = 'body-regex'; break; }
      }
    } catch (e) { logError(e, 'moq-body-regex'); }
  }

  // ===================== 发货时间提取 =====================
  // 1688 常见文案："48小时发货"、"72小时发货"、"7天发货"、"15天发货"、"现货"、"当天发货"
  if (!shipping_time_text) {
    try {
      const shippingPatterns = [
        /(\d+)\s*小时\s*发货/,
        /(\d+)\s*天\s*发货/,
        /当天\s*发货/,
        /(\d+)\s*小时\s*内\s*发货/,
        /(\d+)\s*天\s*内\s*发货/,
        /预计\s*(\d+)\s*天\s*发货/,
        /发货时间[：:\s]*(\d+\s*(?:小时|天))/,
        /(\d+)\s*(?:小时|天)\s*(?:内)?\s*发出/,
      ];
      for (const re of shippingPatterns) {
        const mm = fullBody.match(re);
        if (mm) { shipping_time_text = mm[0]; debug.shipping_time_strategy = 'body-regex'; break; }
      }
    } catch (e) { logError(e, 'shipping-time-body-regex'); }
  }
  if (!shipping_time_text) {
    try {
      const shippingEls = Array.from(document.querySelectorAll('[class*="shipping"], [class*="delivery"], [class*="freight"], [class*="logistics"]'));
      for (const e of shippingEls) {
        const t = (e.textContent || '').trim();
        if (t && /(?:小时|天|发货|发出)/.test(t)) {
          const m = t.match(/(\d+\s*(?:小时|天)|当天\s*发货)/);
          if (m) { shipping_time_text = m[0]; debug.shipping_time_strategy = 'shipping-element'; break; }
        }
      }
    } catch (e) { logError(e, 'shipping-time-element'); }
  }
  if (!shipping_time_text) {
    try {
      const scripts = Array.from(document.querySelectorAll('script:not([src])'));
      for (const sc of scripts) {
        const text = sc.textContent || '';
        const m = text.match(/(?:shippingTime|deliveryTime|发货时间|发货周期|发货时效)["']?\s*[:=]\s*["']?(\d+\s*(?:小时|天)|当天\s*发货)/i);
        if (m) { shipping_time_text = m[0]; debug.shipping_time_strategy = 'script-regex'; break; }
      }
    } catch (e) { logError(e, 'shipping-time-script'); }
  }
  if (!shipping_time_text) {
    try {
      const found = deepSearch(
        [window.__INITIAL_STATE__, window.__GLOBAL_DATA__, window.g_data, window.iDetailData, window.offerDetails, window._INITDATA_, window.detailData].filter(Boolean),
        [/(?:shippingTime|deliveryTime|发货时间|发货周期)["']?\s*[:=]\s*["']?(\d+\s*(?:小时|天)|当天\s*发货)/i],
        new WeakSet(), 12
      );
      if (found.length) { shipping_time_text = found[0]; debug.shipping_time_strategy = 'window-global-deep'; }
    } catch (e) { logError(e, 'shipping-time-global'); }
  }

  // 策略6：从页面脚本 / 全局变量中提取产品规格
  if (!weight_text || !dims_text || !moq_text) {
    try {
      const scripts = Array.from(document.querySelectorAll('script:not([src])'));
      for (const sc of scripts) {
        const text = sc.textContent || '';
        if (!weight_text) {
          const wm = text.match(/(?:weight|重量|净重|毛重)["']?\s*[:=]\s*["']?([\d.]+)\s*(?:kg|g|千克|克|公斤)?/i);
          if (wm) { weight_text = wm[0]; debug.weight_strategy = 'script-regex'; }
        }
        if (!dims_text) {
          const dm = text.match(/(?:size|dimension|尺寸|规格|长宽高)["']?\s*[:=]\s*["']?([\d.]+\s*[xX×*\s]+[\d.]+\s*[xX×*\s]+[\d.]+)/i);
          if (dm) { dims_text = dm[0]; debug.dims_strategy = 'script-regex'; }
        }
        if (!moq_text) {
          const mm = text.match(/(?:moq|minOrder|起订量|起批量|beginAmount)["']?\s*[:=]\s*["']?(\d+)/i);
          if (mm) { moq_text = mm[0]; debug.moq_strategy = 'script-regex'; }
        }
      }
    } catch (e) { logError(e, 'script-regex'); }
  }

  // 策略7：SKU 已在策略0 点过一次，这里只同步重读仍缺的字段；
  // 不再重复点击（可能 toggle 取消选中），也不再固定 sleep 500ms。
  if (!price_text || !weight_text || !dims_text || !moq_text) {
    try {
      // 重新跑一遍关键字段提取（只取还没拿到的）
      if (!price_text) {
        const t = pick('.price-integer', '.price', '[data-current-price]', '[class*="price"] [class*="integer"]');
        if (t && /[\d¥￥]/.test(t)) { price_text = t; debug.price_strategy = 'selector-after-sku-click'; }
      }
      if (!weight_text || !dims_text || !moq_text) {
        const body = (document.body.innerText || '').replace(/\u00a0/g, ' ').replace(/\s+/g, ' ');
        if (!weight_text) {
          const wm = body.match(/(?:重量|净重|毛重)\s*[：:\s]\s*([\d.,]+)\s*(?:kg|g|千克|克|公斤)?/i);
          if (wm) { weight_text = wm[0]; debug.weight_strategy = 'body-regex-after-sku-click'; }
        }
        if (!dims_text) {
          const dm = body.match(/(?:尺寸|规格|长宽高)\s*[：:\s]\s*([\d.,]+\s*[xX×*\s]+[\d.,]+\s*[xX×*\s]+[\d.,]+)/i);
          if (dm) { dims_text = dm[0]; debug.dims_strategy = 'body-regex-after-sku-click'; }
        }
        if (!moq_text) {
          const mm = body.match(/(?:起批数量|起订量|最小起订量|起批量|MOQ|moq|起订)\s*[：:\s]\s*(\d+)/i);
          if (mm) { moq_text = mm[0]; debug.moq_strategy = 'body-regex-after-sku-click'; }
        }
      }
    } catch (e) { logError(e, 'sku-click'); }
  }

  // ===================== SKU 明细提取（每个规格的具体价格与起批数） =====================
  // 1688 详情页 SKU 区常以「规格 + 价格 + 起批提示」逐行呈现（如 45cm ¥30 / 60cm ¥54 ...）。
  // 目标：把每一行拆成 { spec, price, moq }，便于核算分规格采购价与起批量。
  // 多策略：先扫 SKU 表格/列表行（DOM），再回退到页面全局数据（detail state 里的 sku 数组）。
  function extractSkus() {
    const skus = [];
    const seen = new Set();
    const pushSku = (spec, price, moq, rowText = '', rawStock = null) => {
      // 不用整页总库存推断某个颜色可售，不用阶梯最低价代替单件价。
      const count = rowText.match(/库存\s*[:：]?\s*([\d,]+)|([\d,]+)\s*(?:件|台|个|套)?\s*可售/);
      const stock = /缺货|售罄|无货|库存不足|已抢光|新人价|新人专享|首单|首购|券后|补贴价|限时价|活动价|会员价|老客价|拿样价|样品价|定金|[¥￥][\d,.\s]+[-~～至起]|[¥￥][\s\S]*[¥￥]/.test(rowText)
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

    // 递归收集文本片段，在非小数点/非货币符号的相邻节点间显式补空格，
    // 防止 `<span>¥165</span><span>9627件可售</span>` 被 .textContent 无缝拼成 1659627。
    const joinElementTextSmart = (root, opts) => {
      const skipStock = !!(opts && opts.skipStock);
      const parts = [];
      const walk = (node) => {
        if (!node) return;
        if (node.nodeType === 3) {
          const s = (node.nodeValue || '').trim();
          if (s) parts.push(s);
          return;
        }
        if (node.nodeType !== 1) return;
        if (skipStock && node !== root) {
          const cls = typeof node.className === 'string' ? node.className : '';
          if (
            /(?:stock|inventory|amount|count|sale|stepper|input)/i.test(cls) &&
            !/price/i.test(cls)
          ) {
            return;
          }
          const rawText = (node.textContent || '').trim();
          if (
            node.children.length === 0 &&
            rawText &&
            !/[¥￥]/.test(rawText) &&
            /(?:可售|库存|已售|起批|起订)/.test(rawText)
          ) {
            return;
          }
        }
        for (const child of node.childNodes) {
          walk(child);
        }
      };
      walk(root);
      let out = '';
      for (const part of parts) {
        if (!out) {
          out = part;
        } else if (/[¥￥.]$/.test(out) || /^\./.test(part)) {
          out += part;
        } else {
          out += ' ' + part;
        }
      }
      return out;
    };

    const extractSkuPriceFromEl = (container) => {
      if (!container) return 0;
      const purePriceEls = Array.from(
        container.querySelectorAll(
          '[class*="price"]:not([class*="stock"]):not([class*="count"]):not([class*="amount"])'
        )
      );
      for (const el of purePriceEls) {
        const txt = joinElementTextSmart(el, { skipStock: true });
        const m = txt.match(priceRe);
        if (m) {
          const p = parseFloat(m[1].replace(/,/g, ''));
          if (p > 0) return p;
        }
      }
      const fallbackTxt = joinElementTextSmart(container, { skipStock: true });
      const m = fallbackTxt.match(priceRe);
      if (!m) return 0;
      const p = parseFloat(m[1].replace(/,/g, ''));
      return p > 0 ? p : 0;
    };

    // 策略 A：遍历 SKU 表格/列表行，逐行解析规格、价格、起批数
    const rowSels = [
      '[class*="sku"] tr', '[class*="offer-sku"] tr', '[class*="sku-table"] tr',
      '[data-spm="pdp-sku-property"] tr', '.offer-prop-table tr', '.sku-table tr',
      '[class*="sku"] li', '[class*="sku-item"]', '[class*="prop-item"]',
      '[class*="spec-item"]', '[class*="offer-attr-item"]', '.module-od-main-sku [class*="item"]'
    ];
    for (const sel of rowSels) {
      try {
        const rows = Array.from(document.querySelectorAll(sel));
        for (const row of rows) {
          const price = extractSkuPriceFromEl(row);
          if (!(price > 0)) continue;
          const t = joinElementTextSmart(row).replace(/\s+/g, ' ').trim();
          // 规格名 = 去掉价格、起批与可售库存噪声后的文本
          let spec = t
            .replace(priceRe, '')
            .replace(/\d+\s*(?:件|个|套|台|箱)?\s*可售/g, '')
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

    // 策略 B（DOM 新版）：1688 新版「module-od-sku-selection」结构
    // 每个 .feature-item 是一个维度（颜色 / 产品规格…）；含 .expand-view-item 的维度为带
    // 「逐规格价格/库存」的可定价维度，价格直接写在 .item-price-stock 里。
    if (skus.length === 0) {
      try {
        const skuRoot =
          document.querySelector('.module-od-sku-selection') ||
          document.querySelector('[class*="sku-selection"]');
        if (skuRoot) {
          const activeColor = (() => {
            const a =
              skuRoot.querySelector('.sku-filter-button.active .label-name');
            return a ? (a.textContent || '').trim() : '';
          })();
          const items = Array.from(skuRoot.querySelectorAll('.expand-view-item'));
          for (const item of items) {
            const labelEl = item.querySelector('.item-label');
            const spec = labelEl
              ? (labelEl.getAttribute('title') || labelEl.textContent || '').trim()
              : '';
            if (!spec) continue;
            let price = 0;
            const priceEls = [
              ...Array.from(
                item.querySelectorAll(
                  '[class*="price"]:not([class*="stock"]):not([class*="count"]):not([class*="amount"])'
                )
              ),
              ...Array.from(item.querySelectorAll('.item-price-stock')),
            ];
            for (const pe of priceEls) {
              price = extractSkuPriceFromEl(pe);
              if (price > 0) break;
            }
            if (!(price > 0)) continue;
            const fullSpec =
              activeColor && activeColor !== spec ? activeColor + '/' + spec : spec;
            pushSku(fullSpec, price, 0, joinElementTextSmart(item));
          }
          if (skus.length) debug.sku_strategy = 'sku-feature-item';
        }
      } catch (e) { logError(e, 'sku-feature-item'); }
    }

    // 策略 C：1688 全局数据（detail state）里的 SKU 数组（兜底，某些新版页面 SKU 仅存于 JS）
    if (skus.length === 0) {
      try {
        const gvars = [
          window.__INITIAL_STATE__, window.__GLOBAL_DATA__, window.g_data, window.iDetailData,
          window.offerDetails, window.__OFFER_DETAILS__, window._OFFER_DETAILS_, window.__OFFER_DATA__,
          window._DATA_, window._INITDATA_, window.__INIT_DATA__, window.initialState,
          window.detailData, window.offerData
        ].filter(Boolean);
        for (const g of gvars) {
          const json = JSON.stringify(g);
          if (json.length < 50 || json.length > 1000000) continue;
          // 尽力匹配 detail state 中的 sku/skuInfos 数组块并解析
          const arrM = json.match(/"sku(?:Infos|List)?"\s*:\s*(\[[\s\S]*?\])\s*,\s*"(?:price|spec|amount|stock|image|name)/);
          if (!arrM) continue;
          try {
            const arr = JSON.parse(arrM[1]);
            for (const item of arr) {
              if (typeof item !== 'object' || item === null) continue;
              const spec = item.specValue || item.spec || item.name || item.skuName || item.skuNameStr || '';
              const tiers = item.priceRanges;
              if (tiers?.length) debug.unbound_tiers = true;
              const price = tiers?.length ? 0 : (item.price || 0);
              const moq = item.minOrderQuantity || item.beginAmount || item.moq || 0;
              if (spec && price > 0) pushSku(String(spec), Number(price), Number(moq) || 0, "", item.stock ?? item.canBookCount ?? null);
            }
          } catch (e) {}
          if (skus.length) break;
        }
      } catch (e) { logError(e, 'sku-global'); }
    }

    return skus;
  }

  // 商品起批门槛优先于单行，覆盖“台起批”等计量单位。
  const minimums = [...fullBody.matchAll(/(\d+)\s*(?:台|件|个|套|只|双|箱)\s*(?:起批|起订)/g)];
  if (minimums.length) moq_text += ' ' + minimums.map(m => m[0]).join(' ');
  const unitAttributes = [...(document.body.innerText || "").matchAll(/(?:品牌|内存|商品类型|网络接口|电池容量|处理器|运行内存)\s*[:：]?\s*([^\n]{1,40})/g)]
    .slice(0, 10).map(m => m[0].replace(/\s+/g, '')).join(' ');
  const skus = extractSkus();
  // 仅检查当前报价区域，不把推荐商品或平台优惠券当作目标行价格。
  const offerZone = fullBody.slice(Math.max(0, fullBody.search(/\d+\s*(?:台|件|个|套|只|双|箱)\s*(?:起批|起订)/) - 85))
    .split(/立即下单|加采购车|商品评价/)[0].slice(0, 550);
  // 懒加载或选择规格后，当前收货地址的运费优先于页面其他位置的包邮宣传。
  // 顶部可能另有“商品评价”导航。按实际起批点往后定位物流，等待延迟报价。
  function delivery() {
    const live = (document.body.innerText || document.body.textContent || '').replace(/\s+/g, ' ');
    const at = live.search(/\d+\s*(?:台|件|个|套|只|双|箱)\s*(?:起批|起订)/);
    if (at < 0) return '';
    return live.slice(at, at + 850).split(/立即下单|加采购车|商品评价|退货包运费/)[0];
  }
  const fee = /送至.{0,150}?运费\s*[¥￥]\s*(\d+(?:\.\d+)?)(起)?/;
  if (!freight_text && /送至/.test(delivery()) && !fee.test(delivery())) {
    await waitForField(() => fee.test(delivery()), 850, 100);
  }
  const zone = delivery();
  const shipping = zone.match(fee);
  if (shipping?.[2]) debug.freight_lower_bound = true;
  if (skus.length === 1 && /^库存\s*\d+$/.test(skus[0].spec)) {
    const model = fullBody.slice(Math.max(0, fullBody.search(/\d+件起批/)), fullBody.indexOf("立即下单")).match(/(?:订货号|规格)\s*[:：]\s*([^\s¥￥]{2,50})/);
    if (model) skus[0].spec = model[1];
  }
  if (shipping) freight_text = '运费' + shipping[1] + '元';
  debug.freight_missing = !freight_text;
  const conditional = /新人价|新人专享价|首单价|首购价|券后价|限时价|会员价|老客价|拿样价|样品价|补贴价|活动价/.test(offerZone.replace(/\d+天老客价/g, ''));
  if (conditional) {
    debug.conditional_price = true;
    for (const sku of skus) sku.stock = 0;
  }
  debug.sku_count = skus.length;
  if (!debug.sku_strategy) debug.sku_strategy = skus.length ? 'sku-extracted' : '';

  // ===================== 描述与图片（为 Ozon 上架/AI 改图提供素材） =====================
  // 提取详情页完整 HTML（用于后续 AI 翻译/优化描述）。
  const descriptionHtmlEl =
    document.querySelector('.detail-content') ||
    document.querySelector('.offer-detail-content') ||
    document.querySelector('[class*="detail-desc"]') ||
    document.querySelector('[class*="product-detail"]') ||
    document.querySelector('.main-detail');
  const description_html = descriptionHtmlEl ? descriptionHtmlEl.innerHTML : '';

  /**
   * 提取详情页所有商品图片（主图 + 详情图 + SKU 图），去重后返回 URL 数组。
   * 主图/附图优先使用规范化后的有效商品图；详情图只做协议与扩展名基础过滤。
   */
  function extractAllImages(doc) {
    const urls = new Set();
    const add = (raw) => {
      const u = normalizeImageUrl(raw);
      if (!u) return;
      // 去掉常见缩放后缀，尽量取原图。
      const clean = u.replace(/\.(\d+x\d+|\d+)_\d+\.(jpg|jpeg|png|webp|gif)/i, '.$2');
      if (isValidProductImage(clean) || /^https?:\/\/.*\.(jpg|jpeg|png|webp|gif)(\?.*)?$/i.test(clean)) {
        urls.add(clean);
      }
    };
    // 主图 / 附图 / gallery 图
    doc.querySelectorAll('.gallery-image, .detail-gallery img, .image-list img, .vertical-img img, .main-image img, [class*="gallery"] img, [data-spm="offerImage"] img, [data-spm="mainImage"] img').forEach((img) => {
      add(img.getAttribute('data-src') || img.getAttribute('data-lazy-src') || img.src);
    });
    // 详情描述图
    doc.querySelectorAll('.detail-content img, .offer-detail-content img, [class*="detail-desc"] img, [class*="product-detail"] img, .description img, .offer-img-desc img').forEach((img) => {
      add(img.getAttribute('data-src') || img.getAttribute('data-lazy-src') || img.src);
    });
    return Array.from(urls);
  }

  /**
   * 提取 SKU 图与规格图，作为 AI 生成差异化图片的参考素材。
   */
  function extractReferenceImages(doc) {
    const urls = new Set();
    const add = (raw) => {
      const u = normalizeImageUrl(raw);
      if (!u) return;
      const clean = u.replace(/\.(\d+x\d+|\d+)_\d+\.(jpg|jpeg|png|webp|gif)/i, '.$2');
      if (isValidProductImage(clean)) urls.add(clean);
    };
    doc.querySelectorAll('.sku-item img, .sku-prop img, [class*="sku"] img, [class*="prop"] img, [data-spm="pdp-sku-property"] img, [class*="color"] img, [class*="spec"] img').forEach((img) => {
      add(img.getAttribute('data-src') || img.getAttribute('data-lazy-src') || img.src);
    });
    return Array.from(urls);
  }

  const allImages = extractAllImages(document);
  const referenceImages = extractReferenceImages(document);

  // 尺寸文本合法性校验：剔除数字 / 分隔符 / 尺寸相关词与单位 / 标点后，若仍残留字母
  // （如「ML-L914ABC，ML-L860ABC 尺寸」中的型号代号），说明该文本并非真实尺寸，返回 false。
  // 合法尺寸（如「7x7x33cm」「30*20*10」）剔除后无残留字母，正常放行。
  function isValidDimensionText(text) {
    if (!text) return false;
    const residue = String(text).replace(
      /尺寸|规格|长宽高|包装尺寸|产品尺寸|外形尺寸|体积|长|宽|高|约|cm|厘米|毫米|mm|m|米|size|dimension|[\d.,\sxX×*+()（）:：\-，,。.\/]/gi,
      ''
    );
    return residue.trim().length === 0;
  }

  // 收集调试用的原始文本
  if (weight_text) debug.raw_weight_texts.push(weight_text);
  if (dims_text) debug.raw_dims_texts.push(dims_text);
  if (moq_text) debug.raw_moq_texts.push(moq_text);
  if (shipping_time_text) debug.raw_shipping_time_texts = [shipping_time_text];

  // 尺寸文本若实为型号代号（剔除后残留字母），清空并告警，回落到缺值由后端用 Ozon
  // 数据回填；否则会把「ML-L914ABC」这类误当尺寸，触发相关性尺寸量级误杀（2026-11-12 修复）。
  if (dims_text && !isValidDimensionText(dims_text)) {
    console.warn('[1688详情][调试] 尺寸文本实为型号代号，已丢弃:', dims_text);
    dims_text = '';
  }

  resolve({
    spec: spec,
    image: image,
    images: images,
    description: description,
    unit_attributes: unitAttributes,
    link: location.href,
    price_text: conditional || !skus.length && (debug.unbound_tiers || document.querySelector('.expand-view-item')) ? '' : price_text,
    monthly_sales_text: monthly_sales_text,
    stock_text: stock_text,
    moq_text: moq_text,
    freight_text: freight_text,
    weight_text: weight_text,
    dims_text: dims_text,
    shipping_time_text: shipping_time_text,
    description_html: description_html,
    images: allImages.slice(0, 15),
    reference_images: referenceImages.slice(0, 20),
    skus: skus,
    debug: debug
  });
})})()
