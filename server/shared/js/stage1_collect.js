
(() => {
  // 数值解析：只取文本里的「第一个数字」，绝不做多段数字拼接。
  // 旧实现 `parseFloat(s.replace(/[^\d.,]/g,''))` 会把 "₽230 ≈ ¥18.86"（月销售额 卢布≈人民币）
  // 拼成 23018.86，于是毛子 ERP 面板的月销售额被当成商品售价入库（线上事故）。
  function num(s) {
    if (s === null || s === undefined) return 0;
    const t = String(s).replace(/[\u00a0\u202f\u2009]/g, ' ');
    const m = t.match(/\d[\d\s]*(?:[.,]\d{1,2})?/);
    if (!m) return 0;
    let raw = m[0].replace(/\s/g, '');
    if (/,\d{1,2}$/.test(raw)) raw = raw.replace(',', '.');
    else raw = raw.replace(/,/g, '');
    const n = parseFloat(raw);
    return isFinite(n) ? n : 0;
  }
  const container = document.querySelector('#contentScrollPaginator') || document.body;
  const anchors = Array.from(container.querySelectorAll('a[href*="/product/"]'));
  const seen = new Set();
  const out = [];

  // 毛子 ERP 插件面板节点判定：插件把面板注入在卡片内部，面板文案
  // （"月销售额 ₽7553.7 ≈ ¥619.4"、"月销量 6" 等）与真实商品信息混在同一 tile 里。
  // 任何从卡片抽取的字段都必须先排除这些节点，否则会把运营指标当成商品属性。
  function inMaoziPanel(el) {
    return !!(el && el.closest && el.closest('[id^="mz-insertion-"], [data-mz-widget]'));
  }

  // 提取容器内所有可见文本节点（去重、去空；跳过 ERP 插件面板）。
  function collectTexts(el) {
    const texts = [];
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT, null, false);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (inMaoziPanel(node.parentElement)) continue;
      const t = node.textContent.trim();
      if (t) texts.push(t);
    }
  return texts;
}

// 判断一段文本是否「像商品标题」：用于列表卡片标题抽取与兜底过滤。
// 拒绝：过短、含价格符号、纯尺寸（如 "600 x 400 x 100mm"）、纯数字、UI 文案；
// 要求至少含 3 个字母（西里尔 / 拉丁 / 汉字）——Ozon 真实标题必然满足。
// 这样可彻底杜绝无意义的尺寸串 / 数字被当成标题入库。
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

// 从单个列表卡片抽取标题：优先 tsBody 排版元素（Ozon 标题实测所在，见
// scripts/parse_ozon_puppeteer.js 与测试 fixture），否则退到全卡文本里最长的一条像标题的文本。
// 两者都拿不到有效标题时返回空串，由上层丢弃该卡片（不把垃圾当标题）。
function pickTileTitle(tile, tileTexts) {
  var titleEls = tile.querySelectorAll('[class*="tsBody"]');
  var best = '';
  for (var i = 0; i < titleEls.length; i++) {
    var t = (titleEls[i].textContent || '').replace(/\s+/g, ' ').trim();
    if (isTitleLike(t) && t.length > best.length) best = t;
  }
  if (best) return best;
  var texts = (tileTexts || []).filter(isTitleLike);
  if (texts.length) {
    texts.sort(function (a, b) { return b.length - a.length; });
    return texts[0];
  }
  return '';
}

// 从卡片文案推断商品发货区域（供中国跨境准入过滤与前端徽章）。
// 优先级：明确的中国/俄罗斯/其他国家文案 > 未知。返回 {delivery_scope, origin_country, delivery_text}。
function extractDeliveryInfo(texts) {
  const text = (texts || []).join(' ').replace(/\u00a0/g, ' ').toLowerCase();
  // 中国跨境直邮：明确出现「中国 / Китай / China」且与发货相关。
  const cn = text.match(/из\s+китая|доставка\s+из\s+китая|из\s+китая\s+direct|china|китай/);
  // 俄罗斯本土：本地仓 / 次日达 / Ozon 仓，且无中国字样。
  const ru = text.match(/со\s+склада|с\s+склада|склад\s+ozon|в\s+наличии|сегодня|завтра|local/);
  // 其他境外国家（土耳其/白俄罗斯/哈萨克/阿联酋等）。
  const other = text.match(/турц\w*|беларус\w*|казахстан|оаэ|дубай|из\s+европы|из\s+сша|из\s+турции/);
  let scope = 'unknown';
  let origin = '';
  if (cn) {
    scope = 'cross_border_cn';
    origin = 'Китай';
  } else if (ru) {
    scope = 'local_ru';
    origin = 'Россия';
  } else if (other) {
    scope = 'cross_border_other';
    origin = other[0];
  }
  let delivery_text = '';
  const dm = (texts || []).find(function (t) {
    return /доставк|склад|из\s*\w+/i.test(t || '');
  });
  if (dm) delivery_text = dm.replace(/\s+/g, ' ').trim();
  return { delivery_scope: scope, origin_country: origin, delivery_text: delivery_text };
}

for (const a of anchors) {
    const href = a.href || '';
    const m = href.match(/\/product\/[^/]+-(\d+)/);
    const sku = m ? m[1] : null;
    if (!sku || seen.has(sku)) continue;

    // 卡片容器：优先 .tile-root；否则向上找 data-widget="tile" 或最大祖先 div。
    let tile = a.closest('.tile-root');
    if (!tile) tile = a.closest('[data-widget="tile"]');
    if (!tile) tile = a.closest('div[class*="tile"]');
    if (!tile) tile = a.parentElement;

    const tileTexts = collectTexts(tile);

    // 标题：从 Ozon 列表卡片的标题排版元素（tsBody 排版类）优先提取，再用全卡文本兜底。
    // 不再使用「最长文本」启发式——旧逻辑会把促销语、尺寸标签（如 "600 x 400 x 100mm"）、
    // 变体名、描述片段等误当成标题（线上已发生：采集箱出现纯尺寸文本作为标题）。
    // pickTileTitle 内部用 isTitleLike 守卫，确保标题至少含字母，杜绝尺寸串混入采集箱。
    // 兜底：EgoLite/新版 highlight 页的标题 DOM 可能与 tsBody 不同，导致严格守卫全部拒绝
    // （实测补充探针读到 16 条 SKU 但主探针 0 条）。此时用 tile 的链接文本或 SKU 兜底，
    // 宁可入库后标题不完美（可再经 AI 优化），也不能误杀整张卡片导致 0 采集。
    let title = pickTileTitle(tile, tileTexts);
    if (!title) {
      const linkText = (a.textContent || '').replace(/\s+/g, ' ').trim();
      if (isTitleLike(linkText)) title = linkText;
    }
    if (!title) {
      const tileText = (tile && (tile.innerText || tile.textContent) || '').replace(/\s+/g, ' ').trim();
      // 取卡片文本里最长的一条（不过 isTitleLike 守卫），作为最后兜底。
      const candidate = (tileTexts || []).slice().sort(function (x, y) { return y.length - x.length; })[0] || '';
      title = (candidate && candidate.length >= 4) ? candidate : (tileText.slice(0, 120) || ('商品 ' + sku));
    }
    if (!title) title = '商品 ' + sku;

    // 图片 URL 过滤（Bug 1 修复）：排除毛子 ERP 插件注入的 chrome-extension:// 图标，
    // 以及 data:/blob: 等非 Ozon CDN 资源，避免「采集图片」混入插件图标导致前端显示不全。
    // 仅保留：http/https 协议 + 命中 Ozon CDN 特征 + 图片扩展名或 /images/ 路径 + 非 UI 图标路径。
    function isValidOzonImageUrl(src) {
      if (!src || typeof src !== 'string' || src.length === 0) return false;
      const s = src.toLowerCase();
      // 仅允许 http/https 协议（排除 chrome-extension://、data:、blob: 等）
      if (!(s.startsWith('http://') || s.startsWith('https://'))) return false;
      // 必须命中 Ozon CDN 特征之一
      const hasCdn = s.includes('ozonstatic') || s.includes('ozon.ru') || s.includes('ozonusercontent') || s.includes('cdn');
      if (!hasCdn) return false;
      // 排除明显的 UI 图标 / 占位图路径
      const badTokens = ['icon', 'logo', 'favicon', 'sprite', 'placeholder', 'avatar', 'badge', 'banner', '.svg'];
      if (badTokens.some(t => s.includes(t))) return false;
      // 必须以常见图片扩展名结尾，或路径含 /images/
      const extOk = /\.(jpg|jpeg|png|webp|gif|avif)(\?|#|$)/i.test(s) || s.includes('/images/');
      if (!extOk) return false;
      return true;
    }

    const imgEls = Array.from(tile.querySelectorAll('img'));
    const allImgs = imgEls
      .map(i => i.src || i.getAttribute('data-src') || i.getAttribute('data-lazy-src') || '')
      .filter(Boolean);
    // 去重 + 过滤插件图标 + 最多取前 12 张；image 取第一张有效图。
    const seenImgs = new Set();
    const images = [];
    for (const u of allImgs) {
      if (seenImgs.has(u)) continue;
      if (!isValidOzonImageUrl(u)) continue;
      seenImgs.add(u);
      images.push(u);
      if (images.length >= 12) break;
    }
    const image = images.length > 0 ? images[0] : '';

    // —— 价格提取（G6/G7 修复）——
    // 线上事故复盘：
    //   1) 毛子 ERP 插件把面板注入在卡片内部，面板文案形如 "₽7553.7 ≈ ¥619.4"（月销售额
    //      卢布≈人民币）。旧 num() 把两段数字拼成 7553.7619 当成售价 → 采集价、竞品利润、
    //      定价全链路错。
    //   2) Ozon 现价常被拆成两个文本节点（"2 649" + "₽"），只嗅叶子节点里的 "₽" 会漏掉
    //      真价，于是卡片里唯一带 ₽ 的文字反而只剩面板那串换算文案。
    //   3) **币种不是固定的**：Ozon 按访问者地区展示价格，中国区会直接显示 "12,97 ¥"。
    //      上一版把 ¥ 当成「插件换算文案」整段丢弃，导致所有真实价格都采不到（采集价全 0）。
    //      正确做法：认 ₽/₸/¥/$/€ 任一币种，只把带 ≈ 的「A ≈ B」双币种文案当噪音，
    //      并把币种随结果返回，由 Rust 侧统一折算成卢布。
    // 策略：价格容器 → 渐变主价 → 全卡兜底；每一步都排除插件节点、单位价、≈ 换算文案。
    let price = 0, old_price = 0, price_currency = '';

    // 辅助函数：判断文本是否包含单位价格指示符（"1.71 ₽/г"）
    function hasUnitIndicator(text) {
      return /\/(шт|г|мл|кг|м|шт\.|грамм|литр)/i.test(text) ||
             /\s(грамм|литр|мл|кг)\b/i.test(text);
    }

    // 辅助函数：双币种换算文案（"₽7553.7 ≈ ¥619.4"）不是单一价格。
    // 注意：只认 ≈/~，不能把 ¥ 本身当噪音——页面可能整体就是人民币标价。
    function isConvertedText(text) {
      return /≈|~/.test(text || '');
    }

    // 价格币种识别（页面可能整体切到 CNY）。
    const CUR_RE = /[₽₸¥$€]/;
    function currencyOf(text) {
      const t = text || '';
      if (/₽/.test(t)) return 'RUB';
      if (/₸/.test(t)) return 'KZT';
      if (/¥/.test(t)) return 'CNY';
      if (/\$/.test(t)) return 'USD';
      if (/€/.test(t)) return 'EUR';
      return '';
    }

    // 「长得像价格」：纯数字（可含千分位空格/小数点）+ 可选币种符号。
    // 只用来挡掉标题里的型号数字（"Игрушка WX2316"）、"−81%"、"1 077 ед осталось" 之类，
    // 不能靠父容器有没有币种来判断——父容器可能同时包住标题和价格。
    function isPriceShaped(text) {
      const t = String(text || '').replace(/[\u00a0\u202f\u2009]/g, ' ').trim();
      return /^\d[\d\s.,]*\s*[₽₸¥$€]?$/.test(t);
    }

    // 辅助函数：把价格容器里的一串 span 数字收集出来（去重，过滤单位价噪音）。
    function collectBoxPrices(box) {
      const boxText = (box.textContent || '').replace(/\u00a0/g, ' ');
      if (isConvertedText(boxText)) return [];
      const boxHasCurrency = CUR_RE.test(boxText);
      const vals = [];
      for (const span of Array.from(box.querySelectorAll('span'))) {
        const raw = (span.textContent || '').replace(/\u00a0/g, ' ');
        if (!raw.trim() || !isPriceShaped(raw)) continue;
        if (!CUR_RE.test(raw) && !boxHasCurrency) continue;
        const n = num(raw);
        // 容器有单位价（₽/г、₽/шт）时，单位价数值通常远小于主价，靠取最小值规则天然吃亏
        if (n > 0 && n < 1000000 && vals.indexOf(n) < 0) vals.push(n);
      }
      if (!vals.length && boxHasCurrency) {
        const n = num(boxText);
        if (n > 0 && n < 1000000) vals.push(n);
      }
      return vals;
    }

    // 方法1：带渐变背景 / tsHeadline 的主价格元素（Ozon 现价特征）。
    // 币种符号可能在兄弟节点里，因此同时看自身文本与父容器文本。
    const mainPriceSpans = Array.from(
      tile.querySelectorAll('span[style*="background-image:linear-gradient"], .tsHeadline500Medium')
    ).filter(el => !inMaoziPanel(el));
    for (const span of mainPriceSpans) {
      const text = (span.textContent || '').replace(/\u00a0/g, ' ').trim();
      if (!text) continue;
      const parentText = (span.parentElement || span).textContent || '';
      if (isConvertedText(parentText) || hasUnitIndicator(parentText)) continue;
      if (!isPriceShaped(text)) continue;
      const cur = currencyOf(text) || currencyOf(parentText);
      if (!cur) continue;
      const n = num(text);
      if (n > 0 && n < 1000000) {
        price = n;
        price_currency = cur;
        break;
      }
    }

    // 方法2：价格容器（Ozon 类名带构建 hash，如 c35_5_0-a0 / c35_6_0-a0，不能写死）。
    if (price <= 0) {
      const priceBoxes = Array.from(tile.querySelectorAll('[class*="c35_"][class*="-a0"]'))
        .filter(el => !inMaoziPanel(el));
      for (const box of priceBoxes) {
        const vals = collectBoxPrices(box);
        if (!vals.length) continue;
        vals.sort((a, b) => a - b);
        price = vals[0];
        old_price = vals.length >= 2 ? vals[vals.length - 1] : 0;
        price_currency = currencyOf((box.textContent || '').replace(/\u00a0/g, ' '));
        break;
      }
    }

    // 方法3：全卡兜底 —— 逐文本节点判定。币种符号常被拆到兄弟节点，所以逐层上溯找币种；
    // 但遇到「A ≈ B」双币种文案就立即停止上溯，否则会借插件面板的 ¥ 把无关数字当成价格。
    if (price <= 0) {
      const nums = [];
      let fallbackCur = '';
      const walker = document.createTreeWalker(tile, NodeFilter.SHOW_TEXT, null, false);
      while (walker.nextNode()) {
        const node = walker.currentNode;
        const raw = (node.textContent || '').replace(/\u00a0/g, ' ').trim();
        if (!raw) continue;
        const el = node.parentElement;
        if (!el || inMaoziPanel(el)) continue;
        if (hasUnitIndicator(raw) || !isPriceShaped(raw)) continue;
        let cur = currencyOf(raw);
        let host = el;
        for (let depth = 0; !cur && depth < 6 && host && host !== tile; depth++) {
          host = host.parentElement;
          if (!host) break;
          const ctx = (host.textContent || '').replace(/\u00a0/g, ' ');
          if (isConvertedText(ctx) || ctx.length > 120) break;
          cur = currencyOf(ctx);
        }
        if (!cur) continue;
        const n = num(raw);
        if (n > 0 && n < 1000000 && nums.indexOf(n) < 0) {
          nums.push(n);
          if (!fallbackCur) fallbackCur = cur;
        }
      }
      nums.sort((a, b) => a - b);
      if (nums.length) {
        price = nums[0];
        old_price = nums.length >= 2 ? nums[nums.length - 1] : 0;
        price_currency = fallbackCur;
      }
    }

    // 业务约束：划线价必须严格高于现价，否则视为没采到。
    if (old_price > 0 && old_price <= price) old_price = 0;

    // 评分 & 评价数：在整卡文本中搜索。
    //
    // ⚠️ 线上事故（2026-11-08 实测 SKU 3740778074）：Ozon 卡片文本是
    //   "… 4.8 496 отзывов"
    // 旧正则 /(\d[\d\s]*)\s*отзыв/ 从「8」开始吞空格吃到「496」，把评分的小数位
    // 并进了评价数 → 入库 8496（真实 496）。同批判还有 913469 / 929856 等同类脏值
    // （评分 x + 真实评价数 N 拼成 xN）。
    // 修法：先把「评分 token」（1.0~5.0，含逗号写法 "4,8"）整段剔除，再匹配评价数。
    let rating = 0, review_count = 0;
    const allText = tileTexts.join(' ');
    const RATING_RE = /\b([1-5][.,]\d)\b/g;
    const rt = allText.match(RATING_RE);
    if (rt && rt.length) rating = parseFloat(rt[0].replace(',', '.'));
    const textNoRating = allText.replace(/\b[1-5][.,]\d\b/g, ' ');
    const rc = textNoRating.match(/(\d[\d\s]{0,15}?)\s*отзыв/);
    if (rc) review_count = parseInt(rc[1].replace(/[\s\u00a0]/g, ''), 10);

    const hasCarousel =
      !!tile.querySelector('.swiper-pagination, .swiper-pagination-bullet') ||
      Array.from(tile.querySelectorAll('[aria-label]')).some(e => /slide|слайд/i.test(e.getAttribute('aria-label') || '')) ||
      !!tile.querySelector('[class*="carousel"], [class*="gallery"]');
    seen.add(sku);
    const delivery = extractDeliveryInfo(tileTexts);
    out.push({
      sku: Number(sku),
      title: title,
      url: href.indexOf('http') === 0 ? href : ('https://www.ozon.ru' + href),
      image_url: image,
      images: images,
      price: price || 0,
      old_price: old_price || 0,
      // 页面展示币种（Ozon 按地区显示 ₽ / ¥ / $ ...）；Rust 侧据此折算成卢布。
      price_currency: price_currency || '',
      rating: rating,
      review_count: review_count,
      seo_url: href,
      has_list_carousel: hasCarousel,
      delivery_scope: delivery.delivery_scope,
      origin_country: delivery.origin_country,
      delivery_text: delivery.delivery_text
    });
  }
  return out;
})()
