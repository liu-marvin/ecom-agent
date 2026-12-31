// Ozon PDP「结构化补全」探针：补齐采集一直拿不到的品牌 / 图集 / 完整特性 / 描述 / 条码 / 规格参数 / 变体 / 主题标签。
//
// 与既有探针的分工：
//   - extract_ozon_detail.js     素材：图片 / 描述 / 特性（DOM 选择器）
//   - extract_ozon_pdp_fields.js 商业：价格体系 / 卖家 / 库存 / 跟卖 / 销售统计
//   - 本探针                     结构：widget 原始状态 → 归一化商业规格，作为上面两者的补全来源
//
// 数据源（按可靠性排序）：
//   1) 页面内 fetch `api/composer-api.bx|entrypoint-api.bx/page/json/v2?url=...`
//      → 返回 { widgetStates: { "webBrand-xxx-default-1": "{...}" } }，值是 JSON 字符串
//      与扩展 lib/ozon-public-product-snapshot.js 完全同源，是 Ozon 自己的数据，最稳。
//   2) 页面内联 <script data-state="state-webXXX-...">{...}</script>（SSR 已内嵌，零网络）
//      离线 / fetch 被风控时兜底。
// ★ 不能改成后端直接 HTTP 请求：脱离浏览器指纹必被 antibot 403（实测 composer-api 返回
//   incidentId 风控页），必须走已打开的 Electron 页面。
//
// 返回契约：
//   { ok, source, sku, title, brand{name,link,id}, article, barcode, images[], coverImage,
//     description, descriptionHtml, richJson, characteristics[{name,value}],
//     specs{weightG,lengthMm,widthMm,heightMm}, hashtags[], variants[{sku,name,image}],
//     category{id,name,path[]}, diag{widgets[], missing[], errors[]} }
//
// 设计原则：任何一步失败都不抛错，降级返回空值并在 diag 里记录原因 ——
// 采集链路是增益，不能因补全失败阻断主流程。
(function () {
  'use strict';
  const specsOnly = false;

  // 本探针关心的 widget 前缀（对齐扩展 lib/sku-collect.js / ozon-public-product-snapshot.js）。
  var WIDGET_PREFIXES = [
    'webGallery', 'webBrand', 'webProductHeading', 'webDescription',
    'webCharacteristics', 'webShortCharacteristics', 'webVariant', 'webAspects',
    'webDetailSKU', 'webHashtags', 'webPrice', 'breadCrumbs',
    'layoutTrackingInfo', 'trackingInfo'
  ];

  // ================= 基础工具 =================

  // 页面里的 widget 值是「JSON 字符串套 JSON 字符串」，逐层 parse 直到不是字符串。
  function parseLoose(v) {
    var cur = v;
    for (var i = 0; i < 3; i++) {
      if (typeof cur !== 'string') return cur;
      var t = cur.trim();
      if (!t || (t.charAt(0) !== '{' && t.charAt(0) !== '[')) return null;
      try {
        cur = JSON.parse(t);
      } catch (e) {
        return null;
      }
    }
    return cur;
  }

  // 从任意嵌套结构里取「最像文本」的值，按 Ozon 常见承载键优先级。
  function deepText(v, depth) {
    if (v == null) return '';
    if (typeof v === 'string') return v.replace(/\s+/g, ' ').trim();
    if (typeof v === 'number' || typeof v === 'boolean') return String(v);
    depth = depth || 0;
    if (depth > 8) return '';
    if (Array.isArray(v)) {
      var parts = [];
      for (var i = 0; i < v.length && parts.length < 30; i++) {
        var t = deepText(v[i], depth + 1);
        if (t) parts.push(t);
      }
      return parts.join(' ').replace(/\s+/g, ' ').trim();
    }
    if (typeof v !== 'object') return '';
    var keys = ['text', 'content', 'value', 'title', 'name', 'shortValue', 'textRs'];
    for (var k = 0; k < keys.length; k++) {
      if (v[keys[k]] != null) {
        var t2 = deepText(v[keys[k]], depth + 1);
        if (t2) return t2;
      }
    }
    return '';
  }

  // 按前缀取 widget 状态：key 形如 `webGallery-3311626-default-1`。
  function pickByPrefix(states, prefix) {
    if (!states) return null;
    for (var key in states) {
      if (Object.prototype.hasOwnProperty.call(states, key) && key.indexOf(prefix) === 0) {
        return parseLoose(states[key]);
      }
    }
    return null;
  }

  // 诊断模式：由 dump CLI 在执行前置 `window.__OZON_PDP_STRUCT_DEBUG__ = true`。
  function debugMode() {
    try {
      return !!window.__OZON_PDP_STRUCT_DEBUG__;
    } catch (e) {
      return false;
    }
  }

  // 按前缀取 widget 原始字符串（未 parse），用于诊断回传。
  function rawByPrefix(states, prefix) {
    if (!states) return '';
    for (var key in states) {
      if (Object.prototype.hasOwnProperty.call(states, key) && key.indexOf(prefix) === 0) {
        return typeof states[key] === 'string' ? states[key] : JSON.stringify(states[key]);
      }
    }
    return '';
  }

  // 按前缀取「全部」同名 widget（PDP 会同时下发 webDescription-xxx-1 与 -xxx-2：
  // 前者常是「去特性」指针块，真正的富内容在后者，只取第一个会漏）。
  function rawAllByPrefix(states, prefix) {
    var out = [];
    if (!states) return out;
    for (var key in states) {
      if (Object.prototype.hasOwnProperty.call(states, key) && key.indexOf(prefix) === 0) {
        out.push(typeof states[key] === 'string' ? states[key] : JSON.stringify(states[key]));
      }
    }
    return out;
  }

  function allByPrefix(states, prefix) {
    var raw = rawAllByPrefix(states, prefix);
    var out = [];
    for (var i = 0; i < raw.length; i++) {
      var v = parseLoose(raw[i]);
      if (v) out.push(v);
    }
    return out;
  }

  function pushUnique(list, seen, v) {
    if (!v || typeof v !== 'string') return;
    var key = v.split('?')[0].toLowerCase();
    if (seen[key]) return;
    seen[key] = true;
    list.push(v);
  }

  // ================= 数据源 1：data-state 内联状态 =================

  // SSR 把每个 widget 的 JSON 写进 <script data-state="state-webXXX-..."> 的正文。
  function collectFromDom() {
    var states = {};
    var scripts;
    try {
      scripts = document.querySelectorAll('script[data-state]');
    } catch (e) {
      return states;
    }
    for (var i = 0; i < scripts.length; i++) {
      var el = scripts[i];
      var key = String(el.getAttribute('data-state') || '').replace(/^state-/, '');
      if (!key) continue;
      var raw = el.textContent || '';
      if (!raw || raw.length < 2) continue;
      states[key] = raw;
    }
    return states;
  }

  // ================= 数据源 2：页面内 fetch composer =================

  // 由商品 URL 还原 composer 需要的路径（/product/<slug>/）。
  //
  // ⚠️ PDP 有多个子页：/product/<slug>/reviews/、/questions/、/description/ ……
  // 评论采集会把窗口导航到 /reviews/，此时直接拿 location.pathname 去请求 composer，
  // 拿到的是「评论页」的 widgetStates（没有 webGallery/webCharacteristics），
  // PDP 字段会整片变空。所以这里一律截到 /product/<slug>/ 两段。
  function productPath() {
    try {
      var p = String(location.pathname || '');
      var m = p.match(/^\/product\/[^\/]+\/?/);
      if (m) return m[0].replace(/\/+$/, '') + '/';
      return p.replace(/\/+$/, '') + '/';
    } catch (e) {
      return '';
    }
  }

  // Ozon PDP 的 widget 分成多个 layout 页下发：第 1 页只有首屏块（图集/标题/短特性），
  // 「Характеристики」「Описание」在 layout_page_index=2 才返回。
  // 只取第 1 页是「品牌/描述/完整特性恒为空」的直接原因。
  var LAYOUT_PAGES = [
    '',
    '?layout_container=pdpPage2column&layout_page_index=2',
    '?layout_container=pdpPage2column&layout_page_index=3'
  ];

  // 逐个 host / layout 页拉取 widgetStates 并合并；拿到完整特性与描述就提前收工。
  async function fetchWidgetStates() {
    var path = productPath();
    if (!path || path.indexOf('/product/') !== 0) return null;
    var hosts = ['composer-api.bx', 'entrypoint-api.bx'];
    var merged = {};
    var used = '';
    for (var h = 0; h < hosts.length; h++) {
      for (var p = 0; p < LAYOUT_PAGES.length; p++) {
        var url = '/api/' + hosts[h] + '/page/json/v2?url=' +
          encodeURIComponent(path + LAYOUT_PAGES[p]);
        var states = await fetchPage(url);
        if (!states) continue;
        merged = mergeStates(merged, states);
        used = hosts[h];
        if (pickByPrefix(merged, 'webCharacteristics') &&
          pickByPrefix(merged, 'webDescription')) {
          return { states: merged, host: used };
        }
      }
    }
    return Object.keys(merged).length ? { states: merged, host: used } : null;
  }

  async function fetchPage(url, signal) {
    try {
      var resp = await fetch(url, {
        signal: signal,
        credentials: 'include',
        headers: { accept: 'application/json', 'x-o3-app-name': 'dweb_client' }
      });
      if (!resp || !resp.ok) return null;
      var json = await resp.json();
      return json && json.widgetStates ? json.widgetStates : null;
    } catch (e) {
      return null;
    }
  }

  // ================= 归一化：品牌 =================

  // webBrand 是通用 widget，可能被复用来渲染「Оригинал / 官方」等文案。
  // 只有 content.description 命中「品牌 / Бренд」才认定是品牌块，否则丢弃。
  function normalizeBrand(states, chars) {
    var out = { name: '', link: '', id: 0 };
    var bw = pickByPrefix(states, 'webBrand');
    if (bw && bw.content) {
      var desc = deepText(bw.content.description).toLowerCase();
      var isBrandBlock = !desc || desc.indexOf('品牌') >= 0 ||
        desc.indexOf('бренд') >= 0 || desc.indexOf('brand') >= 0;
      var name = deepText(bw.content.title);
      var link = bw.link || '';
      if (!link && bw.content.title && Array.isArray(bw.content.title.text)) {
        for (var i = 0; i < bw.content.title.text.length; i++) {
          if (bw.content.title.text[i] && bw.content.title.text[i].href) {
            link = bw.content.title.text[i].href;
            break;
          }
        }
      }
      if (isBrandBlock && name) out = { name: name, link: link, id: brandId(link) };
    }
    if (!out.name && chars) {
      for (var j = 0; j < chars.length; j++) {
        if (/^(品牌|服装和鞋类品牌|бренд)$/i.test(chars[j].name)) {
          out.name = chars[j].value;
          break;
        }
      }
    }
    return out;
  }

  function brandId(link) {
    var m = String(link || '').match(/\/brand\/[^\/]*?-(\d+)/);
    return m ? parseInt(m[1], 10) || 0 : 0;
  }

  // ================= 归一化：图集 =================

  // webGallery.images 是 [{src, alt}]，coverImage 是首图；两者合并去重。
  function normalizeImages(states) {
    var g = pickByPrefix(states, 'webGallery');
    var out = [];
    var seen = {};
    if (!g) return { images: out, cover: '' };
    pushUnique(out, seen, typeof g.coverImage === 'string' ? g.coverImage : '');
    var arr = Array.isArray(g.images) ? g.images : [];
    for (var i = 0; i < arr.length; i++) {
      var it = arr[i];
      var src = typeof it === 'string' ? it : (it && (it.src || it.url || it.image));
      pushUnique(out, seen, src);
    }
    return { images: out, cover: out.length ? out[0] : '' };
  }

  // ================= 归一化：特性（Характеристики）=================

  // webCharacteristics / webShortCharacteristics 的 characteristics 数组 → [{name, value}]。
  //
  // 真实结构（两个 widget 同构）：
  //   { totalCount, link, characteristics: [ { short: [ {key,name,values:[{text}]} ], long: [...] } ] }
  // 其中 short 是首屏那 5 行、long 是「Все характеристики」展开的其余项。
  // 旧版还有扁平形态 `characteristics: [{name, values}]`，一并兼容。
  function flattenCharacteristics(states) {
    var out = [];
    var seen = {};
    var prefixes = ['webCharacteristics', 'webShortCharacteristics'];
    var add = function (name, value) {
      // name 可能是嵌套对象（{text:...}），必须先 deepText ——
      // 否则 String(obj) 会产出 "[object Object]" 这种脏键名。
      name = deepText(name);
      value = String(value || '').replace(/\s+/g, ' ').trim();
      if (!name || !value || seen[name]) return;
      seen[name] = true;
      out.push({ name: name, value: value });
    };
    for (var p = 0; p < prefixes.length; p++) {
      var st = pickByPrefix(states, prefixes[p]);
      if (st) collectCharGroups(st, add);
    }
    return out;
  }

  function collectCharGroups(st, add) {
    var groups = Array.isArray(st.characteristics) ? st.characteristics : null;
    if (!groups) {
      // 扁平形态：[{ name, values }]
      var flat = Array.isArray(st.items) ? st.items : [];
      for (var f = 0; f < flat.length; f++) {
        add(flat[f] && (flat[f].name || flat[f].title), charValuesText(flat[f]));
      }
      return;
    }
    for (var g = 0; g < groups.length; g++) {
      var grp = groups[g] || {};
      // 扁平形态：[{ name, value|values }] —— 直接当一条特性
      if (grp.name || grp.title) {
        add(grp.name || grp.title, charValuesText(grp) || grp.value);
        continue;
      }
      var buckets = [grp.short, grp.long];
      for (var b = 0; b < buckets.length; b++) {
        var arr = buckets[b];
        if (!Array.isArray(arr)) continue;
        for (var i = 0; i < arr.length; i++) {
          var item = arr[i] || {};
          add(item.name || item.title || item.key, charValuesText(item) || item.copyText);
        }
      }
    }
  }

  // values 是 [{text}]，多值用 ", " 连接（如「Для дома, Для офиса」）。
  function charValuesText(item) {
    if (!item) return '';
    var vals = item.values;
    if (Array.isArray(vals)) {
      var parts = [];
      for (var i = 0; i < vals.length; i++) {
        var t = deepText(vals[i] && (vals[i].text || vals[i].content));
        if (t) parts.push(t);
      }
      return parts.join(', ');
    }
    return deepText(item.shortValue != null ? item.shortValue : item.value);
  }

  // ================= 归一化：规格参数（重量 / 尺寸 / 条码）=================

  function unitOf(text) {
    var m = String(text || '').toLowerCase().match(/кг|kg|см|cm|мм|mm|г|g|метр/);
    return m ? m[0] : '';
  }

  function firstNumber(text) {
    var m = String(text || '').replace(',', '.').match(/\d+(?:\.\d+)?/);
    return m ? parseFloat(m[0]) : null;
  }

  // 克：кг → ×1000；г → 原值。
  function toGrams(value, unit) {
    var n = firstNumber(value);
    if (n == null) return null;
    if (unit === 'кг' || unit === 'kg') return Math.round(n * 1000);
    if (unit === 'г' || unit === 'g') return Math.round(n);
    return null;
  }

  // 毫米：см → ×10；метр → ×1000；мм → 原值。
  function toMillimeters(value, unit) {
    var n = firstNumber(value);
    if (n == null) return null;
    if (unit === 'см' || unit === 'cm') return Math.round(n * 10);
    if (unit === 'метр' || unit === 'м') return Math.round(n * 1000);
    if (unit === 'мм' || unit === 'mm') return Math.round(n);
    return null;
  }

  // 从特性名反推规格：вес/масса → 重量；размер/габарит → "LxWxH"；длина/ширина/высота 单值。
  function parseSpecs(chars) {
    var out = { weightG: null, lengthMm: null, widthMm: null, heightMm: null };
    for (var i = 0; i < chars.length; i++) {
      var name = String(chars[i].name || '').toLowerCase();
      var value = chars[i].value;
      var unit = unitOf(name);
      if (/вес|масса|weight/.test(name) && out.weightG == null) {
        out.weightG = toGrams(value, unitOf(value) || unit);
        continue;
      }
      if (/размер|габарит|dimension|package\s*size/.test(name) && out.lengthMm == null) {
        // "12 x 15 x 11 см" → 三维一次拆完
        var m = String(value).match(/(\d+(?:[.,]\d+)?)\s*[x×х*]\s*(\d+(?:[.,]\d+)?)\s*[x×х*]\s*(\d+(?:[.,]\d+)?)/i);
        var u = unitOf(value) || unit;
        if (m) {
          out.lengthMm = toMillimeters(m[1], u);
          out.widthMm = toMillimeters(m[2], u);
          out.heightMm = toMillimeters(m[3], u);
        }
        continue;
      }
      if (/длина|глубин|length|depth/.test(name) && out.lengthMm == null) {
        out.lengthMm = toMillimeters(value, unitOf(value) || unit);
      } else if (/ширина|width/.test(name) && out.widthMm == null) {
        out.widthMm = toMillimeters(value, unitOf(value) || unit);
      } else if (/высота|height/.test(name) && out.heightMm == null) {
        out.heightMm = toMillimeters(value, unitOf(value) || unit);
      }
    }
    return out;
  }

  // 条码：PDP 不直接暴露 GTIN，只能从特性里的条码类字段取。
  function parseBarcode(chars) {
    var re = /(штрих|barcode|gtin|ean|条形码|条码)/i;
    for (var i = 0; i < chars.length; i++) {
      if (!re.test(chars[i].name)) continue;
      var digits = String(chars[i].value).replace(/\D/g, '');
      if (digits.length >= 8 && digits.length <= 14) return digits;
    }
    return '';
  }

  // ================= 归一化：描述 / 富内容 =================

  // webDescription 常见形状：{ richAnnotationJson: "{\"content\":[...]}", text: "..." }
  // 无描述的商品会返回一个「指针块」（params.descriptionMode = characteristics，
  // 正文只有「Перейти к характеристикам」），这种情况必须判空 —— 否则会把
  // 页面按钮文案当成商品描述写进草稿（历史上一批描述就是这么被污染的）。
  function normalizeDescription(states) {
    var out = { text: '', html: '', richJson: '', images: [] };
    // PDP 可能同时下发多个 webDescription（指针块 + 真富内容），逐个看，挑有料的那个。
    var candidates = allByPrefix(states, 'webDescription');
    if (!candidates.length) return out;
    var st = null;
    var rich = null;
    for (var ci = 0; ci < candidates.length; ci++) {
      var c = candidates[ci];
      var r = parseLoose(c.richAnnotationJson) ||
        parseLoose(c.richAnnotation) ||
        (c.content && typeof c.content === 'object' ? c.content : null) ||
        (c.blocks && typeof c.blocks === 'object' ? c.blocks : null);
      if (r && richHasContent(r)) {
        st = c;
        rich = r;
        break;
      }
      if (!st) st = c;
    }
    if (!st) return out;
    if (!rich) {
      // 有些商品描述就是一组图片（无富内容 JSON），直接收 st.images。
      var loose = st.images || st.imageList || [];
      if (Array.isArray(loose)) {
        for (var li = 0; li < loose.length; li++) {
          var lu = typeof loose[li] === 'string' ? loose[li] : (loose[li] && (loose[li].src || loose[li].img || loose[li].url)) || '';
          if (lu) out.images.push(lu);
        }
      }
      var plain = typeof st.text === 'string' ? st.text.replace(/\s+/g, ' ').trim() : '';
      // ★ descriptionMode=characteristics：Ozon 把描述正文放进 characteristics[]
      //   （如 {title:'配套', content:'Секатор – 1 шт\n...'}），不再下发 richAnnotationJson、
      //   text 或 images。此前这段正文被整段丢弃 → 编辑器「采集描述」/「JSON 富内容」恒空。
      //   把每个 {title, content} 拼成可读文本，标题独立成段，正文保留换行。
      var descChars = (st.params && st.params.descriptionMode === 'characteristics' && Array.isArray(st.characteristics))
        ? st.characteristics : null;
      if (descChars) {
        // 判别「真配置清单」vs「去特性指针块」：
        // 指针块的 content 是单行短文案（如「Тонкий джутовый шнур」/「Перейти к характеристикам」），
        // 真配置清单是多行条目（含 \n，且带「– 1 шт」这类数量）。只认后者，避免污染描述。
        var parts = [];
        var isRealList = false;
        for (var di = 0; di < descChars.length; di++) {
          var dc = descChars[di] || {};
          var dTitle = typeof dc.title === 'string' ? dc.title.trim() : '';
          var dContent = typeof dc.content === 'string' ? dc.content.trim() : '';
          if (/\n/.test(dContent) && dContent.split(/\n/).filter(function (x) { return x.trim(); }).length >= 2) {
            isRealList = true;
          }
          if (dContent) parts.push(dContent);
          else if (dTitle) parts.push(dTitle);
          // 组内还可能带图片（图文型描述），一并收进 descriptionImages。
          var dImgs = dc.images || dc.imageList || [];
          if (Array.isArray(dImgs)) {
            for (var ii = 0; ii < dImgs.length; ii++) {
              var iu = typeof dImgs[ii] === 'string' ? dImgs[ii] : (dImgs[ii] && (dImgs[ii].src || dImgs[ii].img || dImgs[ii].url)) || '';
              if (iu) out.images.push(iu);
            }
          }
        }
        if (isRealList && parts.length) plain = parts.join('\n').trim();
      }
      if (!plain && !out.images.length) return out;
      if (plain) {
        out.text = plain;
        out.html = plain.split(/\n{2,}/).map(function (seg) {
          // 先转义正文里的 <，再把换行替换成 <br/>，否则 <br/> 的 < 也被转义成 &lt;。
          return '<p>' + seg.replace(/</g, '&lt;').replace(/\n/g, '<br/>') + '</p>';
        }).join('');
      }
      return out;
    }
    out.richJson = JSON.stringify(rich);
    var texts = [];
    var htmls = [];
    var imgs = [];
    // 富内容里的「非正文」块：type=roll 且无 text 的纯图片轮播整块跳过
    //（真实结构：{blocks:[{img,imgLink}], type:'roll', widgetName:'raShowcase'}）。
    // 注意带 text 的块外层也可能是 roll，故不能按 type 一刀切，靠 STRUCT_KEYS 挡配置值。
    var SKIP_TYPES = { banner: 1, video: 1 };
    // 兜底遍历时的结构性 key：它们的字符串值是配置而非正文。
    // widgetName='raShowcase' 曾整批混进描述文本（每段正文之间插一行 raShowcase）。
    var STRUCT_KEYS = {
      type: 1, align: 1, color: 1, backgroundColor: 1, widgetType: 1, widgetName: 1,
      id: 1, src: 1, url: 1, href: 1, size: 1, theme: 1, version: 1,
      // img 的字符串值是图片地址（已单独收集），当正文再走一遍会污染描述。
      img: 1, imgLink: 1, alt: 1,
      position: 1, positionMobile: 1, imgLink: 1, reverse: 1, anchor: 1,
      blockType: 1, layout: 1, mode: 1,
    };
    (function walk(node, depth) {
      if (!node || depth > 10) return;
      if (typeof node === 'string') {
        if (node.trim()) texts.push(node.trim());
        return;
      }
      if (Array.isArray(node)) {
        for (var i = 0; i < node.length; i++) walk(node[i], depth + 1);
        return;
      }
      if (typeof node !== 'object') return;
      var type = String(node.type || '');
      if (SKIP_TYPES[type]) return;
      // 图片节点有两种写法：`src/href` 字符串，或 `img: "url"` / `img: {src}` 对象。
      // 对象型 img 常与正文 text 同层（{img:{src}, text:{content:[...]}}），
      // 收完图必须继续下钻，不能 return，否则同一块里的正文会被吞掉。
      var inlineSrc = '';
      if (typeof node.src === 'string') inlineSrc = node.src;
      else if (typeof node.img === 'string') inlineSrc = node.img;
      else if (node.img && typeof node.img === 'object') inlineSrc = node.img.src || node.img.url || '';
      if (inlineSrc) {
        imgs.push(inlineSrc);
        htmls.push('<img src="' + inlineSrc + '" />');
      }
      if (type === 'image' && inlineSrc) return;
      // 只有 content/text 是「字符串」时才当叶子文本节点；
      // 数组/对象必须继续下钻，否则 {content:[{type:'image'}]} 里的图片会被整段吞掉。
      var payload = node.content !== undefined ? node.content : node.text;
      if (typeof payload === 'string') {
        var t = payload.replace(/\s+/g, ' ').trim();
        if (t) {
          texts.push(t);
          htmls.push('<p>' + t.replace(/</g, '&lt;') + '</p>');
        }
        return;
      }
      if (payload !== undefined) {
        walk(payload, depth + 1);
        return;
      }
      for (var k in node) {
        if (STRUCT_KEYS[k]) continue;
        if (Object.prototype.hasOwnProperty.call(node, k)) walk(node[k], depth + 1);
      }
    })(rich || st, 0);
    out.text = texts.join('\n').replace(/\n{3,}/g, '\n\n').trim();
    out.html = htmls.join('\n').trim();
    out.images = imgs;
    return out;
  }

  // 富内容块（含图片就够）非空判定：用来在多个 webDescription 里挑真正的富内容那个。
  // 纯结构字段（type/color/widgetName…）不算「有料」，避免指针块被误判。
  function richHasContent(node) {
    var hit = false;
    var keys = {
      type: 1, align: 1, color: 1, backgroundColor: 1, widgetType: 1, widgetName: 1,
      id: 1, href: 1, size: 1, theme: 1, version: 1, position: 1, positionMobile: 1,
      imgLink: 1, reverse: 1, anchor: 1, blockType: 1, layout: 1, mode: 1, params: 1,
      lexemes: 1, trackingInfo: 1,
    };
    (function walk(n, depth) {
      if (hit || !n || depth > 8) return;
      if (typeof n === 'string') {
        if (n.trim().length > 2) hit = true;
        return;
      }
      if (Array.isArray(n)) {
        for (var i = 0; i < n.length; i++) walk(n[i], depth + 1);
        return;
      }
      if (typeof n !== 'object') return;
      if (n.src || n.img) {
        hit = true;
        return;
      }
      for (var k in n) {
        if (!Object.prototype.hasOwnProperty.call(n, k) || keys[k]) continue;
        walk(n[k], depth + 1);
      }
    })(node, 0);
    return hit;
  }

  // ================= 归一化：变体 / 标签 / 类目 =================

  // webVariant.variants 每项含子商品 sku + 名称 + 图，用于「变体 SKU」面板。
  // 新版 PDP 把变体做进 webAspects（选择器式：aspectName + variants[]），两种都要认。
  // 只接受单个卢布金额。折扣百分比、区间、卡价及其他币种都不能当常规售价。
  function rub(v) {
    if (v && typeof v === 'object') {
      if (!/^RUB$/i.test(v.currencyCode || v.currency || 'RUB')) return null;
      if (v.units != null) return rub(Number(v.units) + Number(v.nanos || 0) / 1e9);
      return rub(v.value ?? v.text ?? v.price ?? v.amount);
    }
    const raw = String(v ?? '').replace(/\s/g, '').replace(/(?:₽|руб\.?|RUB)$/i, '');
    if (!/^\d+(?:[.,]\d+)?$/.test(raw)) return null;
    const n = Number(raw.replace(',', '.'));
    return Number.isFinite(n) && n > 0 ? Math.round(n * 100) / 100 : null;
  }

  function addPrices(row, item) {
    if (!item || !/^RUB$/i.test(item.currencyCode || item.currency || 'RUB')) return;
    const price = rub(item.price ?? item.salePrice);
    const old = rub(item.originalPrice ?? item.oldPrice ?? item.old_price);
    if (price && !row.price) row.price = price;
    if (old && !row.old_price && (!price || price === row.price)) row.old_price = old;
    if (row.old_price <= row.price) delete row.old_price;
  }

  function normalizeVariants(states) {
    const rows = new Map();
    const widgets = fromVariantWidget(pickByPrefix(states, 'webVariant'));
    const aspects = fromAspects(pickByPrefix(states, 'webAspects'));
    for (const item of widgets.concat(aspects)) {
      const row = rows.get(item.sku);
      if (!row) rows.set(item.sku, item);
      else {
        addPrices(row, item);
        for (const k of ['name', 'image', 'color_name', 'size']) {
          if (!row[k] && item[k]) row[k] = item[k];
        }
      }
    }
    const active = rows.get(pageSku(states));
    if (active) addPrices(active, pickByPrefix(states, 'webPrice'));
    return Array.from(rows.values()).slice(0, 200);
  }

  function pageSku(states) {
    return String(pickByPrefix(states, 'webGallery')?.sku ||
      pickByPrefix(states, 'webDetailSKU')?.copyText || '').trim();
  }

  // 仅在详情增强时补查缺价子商品。串行、限量，限流或超时即停止，不借用跳转后的其他商品价格。
  async function fillPrices(rows) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 8000);
    try {
      const pending = rows.filter(v => /^\d+$/.test(v.sku) && (!v.price || !v.old_price));
      pending.sort((a,b) => Number(!!a.price) - Number(!!b.price));
      for (const row of pending.slice(0, 8)) {
        const url = '/api/composer-api.bx/page/json/v2?url=' + encodeURIComponent('/product/' + row.sku + '/');
        const states = await fetchPage(url, controller.signal);
        if (!states) break;
        if (pageSku(states) === row.sku) addPrices(row, pickByPrefix(states, 'webPrice'));
      }
    } finally {
      clearTimeout(timer);
    }
  }

  function fromVariantWidget(st) {
    var out = [];
    if (!st) return out;
    var list = st.variants || st.items || st.products || [];
    if (!Array.isArray(list)) return out;
    for (var i = 0; i < list.length && out.length < 200; i++) {
      var it = list[i] || {};
      var sku = String(it.sku || it.data?.sku || it.id || it.productId || '').trim();
      if (!sku) continue;
      out.push({
        sku: sku,
        // articul 供草稿「变体 SKU」映射 offer_id 使用（save_draft_skus 认 offer_id/articul）
        articul: sku,
        name: deepText(it.name || it.title || it.label),
        image: typeof it.image === 'string' ? it.image : deepText(it.image || it.coverImage || it.data?.coverImage)
      });
      addPrices(out[out.length - 1], it.data);
      addPrices(out[out.length - 1], it);
    }
    return out;
  }

  // webAspects: { aspects: [{ aspectName, aspectKey, variants: [{ sku, data:{ coverImage, searchableText } }] }] }
  function fromAspects(st) {
    var out = [];
    var aspects = st && Array.isArray(st.aspects) ? st.aspects : [];
    for (var a = 0; a < aspects.length && out.length < 200; a++) {
      var asp = aspects[a] || {};
      var label = deepText(asp.aspectName) || String(asp.aspectKey || '');
      var items = Array.isArray(asp.variants) ? asp.variants : (asp.items || []);
      for (var i = 0; i < items.length && out.length < 200; i++) {
        var v = items[i] || {};
        var sku = String(v.sku || v.data?.sku || '').trim();
        if (!sku) continue;
        var value = deepText(v.data && v.data.searchableText) || deepText(v.data && v.data.textRs);
        var img = (v.data && (v.data.coverImage || v.data.image)) || '';
        var parsed = splitAspect(label, value);
        out.push({
          sku: sku,
          articul: sku,
          name: value ? (label ? label + ': ' + value : value) : label,
          image: typeof img === 'string' ? img : '',
          aspect_label: label,
          aspect_value: value,
          color_name: parsed.color_name,
          size: parsed.size
        });
        addPrices(out[out.length - 1], v.data);
        addPrices(out[out.length - 1], v);
      }
    }
    return out;
  }

  // 把 aspect 的「维度名 + 取值」拆成编辑器变体表格需要的列：
  //   Цвет: чёрный              → color_name = чёрный
  //   Размер циферблата: 40mm    → size = 40mm
  // 维度名同时认中俄英（站点按访问地区会显示中文）。
  function splitAspect(label, value) {
    var out = { color_name: '', size: '' };
    var v = String(value || '').trim();
    if (!v) return out;
    var l = String(label || '').toLowerCase();
    if (/цвет|颜色|color/.test(l)) out.color_name = v;
    else if (/размер|尺寸|size|диаметр|диагональ/.test(l)) out.size = v;
    return out;
  }

  // 标签（hashtag）：优先 widget（webHashtags），再回退 DOM。
  // Ozon 的 tag chip 是指向搜索页的链接，href 里的井号编码成 %23，
  // 因此 DOM 兜底只认 text=%23 的锚点，不会把普通标题误判成标签。
  function normalizeHashtags(states) {
    var out = [];
    var st = pickByPrefix(states, 'webHashtags');
    if (st) {
      // 真实结构：{"badges":[{"text":"#новогоднийчехол","size":"SIZE_600",...}]}
      // Ozon 各版本用过 badges / tags / hashtags / items 几种键名，全兜一遍。
      var list = st.badges || st.tags || st.hashtags || st.items || st.hashtagList || [];
      if (!Array.isArray(list) && Array.isArray(st)) list = st;
      if (Array.isArray(list)) {
        for (var i = 0; i < list.length && out.length < 60; i++) {
          var item = list[i];
          pushHashtag(out, deepText(item));
          // badge 项可能把标签放在 text / name / title 上，deepText 已覆盖；
          // 这里再用 link 里的 %23 兜底（text 缺失时不至于整条丢）。
          if (item && typeof item === 'object' && !deepText(item)) {
            pushHashtagFromLink(out, item);
          }
        }
      }
    }
    var dom = collectHashtagsFromDom();
    for (var j = 0; j < dom.length && out.length < 60; j++) pushHashtag(out, dom[j]);
    return out;
  }

  function pushHashtagFromLink(out, item) {
    try {
      var s = JSON.stringify(item);
      var m = s.match(/%23([^&"]+)/);
      if (m) pushHashtag(out, decodeURIComponent(m[1]));
    } catch (e) { /* 忽略 */ }
  }

  function pushHashtag(out, raw) {
    var t = String(raw || '').replace(/\s+/g, ' ').trim().replace(/^#+/, '').trim();
    if (!t || t.length > 60) return;
    if (out.indexOf(t) < 0) out.push(t);
  }

  function collectHashtagsFromDom() {
    var out = [];
    var links;
    try {
      links = document.querySelectorAll('a[href*="%23"], a[href*="text=%23"]');
    } catch (e) {
      return out;
    }
    for (var i = 0; i < links.length && out.length < 60; i++) {
      var el = links[i];
      var href = String(el.getAttribute('href') || '');
      if (href.indexOf('%23') < 0) continue;
      var t = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
      // chip 文本本身就是 "#标签"；没有 # 前缀的不当作标签（可能是搜索词链接）。
      if (t.charAt(0) !== '#') continue;
      pushHashtag(out, t);
    }
    return out;
  }

  // 类目：优先 widget 里显式给出的 descriptionCategoryId / typeId（可直接用于属性 schema），
  // 面包屑只作候选（其 ?category= 是 highlight 分类 id，不等于 description_category_id，
  // 因此单独放在 crumbs 里、不冒充类目 id）。
  function normalizeCategory(states) {
    var out = { id: 0, typeId: 0, name: '', pathNames: [], crumbs: [] };
    var trackers = ['layoutTrackingInfo', 'trackingInfo'];
    for (var i = 0; i < trackers.length; i++) {
      var t = pickByPrefix(states, trackers[i]);
      if (!t || typeof t !== 'object') continue;
      out.id = out.id || Number(t.descriptionCategoryId || t.categoryId || 0) || 0;
      out.typeId = out.typeId || Number(t.typeId || 0) || 0;
    }
    var bc = pickByPrefix(states, 'breadCrumbs');
    var crumbs = bc && Array.isArray(bc.breadcrumbs) ? bc.breadcrumbs : [];
    for (var j = 0; j < crumbs.length; j++) {
      var info = categoryFromLink(crumbs[j].link);
      var name = deepText(crumbs[j].text);
      out.crumbs.push({
        name: name,
        categoryId: info.id,
        // Ozon 允许在类目路径后追加「品牌/高亮」筛选段（如 /category/xxx-19010/molti-77520534/），
        // 这种 crumb 不是新的类目层级，只是筛选条件，不能当类目名/类目 id 用。
        refine: info.refine
      });
      // 站点类目 ID：取面包屑里最深的「非筛选」层级（站点 /category/<slug>-<id>/ 的数字）。
      // 注意这与 Seller API 的 description_category_id 不同命名空间，仅作类目匹配线索。
      if (info.id > 0 && !info.refine) {
        // 逐级覆盖 → 循环结束时拿到的是「最深一级类目」的 id 与名字。
        out.siteCategoryId = info.id;
        if (name) {
          out.name = name;
          out.pathNames.push(name);
        }
      }
    }
    return out;
  }

  // 解析面包屑链接里的类目信息。
  //   /category/kuhonnye-prinadlezhnosti-30711/                  → {id:30711, refine:false}
  //   /category/terki-i-izmelchiteli-19010/molti-77520534/       → {id:19010, refine:true}
  // 第一个 /category/ 段才是类目本身，后续段是品牌/高亮筛选。
  function categoryFromLink(link) {
    var s = String(link || '');
    var m = s.match(/[?&]category=(\d+)/);
    var segs = s.split('/category/')[1];
    if (!segs) return { id: m ? parseInt(m[1], 10) || 0 : 0, refine: false };
    var parts = segs.split('/').filter(function (p) { return p; });
    var id = 0;
    if (parts.length) {
      var tail = parts[0].match(/-(\d+)$/);
      if (tail) id = parseInt(tail[1], 10) || 0;
    }
    if (!id && m) id = parseInt(m[1], 10) || 0;
    return { id: id, refine: parts.length > 1 };
  }

  // ================= 汇总 =================

  function normalize(states, source) {
    var chars = flattenCharacteristics(states);
    var images = normalizeImages(states);
    var desc = normalizeDescription(states);
    var heading = pickByPrefix(states, 'webProductHeading');
    var gallery = pickByPrefix(states, 'webGallery');
    var skuBox = pickByPrefix(states, 'webDetailSKU');
    var specs = parseSpecs(chars);
    var keys = [];
    for (var k in states) {
      if (Object.prototype.hasOwnProperty.call(states, k)) keys.push(k);
    }
    var full = {
      ok: chars.length > 0 || images.images.length > 0,
      source: source,
      sku: String((gallery && gallery.sku) || (skuBox && skuBox.copyText) || '').trim(),
      title: deepText(heading && heading.title),
      // 货号（webDetailSKU.copyText 形如 "2454320458"）→ 草稿「型号/货号」
      article: String((skuBox && skuBox.copyText) || '').trim(),
      brand: normalizeBrand(states, chars),
      barcode: parseBarcode(chars),
      images: images.images,
      coverImage: images.cover,
      description: desc.text,
      descriptionHtml: desc.html,
      // 描述里的图片（纯图型描述的正文）：编辑器「采集描述」用它渲染富文本。
      descriptionImages: desc.images,
      richJson: desc.richJson,
      characteristics: chars,
      specs: specs,
      hashtags: normalizeHashtags(states),
      variants: normalizeVariants(states),
      category: normalizeCategory(states),
      diag: { source: source, widgets: keys, missing: [] }
    };
    // 缺失项写进 diag，便于日志一眼看出是「Ozon 没给」还是「我们没解析到」。
    if (!full.brand.name) full.diag.missing.push('brand');
    if (!full.images.length) full.diag.missing.push('images');
    if (!full.characteristics.length) full.diag.missing.push('characteristics');
    if (!full.description && !full.descriptionImages.length) full.diag.missing.push('description');
    if (!full.barcode) full.diag.missing.push('barcode');
    // 结构探针：webAspects 是完整属性表（含真实属性 ID），结构随 Ozon 版本变动，
    // 因此额外回传一份截断样本，改版时可直接据此修正解析。
    // 结构探针：仅诊断模式（dump）回传原始样本，正常采集不背这部分体积。
    if (debugMode()) {
      var aspects = pickByPrefix(states, 'webAspects');
      if (aspects) full.diag.aspectsSample = JSON.stringify(aspects).slice(0, 1200);
      full.diag.charsSample = rawByPrefix(states, 'webCharacteristics').slice(0, 1200);
      full.diag.descSample = rawByPrefix(states, 'webDescription').slice(0, 800);
      full.diag.descSamples = rawAllByPrefix(states, 'webDescription')
        .map(function (s) { return s.slice(0, 600); })
        .slice(0, 4);
      full.diag.hashtagsSample = rawByPrefix(states, 'webHashtags').slice(0, 1200);
      full.diag.crumbsSample = rawByPrefix(states, 'breadCrumbs').slice(0, 1200);
      full.diag.tapTagsSample = rawByPrefix(states, 'tapTags').slice(0, 600);
      full.diag.trackingSample = rawByPrefix(states, 'layoutTrackingInfo').slice(0, 1500);
    }
    return full;
  }

  // 关键 widget 齐全（品牌 + 图集 + 特性）就不再额外发请求。
  function isSufficient(states) {
    if (!states) return false;
    var hit = 0;
    for (var i = 0; i < WIDGET_PREFIXES.length; i++) {
      if (pickByPrefix(states, WIDGET_PREFIXES[i])) hit++;
    }
    return hit >= 5 && !!pickByPrefix(states, 'webGallery') &&
      !!pickByPrefix(states, 'webCharacteristics');
  }

  async function main() {
    var errors = [];
    var states = collectFromDom();
    var source = 'data-state';
    if (!isSufficient(states) && !window.__OZON_PDP_STRUCT_OFFLINE__) {
      try {
        var fetched = await fetchWidgetStates();
        if (fetched && fetched.states) {
          // fetch 结果是完整 widgetStates，覆盖内联（内联可能只有部分块）。
          states = mergeStates(states, fetched.states);
          source = 'fetch:' + fetched.host;
        }
      } catch (e) {
        errors.push(String((e && e.message) || e));
      }
    }
    if (!states || !Object.keys(states).length) {
      return { ok: false, reason: 'no-widget-state', diag: { errors: errors } };
    }
    var out = normalize(states, source);
    if (specsOnly) {
      const current = {};
      addPrices(current, pickByPrefix(states, 'webPrice'));
      out.listingPrice = current.price || null;
      if (!out.sku) out.sku = pageSku(states);
    }
    if (!window.__OZON_PDP_STRUCT_OFFLINE__ && !specsOnly && out.variants.length) {
      try { await fillPrices(out.variants); } catch (_) { errors.push('变体价格补采失败'); }
    }
    out.diag.errors = errors;
    return out;
  }

  function mergeStates(base, extra) {
    var out = {};
    var k;
    for (k in base) if (Object.prototype.hasOwnProperty.call(base, k)) out[k] = base[k];
    for (k in extra) if (Object.prototype.hasOwnProperty.call(extra, k)) out[k] = extra[k];
    return out;
  }

  // 暴露纯函数供单测（Node + jsdom）直接调用，避免测试依赖网络与 DOM 细节。
  try {
    window.__OZON_PDP_STRUCT__ = {
      normalize: normalize,
      collectFromDom: collectFromDom,
      mergeStates: mergeStates,
      parseSpecs: parseSpecs,
      parseBarcode: parseBarcode,
      productPath: productPath
    };
  } catch (e) {}

  return main();
})();
