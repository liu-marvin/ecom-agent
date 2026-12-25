/**
 * AI Product Tool - Electron 浏览器驱动（纯 stdio 模式）
 *
 * 与 CDP 方案完全对等：
 * 1. 打开浏览器窗口
 * 2. 加载毛子 ERP 插件
 * 3. 注入 Cookie / 登录态
 * 4. 跳转到任务 URL
 * 5. 采集商品 → 采集货源 → 验证利润率 → 入库/丢弃
 *
 * 通过 JSON-RPC over stdio 与 Rust 后端通信。
 * 无 UI 窗口、无 preload、无菜单。
 */

const { app, BrowserWindow, session } = require('electron');
const path = require('path');
const fs = require('fs');

// ============================================================
// EPIPE 防御（launchd 启动的 GUI app 不分配 tty，stdout/stderr 常是已关闭的 pipe）
// 必须双管齐下：
//   1) on('error', ...) 兜**异步** emit 的 EPIPE
//   2) safeStdoutWrite/safeStderrWrite 用 try/catch 吞**同步**抛出的 EPIPE
//      （stream 同步 .write 不会 emit 'error'，必须显式 catch）
// 历史教训：曾因遗漏同步 try/catch + console.log 重写直接走 process.stderr.write
// 触发同步 EPIPE → uncaughtException → 主进程崩（index.js:47:43）
// ============================================================
function safeStdoutWrite(s) {
  try { return process.stdout.write(s); } catch (_) { return false; }
}
function safeStderrWrite(s) {
  try { return process.stderr.write(s); } catch (_) { return false; }
}
process.stdout.on('error', () => {});
process.stderr.on('error', () => {});
process.stdin.on('error', () => {});

// ============================================================
// 配置与常量
// ============================================================

const PLUGIN_PATH = path.resolve(__dirname, '..', '..', '..', '..', 'maozi-plugin-3.0.9');
const ANTI_DETECT_JS = fs.readFileSync(path.join(__dirname, 'anti-detect.js'), 'utf8');

// 与 Rust server 共享的 JS 探针
// electron-app 的部署位置不固定（可能位于项目根级的 archived/electron-app，
// 也可能位于更深的 src-tauri/resources/electron-app，或打包进 .app 的 Resources 内），
// 因此不能写死 .. 的层数。改为从 __dirname 向上逐层查找 server/shared/js，
// 命中第一个真实存在的目录即可 —— 避免「路径差一层 → 探针读不到 → 图搜静默失败」。
function resolveSharedJsDir() {
  let cur = __dirname;
  for (let i = 0; i < 10; i++) {
    const candidate = path.join(cur, 'server', 'shared', 'js');
    if (fs.existsSync(candidate)) {
      console.error('[共享脚本] 解析到共享脚本目录:', candidate);
      return candidate;
    }
    const parent = path.dirname(cur);
    if (parent === cur) break; // 已到达文件系统根
    cur = parent;
  }
  // 兜底：保留原 4 层相对解析，兼容历史目录结构
  const fallback = path.resolve(__dirname, '..', '..', '..', '..', 'server', 'shared', 'js');
  console.error('[共享脚本] 未找到 server/shared/js，回退到:', fallback);
  return fallback;
}
const SHARED_JS_DIR = resolveSharedJsDir();
function loadSharedJs(name) {
  const p = path.join(SHARED_JS_DIR, name);
  if (!fs.existsSync(p)) {
    console.error(`[共享脚本] 找不到: ${p}`);
    return '';
  }
  return fs.readFileSync(p, 'utf8');
}
const STAGE1_COLLECT_JS = loadSharedJs('stage1_collect.js');
const STAGE1_SCROLL_JS = loadSharedJs('stage1_scroll.js');
const SCROLL_STATE_JS = loadSharedJs('scroll_state.js');
const MAOZI_PANEL_EXTRACT_JS = loadSharedJs('maozi_panel_extract.js');
const EXTRACT_DETAIL_JS = loadSharedJs('extract_detail.js');
const PARSE_RESULT_JS = loadSharedJs('parse_result.js');
const CHECK_1688_LOGIN_JS = loadSharedJs('check_1688_login.js');
// 拼多多货源采集探针（与 Rust 端共享，selector 改动即生效，无需重启 Electron）
const PDD_PARSE_RESULT_JS = loadSharedJs('pdd_parse_result.js');
const PDD_EXTRACT_DETAIL_JS = loadSharedJs('pdd_extract_detail.js');
const PDD_IMAGE_SEARCH_JS = loadSharedJs('pdd_image_search.js');
// 拼多多登录探针：同步 IIFE，可直接 executeJavaScript 拿对象（已登录态判定用）。
// 拼多多不再支持账号+密码+短信验证码自动登录，鉴权完全基于 Cookie（见 createPddWindow）。
const PDD_CHECK_LOGIN_JS = loadSharedJs('pdd_check_login.js');

const CHROME_USER_AGENT = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36';
const COLLECT_SESSION_NAME = 'persist:ai-product-tool-collect';

// 所有日志输出到 stderr，stdout 仅用于 JSON-RPC 响应
// 走 safeStderrWrite：吞掉 launchd 启动下 stderr pipe 已关闭导致的同步 EPIPE
console.log = (...args) => safeStderrWrite('[log] ' + args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' ') + '\n');
console.warn = (...args) => safeStderrWrite('[warn] ' + args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' ') + '\n');
console.info = (...args) => safeStderrWrite('[info] ' + args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' ') + '\n');
console.error = (...args) => safeStderrWrite('[error] ' + args.map(a => typeof a === 'string' ? a : JSON.stringify(a)).join(' ') + '\n');

process.on('uncaughtException', (error) => {
  console.error('[Fatal] 未捕获异常:', error && (error.stack || error.message) || error);
  setImmediate(() => app.exit(1));
});
process.on('unhandledRejection', (reason) => {
  const error = reason instanceof Error ? (reason.stack || reason.message) : String(reason);
  console.error('[Fatal] 未处理 Promise rejection:', error);
});

// ============================================================
// 毛子 ERP 登录相关 JS 脚本（从 Rust 端 maozi_login.rs 移植）
// ============================================================

// 填充账号密码并尝试提交登录表单
const FILL_LOGIN_FORM_JS = (phone, password) => `
(() => {
  function findOneInDocs(sels) {
    for (const s of sels) {
      let el = document.querySelector(s);
      if (el) return { el, doc: document, selector: s };
    }
    const iframes = Array.from(document.querySelectorAll('iframe'));
    for (const iframe of iframes) {
      try {
        const idoc = iframe.contentDocument || (iframe.contentWindow && iframe.contentWindow.document);
        if (!idoc) continue;
        for (const s of sels) {
          const el = idoc.querySelector(s);
          if (el) return { el, doc: idoc, selector: s, iframe: true };
        }
      } catch (_) {}
    }
    return null;
  }
  const phoneSelectors = [
    'input[type="tel"]', 'input[type="text"][placeholder*="手机"]',
    'input[type="text"][placeholder*="手机号"]', 'input[type="text"][placeholder*="账号"]',
    'input[type="text"][placeholder*="用户名"]', 'input[type="number"][placeholder*="手机"]',
    'input[placeholder*="手机"]', 'input[placeholder*="手机号"]',
    'input[placeholder*="phone"]', 'input[placeholder*="Phone"]',
    'input[maxlength="11"]', 'input[name="phone"]', 'input[name="mobile"]',
    'input[name="username"]', 'input[name="loginName"]', 'input[name="account"]',
    'input#phone', 'input#mobile', 'input#username', 'input#account',
    'input#form_item_account', 'input#login-account', 'input#loginName'
  ];
  const pwdSelectors = [
    'input[type="password"]', 'input[type="password"][placeholder*="密码"]',
    'input[name="password"]', 'input[name="pwd"]', 'input[name="pass"]',
    'input#password', 'input#pwd', 'input#form_item_password', 'input#login-password'
  ];
  let phoneInfo = findOneInDocs(phoneSelectors);
  let pwdInfo = findOneInDocs(pwdSelectors);
  if (!phoneInfo || !pwdInfo) {
    const tabs = Array.from(document.querySelectorAll('div, span, a, button'));
    const pwdTab = tabs.find(e => /账号密码|密码登录|账户密码|用户名密码/.test(e.innerText || ''));
    if (pwdTab) {
      pwdTab.click();
      return { ok: true, clicked: false, reason: '已点击账号密码Tab，等待渲染', detail: { clickedTab: (pwdTab.innerText || pwdTab.textContent || '').trim().slice(0, 20) } };
    }
  }
  if (!phoneInfo || !pwdInfo) {
    const inputs = Array.from(document.querySelectorAll('input')).map(i => ({
      type: i.type, name: i.name, id: i.id,
      placeholder: (i.placeholder || '').slice(0, 20),
      maxlength: i.maxlength
    })).slice(0, 20);
    const btns = Array.from(document.querySelectorAll('button, a')).map(b => (b.innerText || b.textContent || '').trim().slice(0, 30)).slice(0, 15);
    return { ok: false, clicked: false, reason: '未找到输入框：phone=' + !!phoneInfo + ' password=' + !!pwdInfo, detail: { inputs, buttons: btns } };
  }
  function setValue(el, val) {
    el.focus();
    el.value = val;
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    el.dispatchEvent(new Event('blur', { bubbles: true }));
    try {
      const tracker = el._valueTracker;
      if (tracker) tracker.setValue('');
    } catch (_) {}
  }
  setValue(phoneInfo.el, ${JSON.stringify(phone)});
  setValue(pwdInfo.el, ${JSON.stringify(password)});
  const sliderSelectors = [
    '.slide-unlock', '.slide-unlock__handle',
    '.nc_wrapper', '.nc-container', '.nc-mask', '.nc-lang-cnt', '.alicaptcha',
    '.verify-slider', '.slider-verify', '.slide-verify'
  ];
  function isVisible(el) {
    if (!el || el.offsetParent === null) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  function isSlideUnlockSolved() {
    const track = document.querySelector('.slide-unlock');
    const handle = document.querySelector('.slide-unlock__handle');
    const fill = document.querySelector('.slide-unlock__fill');
    if (!track || !handle) return false;
    const tr = track.getBoundingClientRect();
    const hr = handle.getBoundingClientRect();
    if (fill && (fill.style.width === '100%' || parseFloat(fill.style.width) >= tr.width - 5)) return true;
    const style = window.getComputedStyle(handle);
    const transform = style.transform || style.webkitTransform || 'none';
    if (transform && transform !== 'none') {
      const m = transform.match(/matrix\\(([^)]+)\\)/);
      if (m) {
        const pts = m[1].split(',').map(parseFloat);
        if (pts.length === 6) {
          const tx = pts[4];
          if (tx >= tr.width - hr.width - 5) return true;
        }
      }
    }
    return false;
  }
  let sliderSel = '';
  for (const s of sliderSelectors) {
    try {
      const el = document.querySelector(s);
      if (isVisible(el)) { sliderSel = s; break; }
    } catch (_) {}
  }
  if (sliderSel && sliderSel.includes('slide-unlock') && isSlideUnlockSolved()) {
    sliderSel = '';
  }
  if (sliderSel) {
    return { ok: true, clicked: false, reason: '滑块存在，未点击登录', detail: { phoneSelector: phoneInfo.selector, pwdSelector: pwdInfo.selector, hasSlider: true, sliderSelector: sliderSel } };
  }
  const btnSelectors = [
    'button[type="submit"]', 'button.ant-btn-primary',
    'button.login-btn', 'button.submit-btn',
    'button[class*="login"]', 'button[class*="primary"]'
  ];
  let loginBtn = null;
  for (const s of btnSelectors) {
    try {
      const el = document.querySelector(s) || (phoneInfo.doc && phoneInfo.doc.querySelector(s));
      if (el) { loginBtn = el; break; }
    } catch (_) {}
  }
  if (!loginBtn) {
    loginBtn = Array.from(document.querySelectorAll('button, a')).find(b => {
      const t = (b.innerText || b.textContent || '').trim();
      return t === '登录' || t === '登 录' || t.includes('登录') || t.toLowerCase().includes('login');
    });
  }
  if (loginBtn) {
    loginBtn.click();
    return { ok: true, clicked: true, reason: '已点击登录按钮', detail: { phoneSelector: phoneInfo.selector, pwdSelector: pwdInfo.selector, btnText: (loginBtn.innerText || loginBtn.textContent || '').trim().slice(0, 20) } };
  }
  return { ok: true, clicked: false, reason: '已填充账号密码，但未找到登录按钮', detail: { phoneSelector: phoneInfo.selector, pwdSelector: pwdInfo.selector } };
})()
`;

// 检测登录状态
const CHECK_LOGIN_STATUS_JS = `
(() => {
  const url = location.href || '';
  const pathname = location.pathname || '';
  const host = location.hostname || '';
  const hash = (location.hash || '').split('?')[0];
  const bodyText = (document.body && (document.body.innerText || document.body.textContent)) || '';
  let token = localStorage.getItem('maozierp-token')
    || sessionStorage.getItem('maozierp-token')
    || localStorage.getItem('token')
    || sessionStorage.getItem('token')
    || '';
  let accessToken = '';
  try {
    const coreAccessRaw = localStorage.getItem('maozierp-core-access');
    if (coreAccessRaw) {
      const coreAccess = JSON.parse(coreAccessRaw);
      accessToken = (coreAccess && coreAccess.accessToken) || '';
    }
  } catch (_) {}
  if (!token) {
    const m = document.cookie.match(/(?:^|;\\s*)maozierp-token=([^;]+)/);
    if (m) token = decodeURIComponent(m[1]);
  }
  const isLoginPage = /\\/login|signin|login/.test(pathname) || /\\/login/.test(hash);
  const isDashboard = /\\/dashboard|\\/home|\\/index|\\/main|\\/workspace/.test(pathname + hash);
  const isSsoDomain = host.includes('sso.maozierp.com');
  const hasUserInfo = !!document.querySelector('.user-info, .avatar, .username, .user-name, [class*="user"], [class*="profile"]');
  const hasLogout = bodyText.includes('退出') || bodyText.includes('登出') || bodyText.includes('退出登录');
  const hasToken = token && token.length > 10;
  const hasAccessToken = accessToken && accessToken.length > 10;
  const hasDashboardContent = /晚上好|早上好|下午好|欢迎回来|今日销售额|本月销售额|等待备货/.test(bodyText)
    || /\\d{3}\\*{4}\\d{4}/.test(bodyText);
  const hasPasswordInput = !!document.querySelector('input[type="password"]');
  // 兜底信号：已离开登录页、页面上无密码输入框、且页面有实质内容 —— 强烈暗示已登录。
  // 部分 ERP SPA 的 token 存在 httpOnly cookie 或页面 JS 读不到的存储里，无法靠 token 字段判定，
  // 此时只要「不在登录页 + 没有登录表单」即可认为登录成功，避免误判为未登录而阻断采集。
  const likelyLoggedIn = !isLoginPage && !hasPasswordInput && bodyText.length > 50;
  const isLoggedIn = (isDashboard && (hasToken || hasAccessToken || hasLogout || hasUserInfo || hasDashboardContent))
    || hasLogout
    || (hasUserInfo && !isLoginPage)
    || hasToken
    || hasAccessToken
    || (isDashboard && hasDashboardContent)
    || likelyLoggedIn;
  return {
    token: token,
    accessToken: accessToken,
    isLoggedIn: isLoggedIn,
    isLoginPage: isLoginPage,
    isDashboard: isDashboard,
    isSsoDomain: isSsoDomain,
    hasLogout: hasLogout,
    hasUserInfo: hasUserInfo,
    hasToken: hasToken,
    hasAccessToken: hasAccessToken,
    hasDashboardContent: hasDashboardContent,
    hasPasswordInput: hasPasswordInput,
    likelyLoggedIn: likelyLoggedIn,
    url: url,
    bodyTextSample: bodyText.slice(0, 200)
  };
})()
`;

// 同步 token 到扩展 storage
const SYNC_TOKEN_TO_EXTENSION_JS = `
(() => {
  let token = localStorage.getItem('maozierp-token')
    || sessionStorage.getItem('maozierp-token')
    || localStorage.getItem('token')
    || sessionStorage.getItem('token')
    || '';
  try {
    const coreAccessRaw = localStorage.getItem('maozierp-core-access');
    if (coreAccessRaw) {
      const coreAccess = JSON.parse(coreAccessRaw);
      if (coreAccess && coreAccess.accessToken && coreAccess.accessToken.length > 10) {
        token = coreAccess.accessToken;
      }
    }
  } catch (_) {}
  if (!token || typeof chrome === 'undefined' || !chrome.storage || !chrome.storage.local) {
    return { saved: false, token: token, reason: '无 token 或无法访问 chrome.storage.local' };
  }
  try {
    chrome.storage.local.set({ 'maozierp-token': token }, () => {});
    return { saved: true, token: token };
  } catch (e) {
    return { saved: false, token: token, reason: String(e && e.message || e) };
  }
})()
`;

// ============================================================
// 窗口管理
// ============================================================

let collectWindow = null;       // Ozon 采集窗口（加载毛子 ERP 插件）
let sourceWindow = null;        // 1688 货源窗口（不加载插件）
let pddWindow = null;           // 拼多多货源窗口（不加载插件，与 1688 完全隔离）
let maoziLoginWindow = null;    // 毛子 ERP 登录窗口

const MAOZI_LOGIN_URL = 'https://ozon.maozierp.com/';
const SOURCE_SESSION_NAME = 'persist:ai-product-tool-source';
// 拼多多独立 session：与 1688 不共用 cookie jar，避免两个渠道登录态互相污染。
const PDD_SESSION_NAME = 'persist:ai-product-tool-pdd';
const PDD_ENTRY_URL = 'https://pifa.pinduoduo.com/';

/**
 * 拼多多窗口「开窗瞬间」的占位页。
 *
 * 历史故障：开窗后先停在 `about:blank`（纯白），要等 Rust 侧 `ensure_entry_page`
 * 发来导航请求才开始加载批发站 —— 中间那段 RPC 往返 + 整页冷加载，用户看到的就是
 * 「白屏很久」。现在开窗即画占位页，同时发起首页预热导航，白屏只剩首屏渲染本身。
 */
const PDD_LOADING_PAGE = 'data:text/html;charset=utf-8,' + encodeURIComponent(`
<!DOCTYPE html><html lang="zh"><head><meta charset="utf-8"><style>
html,body{margin:0;height:100%;background:#1f2229;color:#c9ced6;
  font:14px/1.6 -apple-system,"PingFang SC","Microsoft YaHei",sans-serif;
  display:flex;align-items:center;justify-content:center}
.wrap{text-align:center}
.d{display:inline-block;width:9px;height:9px;margin:0 3px;border-radius:50%;
  background:#4e7cff;animation:b 1.2s infinite ease-in-out}
.d:nth-child(2){animation-delay:.15s}.d:nth-child(3){animation-delay:.3s}
@keyframes b{0%,80%,100%{transform:scale(.6);opacity:.4}40%{transform:scale(1);opacity:1}}
p{margin:14px 0 0;color:#8b93a1;font-size:12px}
</style></head><body><div class="wrap">
<span class="d"></span><span class="d"></span><span class="d"></span>
<p>正在打开拼多多批发站…</p>
</div></body></html>`);

/**
 * 创建采集窗口：加载插件 → 注入 Cookie → 导航到目标 URL
 */
async function createCollectWindow(url, cookie) {
  // 复用已有窗口时必须重新注入反检测脚本：
  // executeJavaScript 注入的原型/navigator 覆盖会随文档导航失效，
  // 若只 loadURL 会让后续 URL 丢失反检测能力（复用会话跨 URL 采集的关键修复）。
  if (collectWindow) {
    await collectWindow.loadURL('about:blank');
    try {
      await collectWindow.webContents.executeJavaScript(ANTI_DETECT_JS, true);
      console.log('[AntiDetect] 复用窗口：反检测脚本已重新注入');
    } catch (e) {
      console.error('[AntiDetect] 复用窗口：反检测注入失败:', e.message);
    }
    await collectWindow.loadURL(url);
    return collectWindow;
  }

  // BrowserWindow/session 必须在 app ready 之后创建
  await app.whenReady();

  // 创建持久化 session（cookie / 登录态跨任务保留）
  const collectSession = session.fromPartition(COLLECT_SESSION_NAME, { cache: false });

  // 固定 Accept-Language 请求头为俄语：这是 Ozon 判定页面语言与展示币种（卢布）的
  // 关键信号，比 JS 侧伪造 navigator.languages 更直接有效。Electron/Chromium 默认
  // Accept-Language 是 en-US（随宿主系统），导致 Ozon 前台可能回落到英文/非卢布。
  // 只对 *.ozon.ru 生效，不影响 1688 / 拼多多等国内站点（它们不读此头）。
  collectSession.webRequest.onBeforeSendHeaders((details, callback) => {
    try {
      const host = (() => {
        try { return new URL(details.url).hostname; } catch (_) { return ''; }
      })();
      if (host === 'ozon.ru' || host.endsWith('.ozon.ru')) {
        details.requestHeaders['Accept-Language'] = 'ru-RU,ru;q=0.9,en;q=0.5';
      }
    } catch (e) {
      console.error('[Locale] 设置 Accept-Language 失败:', e.message);
    }
    callback({ requestHeaders: details.requestHeaders });
  });

  // 注入 Cookie（先清理旧的，再逐条注入）
  if (cookie) {
    try {
      const existingCookies = await collectSession.cookies.get({ domain: '.ozon.ru' });
      for (const c of existingCookies) {
        try {
          await collectSession.cookies.remove('https://www.ozon.ru', c.name);
        } catch (e) {
          console.warn(`[Session] 清理旧 cookie ${c.name} 失败:`, e.message);
        }
      }
      if (existingCookies.length > 0) {
        console.log(`[Session] 已清理 ${existingCookies.length} 条旧 .ozon.ru Cookie`);
      }
    } catch (e) {
      console.warn('[Session] 读取旧 cookie 失败:', e.message);
    }

    const cookies = parseCookies(cookie, '.ozon.ru');
    let successCount = 0;
    let failCount = 0;
    for (const c of cookies) {
      try {
        await collectSession.cookies.set({
          url: 'https://www.ozon.ru',
          ...c,
        });
        successCount++;
      } catch (e) {
        failCount++;
        console.error(`[Session] 注入 cookie ${c.name} 失败:`, e.message);
      }
    }
    console.log(`[Session] 已注入 ${successCount}/${cookies.length} 条 .ozon.ru Cookie（失败 ${failCount} 条）`);
  }

  // 创建采集窗口（始终显示，方便调试）
  collectWindow = new BrowserWindow({
    width: 1920,
    height: 1080,
    show: true,
    webPreferences: {
      session: collectSession,
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      backgroundThrottling: false,
    },
  });

  // 覆盖 UA（避免暴露 Electron 标识）
  collectWindow.webContents.setUserAgent(CHROME_USER_AGENT);

  // 阻止新窗口弹出
  collectWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));

  // 加载失败诊断（白屏排查）：主帧网络错误打到 stderr，便于定位是否是代理/网络问题
  collectWindow.webContents.on('did-fail-load', (_e, code, desc, url) => {
    console.error(`[Collect] 页面加载失败: code=${code} desc=${desc} url=${url}`);
  });

  // 加载毛子 ERP 插件
  try {
    const ext = await collectSession.loadExtension(PLUGIN_PATH, { allowFileAccess: true });
    console.log(`[Plugin] 扩展加载成功: ${ext.name} (${ext.id})`);
  } catch (e) {
    console.error(`[Plugin] 扩展加载失败: ${e.message}`);
  }

  // 反检测脚本注入（关键：先加载空白页，注入脚本，再导航到目标 URL）
  // 这样确保反检测脚本在目标页面加载前就已经生效
  // 避免 did-start-loading 注入时机太晚，被 Ozon 风控检测抢先
  await collectWindow.loadURL('about:blank');
  try {
    await collectWindow.webContents.executeJavaScript(ANTI_DETECT_JS, true);
    console.log('[AntiDetect] 反检测脚本注入成功');
  } catch (e) {
    console.error('[AntiDetect] 注入失败:', e.message);
  }

  // 导航到目标 URL
  await collectWindow.loadURL(url);

  collectWindow.on('closed', () => { collectWindow = null; });

  return collectWindow;
}

/**
 * 创建毛子 ERP 登录窗口：用于自动登录毛子 ERP
 */
async function createMaoziLoginWindow(phone, password) {
  if (maoziLoginWindow) {
    const reLoad = await loadUrlWithResult(maoziLoginWindow, MAOZI_LOGIN_URL, 30000);
    return { window: maoziLoginWindow, load: reLoad };
  }

  // 复用采集 session（共享插件和登录态
  const loginSession = session.fromPartition(COLLECT_SESSION_NAME, { cache: false });

  maoziLoginWindow = new BrowserWindow({
    width: 1200,
    height: 800,
    show: true,
    webPreferences: {
      session: loginSession,
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      backgroundThrottling: false,
    },
  });

  maoziLoginWindow.webContents.setUserAgent(CHROME_USER_AGENT);
  maoziLoginWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));

  // 加载毛子 ERP 插件（与采集窗口共用 session，确保 token 同步到同一插件 storage）
  try {
    const ext = await loginSession.loadExtension(PLUGIN_PATH, { allowFileAccess: true });
    console.log(`[MaoziLogin] 扩展加载成功: ${ext.name} (${ext.id})`);
  } catch (e) {
    console.error(`[MaoziLogin] 扩展加载失败: ${e.message}`);
  }

  // 反检测脚本注入（先加载空白页，注入脚本，再导航到登录页）
  await maoziLoginWindow.loadURL('about:blank');
  try {
    await maoziLoginWindow.webContents.executeJavaScript(ANTI_DETECT_JS, true);
    console.log('[MaoziLogin][AntiDetect] 反检测脚本注入成功');
  } catch (e) {
    console.error('[MaoziLogin][AntiDetect] 注入失败:', e.message);
  }

  // 导航到登录页，并携带加载结果（白屏探测）
  const load = await loadUrlWithResult(maoziLoginWindow, MAOZI_LOGIN_URL, 30000);
  console.log('[MaoziLogin] 登录页加载结果:', JSON.stringify(load));

  maoziLoginWindow.on('closed', () => { maoziLoginWindow = null; });

  return { window: maoziLoginWindow, load };
}

/**
 * 创建 1688 货源采集窗口（不加载毛子 ERP 插件
 */
async function createSourceWindow(cookie) {
  if (sourceWindow) {
    return sourceWindow;
  }

  const sourceSession = session.fromPartition(SOURCE_SESSION_NAME, { cache: false });

  // 注入 1688 Cookie
  if (cookie) {
    try {
      const cookies = parseCookies(cookie, '.1688.com');
      let successCount = 0;
      for (const c of cookies) {
        try {
          await sourceSession.cookies.set({
            url: 'https://www.1688.com',
            ...c,
          });
          successCount++;
        } catch (e) {
          console.error(`[Source] 注入 1688 cookie ${c.name} 失败:`, e.message);
        }
      }
      console.log(`[Source] 已注入 ${successCount}/${cookies.length} 条 .1688.com Cookie`);
    } catch (e) {
      console.warn('[Source] 注入 1688 cookie 失败:', e.message);
    }
  }

  sourceWindow = new BrowserWindow({
    width: 1600,
    height: 900,
    show: true,
    webPreferences: {
      session: sourceSession,
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      backgroundThrottling: false,
    },
  });

  sourceWindow.webContents.setUserAgent(CHROME_USER_AGENT);
  sourceWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));

  // 反检测脚本注入（先加载空白页，注入脚本）
  await sourceWindow.loadURL('about:blank');
  try {
    await sourceWindow.webContents.executeJavaScript(ANTI_DETECT_JS, true);
    console.log('[Source][AntiDetect] 反检测脚本注入成功');
  } catch (e) {
    console.error('[Source][AntiDetect] 注入失败:', e.message);
  }

  sourceWindow.on('closed', () => { sourceWindow = null; });

  return sourceWindow;
}

/**
 * 创建拼多多货源采集窗口（不加载毛子 ERP 插件，独立于 1688 会话）。
 *
 * `cookie` 为空时走 Electron 持久化 session——人工在窗口里登录一次即可长期复用，
 * 与 1688「必须配 cookie」的强约束解耦：拼多多采集默认不要求后台配任何凭据。
 */
async function createPddWindow(cookie) {
  if (pddWindow) {
    // 复用窗口时若传入了新 cookie，重新注入，使「设置里更新 cookie」立即生效，
    // 不必重启应用（否则旧 session 仍用过期/游客 cookie，图搜会被静默禁用）。
    if (cookie) {
      try {
        const sess = session.fromPartition(PDD_SESSION_NAME);
        const cookies = parseCookies(cookie, '.pinduoduo.com');
        let ok = 0;
        for (const c of cookies) {
          try {
            await sess.cookies.set({ url: PDD_ENTRY_URL, ...c });
            ok += 1;
          } catch (e) {
            console.error(`[PDD] 复用窗口注入 cookie ${c.name} 失败:`, e.message);
          }
        }
        console.log(`[PDD] 复用窗口：已重新注入 ${ok}/${cookies.length} 条 .pinduoduo.com Cookie`);
      } catch (e) {
        console.warn('[PDD] 复用窗口注入 cookie 失败:', e.message);
      }
    }
    return pddWindow;
  }

  // 独立分区（不继承本地 Chrome 登录态）。
  // 注意：这里**不能**禁用 HTTP 缓存 —— 批发站 SPA 的包体积很大，`cache:false` 会让
  // 每次开窗/每次进详情页都重新下载全套资源，是「开窗后长时间白屏」的主要成因之一。
  // 缓存只影响静态资源，登录态由 cookie 决定，互不干扰。
  const pddSession = session.fromPartition(PDD_SESSION_NAME);

  // 与运行时入口（archived/electron-app）保持一致：当前 Electron 版本的 Session
  // 没有 setAcceptLanguages，HTTP 侧语言头只能由 onBeforeSendHeaders 注入；
  // 顺带剔除 sec-ch-ua 里的 Electron 品牌，避免与改写后的标准 Chrome UA 打架。
  // 同一 session 只注册一个 onBeforeSendHeaders，语言与 UA 清洗必须合并。
  try {
    pddSession.webRequest.onBeforeSendHeaders(
      { urls: ['*://*.pinduoduo.com/*', '*://*.yangkeduo.com/*'] },
      (details, callback) => {
        const headers = details.requestHeaders || {};
        let hasLang = false;
        for (const key of Object.keys(headers)) {
          if (/^accept-language$/i.test(key)) {
            headers[key] = 'zh-CN,zh;q=0.9,en;q=0.8';
            hasLang = true;
            continue;
          }
          if (!/^sec-ch-ua/i.test(key)) continue;
          const value = String(headers[key] || '');
          if (!/Electron/i.test(value)) continue;
          headers[key] = value
            .split(',')
            .map((s) => s.trim())
            .filter((s) => s && !/Electron/i.test(s))
            .join(', ');
        }
        if (!hasLang) headers['Accept-Language'] = 'zh-CN,zh;q=0.9,en;q=0.8';
        callback({ requestHeaders: headers });
      }
    );
    console.log('[PDD] Accept-Language / sec-ch-ua 请求头清洗已注册');
  } catch (e) {
    console.warn('[PDD] 注册请求头清洗失败:', e.message);
  }

  if (cookie) {
    try {
      const cookies = parseCookies(cookie, '.pinduoduo.com');
      let successCount = 0;
      for (const c of cookies) {
        try {
          await pddSession.cookies.set({ url: PDD_ENTRY_URL, ...c });
          successCount++;
        } catch (e) {
          console.error(`[PDD] 注入拼多多 cookie ${c.name} 失败:`, e.message);
        }
      }
      console.log(`[PDD] 已注入 ${successCount}/${cookies.length} 条 .pinduoduo.com Cookie`);
    } catch (e) {
      console.warn('[PDD] 注入拼多多 cookie 失败:', e.message);
    }
  }

  pddWindow = new BrowserWindow({
    width: 1600,
    height: 900,
    show: true,
    webPreferences: {
      session: pddSession,
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      backgroundThrottling: false,
    },
  });

  pddWindow.webContents.setUserAgent(CHROME_USER_AGENT);
  // 图搜结果里常出现商品外链，禁止弹新窗，全部在当前窗口导航。
  pddWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));

  // ① 先画占位页（不再是纯白屏）
  await pddWindow.loadURL(PDD_LOADING_PAGE);
  try {
    await pddWindow.webContents.executeJavaScript(ANTI_DETECT_JS, true);
    console.log('[PDD][AntiDetect] 反检测脚本注入成功');
  } catch (e) {
    console.error('[PDD][AntiDetect] 注入失败:', e.message);
  }

  // ② 反检测脚本只对「注入时的那个文档」生效，导航后会被整份替换。
  //    历史 bug：只在 about:blank 上注入一次，真正采集时完全没生效。
  //    改为每次 dom-ready 重新注入（脚本自身幂等，重复执行无副作用）。
  pddWindow.webContents.on('dom-ready', async () => {
    if (!pddWindow) return;
    try {
      await pddWindow.webContents.executeJavaScript(ANTI_DETECT_JS, true);
    } catch (e) {
      console.error('[PDD][AntiDetect] 重新注入失败:', e.message);
    }
  });

  // ③ 开窗即开始加载批发站首页（不等待）。
  //    以前要等 Rust 侧 `ensure_entry_page` 发来导航才开始加载，中间那段就是白屏。
  //    失败不抛：下面 `pdd_source_navigate` 仍会兜底再导航一次。
  const preheatStart = Date.now();
  pddWindow.loadURL(PDD_ENTRY_URL, { userAgent: CHROME_USER_AGENT })
    .then(() => {
      console.log(`[PDD][preheat] 首页加载完成，耗时 ${Date.now() - preheatStart}ms`);
    })
    .catch((e) => {
      console.error('[PDD] 首页预热导航失败:', e.message);
    });

  pddWindow.webContents.on('closed', () => { pddWindow = null; });

  // 诊断：拼多多批发站导航失败（代理不可达 / 证书 / 风控拦截）必须留痕。
  // 历史故障：导航失败被上层 `let _ =` 吞掉，最终只看到一句图搜入口找不到，
  // 无从区分「没打开页面」和「页面结构变了」。
  pddWindow.webContents.on('did-fail-load', (event, errorCode, errorDescription, validatedURL) => {
    console.error('[PDD][did-fail-load]', 'code=' + errorCode, 'desc=' + errorDescription, 'url=' + validatedURL);
  });
  pddWindow.webContents.on('did-navigate', (event, url) => {
    console.log('[PDD][did-navigate]', url);
  });

  return pddWindow;
}

/**
 * 用 node 侧 https 下载图片并转成 data URL。
 *
 * 必须在**主进程**下载：页面内 fetch 拉 Ozon CDN 会被 CORS 拦掉；
 * 而把 MB 级 base64 通过 stdio 从 Rust 传过来也没必要，主进程本地下载再注入页面即可。
 */
function fetchImageAsDataUrl(url, maxBytes) {
  // 改用 Electron 的 net 模块（Chromium 网络栈），而非 Node 的 http/https。
  // 原因：主进程的 Node https 不读任何代理，而 Electron 启动参数已配 --proxy-server
  // （Ozon 等境外站点必须走代理，国内直连会被 GFW 重置 → 下载超时）。PDD 图搜是在
  // 主进程直连下载 Ozon 商品主图的唯一链路，原实现绕过了为 Ozon 配置的代理，导致
  // cargo run 下永远「下载图片超时」、图搜无反馈 / 搜不到货源。改用 net 后主进程下载
  // 与渲染进程共用同一套代理策略，Ozon CDN 即可访问。
  const { net } = require('electron');
  const abortReq = (r) => {
    try { if (r && r.destroy) r.destroy(); } catch (_) {}
    try { if (r && r.abort) r.abort(); } catch (_) {}
  };
  return new Promise((resolve) => {
    let completed = false;
    const done = (r) => { if (!completed) { completed = true; resolve(r); } };
    const onError = (msg) => done({ ok: false, reason: msg });

    let target;
    try { target = new URL(url); } catch (_) { onError('图片 URL 非法: ' + url); return; }
    if (!/^https?:$/.test(target.protocol)) { onError('不支持的协议: ' + target.protocol); return; }

    let req;
    try {
      req = net.request({
        method: 'GET',
        url: url,
        headers: {
          // 模仿浏览器请求，避免 CDN 因 UA 缺失返回 403。
          // 刻意**不要**声明 image/webp：拼多多 dropzone 的 accept 只认 .jpg/.jpeg/.png，
          // CDN 若按 Accept 协商返回 webp，会在上传前就被前端过滤掉。
          'User-Agent': CHROME_USER_AGENT,
          'Accept': 'image/jpeg,image/png,image/*;q=0.8,*/*;q=0.5',
        },
      });
    } catch (e) {
      onError('创建下载请求失败: ' + e.message);
      return;
    }

    const timer = setTimeout(() => {
      abortReq(req);
      onError('下载图片超时（20s）');
    }, 20000);

    req.on('response', (res) => {
      // 跟随一次 CDN 302
      if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
        clearTimeout(timer);
        const next = new URL(res.headers.location, url).href;
        fetchImageAsDataUrl(next, maxBytes).then(done);
        return;
      }
      if (res.statusCode !== 200) {
        clearTimeout(timer);
        res.on('data', () => {}); // 排空避免 socket 泄漏
        res.on('end', () => {});
        onError('下载图片失败，HTTP ' + res.statusCode);
        return;
      }
      const chunks = [];
      let size = 0;
      let aborted = false;
      const ctype = res.headers['content-type'] || 'image/jpeg';
      res.on('data', (c) => {
        if (aborted || completed) return;
        const b = Buffer.isBuffer(c) ? c : Buffer.from(c);
        chunks.push(b);
        size += b.length;
        if (size > maxBytes) {
          aborted = true;
          abortReq(req);
          clearTimeout(timer);
          onError('图片超过大小上限（>' + Math.round(maxBytes / 1024 / 1024) + 'MB）');
        }
      });
      res.on('end', () => {
        clearTimeout(timer);
        if (aborted || completed) return;
        let mime = String(ctype).split(';')[0].trim() || 'image/jpeg';
        let buf = Buffer.concat(chunks);
        // Ozon CDN 对 `xxx.jpg` 也常返回 image/webp（实测 wc500 全是 webp）。
        // 拼多多图搜 dropzone 的 accept 只有 .jpg/.jpeg/.png，webp 会在前端就被过滤掉，
        // 表现为「注入成功但页面毫无反应」。这里统一转成真正的 jpeg/png，
        // 让文件名、mime、文件内容三者一致，前端 accept 与服务端解码都不会卡。
        if (!/^image\/(jpeg|png)$/i.test(mime)) {
          try {
            const img = require('electron').nativeImage.createFromBuffer(buf);
            if (img && !img.isEmpty()) {
              const png = img.toPNG();
              if (png && png.length > 0 && png.length <= maxBytes) {
                buf = png; mime = 'image/png';
              } else {
                const jpeg = img.toJPEG(90);
                if (jpeg && jpeg.length > 0) { buf = jpeg; mime = 'image/jpeg'; }
              }
            }
          } catch (e) {
            console.error('[PDD][ImageSearch] 图片转码失败（沿用原格式）:', e.message);
          }
        }
        done({ ok: true, dataUrl: 'data:' + mime + ';base64,' + buf.toString('base64'), size: buf.length });
      });
      res.on('error', (e) => { clearTimeout(timer); onError('下载图片响应出错: ' + e.message); });
    });
    req.on('error', (e) => { clearTimeout(timer); onError('下载图片请求失败: ' + e.message); });
    req.end();
  });
}

// ============================================================
// Cookie 解析
// ============================================================

function parseCookies(cookieStr, domain) {
  if (!cookieStr) return [];
  return cookieStr.split(';').map(s => s.trim()).filter(Boolean).map(pair => {
    const eq = pair.indexOf('=');
    if (eq < 0) return null;
    const name = pair.substring(0, eq).trim();
    const value = pair.substring(eq + 1).trim();
    // __Secure- 前缀的 cookie 必须设置 secure: true
    const isSecure = name.startsWith('__Secure-');
    return {
      name,
      value,
      domain,
      path: '/',
      secure: isSecure,
    };
  }).filter(Boolean);
}

// ============================================================
// 带结果返回的 loadURL：捕获「页面加载失败」（白屏的根因）
// ============================================================
//
// 旧逻辑直接 `await win.loadURL(url)`，加载失败时不会报错，窗口停在无内容的
// about:blank 上 → 表现为「登录页白屏」，且后续 executeJavaScript 在空文档上
// 静默跑空、把"登录失败"误判成"表单未渲染"。
//
// 这里显式监听 `did-fail-load`（主帧网络错误，如 ERR_PROXY_CONNECTION_FAILED /
// ERR_NAME_NOT_RESOLVED / ERR_NETWORK_ACCESS_DENIED）与 `did-finish-load`，
// 超时兜底，返回 `{ ok, finalUrl, error }`，让调用方（maozi_login）能明确区分
// "页面压根没加载出来" 与 "页面加载了但登录态没拿到"。
function loadUrlWithResult(win, url, timeoutMs) {
  return new Promise((resolve) => {
    const wc = win.webContents;
    let done = false;
    let failed = null; // { errorCode, errorDescription, url }
    const onFail = (_e, errorCode, errorDescription, failedUrl) => {
      // ERR_ABORTED(-3) 常见于 SPA 内部导航替换，不算加载失败
      if (errorCode === -3) return;
      failed = { errorCode, errorDescription, url: failedUrl };
    };
    const onFinish = () => finish();
    wc.on('did-fail-load', onFail);
    wc.on('did-finish-load', onFinish);
    const finish = () => {
      if (done) return;
      done = true;
      try { wc.removeListener('did-fail-load', onFail); } catch (_) {}
      try { wc.removeListener('did-finish-load', onFinish); } catch (_) {}
      let finalUrl = '';
      try { finalUrl = wc.getURL(); } catch (_) { /* 窗口可能已被销毁 */ }
      const ok = !failed && finalUrl && finalUrl !== 'about:blank';
      resolve({
        ok,
        finalUrl,
        error: failed
          ? `net::ERR (code=${failed.errorCode}) ${failed.errorDescription}`
          : (ok ? null : `页面未渲染（finalUrl=${finalUrl || '空'}）`),
      });
    };
    wc.loadURL(url).catch((e) => {
      failed = { errorCode: -1, errorDescription: e.message, url };
      finish();
    });
    setTimeout(finish, timeoutMs);
  });
}

// ============================================================
// JSON-RPC 处理（stdin/stdout）
// ============================================================

// RPC 响应单行大小限制：与 Rust 端 `MAX_RPC_LINE_LEN` 对齐，
// 防止 Electron 端 JSON.stringify 深层/巨大对象后把 stdout 打爆，进而触发 Rust 工作线程栈溢出。
// 历史：2MB → 1MB → 256KB。
const MAX_RPC_LINE_LEN = 256 * 1024;
// JSON 嵌套深度阈值：与 Rust 端 `MAX_RPC_JSON_DEPTH` 对齐。
const MAX_RPC_JSON_DEPTH = 6;

let buffer = '';

/// 快速估计 JSON 字符串嵌套深度（不真正解析），用于前置过滤超深响应。
function jsonDepthEstimate(s) {
  let maxDepth = 0;
  let depth = 0;
  let inString = false;
  let escape = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (inString) {
      if (escape) {
        escape = false;
      } else if (c === '\\') {
        escape = true;
      } else if (c === '"') {
        inString = false;
      }
    } else {
      if (c === '{' || c === '[') {
        depth += 1;
        if (depth > maxDepth) maxDepth = depth;
      } else if (c === '}' || c === ']') {
        if (depth > 0) depth -= 1;
      } else if (c === '"') {
        inString = true;
      }
    }
  }
  return maxDepth;
}

function safeRpcResponse(id, result, isError = false) {
  const key = isError ? 'error' : 'result';
  let payload;
  try {
    payload = JSON.stringify({ id, [key]: result });
  } catch (e) {
    // JSON.stringify 自身失败（如循环引用）：返回结构化错误
    console.error('[IPC] JSON.stringify 失败:', e.message);
    payload = JSON.stringify({ id, error: `响应序列化失败: ${e.message}` });
  }
  if (payload.length > MAX_RPC_LINE_LEN) {
    console.error(`[IPC] 响应超过 ${MAX_RPC_LINE_LEN} 字符，截断并返回错误`);
    return JSON.stringify({
      id,
      error: `响应过大(${payload.length} 字符)，可能包含深层/巨大对象，已丢弃`
    });
  }
  const estDepth = jsonDepthEstimate(payload);
  if (estDepth > MAX_RPC_JSON_DEPTH) {
    console.error(`[IPC] 响应估计深度 ${estDepth} 超过阈值 ${MAX_RPC_JSON_DEPTH}，返回错误`);
    return JSON.stringify({
      id,
      error: `响应嵌套过深(${estDepth} 层)，可能包含深层对象，已丢弃`
    });
  }
  return payload;
}

process.stdin.on('data', (chunk) => {
  buffer += chunk.toString();
  const lines = buffer.split('\n');
  buffer = lines.pop(); // 保留不完整的行

  for (const line of lines) {
    if (!line.trim()) continue;
    try {
      const msg = JSON.parse(line);
      handleRpcMessage(msg).then(result => {
        safeStdoutWrite(safeRpcResponse(msg.id, result) + '\n');
      }).catch(err => {
        safeStdoutWrite(safeRpcResponse(msg.id, err.message, true) + '\n');
      });
    } catch (e) {
      console.error('[IPC] JSON 解析失败:', e.message);
    }
  }
});

// 安全关闭窗口：先判断是否已销毁，避免析构竞态下对已销毁对象调用 close() 抛
// "Object has been destroyed"（此异常未被捕获会导致 Electron 进程崩溃，退出码 1）。
// stdin 'end' 与 before-quit 都走同一逻辑，避免重复析构互相踩踏。
function safeCloseWindow(win) {
  if (!win) return null;
  try {
    if (!win.isDestroyed()) win.close();
  } catch (e) {
    try { if (!win.isDestroyed()) win.destroy(); } catch (_) {}
  }
  return null;
}

process.stdin.on('end', () => {
  console.log('[IPC] stdin 关闭，立即退出应用');
  // 先关闭所有窗口（安全关闭：已销毁则跳过，避免崩溃）
  collectWindow = safeCloseWindow(collectWindow);
  sourceWindow = safeCloseWindow(sourceWindow);
  pddWindow = safeCloseWindow(pddWindow);
  maoziLoginWindow = safeCloseWindow(maoziLoginWindow);
  // 强制退出，避免 app.quit() 因异步事件不退出
  setTimeout(() => {
    app.exit(0);
  }, 100);
  app.quit();
});

async function handleRpcMessage(msg) {
  const { method, params } = msg;

  switch (method) {
    // 打开采集窗口，导航到目标 URL
    case 'open': {
      await createCollectWindow(params.url, params.cookie);
      return { windowId: collectWindow.id, url: params.url };
    }

    // 在主采集窗口执行任意 JS 脚本并返回结果（等价 CDP page.evaluate，供 Rust 端 run_probe 调用）
    case 'evaluate': {
      if (!collectWindow) throw new Error('采集窗口未打开');
      const { script } = params;
      try {
        const result = await collectWindow.webContents.executeJavaScript(script, true);
        return { result };
      } catch (e) {
        console.error('[Collect] evaluate 失败:', e.message);
        return { result: null, error: e.message };
      }
    }

    // 提取当前 DOM 中已渲染的商品卡片（复用 Rust 端共享脚本）
    case 'collect_once': {
      if (!collectWindow) throw new Error('采集窗口未打开');
      try {
        // 页面就绪检查：readyState 需 complete 且至少存在商品链接
        const ready = await collectWindow.webContents.executeJavaScript(`
          (() => {
            const bodyText = (document.body && document.body.innerText) || '';
            const lower = bodyText.toLowerCase();
            const intercepted =
              lower.includes('войдите') || lower.includes('авторизуйтесь') ||
              lower.includes('доступ ограничен') || lower.includes('access denied') ||
              lower.includes('captcha') || lower.includes('robot') ||
              lower.includes('登录') || lower.includes('请登录') ||
              lower.includes('access blocked') || lower.includes('verify you are human') ||
              lower.includes('проверка') || lower.includes('robot check');
            return {
              readyState: document.readyState,
              productLinks: document.querySelectorAll('a[href*="/product/"]').length,
              allLinks: document.querySelectorAll('a').length,
              title: document.title,
              url: location.href,
              bodyTextLength: bodyText.length,
              intercepted: intercepted
            };
          })()
        `, true);
        if (ready.readyState !== 'complete' || ready.productLinks === 0) {
          console.log('[Collect] 页面未就绪，返回空结果', JSON.stringify(ready));
          return { items: [], count: 0, notReady: true, diag: ready };
        }

        if (!STAGE1_COLLECT_JS) {
          console.error('[Collect] 共享脚本 stage1_collect.js 未加载');
          return { items: [], count: 0, error: '共享脚本未加载' };
        }

        // 通过 JSON.stringify 包装共享脚本返回值，规避 Electron executeJavaScript 的 structured clone 限制
        // （共享脚本可能返回包含 DOM 引用 / 不可克隆对象的结构，直接在主进程 clone 会抛 "An object could not be cloned"）
        // 用 try/catch 包裹脚本执行，将 JS 内部错误结构化返回，避免 executeJavaScript 抛出 "Script failed to execute"
        const resultStr = await collectWindow.webContents.executeJavaScript(wrapSharedJs(STAGE1_COLLECT_JS, false), true);
        let items = [];
        try {
          const parsed = JSON.parse(resultStr || '{}');
          if (parsed && parsed.ok === false) {
            console.error('[Collect] 共享脚本内部错误:', parsed.error, parsed.stack);
            return { items: [], count: 0, error: parsed.error || '共享脚本内部错误' };
          }
          items = Array.isArray(parsed && parsed.data) ? parsed.data : [];
        } catch (e) {
          console.error('[Collect] 解析 JSON 结果失败:', e.message, '原始:', String(resultStr).slice(0, 200));
        }
        return { items, count: items.length };
      } catch (e) {
        console.error('[Collect] executeJavaScript 失败:', e.message);
        return { items: [], count: 0, error: e.message };
      }
    }


    // 平滑滚动一屏，触发懒加载（复用 Rust 端共享脚本）
    case 'scroll_once': {
      if (!collectWindow) throw new Error('采集窗口未打开');
      try {
        if (!STAGE1_SCROLL_JS) {
          console.error('[Scroll] 共享脚本 stage1_scroll.js 未加载');
          return { scrolled: false, distance: 0, prevHeight: 0, error: '共享脚本未加载' };
        }
        // stage1_scroll.js 返回 Promise，需等待 resolve 后再 JSON.stringify，避免 structured clone 失败
        // 用 try/catch 包裹脚本执行，将 JS 内部错误结构化返回，避免 executeJavaScript 抛出 "Script failed to execute"
        const resultStr = await collectWindow.webContents.executeJavaScript(wrapSharedJs(STAGE1_SCROLL_JS, true), true);
        // stage1_scroll.js 内部已完成滚动到位轮询 + 渲染等待；且 Rust 侧后续
        // grab_tiles → apply_scroll → process_pending_items 之间还有充足渲染时间。
        // 150ms 只保留最小让位，错误路径（下方 catch）仍保持 600ms。
        await sleep(150);
        try {
          const parsed = JSON.parse(resultStr || '{}');
          if (parsed && parsed.ok === false) {
            console.error('[Scroll] 共享脚本内部错误:', parsed.error, parsed.stack);
            return { scrolled: false, distance: 0, prevHeight: 0, error: parsed.error || '共享脚本内部错误' };
          }
          return parsed && parsed.data ? parsed.data : {};
        } catch (e) {
          console.error('[Scroll] 解析 JSON 结果失败:', e.message, '原始:', String(resultStr).slice(0, 200));
          return { scrolled: false, distance: 0, prevHeight: 0, error: `解析失败: ${e.message}` };
        }
      } catch (e) {
        console.error('[Scroll] executeJavaScript 失败:', e.message);
        await sleep(600);
        return { scrolled: false, distance: 0, prevHeight: 0, error: e.message };
      }
    }

    // 原生鼠标滚轮输入，触发浏览器原生滚动与懒加载（区别于 JS 直接设置 scrollTop）
    case 'scroll_wheel': {
      if (!collectWindow) throw new Error('采集窗口未打开');
      const readState = async () => {
        const raw = await collectWindow.webContents.executeJavaScript(SCROLL_STATE_JS, true);
        return JSON.parse(raw || '{}');
      };
      const total = Math.max(0, Number(params && params.deltaY) || 600);
      const x = 400;
      const y = 400;
      const before = await readState();
      const startTop = Number(before.top || 0);
      // 按 60px 一格派发并逐格检查实际位置，避免惯性滚动与触底增高叠加导致步长失控
      const step = 60;
      const count = Math.max(1, Math.ceil(total / step));
      for (let i = 0; i < count; i++) {
        if (i > 0) {
          let cur = null;
          try { cur = await readState(); } catch {}
          if (cur) {
            const curTop = Number(cur.top || 0);
            if (curTop - startTop >= total) break;
            if (Number(cur.maxScroll || 0) > 0 && curTop >= Number(cur.maxScroll) - 10) break;
          }
        }
        collectWindow.webContents.sendInputEvent({ type: 'mouseWheel', x, y, deltaX: 0, deltaY: step });
        await sleep(30);
      }
      await sleep(350);
      const after = await readState();
      const actualTop = Number(after.top || 0);
      const distance = Math.max(0, actualTop - startTop);
      return {
        scrolled: distance > 10,
        bottom: actualTop >= Number(after.maxScroll || 0) - 10,
        distance,
        beforeTiles: Number(before.tiles || 0),
        afterTiles: Number(after.tiles || 0),
        tag: 'mouseWheel',
        startTop,
        targetTop: actualTop,
        actualTop,
        pluginH: 0,
        scrollStep: total,
      };
    }

    // 抽取毛子 ERP 插件面板数据（复用 Rust 端共享脚本）
    case 'enrich_maozi_panel': {
      if (!collectWindow) throw new Error('采集窗口未打开');
      try {
        if (!MAOZI_PANEL_EXTRACT_JS) {
          console.error('[MaoziPanel] 共享脚本 maozi_panel_extract.js 未加载');
          return { panelData: {}, error: '共享脚本未加载' };
        }
        // 通过 JSON.stringify 包装返回值，规避 structured clone 限制
        const resultStr = await collectWindow.webContents.executeJavaScript(wrapSharedJs(MAOZI_PANEL_EXTRACT_JS, false), true);
        try {
          const parsed = JSON.parse(resultStr || '{}');
          if (parsed && parsed.ok === false) {
            console.error('[MaoziPanel] 共享脚本内部错误:', parsed.error, parsed.stack);
            return { panelData: {}, error: parsed.error || '共享脚本内部错误' };
          }
          return { panelData: parsed && parsed.data ? parsed.data : {} };
        } catch (e) {
          console.error('[MaoziPanel] 解析 JSON 结果失败:', e.message, '原始:', String(resultStr).slice(0, 200));
          return { panelData: {}, error: `解析失败: ${e.message}` };
        }
      } catch (e) {
        console.error('[MaoziPanel] executeJavaScript 失败:', e.message);
        return { panelData: {}, error: e.message };
      }
    }

    // 获取当前 session 的 Cookie
    case 'get_cookies': {
      if (!collectWindow) throw new Error('采集窗口未打开');
      const cookies = await collectWindow.webContents.session.cookies.get({ domain: '.ozon.ru' });
      return { cookies: cookies.map(c => `${c.name}=${c.value}`).join('; '), count: cookies.length };
    }

    // 关闭采集窗口
    case 'close': {
      if (collectWindow) {
        collectWindow.close();
        collectWindow = null;
      }
      return { closed: true };
    }

    // ============================================================
    // 毛子 ERP 登录相关 RPC 方法
    // ============================================================

    // 毛子 ERP 自动登录
    case 'maozi_login': {
      const { phone, password, maxWait = 60 } = params;
      console.log(`[MaoziLogin] 开始自动登录，账号: ${phone.replace(/(\\d{3})\\d{4}(\\d{4})/, '$1****$2')}`);

      // session.fromPartition 必须在 app ready 之后调用，避免
      // "Session can only be received when app is ready" 错误
      await app.whenReady();

      const { load } = await createMaoziLoginWindow(phone, password);

      // 登录页加载失败（典型表现：白屏，多为系统代理被禁用导致 ozon.maozierp.com 无法访问）
      // 直接返回失败并带上原因，由 Rust 侧据此拦截采集任务。
      if (!load.ok || !load.finalUrl || load.finalUrl === 'about:blank') {
        const reason = load.error || `登录页未加载（finalUrl=${load.finalUrl || '空'}）`;
        console.error('[MaoziLogin] 登录页加载失败，无法登录:', reason);
        return { success: false, pageLoaded: false, error: `毛子ERP登录页加载失败: ${reason}` };
      }

      // 等待 SPA 初始渲染：内容就绪即返回，不再固定白等 3.5s（上限仍是 3.5s）
      await waitForSpaReady(maoziLoginWindow, 3500);

      // 输出页面结构快照
      try {
        const structure = await maoziLoginWindow.webContents.executeJavaScript(`
          (() => {
            const inputs = Array.from(document.querySelectorAll('input')).map(i => ({
              type: i.type, name: i.name, id: i.id,
              placeholder: (i.placeholder || '').slice(0, 30),
              maxlength: i.maxlength
            })).slice(0, 20);
            const btns = Array.from(document.querySelectorAll('button, a')).map(b => (b.innerText || b.textContent || '').trim().slice(0, 30)).slice(0, 15);
            return { url: location.href, title: document.title, inputs, buttons: btns };
          })()
        `, true);
        console.log('[MaoziLogin] 登录页结构:', JSON.stringify(structure).slice(0, 500));
      } catch (e) {
        console.warn('[MaoziLogin] 获取页面结构失败:', e.message);
      }

      // 先检查是否已登录
      let status = await maoziLoginWindow.webContents.executeJavaScript(CHECK_LOGIN_STATUS_JS, true);
      if (status.isLoggedIn) {
        console.log('[MaoziLogin] 检测到已登录');
        // 同步 token 到扩展 storage
        try {
          await maoziLoginWindow.webContents.executeJavaScript(SYNC_TOKEN_TO_EXTENSION_JS, true);
        } catch (e) {}
        return { success: true, token: status.token || status.accessToken || '', alreadyLoggedIn: true, pageLoaded: true };
      }

      // 填充账号密码并提交
      const fillResult = await maoziLoginWindow.webContents.executeJavaScript(
        FILL_LOGIN_FORM_JS(phone, password), true
      );
      console.log('[MaoziLogin] 填充结果:', JSON.stringify(fillResult).slice(0, 300));

      // 如果只是切换 Tab 或未找到表单，等待后重试
      const needRetry = fillResult.reason && (
        fillResult.reason.includes('Tab') ||
        fillResult.reason.includes('渲染') ||
        fillResult.reason.includes('未找到输入框')
      );
      if (needRetry || fillResult.ok === false) {
        console.log('[MaoziLogin] 首次填充未就绪，等待 2.5s 后重试...');
        await sleep(2500);
        const fillResult2 = await maoziLoginWindow.webContents.executeJavaScript(
          FILL_LOGIN_FORM_JS(phone, password), true
        );
        console.log('[MaoziLogin] 二次填充结果:', JSON.stringify(fillResult2).slice(0, 300));
      }

      // 循环检测登录成功
      const startTime = Date.now();
      let loginSuccess = false;
      let finalToken = '';

      while (Date.now() - startTime < maxWait * 1000) {
        try {
          status = await maoziLoginWindow.webContents.executeJavaScript(CHECK_LOGIN_STATUS_JS, true);
          if (status.isLoggedIn) {
            loginSuccess = true;
            finalToken = status.token || status.accessToken || '';
            console.log('[MaoziLogin] 登录成功');
            // 同步 token 到扩展 storage
            try {
              await maoziLoginWindow.webContents.executeJavaScript(SYNC_TOKEN_TO_EXTENSION_JS, true);
            } catch (e) {}
            break;
          }
        } catch (e) {
          console.warn('[MaoziLogin] 检测登录状态失败:', e.message);
        }
        await sleep(1000);
      }

      // 登录窗口保持打开（方便用户手动处理滑块等）
      return {
        success: loginSuccess,
        token: finalToken,
        elapsed: Math.round((Date.now() - startTime) / 1000),
        isLoginPage: status?.isLoginPage,
        isDashboard: status?.isDashboard,
        pageLoaded: true,
        ...(loginSuccess ? {} : { error: '登录超时（限定时间内未检测到登录态）' }),
      };
    }

    // ============================================================
    // 1688 货源采集相关 RPC 方法
    // ============================================================

    // 打开 1688 货源窗口
    case 'source_open': {
      const { cookie } = params;
      await createSourceWindow(cookie);
      return { windowId: sourceWindow.id, opened: true };
    }

    // 1688 导航到指定 URL
    case 'source_navigate': {
      if (!sourceWindow) throw new Error('1688 货源窗口未打开');
      const { url } = params;
      try {
        // loadURL 返回的 Promise 在 did-finish-load 时 resolve；
        // 但 1688 部分页面为 SPA，还需额外等待 readyState
        await sourceWindow.loadURL(url, { userAgent: CHROME_USER_AGENT });
        // 额外等待最多 3 秒让 SPA 完成渲染
        for (let i = 0; i < 15; i++) {
          const ready = await sourceWindow.webContents.executeJavaScript("document.readyState === 'complete'", true);
          if (ready) break;
          await sleep(200);
        }
        return { url, navigated: true };
      } catch (e) {
        console.error('[Source] 导航失败:', e.message);
        return { url, navigated: false, error: e.message };
      }
    }

    // 1688 执行 JS（通用方法：返回原始执行结果）
    case 'source_evaluate': {
      if (!sourceWindow) throw new Error('1688 货源窗口未打开');
      const { script } = params;
      try {
        const result = await sourceWindow.webContents.executeJavaScript(script, true);
        return { result };
      } catch (e) {
        console.error('[Source] executeJavaScript 失败:', e.message);
        return { result: null, error: e.message };
      }
    }

    // 1688 详情页抽取：专用方法，先 JSON.stringify 结果再返回，避免 structured clone 限制/失败。
    case 'source_extract_detail': {
      if (!sourceWindow) throw new Error('1688 货源窗口未打开');
      try {
        if (!EXTRACT_DETAIL_JS) {
          console.error('[Source][Detail] 共享脚本 extract_detail.js 未加载');
          return { result: null, error: '共享脚本 extract_detail.js 未加载' };
        }
        const resultStr = await sourceWindow.webContents.executeJavaScript(wrapSharedJs(EXTRACT_DETAIL_JS, true), true);
        try {
          const parsed = JSON.parse(resultStr || '{}');
          if (parsed && parsed.ok === false) {
            console.error('[Source][Detail] 共享脚本内部错误:', parsed.error, parsed.stack);
            return { result: null, error: parsed.error || '共享脚本内部错误' };
          }
          return { result: parsed && parsed.data ? parsed.data : {} };
        } catch (e) {
          console.error('[Source][Detail] 解析 JSON 结果失败:', e.message, '原始:', String(resultStr).slice(0, 200));
          return { result: null, error: `解析失败: ${e.message}` };
        }
      } catch (e) {
        console.error('[Source][Detail] executeJavaScript 失败:', e.message);
        return { result: null, error: e.message };
      }
    }

    // 关闭 1688 货源窗口
    case 'source_close': {
      if (sourceWindow) {
        sourceWindow.close();
        sourceWindow = null;
      }
      return { closed: true };
    }

    // ============================================================
    // 拼多多货源采集相关 RPC 方法（与 1688 完全独立的一组入口）
    // ============================================================

    // 打开拼多多货源窗口
    case 'pdd_source_open': {
      const { cookie } = params;
      await createPddWindow(cookie);
      return { windowId: pddWindow.id, opened: true };
    }

    // 拼多多导航到指定 URL
    case 'pdd_source_navigate': {
      if (!pddWindow) throw new Error('拼多多货源窗口未打开');
      const { url, force } = params;
      try {
        // 已经在目标页面（开窗时已预热 / 上层重复导航）时不再重新加载：
        // 省掉一次整页冷启动。但 Rust 侧明确要求「强制重新导航」时（页面停在
        // 同一 URL 却未水合完成 / 内容是旧结果）必须真重载，否则上层重导航是空操作。
        const currentUrl = pddWindow.webContents.getURL();
        if (!force && currentUrl && currentUrl === url) {
          console.log('[PDD][navigate] 已在目标页面，跳过重复加载', url);
        } else {
          await pddWindow.loadURL(url, { userAgent: CHROME_USER_AGENT });
        }
        // 拼多多批发站是 SPA，loadURL resolve 后还要等 readyState
        for (let i = 0; i < 15; i++) {
          const ready = await pddWindow.webContents.executeJavaScript("document.readyState === 'complete'", true);
          if (ready) break;
          await sleep(200);
        }
        console.log('[PDD][navigate] ok', url, '->', pddWindow.webContents.getURL());
        return { url, navigated: true, finalUrl: pddWindow.webContents.getURL() };
      } catch (e) {
        console.error('[PDD] 导航失败:', e.message);
        return { url, navigated: false, error: e.message };
      }
    }

    // 拼多多执行 JS（通用方法）
    case 'pdd_source_evaluate': {
      if (!pddWindow) throw new Error('拼多多货源窗口未打开');
      const { script } = params;
      try {
        const result = await pddWindow.webContents.executeJavaScript(script, true);
        return { result };
      } catch (e) {
        console.error('[PDD] executeJavaScript 失败:', e.message);
        return { result: null, error: e.message };
      }
    }

    // 拼多多详情页抽取：先 JSON.stringify 再返回，规避 structured clone 限制。
    case 'pdd_source_extract_detail': {
      if (!pddWindow) throw new Error('拼多多货源窗口未打开');
      try {
        if (!PDD_EXTRACT_DETAIL_JS) {
          console.error('[PDD][Detail] 共享脚本 pdd_extract_detail.js 未加载');
          return { result: null, error: '共享脚本 pdd_extract_detail.js 未加载' };
        }
        const resultStr = await pddWindow.webContents.executeJavaScript(wrapSharedJs(PDD_EXTRACT_DETAIL_JS, true), true);
        try {
          const parsed = JSON.parse(resultStr || '{}');
          if (parsed && parsed.ok === false) {
            console.error('[PDD][Detail] 共享脚本内部错误:', parsed.error, parsed.stack);
            return { result: null, error: parsed.error || '共享脚本内部错误' };
          }
          return { result: parsed && parsed.data ? parsed.data : {} };
        } catch (e) {
          console.error('[PDD][Detail] 解析 JSON 结果失败:', e.message, '原始:', String(resultStr).slice(0, 200));
          return { result: null, error: `解析失败: ${e.message}` };
        }
      } catch (e) {
        console.error('[PDD][Detail] executeJavaScript 失败:', e.message);
        return { result: null, error: e.message };
      }
    }

    /**
     * 拼多多「以图搜款」：主进程下载 Ozon 主图 → 注入页面 → 模拟 file input 上传。
     *
     * 拼多多不支持把图片地址塞进 URL 直接搜同款，只能走页面自己的上传控件，
     * 所以这里是「下载 + 模拟上传」的组合动作，一组 RPC 做完。
     */
    case 'pdd_source_image_search': {
      if (!pddWindow) throw new Error('拼多多货源窗口未打开');
      const { imageUrl } = params;
      const MAX_BYTES = 5 * 1024 * 1024;
      try {
        if (!PDD_IMAGE_SEARCH_JS) {
          return { ok: false, reason: '共享脚本 pdd_image_search.js 未加载' };
        }
        const img = await fetchImageAsDataUrl(imageUrl, MAX_BYTES);
        if (!img.ok) return { ok: false, reason: img.reason };

        // 先写好页面要读的图片数据，再执行注入脚本（避免把 MB 级字符串拼进脚本）
        await pddWindow.webContents.executeJavaScript(
          'window.__JZC_PDD_IMAGE_DATA_URL__ = ' + JSON.stringify(img.dataUrl) + ';'
        );
        const res = await pddWindow.webContents.executeJavaScript(PDD_IMAGE_SEARCH_JS, true);
        if (res && res.ok === false) {
          // 把探针的诊断字段一起打出来：下次失败能直接看出是「入口没找到」还是
          // 「弹层没开」还是「注入了但被服务端拒」，不必再靠猜页面结构。
          console.error(
            '[PDD][ImageSearch] 失败:',
            'reason=' + (res.reason || '?'),
            'stage=' + (res.stage || '?'),
            'attempts=' + (res.attempts === undefined ? '?' : res.attempts),
            'entry=' + (res.entrySelector || '无'),
            'layerSeen=' + (res.layerSeen === true),
            'observed=' + (res.observed || '?'),
            'waitedMs=' + (res.waitedMs === undefined ? '?' : res.waitedMs)
          );
          // 页面现场快照：登录墙 / 风控验证 / 导错域名 / 白屏，一眼可辨。
          if (res.page) {
            console.error('[PDD][ImageSearch] 页面现场:', JSON.stringify(res.page));
          }
        }
        return res || { ok: false, reason: '注入脚本无返回' };
      } catch (e) {
        console.error('[PDD][ImageSearch] 失败:', e.message);
        return { ok: false, reason: e.message };
      } finally {
        // 及时释放页面里的 MB 级 data URL
        try {
          await pddWindow.webContents.executeJavaScript('try { delete window.__JZC_PDD_IMAGE_DATA_URL__; } catch (_) {}');
        } catch (_) {}
      }
    }

    // ------------------------------------------------------------
    // 拼多多鉴权：基于 Cookie（与 1688 同源），在 `pdd_source_open` 开窗时由
    // `createPddWindow(cookie)` 把 `config::source_pdd_cookie()` 注入独立 session。
    // 不再支持「账号 + 密码 + 短信验证码」自动登录——那条链路对拼多多基本不可用
    // （登录页多为短信/滑块验证），且会卡在 30s 超时循环里。未登录由 Rust 侧
    // `ensure_logged_in` 给出明确提示，引导用户去设置里配 Cookie。
    // ------------------------------------------------------------

    // 本轮采集结束后把窗口复位到空闲占位页，避免长时间停在商品详情页。
    // 必须用有内容的 data: 页而非 about:blank：后者在用户侧就是纯白窗口，
    // 会被当成崩溃。data: 页零业务请求，session 仍绑在 webPreferences 上，
    // 下次 pdd_source_navigate 会带着原 Cookie/UA 重新进 /search。
    case 'pdd_source_reset': {
      if (!pddWindow) return { reset: false, reason: 'pddWindow 未打开' };
      try {
        const idlePage = 'data:text/html;charset=utf-8,' + encodeURIComponent(
          '<!DOCTYPE html><html lang="zh"><head><meta charset="utf-8">'
          + '<style>html,body{margin:0;height:100%;background:#1f2229;color:#c9ced6;'
          + 'font:14px/1.6 -apple-system,"PingFang SC","Microsoft YaHei",sans-serif;'
          + 'display:flex;align-items:center;justify-content:center}'
          + 'p{color:#8b93a1;font-size:13px}</style></head>'
          + '<body><p>拼多多通道已就绪，等待下一个商品…</p></body></html>'
        );
        await pddWindow.loadURL(idlePage);
        console.log('[PDD][reset] 窗口已复位到 idle 占位页');
        return { reset: true, url: pddWindow.webContents.getURL() };
      } catch (e) {
        console.warn('[PDD][reset] 复位失败:', e.message);
        return { reset: false, error: e.message };
      }
    }

    // 关闭拼多多货源窗口
    case 'pdd_source_close': {
      if (pddWindow) {
        pddWindow.close();
        pddWindow = null;
      }
      return { closed: true };
    }

    // 心跳检测
    case 'ping':
      return { pong: true, timestamp: Date.now() };

    default:
      throw new Error(`未知方法: ${method}`);
  }
}

// ============================================================
// 工具函数
// ============================================================

function sleep(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

/**
 * 等待毛子 ERP 登录页 SPA 首屏渲染完成（内容驱动，替代固定 sleep(3500)）。
 *
 * 判定同时要求 readyState === 'complete' 且已有输入控件或足够文本，确保 SPA
 * 未渲染时不会比原来的固定等待更早往下走；后续 CHECK_LOGIN_STATUS_JS /
 * FILL_LOGIN_FORM_JS 的 2.5s 重试兜底保持不变。
 * executeJavaScript 抛异常（窗口尚未创建 / 正在导航）一律吞掉并继续下一轮；
 * 总上限 maxMs，超时也正常返回、不抛错，最坏退化为原来的固定等待。
 */
async function waitForSpaReady(win, maxMs) {
  const deadline = Date.now() + maxMs;
  while (Date.now() < deadline) {
    try {
      const state = await win.webContents.executeJavaScript(
        `(() => ({
          ready: document.readyState === 'complete',
          inputs: document.querySelectorAll('input').length,
          textLen: ((document.body && document.body.innerText) || '').trim().length
        }))()`,
        true
      );
      if (state && state.ready && (state.inputs > 0 || state.textLen > 100)) {
        console.log(`[MaoziLogin] SPA 首屏已就绪: inputs=${state.inputs}, textLen=${state.textLen}`);
        return;
      }
    } catch (e) {
      // 页面尚未创建或正在导航：吞掉异常，等下一轮再探。
    }
    await sleep(100);
  }
}

/**
 * 将共享 JS 脚本包装成可在 Electron executeJavaScript 中安全执行的字符串。
 *
 * 为什么不用模板字符串直接嵌入共享脚本？
 * 共享脚本内部可能包含反引号（如 stage1_scroll.js 的 `${el.tagName}`），
 * 直接嵌入外层模板字符串会导致反引号提前终止模板，破坏整个脚本语法。
 * 因此使用普通字符串拼接（+）构造，并对共享脚本做 try/catch 包装，
 * 将内部错误结构化返回，避免 executeJavaScript 抛出 "Script failed to execute"。
 *
 * @param {string} scriptBody 共享脚本源码（IIFE 或返回 Promise 的 IIFE）
 * @param {boolean} isAsync 脚本是否返回 Promise（如 stage1_scroll.js）
 * @returns {string} 包装后的可执行脚本字符串
 */
/** 等拼多多窗口 SPA 到 readyState=complete（最多 3s）。 */
async function waitPddReady() {
  if (!pddWindow) return;
  try {
    for (let i = 0; i < 15; i++) {
      const ready = await pddWindow.webContents.executeJavaScript(
        "document.readyState === 'complete'", true
      );
      if (ready) break;
      await sleep(200);
    }
  } catch (e) {
    console.warn('[PDD][Login] 等待页面就绪失败:', e.message);
  }
}

function wrapSharedJs(scriptBody, isAsync) {
  const body = String(scriptBody || '');
  if (isAsync) {
    return '(() => { try { const __p = (' + body + '); return __p.then(__r => JSON.stringify({ ok: true, data: __r })).catch(__e => JSON.stringify({ ok: false, error: __e.message, stack: __e.stack })); } catch (__e) { return Promise.resolve(JSON.stringify({ ok: false, error: __e.message, stack: __e.stack })); } })()';
  }
  return '(() => { try { const __r = (' + body + '); return JSON.stringify({ ok: true, data: __r }); } catch (__e) { return JSON.stringify({ ok: false, error: __e.message, stack: __e.stack }); } })()';
}

// ============================================================
// 应用生命周期
// ============================================================

// 固定 Chromium 语言 locale 为俄语：Ozon 依据 Accept-Language 请求头 + 浏览器语言
// 判定页面语言与展示币种（俄语界面 + 卢布）。必须在 app ready 前 appendSwitch，
// ready 后再设不生效（Chromium 语言已初始化）。配合 createCollectWindow 里的
// onBeforeSendHeaders 把 Accept-Language 请求头也固定为 ru-RU，双保险。
app.commandLine.appendSwitch('lang', 'ru-RU');

app.whenReady().then(() => {
  // 设置 macOS Dock 图标（开发模式下使用自定义圆角 logo，否则显示 Electron 默认图标）
  if (process.platform === 'darwin' && app.dock) {
    const iconPath = path.join(__dirname, '..', '..', 'logo_rounded.png');
    if (fs.existsSync(iconPath)) {
      app.dock.setIcon(iconPath);
      console.log('[Main] Dock 图标已设置:', iconPath);
    }
  }
  console.log('[Main] Electron 浏览器驱动已启动，等待 Rust 后端指令...');
});

app.on('window-all-closed', () => {
  // 采集窗口关闭后不退出，等待下一个任务
});

app.on('render-process-gone', (_event, webContents, details) => {
  console.error('[Fatal] 渲染进程退出:', JSON.stringify({ id: webContents.id, reason: details.reason, exitCode: details.exitCode }));
});
app.on('child-process-gone', (_event, details) => {
  console.error('[Fatal] Electron 子进程退出:', JSON.stringify({ type: details.type, reason: details.reason, exitCode: details.exitCode }));
});

app.on('before-quit', () => {
  // 与 stdin 'end' 共用同一安全关闭逻辑，避免重复析构对已销毁窗口调用 close() 崩溃。
  collectWindow = safeCloseWindow(collectWindow);
  sourceWindow = safeCloseWindow(sourceWindow);
  pddWindow = safeCloseWindow(pddWindow);
  maoziLoginWindow = safeCloseWindow(maoziLoginWindow);
});
