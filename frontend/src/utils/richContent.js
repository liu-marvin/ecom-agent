/**
 * Ozon 富描述统一解析。
 *
 * 采集侧（ozon_pdp_struct.js）会往 collected_products.rich_description 落两种形态：
 *   1. 原生富块：{content:[{blocks:[{img:{src}}],type:'roll',widgetName:'raShowcase'}],version:0.3}
 *   2. 纯图兜底：{kind:'images',images:[...],html:'...'}
 * 此前前端只认形态 2，于是「描述越丰富（原生图文块）的商品，界面越空」：
 * 「JSON 富内容」为空、「采集描述」也看不到富文本图（sku 5668052528 事故）。
 *
 * 本模块与后端 listing_draft_service/rich_content.rs 的派生口径保持一致：
 * 原生富块直传，纯图型拼成 raShowcase/roll 图片块；不臆造文字块结构。
 *
 * ★ 2026-11-08 事故加固：原生富块「原样直传」曾把别的商品的文案、站外文档链接
 *   （fast-fix.ru/...?doc_id=...）、非 Ozon CDN 热链图片一起带进商品卡片，导致 Ozon
 *   「质量监督 → 商品详情」批量封锁。这里在派生入口就做同源净化，后端
 *   `pre_publish_guard` 再兜底一次，保证送进 /v3/product/import 的富内容干净。
 */

const MAX_IMAGES = 30;
const RICH_VERSION = 0.3;

// ── Ozon 内容审核红线常量（与后端 pre_publish_guard.rs 保持一致）──
const OZON_MEDIA_HOST_RE =
  /(?:^|\.)(?:ozone\.ru|ozon\.ru|ozon\.com|ozon\.kz|ozon\.by|ozonstatic\.(?:com|cn|ru)|ozonusercontent\.(?:com|ru))$/i;
const BAD_MEDIA_RE =
  /fast-fix\.|bit\.ly|tinyurl|doc_id=|file_id=|\/docs\/|download=|\.(?:pdf|docx?|xlsx?|zip|rar|7z|exe|apk|dmg)(?:[?#]|$)/i;
const URL_PATTERN = /(?:https?:\/\/|www\.)[^\s<>"'`)\]}\uFF0C\u3002\uFF1B\u3001]+/;
const RICH_MEDIA_KEYS = new Set([
  'src',
  'srcMobile',
  'src_mobile',
  'imgLink',
  'image',
  'poster',
  'cover',
]);
const BLOCK_ARRAY_KEYS = new Set(['blocks', 'content', 'items']);

/** 取 URL 的 host（容错，不依赖 URL 构造器的严格解析）。 */
function hostOf(url) {
  const m = /^https?:\/\/([^/?#]+)/i.exec(String(url || '').trim());
  return m ? m[1].replace(/^.*@/, '').split(':')[0].toLowerCase() : '';
}

/** 富内容图片是否来自 Ozon 自有 CDN（Ozon 详情不接受站外热链图）。 */
export function isOzonMediaUrl(url) {
  const host = hostOf(url);
  return !!host && OZON_MEDIA_HOST_RE.test(host);
}

/** 明显不是「可下载图片」的链接：文档站、短链、下载类 URL。 */
function isSafeMediaUrl(url) {
  return /^https?:/i.test(url) && !BAD_MEDIA_RE.test(url);
}

/** 剥离正文里的 URL 文本（含裸 www.）。 */
export function stripUrlsFromText(text) {
  if (!text || typeof text !== 'string') return { text: text || '', removed: 0 };
  const re = new RegExp(URL_PATTERN.source, 'gi');
  const matches = text.match(re);
  const cleaned = text
    .replace(new RegExp(URL_PATTERN.source, 'gi'), '')
    .replace(/[ \t]{2,}/g, ' ')
    .trim();
  return { text: cleaned, removed: matches ? matches.length : 0 };
}

/** 富内容块里的图片被清空后，整块留着会变成空白图位，应删除。 */
function hasEmptyImg(item) {
  if (!item || typeof item !== 'object') return false;
  const img = item.img;
  if (typeof img === 'string') return !img;
  if (img && typeof img === 'object') {
    return typeof img.src === 'string' && !img.src;
  }
  return item.type === 'image' && typeof item.image === 'string' && !item.image;
}

/**
 * 递归净化富内容 JSON：剥离正文 URL、清空非 Ozon CDN 图片与站外 imgLink、删除空图块。
 * 不修改入参，返回 { value, report }。
 */
export function sanitizeRichJson(input) {
  const report = { removedUrlText: 0, removedMedia: 0, removedBlocks: 0 };
  const clone = JSON.parse(JSON.stringify(input));

  const walk = (node, key) => {
    if (!node || typeof node !== 'object') return;
    if (Array.isArray(node)) {
      for (const child of node) walk(child, key);
      if (BLOCK_ARRAY_KEYS.has(key)) {
        const before = node.length;
        for (let i = node.length - 1; i >= 0; i -= 1) {
          if (hasEmptyImg(node[i])) node.splice(i, 1);
        }
        report.removedBlocks += before - node.length;
      }
      return;
    }
    for (const [k, v] of Object.entries(node)) {
      if (typeof v === 'string') {
        if (RICH_MEDIA_KEYS.has(k)) {
          const t = v.trim();
          // 空 imgLink / src 是合法缺省值，不计数也不改。
          if (t && !(isSafeMediaUrl(t) && isOzonMediaUrl(t))) {
            node[k] = '';
            report.removedMedia += 1;
          }
          continue;
        }
        const r = stripUrlsFromText(v);
        if (r.removed) {
          node[k] = r.text;
          report.removedUrlText += r.removed;
        }
        continue;
      }
      walk(v, k);
    }
  };

  walk(clone, null);
  return { value: clone, report };
}

/**
 * 给编辑器用的即时审计：统计一份富内容文本里的站外链接与非 Ozon CDN 图片数。
 * 只用于提示，实际拦截由后端 update / build_ozon_items 完成。
 */
export function auditRichContentText(raw) {
  const text = typeof raw === 'string' ? raw : JSON.stringify(raw || {});
  const urls = text.match(new RegExp(URL_PATTERN.source, 'gi')) || [];
  let externalLinks = 0;
  let foreignImages = 0;
  for (const rawUrl of urls) {
    const url = rawUrl.replace(/[",}\]]+$/, '');
    // Ozon 自有域名一律合规：`ir-20.ozonstatic.cn`（中国区多媒体 CDN）、
    // `cdn1.ozone.ru`、`ozonstatic.com` 等在商品详情里被大量使用，
    // 既不是站外链接也不是外来图，不能报成风险。
    if (isOzonMediaUrl(url)) continue;
    const isImage =
      /\.(?:jpe?g|png|webp|gif|avif)(?:[?#]|$)/i.test(url) ||
      /\/s3\/|\/multimedia|\/images\//i.test(url);
    if (isImage) {
      foreignImages += 1;
    } else {
      externalLinks += 1;
    }
  }
  return { externalLinks, foreignImages };
}

/** 采集列可能是 JSON 字符串，也可能是已解析对象，两种都要认。 */
function parseRich(raw) {
  if (!raw) return null;
  if (typeof raw === 'string') {
    try {
      return JSON.parse(raw);
    } catch (e) {
      return null;
    }
  }
  return raw && typeof raw === 'object' ? raw : null;
}

/** 收集图片 URL：去空、按去查询串后的地址去重、限量，保持页面顺序。 */
function pushUrl(src, out, seen) {
  if (typeof src !== 'string' || out.length >= MAX_IMAGES) return;
  const url = src.trim();
  if (!isSafeMediaUrl(url)) return;
  const key = url.split('?')[0].toLowerCase();
  if (!key || seen.has(key)) return;
  seen.add(key);
  out.push(url);
}

/** 递归收集原生富块里的图片（img 可能是字符串，也可能是 {src,srcMobile} 对象）。 */
function collectBlockImages(node, out, seen) {
  if (!node || typeof node !== 'object') return;
  let src = '';
  if (typeof node.img === 'string') src = node.img;
  else if (node.img && typeof node.img === 'object') src = node.img.src || node.img.url || '';
  if (typeof node.src === 'string' && node.src) src = node.src;
  pushUrl(src, out, seen);
  for (const key of ['blocks', 'content', 'items']) {
    if (Array.isArray(node[key])) {
      for (const child of node[key]) collectBlockImages(child, out, seen);
    }
  }
}

/** 富描述里的全部描述图，供「采集描述」tab 预览。 */
export function collectedRichImages(raw) {
  const desc = parseRich(raw);
  if (!desc) return [];
  const out = [];
  const seen = new Set();
  if (Array.isArray(desc)) {
    for (const item of desc) pushUrl(item, out, seen);
  } else if (Array.isArray(desc.images)) {
    for (const item of desc.images) {
      pushUrl(typeof item === 'string' ? item : item && (item.src || item.url), out, seen);
    }
  }
  if (Array.isArray(desc.content)) {
    for (const block of desc.content) collectBlockImages(block, out, seen);
  }
  return out;
}

/** 后端 get_one 可能已注入 rich_content（对象或字符串），已有值优先且不改写。 */
function existingRichContent(value) {
  if (typeof value === 'string') {
    const trimmed = value.trim();
    return trimmed && trimmed !== '[]' && trimmed !== '{}' ? value : '';
  }
  if (Array.isArray(value)) return value.length ? JSON.stringify(value, null, 2) : '';
  if (value && typeof value === 'object') {
    return Object.keys(value).length ? JSON.stringify(value, null, 2) : '';
  }
  return '';
}

/** 纯图型描述拼成 Ozon 原生 roll 图片块（字段对齐页面下发的真实富内容）。 */
function imageRoll(images) {
  return {
    content: [
      {
        blocks: images.map((src) => ({
          img: {
            alt: '',
            position: 'width_full',
            positionMobile: 'width_full',
            src,
            srcMobile: src,
          },
          imgLink: '',
        })),
        type: 'roll',
        widgetName: 'raShowcase',
      },
    ],
    version: RICH_VERSION,
  };
}

/**
 * 从采集商品派生「JSON 富内容」文本框的值；无可用富内容返回空串。
 * 优先级：后端注入的 rich_content > 原生富块 > 纯图兜底。
 * 派生结果统一过 sanitizeRichJson，避免把竞品的脏内容带进自己的卡片。
 */
export function deriveRichContent(product) {
  if (!product) return '';
  const existing = existingRichContent(product.rich_content);
  if (existing) return existing;
  const desc = parseRich(product.rich_description || product.description_images);
  if (!desc) return '';
  if (Array.isArray(desc.content) && desc.content.length) {
    const safe = sanitizeRichJson({
      content: desc.content,
      version: desc.version ?? RICH_VERSION,
    });
    return JSON.stringify(safe.value, null, 2);
  }
  const images = collectedRichImages(desc);
  if (!images.length) return '';
  return JSON.stringify(sanitizeRichJson(imageRoll(images)).value, null, 2);
}
