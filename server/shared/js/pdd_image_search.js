/**
 * 拼多多批发站「以图搜款」注入探针。
 *
 * 拼多多不支持像 1688 那样把图片地址塞进 URL 直接搜同款，只能走页面自带的
 * 「上传图片」入口。因此这里做的是**模拟用户上传**：把图片字节包成 File，
 * 塞进页面的 `<input type="file">` 并派发 input / change 事件，
 * 剩下的搜索动作由拼多多自己的逻辑完成（与参考插件 pdd-image-search.js 同思路）。
 *
 * 数据来源：`window.__JZC_PDD_IMAGE_DATA_URL__` —— 由 Electron 主进程在调用本脚本前
 * 写好（主进程用 node 侧 https 下载，不受页面跨域限制，也不会让 MB 级 base64 过 stdio）。
 *
 * 执行环境：页面主世界（Electron pddWindow），异步 IIFE 表达式，返回可直接结构化克隆的对象。
 *
 * ---------------------------------------------------------------------------
 * 页面真实结构（2026-10 从批发站前端 chunk 反查确认，勿凭猜测改选择器）：
 *
 *   <div class="input-container">
 *     <div class="sc-xxx LjvDl">
 *       <span class="beast-icon search-icon"><svg>#icon-search_line</svg></span>   ← 放大镜（先出现）
 *       <span class="beast-icon img-icon">  <svg>#icon-camera_filled</svg></span> ← 相机（图搜入口）
 *       <input value="">                                                          ← 搜索词输入框
 *     </div>
 *   </div>
 *
 * 点击相机 → 受控 Popover 的 dropdownVisible 置 2 → 渲染上传层：
 *   <div class="...">                      ← react-dropzone getRootProps
 *     <div class="drag-area">
 *       <input type="file" accept=".jpg,.jpeg,.png" style="display:none">
 *       拖拽图片到这里
 *     </div>
 *     <div class="bottom"><button>选择文件</button><div class="close">×</div></div>
 *   </div>
 *
 * 上传成功后页面自己 push 到 `/search?imgUrl=<上传返回的 imageUrl>`，本探针不负责跳转。
 *
 * ---------------------------------------------------------------------------
 * 历史失败原因（勿退回旧写法）：
 *
 * ① **入口选错**：旧版把所有候选拼成一个 `querySelectorAll(...).find(isVisible)`，
 *    `.search-icon`（放大镜）在 DOM 里排在 `.img-icon`（相机）之前，于是每次都点中
 *    放大镜 —— 只触发搜索，永远不会出现上传层。
 *    → 现在改为**有序候选逐个尝试**，`.input-container .img-icon` 优先级最高。
 *
 * ② **缺 hover，弹层被覆盖**：相机的 onClick 是 `2===d ? f(0) : f(2)`，
 *    而外层 Popover 的 `onVisibleChange` 是 `2!==d && n && f(1)`。真实用户先 hover
 *    搜索框（Popover 已开，d 已是 1），再点相机时 f(2) 才是最后状态；若直接发
 *    `element.click()` 跳过 hover，Popover 从关到开会触发 onVisibleChange(true)，
 *    把 d 覆盖回 1 → 弹出的是「历史搜索」层，没有 input。
 *    → 现在点击前先派发完整 mouseover/mouseenter 序列，再发指针+鼠标点击序列。
 *
 * ③ 兜底：弹层状态是 toggle（`2===d ? f(0) : f(2)`），单次点击失败后再点一次会关闭。
 *    因此采用「点 → 验 → 重试」，重试前若检测到残留弹层会先发 Escape/点关闭再重来。
 *
 * ④ **入口未渲染就放弃**（2026-10-30 修复）：批发站是 SPA，`document.readyState === 'complete'`
 *    只代表文档解析完，header 搜索框可能还在水合/异步渲染。旧版一发现入口不存在就
 *    立刻返回 `entry-not-found`，把「页面还没画出来」误判成「页面结构变了」。
 *    → 现在首轮给入口一个等待窗口（`ENTRY_WAIT`，默认 12s，测试可用
 *      `window.__JZC_PDD_ENTRY_WAIT_MS__` 覆盖），期间 MutationObserver + 超时双保险。
 *
 * ⑤ **失败不带现场**（2026-10-30 修复）：以前失败只回传 stage，日志里看不出页面到底
 *    停在哪（登录墙？风控验证？导航到了别的域名？空白页？），只能靠猜。
 *    → 现在失败必回传 `page` 快照（url/title/body 摘要/input 数量/svg 图标引用/含
 *      icon 的 class 清单），并按现场把 stage 细分为
 *      `wrong-page` / `login-wall` / `rate-limited` / `captcha` / `blank-page` / `entry-not-found`。
 *
 * ⑥ **注入了无效 input → 页面毫无反应**（2026-10-31 修复）：旧版 `openUploadLayer()`
 *    一进来就 `findInput()`（含兜底 `input[type="file"]`），而批发站初始 DOM 里本就
 *    带着隐藏的 file input —— 于是**相机根本没被点**，图片被注入进一个没人监听的
 *    input：页面不弹层、不上传、不跳转，探针却回 `ok=true`，上层白等到 30s 超时。
 *    → 现在：
 *      · 只有「上传层容器 `.drag-area` **可见**」才认为层已打开，才取层内 input；
 *      · 兜底 file input 只认「点击相机之后**新出现**」的那一个（点击前先拍快照）；
 *      · 注入后 6s 内既没 `.uploading` 也没跳到 `/search?imgUrl=` ⇒ 回 `ok=false`
 *        并带上 `stage/observed/上传层已开` 现场，不再假成功。
 */
(() => { return new Promise(async (resolve) => {
  // 拼多多 react-dropzone 的 maxSize 就是 5242880，与这里保持一致
  const MAX_BYTES = 5 * 1024 * 1024;
  /** 单次点击后等上传层出现的时长 */
  const LAYER_WAIT = 2500;
  /** 最多点击几轮（弹层是 toggle，重试可自愈「第一次开出别的层」） */
  const MAX_CLICK_ATTEMPTS = 3;
  /** 等 React 把事件挂到 SSR 节点上的上限 */
  const REACT_READY_WAIT = 6000;
  /**
   * 注入后观察页面是否有反应的时长（用于区分「事件生效」与「事件没生效」）。
   * 2s 太短：上传请求 + 状态更新偶尔要 3~5s，会导致误判「无反应」。
   * 测试可注入 window.__JZC_PDD_INJECT_OBSERVE_MS__ 覆盖，避免用例真等 6s。
   */
  const INJECT_OBSERVE = (typeof window.__JZC_PDD_INJECT_OBSERVE_MS__ === 'number'
    && window.__JZC_PDD_INJECT_OBSERVE_MS__ >= 0)
    ? window.__JZC_PDD_INJECT_OBSERVE_MS__
    : 6000;
  /** 入口未出现时的等待上限（SPA 水合）。测试可注入 window.__JZC_PDD_ENTRY_WAIT_MS__ 覆盖。 */
  const DEFAULT_ENTRY_WAIT = 12000;
  const ENTRY_WAIT = (typeof window.__JZC_PDD_ENTRY_WAIT_MS__ === 'number'
    && window.__JZC_PDD_ENTRY_WAIT_MS__ >= 0)
    ? window.__JZC_PDD_ENTRY_WAIT_MS__
    : DEFAULT_ENTRY_WAIT;

  /** 上传层容器（react-dropzone 的根节点）。它「可见」= 弹层真的开着。 */
  const LAYER_SELECTORS = ['.drag-area', '[class*="drag-area"]'];

  /** 上传层内的 file input —— 唯一可信的上传目标。 */
  const LAYER_INPUT_SELECTORS = [
    '.drag-area input[type="file"]',
    '[class*="drag-area"] input[type="file"]'
  ];

  /**
   * 兜底 file input 候选：**只认「点击相机之后新出现」的那一个**。
   * 绝不能直接拿页面上现存的 file input 当目标 —— 批发站初始 DOM 里就带着隐藏的
   * file input，注入它不会触发任何上传动作（页面毫无反应、也不跳转）。
   */
  const LOOSE_INPUT_SELECTORS = [
    'input[type="file"][accept=".jpg,.jpeg,.png"]',
    'input[type="file"][accept*=".jpg"]',
    'input[type="file"][accept*="image"]',
    'input[type="file"]'
  ];

  /**
   * 「以图搜款」入口候选，**按优先级逐个尝试**，不可合并成一个选择器。
   * 合并会让 `.search-icon`（放大镜，DOM 中排在前面）被优先命中，点击无效。
   *
   * 顺序原则：先精确 class，再 svg 图标引用，最后模糊 class。
   * 任何情况下都不得把「放大镜/搜索」类选择器放在相机之前。
   */
  const ENTRY_SELECTORS = [
    '.input-container .img-icon',          // 批发站 header 搜索框（当前线上结构）
    '.input-container [class*="img-icon"]',
    '[class*="input-container"] [class*="img-icon"]',
    '[class*="img-icon"]',
    'use[href*="camera"]',                 // sprite 图标引用，命中后上溯到可点击容器
    'use[xlink\\:href*="camera"]',
    'use[href*="photo"]',
    'use[xlink\\:href*="photo"]',
    'use[href*="scan"]',
    'use[xlink\\:href*="scan"]',
    '[class*="camera"]',
    '[class*="ImgSearch"]',
    '[class*="imgSearch"]',
    '[class*="imageSearch"]'
  ];

  /** 图搜入口的文案特征（class 全改版时的最后兜底）。 */
  const ENTRY_TEXT_RE = /以图\s*搜|图片\s*搜索|拍照\s*搜|搜同款|上传图片|找同款/;

  const out = {
    ok: false,
    reason: '',
    // —— 对外契约字段（Rust 侧读 ok / reason / size）——
    inputFound: false,
    clickedEntry: false,
    size: 0,
    // —— 诊断字段：失败时回传，下次不必再靠猜 ——
    stage: 'init',
    attempts: 0,
    entrySelector: '',
    layerSeen: false,
    observed: '',
    waitedMs: 0,
    page: null,
  };

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  /** 元素是否真实可见（排除 display:none / 零尺寸的隐藏节点）。 */
  function isVisible(el) {
    try {
      const r = el.getBoundingClientRect();
      return !!(r && r.width > 0 && r.height > 0);
    } catch (_) { return false; }
  }

  /** React 是否已把 fiber/props 挂到这个 DOM 节点上（=事件已绑定）。 */
  function isReactBound(el) {
    try {
      return Object.keys(el).some(
        (k) => k.indexOf('__reactFiber$') === 0 || k.indexOf('__reactProps$') === 0
      );
    } catch (_) { return false; }
  }

  /** 收集 document + 开放 shadow root + 同源 iframe 文档，作为查询根。 */
  function collectRoots() {
    const roots = [document];
    const seen = new Set();
    const walk = (root) => {
      if (!root || seen.has(root)) return;
      seen.add(root);
      let nodes;
      try { nodes = Array.from(root.querySelectorAll('*')); } catch (_) { return; }
      for (const el of nodes) {
        if (el.shadowRoot) {
          roots.push(el.shadowRoot);
          walk(el.shadowRoot);
        }
        if (el.tagName === 'IFRAME') {
          try {
            const d = el.contentDocument;
            if (d) { roots.push(d); walk(d); }
          } catch (_) { /* 跨域 iframe：读不到，跳过 */ }
        }
      }
    };
    walk(document);
    return roots;
  }

  let cachedRoots = null;
  function roots() {
    if (!cachedRoots) cachedRoots = collectRoots();
    return cachedRoots;
  }

  /** 快路径 + 深路径的 querySelectorAll。 */
  function queryAll(selector, deep) {
    const hits = [];
    if (!deep) {
      try { return Array.from(document.querySelectorAll(selector)); } catch (_) { return hits; }
    }
    for (const root of roots()) {
      try { hits.push.apply(hits, Array.from(root.querySelectorAll(selector))); } catch (_) {}
    }
    return hits;
  }

  function queryOne(selector, deep) {
    const list = queryAll(selector, false);
    return list.length ? list[0] : null;
  }

  /**
   * 元素是否「真的画出来了」：有尺寸 + 自身与祖先都没有 display:none /
   * visibility:hidden / opacity:0。
   *
   * 比单看 `getBoundingClientRect` 更严格：受控 Popover 关闭时常见做法是保留
   * DOM 只切 `visibility`/`opacity`，此时 rect 仍有尺寸 —— 只看 rect 会把
   * 「关着的上传层」误判成「已打开」，于是又回到「注入无效 input、页面没反应」。
   */
  function isRendered(el) {
    try {
      const r = el.getBoundingClientRect();
      if (!r || r.width <= 0 || r.height <= 0) return false;
      let n = el;
      for (let i = 0; i < 8 && n && n.nodeType === 1; i += 1) {
        const cs = window.getComputedStyle(n);
        if (!cs) break;
        if (cs.display === 'none' || cs.visibility === 'hidden') return false;
        if (cs.opacity !== '' && parseFloat(cs.opacity) === 0) return false;
        n = n.parentElement;
      }
      return true;
    } catch (_) {
      return false;
    }
  }

  /** 上传层是否真的打开（容器存在 **且真的渲染出来了**）。 */
  function isLayerOpen() {
    for (const sel of LAYER_SELECTORS) {
      const list = queryAll(sel, false);
      for (const el of list) {
        if (isRendered(el)) return true;
      }
    }
    return false;
  }

  /** 只在上传层内部找 file input（快路径 + shadow/iframe 深路径）。 */
  function findLayerInput() {
    for (const sel of LAYER_INPUT_SELECTORS) {
      const el = queryOne(sel, false);
      if (el) return el;
    }
    for (const sel of LAYER_INPUT_SELECTORS) {
      const el = queryOne(sel, true);
      if (el) return el;
    }
    return null;
  }

  /** 点击前给页面现有的 file input 拍个快照，用于识别「点击后新出现的那个」。 */
  function snapshotFileInputs() {
    const set = new Set();
    for (const sel of LOOSE_INPUT_SELECTORS) {
      for (const el of queryAll(sel, false)) set.add(el);
    }
    return set;
  }

  /** 点击后**新出现**的 file input（页面原有的隐藏 input 一律排除）。 */
  function findNewInput(before) {
    for (const sel of LOOSE_INPUT_SELECTORS) {
      for (const el of queryAll(sel, false)) {
        if (!before.has(el)) return el;
      }
    }
    return null;
  }

  /** 从 svg/use 之类的图标节点上溯到真正承载点击的元素。 */
  function closestClickable(el) {
    let n = el;
    for (let i = 0; i < 4 && n; i += 1) {
      const tag = (n.tagName || '').toLowerCase();
      if (tag !== 'use' && tag !== 'svg' && tag !== 'path' && tag !== 'g') return n;
      n = n.parentElement;
    }
    return el;
  }

  /** 按优先级定位相机入口，返回 { el, sel }。 */
  function findEntry() {
    for (const sel of ENTRY_SELECTORS) {
      const list = queryAll(sel, false);
      for (const raw of list) {
        const el = closestClickable(raw);
        if (el && isVisible(el)) return { el, sel };
      }
      // 快路径没有再看 shadow/iframe
      const deepList = queryAll(sel, true);
      for (const raw of deepList) {
        const el = closestClickable(raw);
        if (el && isVisible(el)) return { el, sel };
      }
    }
    return { el: null, sel: '' };
  }

  /**
   * class 全改版时的兜底：按「图搜」文案找入口。
   * 只在 class 候选全部落空后使用，避免误命中放大镜（放大镜无文案）。
   */
  function findEntryByText() {
    let nodes = [];
    try { nodes = Array.from(document.querySelectorAll('[title],[aria-label],span,div,button,a')); }
    catch (_) { return null; }
    for (const el of nodes) {
      let label = '';
      let txt = '';
      try { label = String(el.getAttribute('title') || el.getAttribute('aria-label') || ''); } catch (_) {}
      try { txt = String(el.innerText || el.textContent || '').trim(); } catch (_) {}
      // 只看短文本节点：长文本多半是祖先容器，点了没有意义
      const hit = ENTRY_TEXT_RE.test(label)
        || (txt.length > 0 && txt.length <= 16 && ENTRY_TEXT_RE.test(txt));
      if (!hit) continue;
      const target = closestClickable(el);
      if (target && isVisible(target)) {
        return { el: target, sel: 'text:' + String(label || txt).slice(0, 16) };
      }
    }
    return null;
  }

  /** 轮询等待元素出现（MutationObserver + 超时兜底）。 */
  function waitFor(fn, timeoutMs) {
    return new Promise((done) => {
      const initial = fn();
      if (initial) { done(initial); return; }
      let settled = false;
      const finish = (v) => {
        if (settled) return;
        settled = true;
        try { obs.disconnect(); } catch (_) {}
        done(v);
      };
      const obs = new MutationObserver(() => {
        const el = fn();
        if (el) finish(el);
      });
      try {
        obs.observe(document.documentElement, { childList: true, subtree: true });
      } catch (_) {}
      setTimeout(() => finish(fn()), timeoutMs || LAYER_WAIT);
    });
  }

  /** 轮询等待某个布尔条件成立（含属性变化：弹层常靠 style/class 切换显隐）。 */
  function waitUntil(fn, timeoutMs) {
    return new Promise((done) => {
      let settled = false;
      let obs = null;
      const finish = (v) => {
        if (settled) return;
        settled = true;
        try { if (obs) obs.disconnect(); } catch (_) {}
        done(v);
      };
      let hit = false;
      try { hit = !!fn(); } catch (_) {}
      if (hit) { done(true); return; }
      obs = new MutationObserver(() => {
        let v = false;
        try { v = !!fn(); } catch (_) {}
        if (v) finish(true);
      });
      try {
        obs.observe(document.documentElement, {
          childList: true, subtree: true, attributes: true, attributeFilter: ['style', 'class', 'hidden']
        });
      } catch (_) {}
      setTimeout(() => {
        let v = false;
        try { v = !!fn(); } catch (_) {}
        finish(v);
      }, timeoutMs || LAYER_WAIT);
    });
  }

  /**
   * 取入口：先直接找；找不到时给页面一段水合时间再找（`allowWait` 仅在首轮开启，
   * 避免 3 轮点击各等 12s 把单次采集拖到分钟级）。
   */
  async function resolveEntry(allowWait) {
    const direct = findEntry();
    if (direct.el) return direct;

    if (allowWait && ENTRY_WAIT > 0) {
      const t0 = Date.now();
      const waited = await waitFor(() => {
        const e = findEntry();
        return e.el ? e : null;
      }, ENTRY_WAIT);
      out.waitedMs = Date.now() - t0;
      if (waited) return waited;
    }

    const byText = findEntryByText();
    if (byText) return byText;
    return { el: null, sel: '' };
  }

  /** 滑块验证检测：文本 + iframe/DOM 双判据，与另两个探针口径一致。 */
  const CAPTCHA_RE = /请向右滑块完成拼图|向右滑块|拖动滑块|滑动拼图|滑块验证|拼图验证|请完成安全验证|安全验证|安全校验/;
  const CAPTCHA_FRAME_RE = /verify|captcha|slider/i;
  function detectCaptcha() {
    try {
      const t = (document.body && (document.body.innerText || document.body.textContent)) || '';
      const hit = CAPTCHA_RE.exec(String(t));
      if (hit) return hit[0];
    } catch (_) {}
    try {
      const f = Array.from(document.querySelectorAll('iframe'))
        .map((x) => String(x.getAttribute('src') || ''))
        .find((src) => CAPTCHA_FRAME_RE.test(src));
      if (f) return 'iframe:' + f.slice(0, 80);
    } catch (_) {}
    try {
      const t = Array.from(document.querySelectorAll(
        '[class*="captcha"], [class*="verify"], [id*="captcha"], [id*="verify"]'
      )).map((n) => String((n.innerText || n.textContent) || ''))
        .find((x) => /滑块|拼图|拖动/.test(x));
      if (t) return t.replace(/\s+/g, ' ').trim().slice(0, 80);
    } catch (_) {}
    return '';
  }

  /** 抓一份页面现场快照：失败时回传，省掉「猜页面结构」。 */
  function pageSnapshot() {
    const s = {
      url: '',
      host: '',
      title: '',
      bodyLen: 0,
      bodyHead: '',
      inputs: 0,
      fileInputs: 0,
      hasSearchInput: false,
      guestMode: false,
      captchaPresent: false,
      captchaText: '',
      useHrefs: [],
      iconClasses: [],
    };
    try { s.url = String(location.href || '').slice(0, 300); } catch (_) {}
    try { s.host = String(location.hostname || ''); } catch (_) {}
    try { s.title = String(document.title || '').slice(0, 120); } catch (_) {}
    try {
      const t = (document.body && (document.body.innerText || document.body.textContent)) || '';
      s.bodyLen = String(t).length;
      s.bodyHead = String(t).replace(/\s+/g, ' ').trim().slice(0, 200);
      // 未登录的批发站首页会显示「游客身份 / 欢迎来到拼多多批发，请先登录/注册」。
      // 只作诊断提示：图搜上传层在游客态下可能点不出来，日志里能一眼分辨。
      s.guestMode = /游客身份|请先\s*登录|请先登录/.test(String(t));
      s.captchaText = detectCaptcha();
      s.captchaPresent = s.captchaText.length > 0;
    } catch (_) {}
    try { s.inputs = document.querySelectorAll('input').length; } catch (_) {}
    try { s.fileInputs = document.querySelectorAll('input[type="file"]').length; } catch (_) {}
    try { s.hasSearchInput = !!document.querySelector('input:not([type="file"])'); } catch (_) {}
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
  }

  /**
   * 入口找不到的现场分级。目的：让日志一句话说清「是没登录 / 被风控 / 导错页 /
   * 白屏 / 还是真的结构变了」，而不是笼统的 entry-not-found。
   */
  function classifyEntryFailure(s) {
    const u = String(s.url || '').toLowerCase();
    const t = String(s.title || '');
    const b = String(s.bodyHead || '');
    if (s.host && s.host.indexOf('pinduoduo.com') < 0) return 'wrong-page';
    if (u.indexOf('/login') >= 0 || u.indexOf('login/sso') >= 0 || /登录/.test(t)) return 'login-wall';
    // 验证浮层需要人工过一次，语义强于频控：优先分级，避免只开冷却却不解除验证。
    if (s.captchaPresent || CAPTCHA_RE.test(t + b)) return 'captcha';
    // 频控兜底页：页面结构没变、也不是登录/验证码问题，硬等水合窗口只会白等 12s。
    // 正则与 pdd_extract_detail.js / pdd_page_state.js 保持一致。
    if (/操作[^，。！\s]{0,4}频繁|请稍后再试|访问[^，。！\s]{0,4}频繁|请求[^，。！\s]{0,4}频繁/.test(t + b)) {
      return 'rate-limited';
    }
    if (s.bodyLen === 0 || (s.inputs === 0 && s.bodyLen < 50)) return 'blank-page';
    return 'entry-not-found';
  }

  /**
   * 模拟真实鼠标移入：Popover 的 hover 态必须先就位，否则随后的 click 会让
   * 受控 visible 的 onVisibleChange 把弹层状态覆盖回「历史搜索」。
   */
  function hoverChain(el) {
    const chain = [];
    let n = el;
    for (let i = 0; i < 4 && n; i += 1) { chain.push(n); n = n.parentElement; }
    let rect = { left: 0, top: 0, width: 0, height: 0 };
    try { rect = el.getBoundingClientRect(); } catch (_) {}
    const base = {
      bubbles: true,
      cancelable: true,
      composed: true,
      view: window,
      clientX: rect.left + rect.width / 2,
      clientY: rect.top + rect.height / 2,
    };
    // 由外到内，模拟指针从容器移入图标
    chain.reverse().forEach((node) => {
      try { node.dispatchEvent(new MouseEvent('mouseover', base)); } catch (_) {}
      try { node.dispatchEvent(new MouseEvent('mouseenter', Object.assign({}, base, { bubbles: false }))); } catch (_) {}
    });
  }

  /** 派发一整套「指针 + 鼠标」点击序列（单发 click 对受控 Popover 不够）。 */
  function clickSequence(el) {
    let rect = { left: 0, top: 0, width: 0, height: 0 };
    try { rect = el.getBoundingClientRect(); } catch (_) {}
    const base = {
      bubbles: true,
      cancelable: true,
      composed: true,
      view: window,
      clientX: rect.left + rect.width / 2,
      clientY: rect.top + rect.height / 2,
      button: 0,
      buttons: 1,
    };
    const fire = (Ctor, type, extra) => {
      try { el.dispatchEvent(new Ctor(type, Object.assign({}, base, extra))); } catch (_) {
        try { el.dispatchEvent(new Event(type, base)); } catch (_) {}
      }
    };
    fire(PointerEvent, 'pointerover', {});
    fire(PointerEvent, 'pointerenter', { bubbles: false });
    fire(PointerEvent, 'pointerdown', {});
    fire(MouseEvent, 'mousedown', {});
    fire(PointerEvent, 'pointerup', { buttons: 0 });
    fire(MouseEvent, 'mouseup', { buttons: 0 });
    fire(MouseEvent, 'click', { buttons: 0 });
  }

  /** 关掉残留弹层（相机是 toggle，重试前必须先归零）。 */
  function closeLayerIfAny() {
    try {
      const closer = document.querySelector('.drag-area ~ .bottom .close, .bottom .close');
      if (closer) { clickSequence(closer); return true; }
    } catch (_) {}
    try {
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', keyCode: 27, bubbles: true }));
      return true;
    } catch (_) { return false; }
  }

  /** base64 data URL → File。 */
  function dataUrlToFile(dataUrl) {
    const parts = String(dataUrl).split(',');
    if (parts.length < 2) return null;
    const mimeMatch = parts[0].match(/data:([^;]+)/);
    const rawMime = ((mimeMatch && mimeMatch[1]) || 'image/jpeg').toLowerCase();
    const bin = atob(parts[1]);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
    // 拼多多 dropzone 的 accept 只认 .jpg/.jpeg/.png。CDN 可能返 webp/avif，
    // 这里统一归一成 jpeg/png 的名字与 type，避免被 accept 前置校验直接拦掉。
    const isPng = rawMime.indexOf('png') >= 0;
    const mime = isPng ? 'image/png' : 'image/jpeg';
    const ext = isPng ? 'png' : 'jpg';
    return new File([bytes], 'ozon-main-image.' + ext, { type: mime });
  }

  /** 通过「点相机」打开上传层并返回其中的 file input；失败返回 null。 */
  async function openUploadLayerByCamera() {
    // ① 上传层已经开着（上一轮残留 / 页面自行弹出）：直接用层里的 input。
    //    注意判定依据是「层可见」，不是「页面上有 file input」——
    //    批发站初始 DOM 里就带隐藏的 file input，注入它不会触发任何动作。
    if (isLayerOpen()) {
      const ready = findLayerInput();
      if (ready) { out.stage = 'layer-already-open'; out.layerSeen = true; return ready; }
    }

    for (let attempt = 1; attempt <= MAX_CLICK_ATTEMPTS; attempt += 1) {
      out.attempts = attempt;

      // 仅首轮给水合等待：后面几轮是「点了没开出弹层」的重试，页面早已就绪
      const entry = await resolveEntry(attempt === 1);
      if (!entry.el) {
        out.page = pageSnapshot();
        out.stage = classifyEntryFailure(out.page);
        return null;
      }
      out.entrySelector = entry.sel;

      // 记录点击前页面已有的 file input，用于排除「原有隐藏 input」的误命中
      const inputsBefore = snapshotFileInputs();

      // 点之前先给 React 一点时间把事件挂上（SSR 节点存在 ≠ 可交互）
      if (!isReactBound(entry.el)) {
        const bound = await waitFor(
          () => (isReactBound(entry.el) ? entry.el : null),
          REACT_READY_WAIT
        );
        if (!bound) out.stage = 'react-not-bound';
      }

      hoverChain(entry.el);
      await sleep(220);
      clickSequence(entry.el);
      out.clickedEntry = true;

      // ② 必须等到「上传层可见」，才去取层里的 input
      const opened = await waitUntil(isLayerOpen, LAYER_WAIT);
      out.layerSeen = opened || isLayerOpen();

      let input = null;
      if (out.layerSeen) {
        input = await waitFor(
          () => findLayerInput() || findNewInput(inputsBefore),
          opened ? 1500 : 800
        );
      }
      if (input) { out.stage = opened ? 'layer-open' : 'layer-open-late'; return input; }

      // ③ 层出现了却没有 input：点一下拖拽区，让 dropzone 自己去触发选择
      if (out.layerSeen) {
        let dragArea = null;
        try { dragArea = document.querySelector('.drag-area'); } catch (_) {}
        if (dragArea) {
          clickSequence(dragArea);
          input = await waitFor(
            () => findLayerInput() || findNewInput(inputsBefore),
            1500
          );
          if (input) { out.stage = 'layer-open-by-dragarea'; return input; }
        }
      }

      // 没开出来：可能上一轮把弹层 toggle 掉了，清干净再试
      closeLayerIfAny();
      await sleep(350);
    }
    out.page = pageSnapshot();
    out.stage = out.layerSeen ? 'layer-without-input' : 'layer-not-open';
    return null;
  }

  /**
   * 参考扩展 pdd-image-search.js 的上传入口选择器：只认 accept 匹配图片的 file input，
   * 不用裸 input[type=file] 兜底，避免误中页面里无关的 file input。
   */
  const EXISTING_INPUT_SELECTORS = [
    'input[type="file"][accept=".jpg,.jpeg,.png"]',
    'input[type="file"][accept*=".jpg"]',
    'input[type="file"][accept*="image"]'
  ];

  /** 直接取页面上现成的、accept 匹配图片的 file input（参考扩展式），没有则返回 null。 */
  function findExistingInput() {
    for (const sel of EXISTING_INPUT_SELECTORS) {
      const el = queryOne(sel, false);
      if (el) return el;
    }
    return null;
  }

  /**
   * 打开上传层并返回可用 file input。
   *
   * 顺序与参考扩展 pdd-image-search.js 一致：**先用页面上现成的 file input**
   * （在已登录 /search 页，现成 input 就是有效上传入口，直接注入即可，无需点相机）；
   * 没有现成的再走「点相机开上传层」。
   *
   * 注意：批发站**首页游客态**下初始 DOM 里也带一个隐藏 file input，注入它不会有反应；
   * 这种情况由主流程在 `existing-input` 注入无反应后回退到点相机（见调用处）。
   */
  async function openUploadLayer() {
    const existing = findExistingInput();
    if (existing) { out.stage = 'existing-input'; return existing; }
    return openUploadLayerByCamera();
  }

  /**
   * 注入 File 并观察页面反应。
   *
   * 返回值：`'accepted'`（开始上传 / 已跳结果页）、`'rejected'`（服务端拒图）、
   * `'no-reaction'`（毫无反应 —— 通常是注入到了无效 input，或点击没真正打开弹层）。
   *
   * 历史 bug：`no-reaction` 曾被当作成功（注释「交给上层轮询结果页」），
   * 于是 Rust 侧白等 30s 再报「未跳转到结果页」，日志里看不出到底是哪一步断的。
   * 现在明确回失败，并带上 `stage/observed` 供分诊。
   */
  function injectAndObserve(input, file) {
    const dt = new DataTransfer();
    dt.items.add(file);
    input.files = dt.files;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));

    return new Promise((done) => {
      const started = Date.now();
      const tick = () => {
        // 出现「正在以图搜货…」= dropzone 已接收，开始上传
        try {
          if (document.querySelector('.uploading')) { out.observed = 'uploading'; return done('accepted'); }
        } catch (_) {}
        // 页面已经跳到 /search?imgUrl=xxx
        try {
          if (location.href.indexOf('imgUrl=') >= 0) { out.observed = 'navigated'; return done('accepted'); }
        } catch (_) {}
        // 弹层里出现「上传失败」文案
        try {
          const area = document.querySelector('.drag-area');
          const txt = (area && (area.innerText || area.textContent)) || '';
          if (txt.indexOf('上传失败') >= 0) { out.observed = 'rejected-by-server'; return done('rejected'); }
        } catch (_) {}
        if (Date.now() - started > INJECT_OBSERVE) {
          out.observed = 'no-visible-reaction';
          return done('no-reaction');
        }
        setTimeout(tick, 150);
      };
      setTimeout(tick, 150);
    });
  }

  try {
    // 验证浮层在场时绝不点相机/上传：验证未通过时任何请求都会被挡，
    // 且持续请求只会继续抬高会话风险分。直接回 stage=captcha，
    // 由上层停止本轮、等待人工在窗口里过一次验证。
    const captcha = detectCaptcha();
    if (captcha) {
      out.page = pageSnapshot();
      out.stage = 'captcha';
      out.reason = '拼多多滑块/安全验证未通过（' + captcha + '）：请在拼多多货源窗口手动完成验证后再采集';
      resolve(out);
      return;
    }

    const dataUrl = window.__JZC_PDD_IMAGE_DATA_URL__;
    if (!dataUrl || typeof dataUrl !== 'string') {
      out.reason = '未提供图片数据（__JZC_PDD_IMAGE_DATA_URL__ 缺失）';
      resolve(out);
      return;
    }

    const file = dataUrlToFile(dataUrl);
    if (!file) {
      out.reason = '图片数据无法转 File（data URL 格式异常）';
      resolve(out);
      return;
    }
    out.size = file.size;
    if (file.size > MAX_BYTES) {
      out.reason = '图片超过 5MB，放弃上传（size=' + file.size + '）';
      resolve(out);
      return;
    }

    let input = await openUploadLayer();
    if (!input) {
      const p = out.page || pageSnapshot();
      const hint = 'url=' + (p.url || '?') + ' title=' + (p.title || '?')
        + ' bodyLen=' + p.bodyLen + ' inputs=' + p.inputs + ' fileInputs=' + p.fileInputs
        + ' 游客态=' + (p.guestMode === true);
      out.page = p;
      out.reason = '未找到可用于上传的 file input'
        + '（入口=' + (out.entrySelector || '无') + '，点击 ' + out.attempts + ' 次，stage=' + out.stage
        + '，上传层已开=' + (out.layerSeen === true) + '，游客态=' + (p.guestMode === true) + '）'
        + ' [' + hint + ']';
      resolve(out);
      return;
    }
    out.inputFound = true;

    let accepted = await injectAndObserve(input, file);
    // 现成 input 无反应（典型：首页游客态的隐藏 input）→ 回退「点相机开上传层」重试。
    if (accepted === 'no-reaction' && out.stage === 'existing-input') {
      out.stage = 'existing-input-no-reaction';
      const camInput = await openUploadLayerByCamera();
      if (camInput) {
        input = camInput;
        out.stage = 'camera-fallback';
        accepted = await injectAndObserve(input, file);
      }
    }
    if (accepted === 'rejected') {
      out.reason = '拼多多拒绝了该图片（弹层提示上传失败，可能是格式/尺寸不合法）';
      resolve(out);
      return;
    }
    if (accepted !== 'accepted') {
      // 注入后页面毫无反应：input 无效 / 弹层其实没打开 / 点击未生效。
      // 必须判失败，否则上层会白等 30s 才报「未跳转到结果页」。
      const p = pageSnapshot();
      out.page = p;
      out.reason = '图片已注入但页面无任何反应（uploading 未出现、url 未变化）'
        + '（入口=' + (out.entrySelector || '无') + '，点击 ' + out.attempts + ' 次，stage=' + out.stage
        + '，上传层已开=' + (out.layerSeen === true) + '，observed=' + (out.observed || '无')
        + '，游客态=' + (p.guestMode === true) + '）'
        + (p.guestMode === true ? '；当前为未登录游客态，图搜上传大概率被拼多多禁用，请先在拼多多窗口登录' : '');
      resolve(out);
      return;
    }

    out.ok = true;
    resolve(out);
  } catch (e) {
    out.reason = String((e && e.message) || e);
    resolve(out);
  } finally {
    // 用完即清理，避免 MB 级字符串长期驻留页面内存
    try { delete window.__JZC_PDD_IMAGE_DATA_URL__; } catch (_) {}
  }
})})()
