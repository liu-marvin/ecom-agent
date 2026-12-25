
(() => {
  function clean(s) {
    return String(s || '').replace(/^[：:\s]+/, '').replace(/[：:\s]+$/, '').trim();
  }

  // 插件把 rFBS/FBP 佣金渲染成三个独立百分比 Tag，label 与值可能黏连且没有冒号，
  // 逐行 label:value 提取会整段丢失或只取到第一档。这里按 label 出现位置向后收集
  // 纯百分比 Tag；遇到含中文的下一行（下一个字段 label）立即停止，避免串档。
  function collectRateTags(lines, labels, maxTags) {
    let start = -1;
    let used = '';
    for (let i = 0; i < lines.length; i++) {
      const hit = labels.find(l => lines[i].indexOf(l) !== -1);
      if (hit) { start = i; used = hit; break; }
    }
    if (start < 0) return '';
    const line = lines[start];
    let tail = line.slice(line.indexOf(used) + used.length);
    // 同一行里若出现下一个字段 label（如「广告费占比：」），把该 label 及其
    // 第一个数值划给那个字段，其余尾部纯 % Tag 仍属当前字段继续收集。
    // 既不把广告率误收成佣金档位，也不会把佣金后两档一起丢掉。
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
      // 只收「整行纯百分比」的独立 Tag，遇到下一个字段或杂项文本立即停。
      const next = lines[i].trim();
      if (!/^\d+(?:\.\d+)?\s*%$/.test(next)) break;
      tags.push(next);
    }
    return tags.join('');
  }

  // 插件面板中可能出现的所有字段名（来自 I_array.js 的 name）。
  // 注意：毛子插件真实渲染时部分字段名带空格（如「长 宽 高」「重 量」），
  // 但 Rust 解析侧统一使用无空格规范 key（长宽高/重量），因此匹配后需做别名映射。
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
    '搜索目录浏览量': ['搜索目录浏览量'],
    '商品卡加购率': ['商品卡加购率'],
    '搜索目录加购率': ['搜索目录加购率'],
    '展示转化率': ['展示转化率'],
    '商品点击率': ['商品点击率'],
    '发货模式': ['发货模式'],
    '退货取消率': ['退货取消率'],
    '上架时间': ['上架时间'],
    '跟卖列表': ['跟卖列表'],
    '跟卖最低价': ['跟卖最低价'],
    '跟卖最高价': ['跟卖最高价'],
    // 尺寸/重量：插件可能带空格或同义词，规范 key 固定为无空格
    // 常见变体：尺寸/体积/规格/包装尺寸/产品尺寸；净重/毛重/产品重量
    '长宽高': ['长宽高', '长 宽 高', '尺寸', '体积', '规格', '包装尺寸', '产品尺寸', '外形尺寸'],
    '重量': ['重量', '重 量', '净重', '毛重', '产品重量', '总重']
  };

  const CANONICAL_KEYS = Object.keys(FIELD_ALIASES);
  const ALL_FIELD_NAMES = CANONICAL_KEYS.flatMap(k => FIELD_ALIASES[k]);

  // 返回结构：{ widgets_found: number, data: { sku: { fields } } }
  // widgets_found > 0 表示插件已渲染；=0 表示插件未加载/未登录/页面无面板
  const result = { widgets_found: 0, data: {} };

  // 把插件渲染的字段名（可能带空格）映射为 Rust 解析使用的规范 key。
  function canonicalKey(name) {
    for (const canonical of CANONICAL_KEYS) {
      if (FIELD_ALIASES[canonical].includes(name)) return canonical;
    }
    return name;
  }

  // 真实插件容器：外层 <div id="mz-insertion-{pos}-{sku}">，内层 <div data-mz-widget="{sku}">
  const widgets = Array.from(document.querySelectorAll('[data-mz-widget]'));
  result.widgets_found = widgets.length;
  if (widgets.length === 0) {
    return result;
  }

  for (const widget of widgets) {
    const sku = widget.getAttribute('data-mz-widget');
    if (!sku || !/^\d+$/.test(sku)) continue;

    const text = (widget.innerText || widget.textContent || '').replace(/\u00a0/g, ' ');
    const lines = text
      .split('\n')
      .map(s => clean(s))
      .filter(s => s.length > 0);

    const fields = {};

    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];

      // 情况 A：单行内包含分隔符 "类目：住宅和花园/沥水篮"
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

      // 情况 B：字段名和值分在两行
      const matchedKey = ALL_FIELD_NAMES.find(f => line === f);
      if (matchedKey && i + 1 < lines.length) {
        const val = clean(lines[i + 1]);
        if (val) {
          fields[canonicalKey(matchedKey)] = val;
          i++;
        }
      }
    }

    // 佣金/广告率无条件提取：不能挂在「类目或 SKU 缺失」的兜底门控下，
    // 否则类目/SKU 正常时佣金三档永远进不了面板 JSON（表现为类目佣金与广告率全 0）。
    // 只在「新串档数更多」或「原值混入别的字段 label」时覆盖，避免三档退化成一档。
    const rateFields = [
      ['rFBS佣金', ['rFBS佣金', 'rFBS 佣金'], 3],
      ['FBP佣金', ['FBP佣金'], 3],
      ['广告费占比', ['广告费占比', '广告率占比'], 1]
    ];
    const rateCount = s => (String(s || '').match(/\d+(?:\.\d+)?\s*%/g) || []).length;
    for (const [key, labels, max] of rateFields) {
      const tags = collectRateTags(lines, labels, max);
      if (!tags) continue;
      const cur = fields[key];
      // 原值档数超出上限（混进了别的字段）、含中文 label、或新串档数更多时才覆盖。
      if (rateCount(tags) > rateCount(cur)
          || rateCount(cur) > max
          || /[\u4e00-\u9fa5]/.test(String(cur || ''))) {
        fields[key] = tags;
      }
    }

    // 兜底：用正则从完整文本中提取关键字段
    if (!fields['类目'] || !fields['SKU']) {
      const fullText = lines.join('\n');
      const patterns = [
        { key: '类目', regex: /类目[：:\s]*([^\n]+)/ },
        { key: 'rFBS佣金', regex: /rFBS佣金[：:\s]*([^\n]+)/ },
        { key: 'FBP佣金', regex: /FBP佣金[：:\s]*([^\n]+)/ },
        { key: 'SKU', regex: /SKU[：:\s]*(\d{6,})/ },
        { key: '品牌', regex: /品牌[：:\s]*([^\n]+)/ },
        { key: '月销量', regex: /月销量[：:\s]*([\d\s,]+)/ },
        { key: '月销售额', regex: /月销售额[：:\s]*([^\n]+)/ },
        { key: '月周转动态', regex: /月周转动态[：:\s]*([^\n]+)/ },
        { key: '广告费占比', regex: /广告费占比[：:\s]*([^\n]+)/ },
        { key: '长宽高', regex: /长\s*宽\s*高[：:\s]*([^\n]+)/ },
        { key: '长宽高', regex: /(?:尺寸|体积|规格|包装尺寸|产品尺寸|外形尺寸)[：:\s]*([^\n]+)/ },
        { key: '重量', regex: /重\s*量[：:\s]*([^\n]+)/ },
        { key: '重量', regex: /(?:净重|毛重|产品重量|总重)[：:\s]*([^\n]+)/ },
        { key: '发货模式', regex: /发货模式[：:\s]*([^\n]+)/ },
        { key: '上架时间', regex: /上架时间[：:\s]*([^\n]+)/ },
        { key: '跟卖列表', regex: /跟卖列表[：:\s]*([^\n]+)/ },
        { key: '跟卖最低价', regex: /跟卖最低价[：:\s]*([^\n]+)/ },
        { key: '跟卖最高价', regex: /跟卖最高价[：:\s]*([^\n]+)/ }
      ];
      for (const p of patterns) {
        if (!fields[p.key]) {
          const match = fullText.match(p.regex);
          if (match) {
            fields[p.key] = clean(match[1]);
          }
        }
      }
    }

    if (Object.keys(fields).length > 0) {
      result.data[sku] = fields;
    }
  }

  return result;
})()
