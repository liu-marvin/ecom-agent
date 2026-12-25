/**
 * 拼多多货源窗口「页面现场」探针（同步 IIFE，返回普通对象）。
 *
 * 用途：Rust 侧在发起图搜**之前**先问一句「这个窗口现在到底在什么页面上」，
 * 把历史故障从「图搜失败 stage=entry-not-found」前移到「导航压根没到批发站」。
 *
 * 判定要点：
 *  - `host` 不含 pinduoduo.com        → 导错域名（代理/重定向/上一次详情页残留）
 *  - `url` 含 /login 或 title 含「登录」→ 登录墙
 *  - `bodyLen` 极小且没有 input        → 白屏 / 风控拦截页
 *  - `hasCamera`                      → 图搜入口（相机）是否已在 DOM 里
 *  - `noResult`                       → 「抱歉，没有找到相关商品」空搜索结果页
 *
 * 与 pdd_image_search.js 的 `pageSnapshot` 字段保持一致，便于同一套日志阅读。
 */
(() => {
  const s = {
    url: '',
    host: '',
    title: '',
    bodyLen: 0,
    bodyHead: '',
    inputs: 0,
    fileInputs: 0,
    hasSearchInput: false,
    hasCamera: false,
    cameraSelector: '',
    useHrefs: [],
    iconClasses: [],
    /** 是否命中拼多多频控文案（与 pdd_extract_detail.js 的 RISK_RE 保持一致） */
    riskLimited: false,
    riskText: '',
    /** 是否出现滑块拼图/安全验证浮层（需人工过一次，与另两个探针口径一致） */
    captchaPresent: false,
    captchaText: '',
    /** 是否是无关键词的「抱歉，没有找到相关商品」空结果页（不可复用作图搜起手页） */
    noResult: false,
    noResultText: '',
  };
  const RISK_RE = /操作[^，。！\s]{0,4}频繁|请稍后再试|访问[^，。！\s]{0,4}频繁|请求[^，。！\s]{0,4}频繁/;
  const CAPTCHA_RE = /请向右滑块完成拼图|向右滑块|拖动滑块|滑动拼图|滑块验证|拼图验证|请完成安全验证|安全验证|安全校验/;
  // 与 pdd_parse_result.js 的 NO_RESULT_PHRASES 同口径（那里是数组，这里是正则，
  // 两处都由本仓维护、短语保持一致即可，不为一个数组新建共享模块）。
  // 裸 /search 无关键词时站点会渲染这个空态；它虽有相机入口，却不是健康的
  // 图搜起手页：游客态下复用它，会把「空搜索页」误当成图搜结果并落库为无同款。
  const NO_RESULT_RE = /抱歉[^，。！\s]{0,4}没有找到相关|没有找到相关|未找到相关|暂无相关|暂无商品|暂无结果|没有搜索到|无搜索结果/;
  const CAMERA_SELECTORS = [
    '.input-container .img-icon',
    '[class*="input-container"] [class*="img-icon"]',
    '[class*="img-icon"]',
    'use[href*="camera"]',
    'use[xlink\\:href*="camera"]',
    '[class*="camera"]',
  ];
  try { s.url = String(location.href || '').slice(0, 300); } catch (_) {}
  try { s.host = String(location.hostname || ''); } catch (_) {}
  try { s.title = String(document.title || '').slice(0, 120); } catch (_) {}
  try {
    const t = (document.body && (document.body.innerText || document.body.textContent)) || '';
    s.bodyLen = String(t).length;
    s.bodyHead = String(t).replace(/\s+/g, ' ').trim().slice(0, 200);
    s.riskText = (String(t).match(RISK_RE) || [''])[0];
    s.riskLimited = s.riskText.length > 0;
    s.captchaText = (String(t).match(CAPTCHA_RE) || [''])[0];
    s.captchaPresent = s.captchaText.length > 0;
    s.noResultText = (String(t).match(NO_RESULT_RE) || [''])[0];
    s.noResult = s.noResultText.length > 0;
  } catch (_) {}
  // iframe 形态的验证组件：iframe 内文本取不到，只能查 src 特征。
  if (!s.captchaPresent) {
    try {
      const f = Array.from(document.querySelectorAll('iframe'))
        .map((x) => String(x.getAttribute('src') || ''))
        .find((src) => /verify|captcha|slider/i.test(src));
      if (f) { s.captchaPresent = true; s.captchaText = 'iframe:' + f.slice(0, 80); }
    } catch (_) {}
  }
  // 弹层容器兜底：类名/id 带 captcha/verify 且内含滑块语义，避免「已验证商家」误伤。
  if (!s.captchaPresent) {
    try {
      const t = Array.from(document.querySelectorAll(
        '[class*="captcha"], [class*="verify"], [id*="captcha"], [id*="verify"]'
      )).map((n) => String((n.innerText || n.textContent) || ''))
        .find((x) => /滑块|拼图|拖动/.test(x));
      if (t) { s.captchaPresent = true; s.captchaText = t.replace(/\s+/g, ' ').trim().slice(0, 80); }
    } catch (_) {}
  }
  try { s.inputs = document.querySelectorAll('input').length; } catch (_) {}
  try { s.fileInputs = document.querySelectorAll('input[type="file"]').length; } catch (_) {}
  try { s.hasSearchInput = !!document.querySelector('input:not([type="file"])'); } catch (_) {}
  for (const sel of CAMERA_SELECTORS) {
    try {
      const el = document.querySelector(sel);
      if (el) {
        let r = null;
        try { r = el.getBoundingClientRect(); } catch (_) {}
        if (r && r.width > 0 && r.height > 0) { s.hasCamera = true; s.cameraSelector = sel; break; }
      }
    } catch (_) {}
  }
  try {
    s.useHrefs = Array.from(document.querySelectorAll('use')).slice(0, 30)
      .map((u) => u.getAttribute('href') || u.getAttribute('xlink:href') || '')
      .filter(Boolean);
  } catch (_) {}
  try {
    s.iconClasses = Array.from(document.querySelectorAll('[class]')).slice(0, 2000)
      .map((el) => {
        const c = el.className;
        if (typeof c === 'string') return c;
        if (c && typeof c.baseVal === 'string') return c.baseVal;
        return '';
      })
      .filter((n) => /icon|camera|image|search|photo|scan/i.test(n))
      .slice(0, 25);
  } catch (_) {}
  return s;
})()
