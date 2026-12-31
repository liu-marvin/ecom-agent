/**
 * 毛子 ERP 商品详情页（PDP）面板探针（A2' 补全层）。
 *
 * PDP 上毛子插件渲染在 `.mz-widget-product` Vue 容器内，字段比列表页更全，
 * 且不使用 `[data-mz-widget]` 属性，因此不能复用 `maozi_panel_extract.js` 的容器选择器。
 * 本探针复用其字段名映射与解析规则，输出与 `maozi_panel_extract.js` 同构的
 * `{ widgets_found, data: { "<sku>": { fields } } }`，供 Rust 侧直接复用
 * `parse_maozi_panel_page()`，无需重复实现字段映射。
 */
(() => {
  function clean(s) {
    return String(s || '').replace(/^[：:\s]+/, '').replace(/[：:\s]+$/, '').trim();
  }

  function collectRateTags(lines, labels, maxTags) {
    let start = -1, used = '';
    for (let i = 0; i < lines.length; i++) {
      const hit = labels.find(l => lines[i].indexOf(l) !== -1);
      if (hit) { start = i; used = hit; break; }
    }
    if (start < 0) return '';
    const line = lines[start];
    let tail = line.slice(line.indexOf(used) + used.length);
    const nextLabel = /[\u4e00-\u9fa5A-Za-z][\u4e00-\u9fa5A-Za-z（）()]{1,}[：:]/.exec(tail);
    if (nextLabel) {
      const before = tail.slice(0, nextLabel.index);
      const after = tail.slice(nextLabel.index + nextLabel[0].length);
      const firstVal = /\d+(?:\.\d+)?\s*%/.exec(after);
      tail = before + (firstVal ? after.slice(firstVal.index + firstVal[0].length) : '');
    }
    const tags = [];
    const re = /(\d+(?:\.\d+)?\s*%)/g;
    let m;
    while ((m = re.exec(tail)) !== null && tags.length < maxTags) tags.push(m[1]);
    for (let i = start + 1; i < lines.length && tags.length < maxTags; i++) {
      const next = lines[i].trim();
      if (!/^\d+(?:\.\d+)?\s*%$/.test(next)) break;
      tags.push(next);
    }
    return tags.join('');
  }

  const FIELD_ALIASES = {
    '类目': ['类目'],
    'rFBS佣金': ['rFBS佣金', 'rFBS佣金（按售价）', 'rFBS 佣金'],
    'FBP佣金': ['FBP佣金', 'FBP佣金（按售价）'],
    'SKU': ['SKU'],
    '品牌': ['品牌'],
    '月销量': ['月销量'],
    '月销售额': ['月销售额'],
    '月周转动态': ['月周转动态'],
    '日销量': ['日销量'],
    '日销售额': ['日销售额'],
    '广告费占比': ['广告费占比', '广告费占比（近30天）', '广告率占比'],
    '参与促销天数': ['参与促销天数'],
    '参与促销的折扣': ['参与促销的折扣'],
    '促销活动的转化率': ['促销活动的转化率'],
    '付费推广天数': ['付费推广天数'],
    '商品卡浏览量': ['商品卡浏览量'],
    '商品卡加购率': ['商品卡加购率'],
    '搜索目录浏览量': ['搜索目录浏览量'],
    '搜索目录加购率': ['搜索目录加购率'],
    '展示转化率': ['展示转化率'],
    '商品点击率': ['商品点击率'],
    '发货模式': ['发货模式'],
    '退货取货费': ['退货取货费'],
    '退货取消率': ['退货取消率'],
    '长宽高': ['长宽高', '长 宽 高', '尺寸', '体积', '规格', '包装尺寸', '产品尺寸', '外形尺寸'],
    '重量': ['重量', '重 量', '净重', '毛重', '产品重量', '总重'],
    '上架时间': ['上架时间'],
    '跟卖列表': ['跟卖列表'],
    '跟卖最低价': ['跟卖最低价'],
    '跟卖最高价': ['跟卖最高价'],
  };

  const CANONICAL_KEYS = Object.keys(FIELD_ALIASES);
  const ALL_FIELD_NAMES = CANONICAL_KEYS.flatMap(k => FIELD_ALIASES[k]);
  // 未就绪诊断字段：供 Rust 侧 WARN 输出，区分「容器未渲染 / 文本为空 / 字段空 / SKU 缺失」。
  const result = {
    widgets_found: 0,
    data: {},
    diagnostic: {
      reason: "widget_absent",
      widget_found: false,
      text_len: 0,
      lines: 0,
      fields: 0,
      sku: "",
      sku_source: "",
      href: typeof location !== "undefined" ? String(location.href || "") : "",
    },
  };

  function canonicalKey(name) {
    for (const canonical of CANONICAL_KEYS) {
      if (FIELD_ALIASES[canonical].includes(name)) return canonical;
    }
    return name;
  }

  const widget = document.querySelector('.mz-widget-product');
  if (!widget) return result;
  const text = (widget.innerText || widget.textContent || '').replace(/\u00a0/g, ' ');
  result.diagnostic.widget_found = true;
  result.diagnostic.text_len = text.length;
  const lines = text.split('\n').map(clean).filter(s => s.length > 0);
  result.diagnostic.lines = lines.length;
  if (lines.length === 0) {
    result.diagnostic.reason = "widget_empty";
    return result;
  }

  const fields = {};
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.includes('：') || line.includes(':')) {
      const sepIndex = line.search(/[：:]/);
      const maybeKey = clean(line.slice(0, sepIndex));
      const maybeVal = clean(line.slice(sepIndex + 1));
      const matched = ALL_FIELD_NAMES.find(f => maybeKey === f);
      if (matched && maybeVal) {
        fields[canonicalKey(matched)] = maybeVal;
        continue;
      }
    }
    const matchedKey = ALL_FIELD_NAMES.find(f => line === f);
    if (matchedKey && i + 1 < lines.length) {
      const val = clean(lines[i + 1]);
      if (val) {
        fields[canonicalKey(matchedKey)] = val;
        i++;
      }
    }
  }

  const rateFields = [
    ['rFBS佣金', ['rFBS佣金', 'rFBS 佣金'], 3],
    ['FBP佣金', ['FBP佣金'], 3],
    ['广告费占比', ['广告费占比', '广告率占比'], 1],
  ];
  const rateCount = s => (String(s || '').match(/\d+(?:\.\d+)?\s*%/g) || []).length;
  for (const [key, labels, max] of rateFields) {
    const tags = collectRateTags(lines, labels, max);
    if (!tags) continue;
    const cur = fields[key];
    if (rateCount(tags) > rateCount(cur) || rateCount(cur) > max || /[\u4e00-\u9fa5]/.test(String(cur || ''))) {
      fields[key] = tags;
    }
  }

  // 优先用面板文本里的 SKU；兜底从 PDP URL 中提取（/product/<slug>-<sku>/）。
  let sku = String(fields['SKU'] || '').replace(/[^\d]/g, '');
  if (sku) result.diagnostic.sku_source = "panel";
  if (!sku) {
    const m = location.pathname.match(/[-/](\d{6,})\/?$/);
    sku = m ? m[1] : '';
    if (sku) result.diagnostic.sku_source = "url";
  }
  result.diagnostic.sku = sku;
  result.diagnostic.fields = Object.keys(fields).length;
  if (!sku) {
    result.diagnostic.reason = "sku_missing";
    return result;
  }
  if (Object.keys(fields).length === 0) {
    result.diagnostic.reason = "fields_empty";
    return result;
  }

  // 与 Rust parse_maozi_fields 的 has_any 对齐：容器骨架先渲染、数据后异步填充，
  // 仅当至少一个核心业务字段填入真实值才算面板就绪，避免轮询过早退出。
  function hasRealPanelValue(f) {
    const real = (key) => {
      const s = String(f[key] || '').trim();
      if (!s || s === '--' || s === '—' || s === '暂无数据' || s === '-') return false;
      return /\d/.test(s) && Number(s.replace(/[^\d.]/g, '')) > 0;
    };
    const text = (key) => {
      const s = String(f[key] || '').trim();
      return Boolean(s) && s !== '--' && s !== '—' && s !== '暂无数据' && s !== '-';
    };
    return text('类目')
      || real('月销量')
      || real('月销售额')
      || real('rFBS佣金')
      || real('广告费占比')
      || real('重量')
      || text('上架时间')
      || real('跟卖数量')
      || /[1-9]\d*\s*个卖家/.test(String(f['跟卖列表'] || ''));
  }

  // 只读当前商品的其他卖家组件；不把推荐卡、优惠价或卖家总数当逐店明细。
  if (location.pathname.match(/[-/](\d+)\/?$/)?.[1] === sku) {
    const best = document.querySelector('[data-widget="webBestSeller"]')?.innerText || '';
    const quote = best.match(/^Есть дешевле\s+от\s+([\d\s]+(?:[.,]\d+)?)\s*₽\s+(\d+)\s*$/i);
    const amount = Number(quote?.[1].replace(/\s/g, '').replace(',', '.'));
    const current = Number(fields['跟卖最低价']?.match(/₽\s*([\d.]+)/)?.[1]);
    if (amount > 0 && Number(quote[2]) > 0 && (!(current > 0) || amount < current)) {
      fields['跟卖最低价'] = '₽' + amount;
      fields['跟卖数量'] = quote[2];
      result.diagnostic.quote_source = 'webBestSeller';
    }
    const attrs = document.querySelector('[data-widget="webCharacteristics"]')?.innerText || '';
    const weight = attrs.match(/(?:^|\n)Вес товара, г\s*\n([\d.,]+)(?:\n|$)/);
    if (!/\d/.test(fields['重量'] || '') && Number(weight?.[1].replace(',', '.')) > 0 &&
        attrs.includes('Артикул\n' + sku + '\n')) {
      fields['重量'] = weight[1].replace(',', '.') + 'g';
      result.diagnostic.weight_source = 'webCharacteristics';
    }
  }
  result.diagnostic.sales_missing = !/\d/.test(fields['月销量'] || '');
  const ready = hasRealPanelValue(fields);
  result.diagnostic.reason = ready ? "ok" : "widget_placeholder";
  result.widgets_found = ready ? 1 : 0;
  result.data[sku] = fields;
  // 同 SKU 的商品主价；只认主价格组件，不读推荐卡、分期和划线价。
  if (String(location.pathname).match(/(\d+)\/?$/)?.[1] === sku) {
    const priceBox = document.querySelector('[data-widget="webPrice"]');
    const amounts = [];
    for (const el of priceBox?.querySelectorAll("span") || []) {
      const value = (el.innerText || el.textContent || "").replace(/\s/g, "");
      if (!/^\d+(?:[.,]\d+)?₽$/.test(value) || el.closest("del,s,strike")) continue;
      if (getComputedStyle(el).textDecorationLine?.includes("line-through")) continue;
      const n = Number(value.slice(0, -1).replace(",", "."));
      if (n > 0 && !amounts.includes(n)) amounts.push(n);
    }
    const card = /[Кк]арт|[Сс]ч[её]т|[Бб]анками/.test(priceBox?.innerText || "");
    if (!card || amounts.length >= 2) result.listingPrice = amounts[card ? 1 : 0];
  }
  return result;
})()
