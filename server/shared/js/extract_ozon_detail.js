// Ozon 商品详情探针：抽取主图 / SKU 图 / 详情描述图（去重，最多 15 张）、商品描述与商品特性（Характеристики）。
// 以 IIFE 返回 { ok, images: string[], description: string, characteristics: object }；失败返回 { ok:false, reason, diag }。
//
// 健壮性策略（按优先级）：
//   1) 页面内嵌状态（window.__NUXT__ / __PRELOADED_STATE__ / __INITIAL_STATE__ 等）递归扫描图片与描述；
//   2) JSON-LD（application/ld+json 的 Product 节点）兜底图片与描述；
//   3) 商品 gallery 专用 DOM（[data-widget="webProductGallery"] 等）取主图 / SKU 图；
//   4) 描述区块（[data-widget="webDescription"] / [id="section-description"] 等）取描述与配图；
//   5) 限定在「商品主内容区」内扫描 img（仅 Ozon CDN 域名、排除 icon/logo/占位），绝不全页扫 UI 元素。
//
// 2026-07 选择器漂移修复（基于真机 DOM 截图）：
// - gallery 容器使用精确匹配 `[data-widget="webProductGallery" i]`，大小写不敏感（实际 Ozon
//   DOM 为大写 G，保留 `i` 标志以应对将来小写化）；旧 `[data-widget*="Gallery"]` 仍作
//   fallback 继续保留。
// - description 容器使用精确匹配 `[data-widget="webDescription" i]` 与 `[id="section-description"]`
//   双路（DOM id 全小写）；旧 `[data-widget*="Description"]` / `[class*="productDescription"]`
//   等也保留作 fallback。
// - `images.length === 0` 时返回结构化 diag：foundGalleryRoots / foundDescRoots / contentRootImgs、
//   前 5 个 img src 截断、stateImages / jsonLdFound，便于真机再贴一次即可精修。
(async function () {
  try {
    // ---- 工具：规范化图片 URL ----
    // 仅过滤明显无效 / UI 元素；不再一刀切去掉 ?query（避免破坏 Ozon CDN 签名）。
    // Ozon 主站域名同时存在 ozon.ru / ozone.ru 两种拼写，图片 CDN 还可能是 ozonstatic.cn。
    // 匹配 ozon.ru / ozone.ru / ozonstatic.cn / cdn*.ozon.ru 等 Ozon 媒体域名。
    var OZON_HOST = /(^|\.)ozon(e?\.)|(^|\.)ozone\.|(^|\.)ozonstatic/i;
    var IMG_EXT = /\.(jpe?g|png|webp|gif|bmp|avif)(\?|$)/i;
    var VIDEO_EXT = /\.(mp4|webm|mov|m3u8|ogv)(\?|$)/i;
    var UI_JUNK = /(^|\/|%2f)(icon|logo|favicon|sprite|placeholder|avatar|badge|banner|pixel|blank|loading|preloader|arrow|chevron|close|burger|search|cart|star|rating|flag)/i;

    function stripTrackingParams(u) {
      // 仅删除已知跟踪 / 页面级参数，保留图片可能的签名 / 尺寸参数。
      try {
        var qIdx = u.indexOf('?');
        if (qIdx < 0) return u;
        var base = u.slice(0, qIdx);
        var query = u.slice(qIdx + 1);
        var keep = [];
        var pairs = query.split('&');
        for (var i = 0; i < pairs.length; i++) {
          var p = pairs[i];
          var key = p.split('=')[0].toLowerCase();
          if (/^(utm_|at$|sh$|ref$|from$|spm|ym_|_|clid|fbclid|gclid|mc|roistat|mda)/.test(key)) continue;
          keep.push(p);
        }
        return keep.length ? base + '?' + keep.join('&') : base;
      } catch (e) {
        return u;
      }
    }

    function normalize(u) {
      if (!u) return null;
      u = String(u).trim();
      if (!u) return null;
      if (!/^https?:\/\//i.test(u)) return null;
      if (/^data:/i.test(u)) return null;
      if (/^blob:/i.test(u)) return null;
      if (/\.svg(\?|$)/i.test(u)) return null;
      if (UI_JUNK.test(u)) return null;
      u = stripTrackingParams(u);
      // 去除 Ozon CDN 常见尺寸 / 裁剪路径后缀，拿原图 cleaner 版本（保留 query 其余部分）。
      // 同时处理 /wc50/filename.jpg 与 /filename/wc50 两种路径形态。
      u = u.replace(/\/wc\d+(_\w+)?\//gi, '/');
      u = u.replace(/\/wc\d+(_\w+)?$/i, '');
      u = u.replace(/\/c\d+x\d+(\/|$)/i, '/');
      u = u.replace(/\/resize[^/]*/i, '');
      return u;
    }

    var seen = {};
    var images = [];
    var seenVideos = {};
    var videos = [];

    function pushImg(u) {
      u = normalize(u);
      if (!u) return;
      if (seen[u]) return;
      // 不再按 naturalWidth 过滤：Ozon 商品图常带 /wc50 缩略图，其真实尺寸虽小，
      // 但 normalize 会去掉尺寸后缀拿到原图；按尺寸过滤会误删有效主图。
      seen[u] = true;
      images.push(u);
    }

    function isOzonImg(u) {
      if (!u) return false;
      try {
        var host = (function () {
          var m = /^https?:\/\/([^\/]+)/i.exec(u);
          return m ? m[1] : '';
        })();
        return OZON_HOST.test(host) && IMG_EXT.test(u);
      } catch (e) {
        return false;
      }
    }

    function isOzonVideo(u) {
      if (!u) return false;
      try {
        var host = (function () {
          var m = /^https?:\/\/([^\/]+)/i.exec(u);
          return m ? m[1] : '';
        })();
        return OZON_HOST.test(host) && VIDEO_EXT.test(u);
      } catch (e) {
        return false;
      }
    }

    function pushVideo(u) {
      if (!u) return;
      u = String(u).trim();
      if (!/^https?:\/\//i.test(u)) return;
      if (/^data:|^blob:/i.test(u)) return;
      u = stripTrackingParams(u);
      if (seenVideos[u]) return;
      if (!isOzonVideo(u)) return;
      seenVideos[u] = true;
      videos.push(u);
    }

    // 从 srcset 中挑选最大尺寸的图片 URL（Ozon 常见 1x/2x 写法）。
    function pickBestSrcset(srcset) {
      if (!srcset) return '';
      var candidates = srcset.split(',');
      var best = '';
      var bestSize = 0;
      for (var i = 0; i < candidates.length; i++) {
        var parts = candidates[i].trim().split(/\s+/);
        if (!parts[0]) continue;
        var url = parts[0];
        var size = 0;
        if (parts[1]) {
          var m = parts[1].match(/(\d+)x$/);
          if (m) size = parseInt(m[1], 10) || 0;
          var m2 = parts[1].match(/(\d+)w$/);
          if (m2) size = parseInt(m2[1], 10) || size;
        }
        if (size >= bestSize) {
          bestSize = size;
          best = url;
        }
      }
      return best;
    }

    // 从 <img> 元素获取最可用的图片 URL：优先 srcset 最大尺寸，再 data-src/src。
    function pickImgSrc(im) {
      var srcset = im.getAttribute('srcset') || im.getAttribute('data-srcset') || '';
      var best = pickBestSrcset(srcset);
      if (best) return best;
      return (
        im.getAttribute('data-src') ||
        im.getAttribute('data-lazy-src') ||
        im.getAttribute('src') ||
        im.currentSrc ||
        im.src ||
        ''
      );
    }

    // 描述位置的「伪文本」判定：链接 / JSON 配置 / Ozon 营销文案都不是描述。
    //
    // 背景：Ozon 的 states 里大量 widget 带 `text` 字段（分享按钮、锚点、SEO 文案），
    // 其中分享/跳转类 widget 的 `text` 就是商品自身的绝对 URL 或页面 <title>。
    // 历史 bug：`DESC_KEYS.text` 与「长度 > 40 且含点号」的启发式都会命中它，
    // 于是 description 被写成 URL / `{"name":"cms.header",…}` /「…купить на OZON
    // по низкой цене (sku)」，真正的描述（若有）反而因为 `!foundDesc` 再也进不来。
    function isUrlLike(s) {
      var t = String(s == null ? '' : s).trim();
      if (!t) return true;
      if (/^https?:\/\//i.test(t)) return true;            // 绝对 URL
      if (/^www\./i.test(t)) return true;                   // 省略协议的 URL
      if (/^(mailto|tel):/i.test(t)) return true;
      // 单行且为站内相对路径（/product/xxx/、/category/xxx/）
      if (t.indexOf(' ') < 0 && /^\/[a-z0-9\-_\/]+$/i.test(t)) return true;
      // 单行且含 Ozon 域名/图床域名（防止 `ozon.ru/product/...` 这类裸串）
      if (t.indexOf(' ') < 0 && /(ozon\.ru|ozon\.com|ozonstatic|ozonusercontent|ozon\.kz|ozon\.by)/i.test(t)) return true;
      return false;
    }

    // Ozon 自己的营销/SEO 文案（页面 <title> / og:title / 分享预览文本）也不是描述。
    // 「扫码下载 App」横幅（sku 4176908568）同样是 UI 引导语，历史事故里被当成了正文。
    var OZON_SEO_RE = /купить на ozon|по низкой цене|купить по низкой|наведите камеру|скачайте бесплатное приложение/i;

    function isNoiseText(s) {
      var t = String(s == null ? '' : s).trim();
      if (isUrlLike(t)) return true;
      if (OZON_SEO_RE.test(t)) return true;
      // Ozon 类目 SEO 横幅：`Товары для <类目> из Китая/<面包屑路径>` —— 类目导航文案，不是正文。
      var tl = t.toLowerCase();
      if (tl.indexOf('товары для ') === 0 && tl.indexOf('из китая/') > 0) return true;
      // widget 配置对象 / JSON-LD 整块
      if (/^[\{\[]/.test(t)) {
        try { JSON.parse(t); return true; } catch (e) {}
      }
      return false;
    }

    // ---- 1) 从页面内嵌状态递归扫描图片 URL 与描述文本 ----
    function collectFromState() {
      var foundImages = [];
      var foundDesc = '';
      var candidates = [];
      try {
        // 收集所有可能承载页面状态的全局变量。
        var names = [
          '__NUXT__', '__NUXT', '__INITIAL_STATE__', '__PRELOADED_STATE__',
          '__STATE__', '__APP_STATE__', '__appState', 'reduxState', '__initialState'
        ];
        for (var n = 0; n < names.length; n++) {
          try { if (window[names[n]] != null) candidates.push(window[names[n]]); } catch (e) {}
        }
        // 兜底：扫描所有 window 键，命中包含 NUXT / STATE / INITIAL 的变量。
        try {
          var keys = Object.keys(window);
          for (var k = 0; k < keys.length; k++) {
            var key = keys[k];
            if (/NUXT|STATE|INITIAL|PRELOADED/i.test(key)) {
              try { if (window[key] != null) candidates.push(window[key]); } catch (e) {}
            }
          }
        } catch (e) {}

        var DESC_KEYS = { description: 1, webdescription: 1, fulldescription: 1, detailtext: 1, text: 1 };
        var IMG_KEYS = { images: 1, gallery: 1, media: 1, photos: 1, pictures: 1, detailpictures: 1, imagelist: 1, imagesrc: 1 };
        var VIDEO_KEYS = { videos: 1, video: 1, videourl: 1, video_url: 1, videoSrc: 1, sources: 1 };

        function walk(obj, depth) {
          if (depth > 12) return;
          if (obj == null) return;
          var t = typeof obj;
          if (t === 'string') {
            // 字符串：可能是图片 URL、视频 URL 或描述。
            var s = obj;
            if (isOzonImg(s) && foundImages.length < 60) foundImages.push(s);
            else if (isOzonVideo(s)) pushVideo(s);
            else if (s.length > 120 && /[\.\u0410-\u044f]/i.test(s) && !foundDesc && (s.indexOf('<') < 0) && !isNoiseText(s)) {
              // 看起来像富文本 / 描述（含西里尔文、较长、无 HTML 标签、不是链接）。
              if (s.length < 6000) foundDesc = s;
            }
            return;
          }
          if (t !== 'object') return;
          if (Array.isArray(obj)) {
            for (var i = 0; i < obj.length && (foundImages.length < 60); i++) walk(obj[i], depth + 1);
            return;
          }
          // 普通对象：检查已知字段名。
          try {
            for (var key2 in obj) {
              if (!Object.prototype.hasOwnProperty.call(obj, key2)) continue;
              var val = obj[key2];
              var lk = key2.toLowerCase();
              if (IMG_KEYS[lk] && Array.isArray(val)) {
                for (var j = 0; j < val.length && foundImages.length < 60; j++) {
                  var item = val[j];
                  if (typeof item === 'string') { if (isOzonImg(item)) foundImages.push(item); }
                  else if (item && typeof item === 'object') {
                    // { src } / { url } / { original } 等常见结构。
                    var u = item.src || item.url || item.original || item.fullSize || item.href || item.link;
                    if (typeof u === 'string' && isOzonImg(u)) foundImages.push(u);
                  }
                }
              }
              if (VIDEO_KEYS[lk] && Array.isArray(val)) {
                for (var vj = 0; vj < val.length; vj++) {
                  var vitem = val[vj];
                  if (typeof vitem === 'string') pushVideo(vitem);
                  else if (vitem && typeof vitem === 'object') {
                    var vu = vitem.src || vitem.url || vitem.videoUrl || vitem.video_url || vitem.link || vitem.href || '';
                    if (typeof vu === 'string') pushVideo(vu);
                  }
                }
              }
              if (!foundDesc && DESC_KEYS[lk] && typeof val === 'string' && val.length > 40 && !isNoiseText(val)) {
                foundDesc = val;
              }
              walk(val, depth + 1);
            }
          } catch (e) {}
        }

        for (var c = 0; c < candidates.length; c++) walk(candidates[c], 0);
      } catch (e) {}
      return { images: foundImages, description: foundDesc };
    }

    var stateData = collectFromState();
    var stateImagesCount = stateData.images.length;
    for (var si = 0; si < stateData.images.length; si++) pushImg(stateData.images[si], null);

    // ---- 1.5) 提取商品特性（Характеристики）----
    // 工具：从 Ozon 特性 title 对象中抽取可读名称（字符串或 {textRs:[{content}]}）。
    function charTitleText(v) {
      if (v == null) return '';
      if (typeof v === 'string') return v.trim();
      if (typeof v === 'object') {
        var rs = v.textRs || v.text || v.content;
        if (Array.isArray(rs)) {
          var out = '';
          for (var ti = 0; ti < rs.length; ti++) {
            var part = rs[ti];
            if (part && typeof part === 'object') {
              out += part.content || part.text || '';
            } else if (typeof part === 'string') {
              out += part;
            }
          }
          return out.trim();
        }
        if (typeof rs === 'string') return rs.trim();
        if (typeof v.content === 'string') return v.content.trim();
      }
      return '';
    }

    // 工具：从 Ozon 特性 values 数组中抽取值（values[].text 或直接字符串）。
    function charValuesText(v) {
      if (v == null) return '';
      if (typeof v === 'string') return v.trim();
      if (Array.isArray(v)) {
        var parts = [];
        for (var vi = 0; vi < v.length; vi++) {
          var item = v[vi];
          if (item == null) continue;
          if (typeof item === 'string') {
            parts.push(item.trim());
          } else if (typeof item === 'object') {
            parts.push((item.text || item.value || item.content || '').toString().trim());
          }
        }
        return parts.filter(function (x) { return x; }).join(', ');
      }
      if (typeof v === 'object') {
        return (v.text || v.value || v.content || '').toString().trim();
      }
      return '';
    }

    // 解析 characteristics 数组 [{title, values}]，返回 {key: value}。
    function parseCharacteristicsArray(arr) {
      var out = {};
      if (!Array.isArray(arr)) return out;
      for (var ci = 0; ci < arr.length; ci++) {
        var item = arr[ci];
        if (!item || typeof item !== 'object') continue;
        var key = charTitleText(item.title);
        var val = charValuesText(item.values);
        if (!key) continue;
        out[key] = val || out[key] || '';
      }
      return out;
    }

    // 从页面内嵌状态中递归扫描 characteristics 结构。
    function collectCharacteristicsFromState() {
      var out = {};
      var candidates = [];
      try {
        var names = [
          '__NUXT__', '__NUXT', '__INITIAL_STATE__', '__PRELOADED_STATE__',
          '__STATE__', '__APP_STATE__', '__appState', 'reduxState', '__initialState'
        ];
        for (var n = 0; n < names.length; n++) {
          try { if (window[names[n]] != null) candidates.push(window[names[n]]); } catch (e) {}
        }
        try {
          var keys = Object.keys(window);
          for (var k = 0; k < keys.length; k++) {
            var key = keys[k];
            if (/NUXT|STATE|INITIAL|PRELOADED/i.test(key)) {
              try { if (window[key] != null) candidates.push(window[key]); } catch (e) {}
            }
          }
        } catch (e) {}

        // ★ 关键补齐：Ozon 新版 PDP 把 characteristics 内联在 <script data-state="state-xxx">
        // 或元素 data-state 属性上（同步可得，不依赖懒加载 DOM 渲染）。
        // 与 extract_ozon_pdp_fields.js 的 collectStates() 同源思路：
        //   形态 A：data-state 属性值直接是 JSON（字段级对象）
        //   形态 B：data-state 是键名，节点 textContent 承载 JSON（widget 级对象，如 state-webCharacteristics）
        //   形态 C：<script data-state="state-webShortCharacteristics">{...}</script>
        var stateNodes = document.querySelectorAll('[data-state]');
        for (var sni = 0; sni < stateNodes.length; sni++) {
          var el = stateNodes[sni];
          var attr = el.getAttribute('data-state') || '';
          // 形态 A：属性值是 JSON 字符串
          if (attr.length >= 10 && attr.charAt(0) === '{') {
            try {
              var fromAttr = JSON.parse(attr);
              if (fromAttr && typeof fromAttr === 'object') candidates.push(fromAttr);
            } catch (e) {}
          }
          // 形态 B/C：属性是键名，节点内容承载 JSON
          if (attr.length >= 4 && attr.charAt(0) !== '{') {
            var txt = el.textContent || el.text || '';
            if (txt && txt.length > 2) {
              try {
                var fromText = JSON.parse(txt);
                if (fromText && typeof fromText === 'object') candidates.push(fromText);
              } catch (e) {}
            }
          }
        }

        function walkChar(obj, depth) {
          if (depth > 12) return;
          if (obj == null) return;
          var t = typeof obj;
          if (t === 'string') {
            var s = obj.trim();
            if (s.startsWith('{') || s.startsWith('[')) {
              try {
                var j = JSON.parse(s);
                walkChar(j, depth + 1);
              } catch (e) {}
            }
            return;
          }
          if (t !== 'object') return;
          if (Array.isArray(obj)) {
            for (var i = 0; i < obj.length; i++) walkChar(obj[i], depth + 1);
            return;
          }
          // 普通对象：检查是否包含 characteristics 数组或 webShortCharacteristics/webCharacteristics 键。
          for (var key2 in obj) {
            if (!Object.prototype.hasOwnProperty.call(obj, key2)) continue;
            var val = obj[key2];
            var lk = key2.toLowerCase();
            // 命中 characteristics 数组（[{title,values}] 或 [{name,value}]）。
            if ((lk === 'characteristics' || lk.indexOf('shortcharacteristics') >= 0 || lk.indexOf('webcharacteristics') >= 0 || lk === 'items' || lk === 'list') && Array.isArray(val)) {
              // 只有当数组元素「像特性条目」时才解析，避免把无关 items/list 误当特性。
              if (val.length > 0) {
                var firstItem = val[0];
                var looksLikeChar = firstItem && typeof firstItem === 'object' &&
                  (firstItem.title != null || firstItem.name != null || firstItem.values != null || firstItem.value != null);
                if (looksLikeChar) {
                  var parsed = parseCharacteristicsArray(val);
                  for (var pk in parsed) {
                    if (Object.prototype.hasOwnProperty.call(parsed, pk)) out[pk] = parsed[pk];
                  }
                }
              }
            } else if (lk === 'characteristics' && typeof val === 'object' && !Array.isArray(val)) {
              // 有时是 { key: value } 对象。
              for (var vk in val) {
                if (Object.prototype.hasOwnProperty.call(val, vk)) {
                  out[vk] = charValuesText(val[vk]);
                }
              }
            }
            walkChar(val, depth + 1);
          }
        }

        for (var c = 0; c < candidates.length; c++) walkChar(candidates[c], 0);
      } catch (e) {}
      return out;
    }

    // 从 DOM 中提取特性（多路选择器兜底）。
    function collectCharacteristicsFromDom() {
      var out = {};
      try {
        var roots = document.querySelectorAll(
          '[data-widget="webShortCharacteristics" i], ' +
          '[data-widget="webCharacteristics" i], ' +
          '[data-widget*="Characteristics" i], ' +
          '[id="section-characteristics" i], ' +
          '[id*="characteristics" i], ' +
          '[class*="characteristics" i], ' +
          '[class*="Characteristics" i]'
        );
        // 也尝试通过 heading 文本定位 Характеристики 区域。
        if (roots.length === 0) {
          var hs = document.querySelectorAll('h1, h2, h3, h4, h5, h6, div, span');
          for (var hi = 0; hi < hs.length; hi++) {
            var txt = (hs[hi].textContent || '').trim();
            if (/Характеристики|ХАРАКТЕРИСТИКИ|Characteristics|特性|参数/i.test(txt)) {
              roots = [hs[hi].parentElement || hs[hi]];
              break;
            }
          }
        }
        for (var ri = 0; ri < roots.length; ri++) {
          var root = roots[ri];
          if (!root) continue;
          // 策略 A：行内 dl/dt/dd 结构。
          var dls = root.querySelectorAll('dl');
          for (var dli = 0; dli < dls.length; dli++) {
            var dtList = dls[dli].querySelectorAll('dt');
            var ddList = dls[dli].querySelectorAll('dd');
            for (var dti = 0; dti < dtList.length && dti < ddList.length; dti++) {
              var k = (dtList[dti].textContent || '').trim();
              var v = (ddList[dti].textContent || '').trim();
              if (k) out[k] = v;
            }
          }
          // 策略 B：行内 div.row / div.cell 结构。
          var rows = root.querySelectorAll('[class*="row" i], [class*="line" i], tr');
          for (var rri = 0; rri < rows.length; rri++) {
            var row = rows[rri];
            var cells = row.querySelectorAll('div, td');
            if (cells.length >= 2) {
              var k2 = (cells[0].textContent || '').trim();
              var v2 = (cells[1].textContent || '').trim();
              if (k2 && v2 && k2 !== v2) out[k2] = v2;
            }
          }
          // 策略 C：data-testid 或 key/value 标记。
          var kvEls = root.querySelectorAll('[data-testid*="characteristic" i], [data-testid*="property" i]');
          for (var kvi = 0; kvi < kvEls.length; kvi++) {
            var el = kvEls[kvi];
            var label = el.querySelector('[data-testid*="label" i], [class*="label" i]');
            var value = el.querySelector('[data-testid*="value" i], [class*="value" i]');
            if (label && value) {
              var k3 = (label.textContent || '').trim();
              var v3 = (value.textContent || '').trim();
              if (k3) out[k3] = v3;
            }
          }
        }

        // 兜底 A：新版 Ozon 特性区可能是 pdp_* 哈希类容器（如 pdp_i5a），
        // 内部每个特性一条 <dl>。查找 class 含 pdp_i 且包含 >=3 条 dl 的容器。
        if (Object.keys(out).length < 3) {
          var allEls = document.querySelectorAll('*');
          for (var ei = 0; ei < allEls.length; ei++) {
            var el = allEls[ei];
            var cls = el.className || '';
            if (typeof cls !== 'string' || !/\bpdp_i\w+\b/i.test(cls)) continue;
            var dls = el.querySelectorAll('dl');
            if (dls.length < 3) continue;
            for (var dli = 0; dli < dls.length; dli++) {
              var dtList = dls[dli].querySelectorAll('dt');
              var ddList = dls[dli].querySelectorAll('dd');
              for (var dti = 0; dti < dtList.length && dti < ddList.length; dti++) {
                var k = (dtList[dti].textContent || '').trim();
                var v = (ddList[dti].textContent || '').trim();
                if (k) out[k] = v;
              }
            }
            if (Object.keys(out).length >= 3) break;
          }
        }

        // 兜底 B：widget/heading/section-characteristics 都未命中时，在主内容区扫描 dl/dt/dd。
        if (Object.keys(out).length < 3) {
          var contentRoots = document.querySelectorAll(
            '#layoutPage, main, article, [class*="productPage" i], [class*="content" i]'
          );
          var fallbackRoot = contentRoots.length ? contentRoots[0] : document.body;
          var allDls = fallbackRoot.querySelectorAll('dl');
          for (var fdi = 0; fdi < allDls.length; fdi++) {
            var dl = allDls[fdi];
            var dtList = dl.querySelectorAll('dt');
            var ddList = dl.querySelectorAll('dd');
            if (dtList.length < 3) continue;
            var tmp = {};
            var valid = 0;
            for (var fti = 0; fti < dtList.length && fti < ddList.length; fti++) {
              var fk = (dtList[fti].textContent || '').trim();
              var fv = (ddList[fti].textContent || '').trim();
              if (!fk) continue;
              // 过滤评论、配送、支付、菜单等无关 dl
              if (/отзывы|reviews|доставка|оплата|способ|menu|nav|footer/i.test(fk)) continue;
              tmp[fk] = fv;
              valid++;
            }
            // 仅当该 dl 包含至少 3 对有效键值时才合并，避免零散列表混入。
            if (valid >= 3) {
              for (var tk in tmp) {
                if (Object.prototype.hasOwnProperty.call(tmp, tk)) {
                  out[tk] = tmp[tk];
                }
              }
            }
          }
        }
      } catch (e) {}
      return out;
    }

    // 从 JSON-LD 中提取 additionalProperty。
    function collectCharacteristicsFromJsonLd() {
      var out = {};
      try {
        var ldScripts = document.querySelectorAll('script[type="application/ld+json"]');
        for (var li = 0; li < ldScripts.length; li++) {
          var txt = ldScripts[li].textContent || ldScripts[li].text || '';
          if (!txt) continue;
          var data = JSON.parse(txt);
          var nodes = Array.isArray(data) ? data : [data];
          for (var ni = 0; ni < nodes.length; ni++) {
            var node = nodes[ni];
            if (!node || node['@type'] !== 'Product') continue;
            var props = node.additionalProperty;
            if (Array.isArray(props)) {
              for (var pi = 0; pi < props.length; pi++) {
                var p = props[pi];
                if (p && typeof p === 'object') {
                  var k = (p.name || p.propertyID || '').toString().trim();
                  var v = (p.value || '').toString().trim();
                  if (k) out[k] = v;
                }
              }
            }
          }
        }
      } catch (e) {}
      return out;
    }

    // 合并所有来源的特性：状态优先，DOM 补充，JSON-LD 兜底。
    function collectCharacteristics() {
      var stateChars = collectCharacteristicsFromState();
      var domChars = collectCharacteristicsFromDom();
      var ldChars = collectCharacteristicsFromJsonLd();
      var merged = {};
      for (var k in ldChars) if (Object.prototype.hasOwnProperty.call(ldChars, k)) merged[k] = ldChars[k];
      for (var k2 in domChars) if (Object.prototype.hasOwnProperty.call(domChars, k2)) merged[k2] = domChars[k2];
      for (var k3 in stateChars) if (Object.prototype.hasOwnProperty.call(stateChars, k3)) merged[k3] = stateChars[k3];
      return merged;
    }

    var characteristics = collectCharacteristics();

    // ---- 2) JSON-LD 兜底（Product 节点的 image / description）----
    var jsonLdFound = false;
    try {
      var ldScripts = document.querySelectorAll('script[type="application/ld+json"]');
      for (var li = 0; li < ldScripts.length; li++) {
        var txt = ldScripts[li].textContent || ldScripts[li].text || '';
        if (!txt) continue;
        jsonLdFound = true;
        var data = JSON.parse(txt);
        var nodes = Array.isArray(data) ? data : [data];
        for (var ni = 0; ni < nodes.length; ni++) {
          var node = nodes[ni];
          if (!node || node['@type'] !== 'Product') continue;
          var img = node.image;
          if (typeof img === 'string') pushImg(img, null);
          else if (Array.isArray(img)) for (var ii = 0; ii < img.length; ii++) pushImg(img[ii], null);
          if (!stateData.description && typeof node.description === 'string' && node.description.length > 40) {
            stateData.description = node.description;
          }
        }
      }
    } catch (e) {}

    // ---- 3) 商品 gallery 专用 DOM 取主图 / SKU 图 ----
    // 主选择器精确匹配（覆盖 `webProductGallery` / `WebproductGallery` 等变体），
    // 并补充新版 Ozon 详情页主图容器 `.pdp_a3s` / `.pdp_sa` / `[data-widget="webGallery"]`。
    var galleryRoots = document.querySelectorAll(
      '[data-widget="webProductGallery" i], ' +
      '[data-widget="webGallery" i], ' +
      '[data-widget*="Gallery" i], ' +
      '.pdp_a3s, ' +
      '.pdp_sa, ' +
      '[class*="pdp_a3s" i], ' +
      '[class*="pdp_sa" i], ' +
      '[class*="gallery" i], ' +
      '[id*="gallery" i], ' +
      '[class*="productImages" i], ' +
      '[class*="mediaGallery" i], ' +
      '[class*="productGallery" i]'
    );
    for (var g = 0; g < galleryRoots.length; g++) {
      var gimgs = galleryRoots[g].querySelectorAll('img');
      for (var gi = 0; gi < gimgs.length; gi++) {
        pushImg(pickImgSrc(gimgs[gi]), gimgs[gi]);
      }
    }

    // ---- 3.5) 兜底：扫描所有带 data-index 的商品图卡片（新版 Ozon 无明确 widget 名时）----
    try {
      var indexedImgs = document.querySelectorAll('[data-index] img, [data-index]');
      for (var ii2 = 0; ii2 < indexedImgs.length; ii2++) {
        var el = indexedImgs[ii2];
        if (el.tagName === 'IMG') {
          pushImg(pickImgSrc(el), el);
        } else {
          // 容器本身可能是 div 背景图或内嵌 img。
          var innerImgs = el.querySelectorAll('img');
          for (var ij = 0; ij < innerImgs.length; ij++) {
            pushImg(pickImgSrc(innerImgs[ij]), innerImgs[ij]);
          }
        }
      }
    } catch (e) {}

    // ---- 4) 描述区块（#description / webDescription / section-description 等）：HTML → Markdown ----
    // 保留段落 / 列表 / 加粗 / 链接 / 图片；列表项用 "- "，标题用 "#"~"######"。
    // 行内元素（strong/b、em/i、a、img）就地转换为 Markdown 语法；其余标签透传文本。
    function htmlToMarkdown(node) {
      var out = [];
      function walkChildren(n, depth) {
        for (var c = 0; c < n.childNodes.length; c++) walk(n.childNodes[c], depth);
      }
      function walk(n, depth) {
        if (!n) return;
        if (n.nodeType === 3) { out.push(n.nodeValue || ''); return; }
        if (n.nodeType !== 1) return;
        var tag = (n.tagName || '').toUpperCase();
        if (tag === 'BR') { out.push('\n'); return; }
        // 跳过脚本、样式、按钮及 Ozon 翻译按钮，避免描述里混入 "翻译" 等 UI 文本。
        if (tag === 'SCRIPT' || tag === 'STYLE' || tag === 'BUTTON' || tag === 'SVG') { return; }
        if (n.getAttribute && n.getAttribute('data-widget') === 'webTranslateButton') { return; }
        // 标题 h1~h6 → #~######
        if (/^H([1-6])$/.test(tag)) {
          var lvl = parseInt(tag.charAt(1), 10);
          var hashes = '';
          for (var i = 0; i < lvl; i++) hashes += '#';
          out.push('\n\n' + hashes + ' ');
          walkChildren(n, depth);
          out.push('\n\n');
          return;
        }
        // 块级段落
        if (tag === 'P' || tag === 'DIV' || tag === 'SECTION' || tag === 'ARTICLE' || tag === 'BLOCKQUOTE') {
          out.push('\n\n');
          walkChildren(n, depth);
          out.push('\n\n');
          return;
        }
        // 列表：ul/ol 整体包一层空行，li 用 "- " 前缀（ol 同样用 "-" 以保持简洁）
        if (tag === 'UL' || tag === 'OL') {
          out.push('\n\n');
          walkChildren(n, depth + 1);
          out.push('\n\n');
          return;
        }
        if (tag === 'LI') {
          out.push('- ');
          walkChildren(n, depth);
          out.push('\n');
          return;
        }
        // 行内：加粗 / 斜体 / 链接 / 图片
        if (tag === 'STRONG' || tag === 'B') { out.push('**'); walkChildren(n, depth); out.push('**'); return; }
        if (tag === 'EM' || tag === 'I') { out.push('*'); walkChildren(n, depth); out.push('*'); return; }
        if (tag === 'A') {
          var href = n.getAttribute('href') || '';
          out.push('['); walkChildren(n, depth); out.push('](' + href + ')');
          return;
        }
        if (tag === 'IMG') {
          var alt = n.getAttribute('alt') || n.getAttribute('title') || '';
          var src = n.getAttribute('src') || n.getAttribute('data-src') || n.currentSrc || n.src || '';
          out.push('![' + alt + '](' + src + ')');
          return;
        }
        // 默认：当行内递归透传文本
        walkChildren(n, depth);
      }
      walk(node, 0);
      // 清理：折叠 3+ 换行、去除行尾空白、trim（保留段落与列表所需的 2 个换行）。
      return out.join('')
        .replace(/\n{3,}/g, '\n\n')
        .replace(/[ \t]+\n/g, '\n')
        .trim();
    }

    var descRoots = document.querySelectorAll(
      '[data-widget="webDescription" i], ' +
      '[id="section-description" i], ' +
      '#description, ' +
      '[data-widget*="Description" i], ' +
      '[class*="webDescription" i], ' +
      '[class*="productDescription" i], ' +
      '[class*="descriptionText" i], ' +
      '[id*="description" i]'
    );
    var description = stateData.description || '';
    for (var d = 0; d < descRoots.length; d++) {
      var dEl = descRoots[d];
      // 描述内配图
      var dimgs = dEl.querySelectorAll('img');
      for (var di = 0; di < dimgs.length; di++) {
        pushImg(pickImgSrc(dimgs[di]), dimgs[di]);
      }
      if (!description) {
        var txt = htmlToMarkdown(dEl);
        if (txt && txt.length > 10) description = txt;
      }
    }

    // 统一清理（state / JSON-LD 的纯文本描述也走这里）：折叠 3+ 换行、去行尾空白、trim。
    description = description.replace(/\n{3,}/g, '\n\n').replace(/[ \t]+\n/g, '\n').trim();
    // 最后一关：整段就是链接（分享按钮 / 锚点 widget 的 text），宁可留空也不当描述。
    // 采集侧留空是安全的——正文由富内容承载，草稿里也不会出现一串 URL。
    if (isNoiseText(description)) description = '';

    // ---- 4.5) 商品视频采集（<video-player> / <video> / 页面状态）----
    // Ozon 详情页主图区使用自定义 <video-player src="...">，评论视频使用 <video>。
    try {
      var videoSelectors = [
        'video-player[src]',
        'video[src]',
        'video source[src]',
        '[data-widget="webGallery" i] video',
        '.pdp_a3s video-player',
        '.pdp_a3s video',
        '[class*="pdp_"] video-player',
        '[class*="pdp_"] video'
      ];
      for (var vs = 0; vs < videoSelectors.length; vs++) {
        var vels = document.querySelectorAll(videoSelectors[vs]);
        for (var vi = 0; vi < vels.length; vi++) {
          pushVideo(vels[vi].getAttribute('src') || vels[vi].getAttribute('data-src') || '');
        }
      }
    } catch (e) {}

    // ---- 5) 限定「商品主内容区」内扫描 img（最后兜底，绝不全页扫 UI）----
    if (images.length < 3) {
      var contentRoots = document.querySelectorAll(
        '#layoutPage, main, [data-widget="webProductGallery" i], [class*="productPage" i], [class*="product-section" i], [class*="contentScroll" i], article'
      );
      var root = contentRoots.length ? contentRoots[0] : document.body;
      var allImgs = root.querySelectorAll('img');
      for (var ai = 0; ai < allImgs.length; ai++) {
        var a = allImgs[ai];
        var src = pickImgSrc(a);
        // 仅采纳 Ozon CDN 图片，进一步过滤 UI 图标。
        if (src && isOzonImg(src)) {
          pushImg(src, a);
        }
      }
    }

    images = images.slice(0, 15);
    videos = videos.slice(0, 5);

    // ---- 5.5) 懒加载兜底：滚动触发 webCharacteristics / webDescription 区块渲染后重采 ----
    // Ozon 新版 PDP 的特性（Характеристики）与描述区块是懒加载/滚动触发的，
    // 探针首轮同步采集时它们常未渲染 → characteristics 为空。这里做一次「滚到底→回顶→等待」，
    // 触发懒加载后再重采 characteristics / description，覆盖首轮空值。
    try {
      var charsBefore = Object.keys(characteristics).length;
      var descBefore = (description || '').trim().length;
      if (charsBefore === 0 || descBefore === 0) {
        // 滚动到底部（触发所有懒加载区块），再滚回顶部（确保 gallery 首屏就位）。
        function scrollTo(y) {
          try { window.scrollTo(0, y); } catch (e) {}
          // 兼容 Ozon 内部滚动容器（滚动容器可能是内层 div 而非 window）。
          var docEl = document.documentElement;
          if (docEl) docEl.scrollTop = y;
          var body = document.body;
          if (body) body.scrollTop = y;
          // 触发内部滚动容器的滚动事件：逐层查找 overflow 容器并置顶/置底。
          try {
            var scrollers = document.querySelectorAll('[class*="scroll" i], [class*="content" i]');
            for (var sci = 0; sci < scrollers.length; sci++) {
              var sc = scrollers[sci];
              if (sc.scrollHeight > sc.clientHeight + 50) {
                sc.scrollTop = (y === 0) ? 0 : sc.scrollHeight;
              }
            }
          } catch (e) {}
        }
        var maxScroll = Math.max(
          document.body ? document.body.scrollHeight : 0,
          document.documentElement ? document.documentElement.scrollHeight : 0
        );
        scrollTo(maxScroll);
        // 等待懒加载区块渲染（分 3 次短暂等待，覆盖滚动触发的异步渲染）。
        await new Promise(function (res) { setTimeout(res, 800); });
        scrollTo(maxScroll);
        await new Promise(function (res) { setTimeout(res, 800); });
        scrollTo(0);
        await new Promise(function (res) { setTimeout(res, 500); });

        // 重采 characteristics（状态 + DOM + JSON-LD 三路合并）。
        if (charsBefore === 0) {
          var reChars = collectCharacteristics();
          if (Object.keys(reChars).length > charsBefore) {
            characteristics = reChars;
          }
        }
        // 重采 description（描述区块懒加载后可能才出现）。
        if (descBefore === 0) {
          var reDesc = '';
          var reDescRoots = document.querySelectorAll(
            '[data-widget="webDescription" i], [id="section-description" i], #description'
          );
          for (var rd = 0; rd < reDescRoots.length; rd++) {
            var reTxt = htmlToMarkdown(reDescRoots[rd]);
            if (reTxt && reTxt.length > 10) { reDesc = reTxt; break; }
          }
          if (!reDesc) {
            var stateDesc = collectFromState();
            if (stateDesc.description) reDesc = stateDesc.description;
          }
          if (reDesc && !isNoiseText(reDesc)) description = reDesc.replace(/\n{3,}/g, '\n\n').replace(/[ \t]+\n/g, '\n').trim();
        }
      }
    } catch (e) {}

    // ---- empty 兜底：返回结构化 diag 便于精修 ----
    if (images.length === 0) {
      var diagContentRoots = document.querySelectorAll(
        '#layoutPage, main, [data-widget="webProductGallery" i], [class*="productPage" i]'
      );
      var diagContentRoot = diagContentRoots.length ? diagContentRoots[0] : document.body;
      var diagImgs = diagContentRoot.querySelectorAll('img');
      var diagSrcs = [];
      for (var dgi = 0; dgi < diagImgs.length && diagSrcs.length < 5; dgi++) {
        var dsi = (
          diagImgs[dgi].getAttribute('src') ||
          diagImgs[dgi].getAttribute('data-src') ||
          diagImgs[dgi].currentSrc ||
          diagImgs[dgi].src ||
          ''
        ).slice(0, 200);
        // 与正式采集路径保持一致：仅采纳 Ozon CDN 图片并过滤 UI_JUNK（icon/logo/banner…）。
        if (dsi && isOzonImg(dsi) && !UI_JUNK.test(dsi)) diagSrcs.push(dsi);
      }
      return {
        ok: false,
        reason: 'empty',
        diag: {
          stage: 'empty',
          foundGalleryRoots: galleryRoots.length,
          foundDescRoots: descRoots.length,
          contentRootImgs: diagImgs.length,
          first5Srcs: diagSrcs,
          stateImagesCount: stateImagesCount,
          jsonLdFound: jsonLdFound,
          hasDescription: !!description,
          hasCharacteristics: Object.keys(characteristics).length > 0,
          videoCount: videos.length,
        },
      };
    }
    return {
      ok: true,
      images: images,
      description: description,
      characteristics: characteristics,
      videos: videos,
    };
  } catch (e) {
    return {
      ok: false,
      reason: 'structure',
      detail: String((e && e.message) ? e.message : e),
    };
  }
})();
