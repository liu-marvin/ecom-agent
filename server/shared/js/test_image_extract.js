// 1688 主图提取离线测试：用 jsdom 加载本地保存的详情页 HTML，验证策略能否命中第一张主图。
// 同时包含多组合成样本，覆盖 og:image、data-src 懒加载、背景图、JSON-LD、全局变量等结构。
const fs = require('fs');
const { JSDOM } = require('jsdom');

// ========== 与 extract_detail.js 保持一致的图片提取核心逻辑 ==========
function isValidProductImage(url) {
  if (!url || typeof url !== 'string') return false;
  const lower = url.toLowerCase();
  if (lower.includes('.svg')) return false;
  if (lower.includes('tps-')) return false;
  if (lower.includes('1x1') || lower.includes('pixel') || lower.includes('blank') || lower.includes('placeholder')) return false;
  if (url.startsWith('data:')) return false;
  if (/\.(alicdn|tbcdn)\.com.*icon/i.test(url)) return false;
  if (!url.startsWith('http://') && !url.startsWith('https://') && !url.startsWith('//')) return false;
  if (!/\.(jpg|jpeg|png|webp|gif|bmp)(\?.*)?$/i.test(url)) return false;
  return true;
}

function normalizeImageUrl(url) {
  if (!url || typeof url !== 'string') return '';
  let u = url.trim();
  if (u.startsWith('//')) u = 'https:' + u;
  return u;
}

function getBestSrcset(srcset) {
  if (!srcset) return '';
  const candidates = srcset.split(',').map(s => s.trim()).filter(Boolean);
  if (candidates.length === 0) return '';
  let best = '', maxSize = 0;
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

function extractImageFromElement(el) {
  if (!el) return '';
  const src = el.getAttribute('data-src') || el.getAttribute('data-lazy-src') || el.getAttribute('src') || '';
  if (isValidProductImage(src)) return normalizeImageUrl(src);
  const srcset = el.getAttribute('srcset') || '';
  const best = getBestSrcset(srcset);
  if (best) return best;
  try {
    const style = el.ownerDocument.defaultView.getComputedStyle(el);
    const bg = style.backgroundImage || el.style.backgroundImage || '';
    const m = bg.match(/url\(["']?(.*?)["']?\)/);
    if (m && m[1]) {
      const bgUrl = normalizeImageUrl(m[1]);
      if (isValidProductImage(bgUrl)) return bgUrl;
    }
  } catch (e) {}
  return '';
}

function extractImage(document, window) {
  let image = '';
  let strategy = 'none';
  const candidates = [];

  function recordCandidate(url, source) {
    if (url && candidates.length < 20) {
      candidates.push({ url: String(url).slice(0, 300), source, valid: isValidProductImage(url) });
    }
  }

  const imgSelectors = [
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
    '.main-image',
    '.detail-gallery',
    '[class*="gallery"]',
    '[class*="mainImage"]'
  ];

  // 策略0：og:image
  const ogImage = document.querySelector('meta[property="og:image"]');
  if (!image && ogImage) {
    const ogUrl = normalizeImageUrl(ogImage.getAttribute('content') || '');
    recordCandidate(ogUrl, 'og:image');
    if (isValidProductImage(ogUrl)) {
      image = ogUrl;
      strategy = 'og:image';
    }
  }

  // 策略1：选择器遍历
  if (!image) {
    for (const s of imgSelectors) {
      const els = Array.from(document.querySelectorAll(s));
      for (const el of els) {
        const candidate = extractImageFromElement(el);
        if (candidate) recordCandidate(candidate, `selector:${s}`);
        if (candidate && !image) {
          image = candidate;
          strategy = `selector:${s}`;
          break;
        }
      }
      if (image) break;
    }
  }

  // 策略2：全局变量
  if (!image) {
    const globalVars = [
      window.__INITIAL_STATE__, window.__GLOBAL_DATA__, window.g_data, window.iDetailData,
      window.offerDetails, window.__OFFER_DETAILS__, window._OFFER_DETAILS_, window.__OFFER_DATA__,
      window._DATA_, window._INITDATA_, window.__INIT_DATA__, window.initialState,
      window.detailData, window.offerData
    ].filter(Boolean);
    for (const g of globalVars) {
      const json = JSON.stringify(g);
      if (json.length < 50 || json.length > 1000000) continue;
      const imgPatterns = [
        /https?:\/\/[a-z0-9]+\.alicdn\.com\/[^\s"\\]+?\.(?:jpg|jpeg|png|webp|gif)/gi,
        /\/\/[a-z0-9]+\.alicdn\.com\/[^\s"\\]+?\.(?:jpg|jpeg|png|webp|gif)/gi
      ];
      let found = [];
      for (const re of imgPatterns) found = found.concat(json.match(re) || []);
      if (found.length > 0) {
        const validImgs = found.map(normalizeImageUrl).filter(isValidProductImage).filter((v, i, a) => a.indexOf(v) === i);
        if (validImgs.length > 0) {
          image = validImgs[0];
          strategy = 'global-data-img';
          validImgs.slice(0, 5).forEach(u => recordCandidate(u, 'global-data-img'));
          break;
        }
      }
    }
  }

  // 策略3：最大图片
  if (!image) {
    const allImgs = Array.from(document.querySelectorAll('img'));
    let bestImg = '', bestArea = 0;
    for (const img of allImgs) {
      const candidate = extractImageFromElement(img);
      if (!candidate) continue;
      const width = img.naturalWidth || img.width || 0;
      const height = img.naturalHeight || img.height || 0;
      const area = width * height;
      if (width >= 100 && height >= 100 && area > bestArea) {
        bestArea = area;
        bestImg = candidate;
      }
    }
    if (!bestImg) {
      const bgEls = Array.from(document.querySelectorAll('div, span, a, li'));
      for (const el of bgEls) {
        const candidate = extractImageFromElement(el);
        if (candidate) { bestImg = candidate; break; }
      }
    }
    if (bestImg) {
      image = bestImg;
      strategy = 'largest-valid-img';
    }
  }

  // 策略4：JSON-LD
  if (!image) {
    const ldScripts = Array.from(document.querySelectorAll('script[type="application/ld+json"]'));
    for (const sc of ldScripts) {
      const text = sc.textContent || '';
      const m = text.match(/"image"\s*:\s*"(https?:\/\/[^"]+)"/);
      if (m && m[1]) {
        const candidate = normalizeImageUrl(m[1]);
        recordCandidate(candidate, 'json-ld');
        if (isValidProductImage(candidate)) {
          image = candidate;
          strategy = 'json-ld';
          break;
        }
      }
    }
  }

  return { image, strategy, candidates };
}

// ========== 真实样本测试 ==========
function testRealSample() {
  const htmlPath = '/Users/marvin/Downloads/鸡蛋收纳盒滚动冰箱侧门放鸡蛋架托厨房用保鲜自动滑梯式滚蛋神器 - 阿里巴巴.html';
  if (!fs.existsSync(htmlPath)) {
    console.error('HTML 文件不存在:', htmlPath);
    return { ok: false, name: '真实1688详情页样本', reason: '文件不存在' };
  }
  const html = fs.readFileSync(htmlPath, 'utf8');
  const dom = new JSDOM(html, { runScripts: 'dangerously', resources: 'usable', url: 'https://detail.1688.com/offer/12345.html' });
  const { document, window } = dom.window;
  const { image, strategy, candidates } = extractImage(document, window);
  const ok = isValidProductImage(image);
  console.log(`\n[真实样本] ${ok ? '通过' : '失败'}`);
  console.log('  主图:', image || '(空)');
  console.log('  策略:', strategy);
  console.log('  候选数:', candidates.length);
  return { ok, name: '真实1688详情页样本', image, strategy };
}

// ========== 合成样本测试（覆盖多种页面结构） ==========
function makeDom(htmlBody, extraScript = '') {
  const html = `<!DOCTYPE html><html><head><meta charset="utf-8">${extraScript}</head><body>${htmlBody}</body></html>`;
  const dom = new JSDOM(html, { url: 'https://detail.1688.com/offer/12345.html', runScripts: 'outside-only' });
  return dom.window;
}

function testSyntheticSamples() {
  const cases = [
    {
      name: 'og:image 元标签',
      expected: 'og:image',
      body: '<meta property="og:image" content="https://cbu01.alicdn.com/img/ibank/O1CN01A_main.jpg">',
    },
    {
      name: 'data-src 懒加载主图',
      expected: 'selector',
      body: '<div data-spm="offerImage"><img data-src="https://cbu01.alicdn.com/img/ibank/O1CN01B_lazy.jpg" src="https://cbu01.alicdn.com/img/ibank/tps-1-1.jpg"></div>',
    },
    {
      name: 'srcset 多尺寸主图',
      expected: 'selector',
      body: '<div class="detail-gallery"><img srcset="https://cbu01.alicdn.com/img/ibank/O1CN01C_small.jpg 200w, https://cbu01.alicdn.com/img/ibank/O1CN01C_large.jpg 800w"></div>',
    },
    {
      name: 'div 背景图主图',
      expected: 'selector',
      body: '<div class="main-image" style="background-image:url(https://cbu01.alicdn.com/img/ibank/O1CN01D_bg.jpg)"></div>',
    },
    {
      name: 'JSON-LD 结构化数据',
      expected: 'json-ld',
      body: '<script type="application/ld+json">{"image":"https://cbu01.alicdn.com/img/ibank/O1CN01E_ld.jpg"}</script>',
    },
    {
      name: '全局变量 window.offerDetails',
      expected: 'global-data-img',
      body: '',
      setup: (w) => { w.offerDetails = { images: ['https://cbu01.alicdn.com/img/ibank/O1CN01F_global.jpg'] }; }
    },
    {
      name: '过滤 SVG 小图标，取真实主图',
      expected: 'largest-valid-img',
      body: '<img src="https://cbu01.alicdn.com/img/tps-15-8.svg" width="15" height="8"><img src="https://cbu01.alicdn.com/img/ibank/O1CN01G_real.jpg" width="400" height="400">',
    },
    {
      name: '协议相对 URL 自动补齐',
      expected: 'og:image',
      body: '<meta property="og:image" content="//cbu01.alicdn.com/img/ibank/O1CN01H_relative.jpg">',
    }
  ];

  const results = [];
  for (const c of cases) {
    const window = makeDom(c.body);
    if (c.setup) c.setup(window);
    const { image, strategy } = extractImage(window.document, window);
    const ok = isValidProductImage(image) && strategy.startsWith(c.expected.split('-')[0]);
    results.push({ ok, name: c.name, image, strategy, expected: c.expected });
    console.log(`\n[合成样本: ${c.name}] ${ok ? '通过' : '失败'}`);
    console.log('  期望策略:', c.expected);
    console.log('  实际策略:', strategy);
    console.log('  主图:', image || '(空)');
  }
  return results;
}

// ========== 主入口 ==========
(async function main() {
  console.log('=== 1688 主图提取多样本测试 ===');
  const real = testRealSample();
  const synthetic = testSyntheticSamples();
  const all = [real, ...synthetic];
  const passed = all.filter(r => r.ok).length;
  console.log('\n=== 测试结果汇总 ===');
  console.log(`通过: ${passed}/${all.length}`);
  for (const r of all) {
    console.log(`  [${r.ok ? '✓' : '✗'}] ${r.name} -> ${r.strategy}`);
  }
  process.exit(passed === all.length ? 0 : 1);
})();
