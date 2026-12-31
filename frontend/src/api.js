// 真实 API 客户端：所有请求打到 Rust 后端 /api。开发态由 Vite 代理转发，
// 生产态由 Rust 直接同源托管，均无需任何 mock。
const BASE = '/api';

/**
 * 请求默认超时时间（毫秒）。
 * 用于兜底后端处理慢 / 数据库锁等待导致的 fetch 永久挂起问题：
 * 超过该时长未完成则主动 abort 并抛出 timeout 错误，避免界面一直转圈。
 */
const DEFAULT_TIMEOUT_MS = 15000;

/**
 * 慢请求（LLM 调用、1688 抓取、草稿生成等）的较长超时。
 * 这些接口后端处理可能超过默认值，单独放宽以避免误报超时。
 */
const SLOW_TIMEOUT_MS = 120000;

/**
 * 统一 API 错误类型。
 * 携带 kind 字段用于上层区分错误类别并给出针对性提示：
 * - 'timeout'：客户端超时（AbortController 触发）
 * - 'network'：网络层错误（断网 / CORS / 后端未启动）
 * - 'server' ：后端 5xx 错误
 * - 'http'   ：后端 4xx 错误（含 422 参数错误）
 * - 'unknown'：其它未知错误
 */
export class ApiError extends Error {
  constructor(message, { status = null, statusText = '', kind = 'unknown' } = {}) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.statusText = statusText;
    this.kind = kind;
  }
}

/**
 * 底层请求封装。
 * @param {string} method  HTTP 方法
 * @param {string} path    请求路径（不含 BASE）
 * @param {*} [body]       请求体（可选，POST/PUT/DELETE 使用）
 * @param {{ timeout?: number }} [options] 超时配置（ms，0 表示不超时）
 * @returns {Promise<any>}  解析后的响应体
 */
async function req(method, path, body, options = {}) {
  const timeout = options.timeout ?? DEFAULT_TIMEOUT_MS;
  const opts = { method, headers: {} };

  // 兼容调用方以 { params } 作为第 3 个参数传入 GET 查询参数
  // （部分接口约定 req('GET', path, { params })），同时也支持 options.params。
  let params = options.params;
  if (
    !params &&
    body &&
    typeof body === 'object' &&
    !Array.isArray(body) &&
    body.params !== undefined &&
    method === 'GET'
  ) {
    params = body.params;
    body = undefined;
  }
  if (params && typeof params === 'object') {
    const q = new URLSearchParams();
    Object.entries(params).forEach(([k, v]) => {
      if (v !== undefined && v !== null && v !== '') q.set(k, String(v));
    });
    const qs = q.toString();
    if (qs) path += (path.includes('?') ? '&' : '?') + qs;
  }

  if (body !== undefined) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }

  // 根因 1：无超时会导致 fetch 永久挂起（数据库锁等待 / 后端慢）。
  // 用 AbortController 兜底：超时主动 abort，避免界面一直转圈。
  const controller = new AbortController();
  const timer = timeout > 0 ? setTimeout(() => controller.abort(), timeout) : null;
  opts.signal = controller.signal;

  try {
    const res = await fetch(BASE + path, opts);

    // 根因 3：非 2xx 响应此前被静默吞掉（一律尝试 json）。
    // 现在检查 res.ok，失败响应提取后端错误信息并抛出，交由上层处理。
    if (!res.ok) {
      let detail = '';
      try {
        const errBody = await res.json();
        detail = errBody?.error || errBody?.message || '';
      } catch {
        // 响应体非 JSON（可能是 HTML 错误页），再尝试读取纯文本（截断避免过长）
        try {
          detail = (await res.text()).slice(0, 200);
        } catch {
          detail = '';
        }
      }
      const isServer = res.status >= 500;
      const message =
        `请求失败（${res.status} ${res.statusText || ''}）` +
        (detail ? `：${detail}` : '');
      throw new ApiError(message, {
        status: res.status,
        statusText: res.statusText,
        kind: isServer ? 'server' : 'http',
      });
    }

    // 成功：解析 JSON；空/非法体回退为 {}，保持旧行为
    const data = await res.json().catch(() => ({}));
    return data;
  } catch (e) {
    // 已是我们包装的 ApiError，直接透传
    if (e instanceof ApiError) throw e;
    // 超时（AbortController 触发）
    if (e && e.name === 'AbortError') {
      throw new ApiError(
        `请求超时（约 ${Math.round(timeout / 1000)} 秒），请检查网络或后端服务`,
        { kind: 'timeout' }
      );
    }
    // 网络层错误（fetch 自身抛错）
    throw new ApiError(e?.message || '网络异常，无法连接服务器', {
      kind: 'network',
    });
  } finally {
    if (timer) clearTimeout(timer);
  }
}

/**
 * 判断当前运行环境是否为 Tauri 封装态（桌面 APP 或移动 APP）。
 * Tauri v2 在 WebView 中注入 __TAURI_INTERNALS__，v1 为 __TAURI__；
 * 通过该标志可区分浏览器 dev 与打包后的 APP。
 */
function isTauri() {
  return (
    typeof window !== 'undefined' &&
    !!(window.__TAURI_INTERNALS__ || window.__TAURI__)
  );
}

/**
 * 附件导出专用超时（ms）。
 * 生成 xlsx + 后端写盘比普通 JSON 请求慢，单独放宽到 30s，避免误报超时。
 */
const EXPORT_TIMEOUT_MS = 30000;

/**
 * 拼接「保存目录 + 文件名」用于展示。后端给的是绝对路径，统一用 / 分隔。
 * 任一缺失都返回 null，表示「后端未确认落盘」，由上层给出保守提示。
 */
function joinSavedPath(dir, filename) {
  if (!dir || !filename) return null;
  const sep = dir.endsWith('/') || dir.endsWith('\\') ? '' : '/';
  return `${dir}${sep}${filename}`;
}

/**
 * 通用「附件导出」请求封装（同源 fetch）。
 *
 * 背景：打包后的 Tauri 桌面端是 WKWebView，它不会把
 * `Content-Disposition: attachment` 的响应保存成文件；此前用 window.open
 * 打开导出 URL 时，成功拿不到文件、失败（400/500 的 JSON）也被吞掉，
 * 用户看到的就是「点了没反应」。
 *
 * 现在改为同源 fetch：
 * - 失败：解析后端 {"ok":false,"error":"中文错误"}，抛出中文 Error 让上层 toast；
 * - 成功：读取后端新增的 X-Exported-File / X-Exported-Dir 响应头
 *   （后端已把文件写入该目录），还原出保存路径返回；
 * - 仅在「非 Tauri」的浏览器直连场景才用 <a download> 触发一次浏览器下载兜底。
 *   Tauri 下绝不触发 a[download]：WKWebView 会吞掉下载，甚至弹出异常空白窗口，
 *   桌面端一律依赖后端落盘。若环境探测误判（remote origin 下注入标志缺失）
 *   或 WKWebView 的 DOM/blob API 抛错，兜底分支只记 warn、不影响导出结果：
 *   只要 res.ok === true，成功语义就由响应头决定。
 *
 * @param {string} url 同源导出 URL（含 BASE）
 * @returns {Promise<{ filename: string|null, savedPath: string|null }>}
 */
async function fetchAttachmentExport(url) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), EXPORT_TIMEOUT_MS);

  try {
    const res = await fetch(url, { signal: controller.signal });

    if (!res.ok) {
      let detail = '';
      try {
        const errBody = await res.json();
        detail = errBody?.error || errBody?.message || '';
      } catch {
        // 非 JSON 错误体（HTML 错误页等）：回退到 HTTP 状态文本
      }
      const fallback = `${res.status} ${res.statusText || ''}`.trim() || '未知错误';
      throw new ApiError(`下载失败：${detail || fallback}`, {
        status: res.status,
        statusText: res.statusText,
        kind: res.status >= 500 ? 'server' : 'http',
      });
    }

    // 浏览器直连兜底：需要先拿到完整 blob 才能给 <a download> 用。
    // Tauri 下只消费响应体、不创建 a[download]，避免 WKWebView 的下载被吞。
    const needBrowserFallback = !isTauri();
    if (needBrowserFallback) {
      let objectUrl = null;
      let anchor = null;
      try {
        const blob = await res.blob();
        // 文件名优先用后端给的 ASCII 名；响应头还没读时给个安全默认值
        const fallbackName =
          res.headers.get('X-Exported-File') || 'export.xlsx';
        objectUrl = URL.createObjectURL(blob);
        anchor = document.createElement('a');
        anchor.href = objectUrl;
        anchor.download = fallbackName;
        anchor.style.display = 'none';
        document.body.appendChild(anchor);
        anchor.click();
        document.body.removeChild(anchor);
        anchor = null;
        // 给浏览器一点时间发起下载再释放，避免下载被中断。
        // 用常量接住当前值：下面会把 objectUrl 置空交给 catch 判断，
        // 若闭包直接引用 let 变量，定时器执行时读到的会是 null。
        const urlToRevoke = objectUrl;
        setTimeout(() => {
          try {
            URL.revokeObjectURL(urlToRevoke);
          } catch (e) {
            console.warn('[export] 释放下载 blob URL 失败（不影响导出结果）', e);
          }
        }, 1000);
        objectUrl = null; // 已交给定时器释放，catch 不重复清理
      } catch (e) {
        // 兜底下载失败不影响导出结果，文件已由后端落盘。
        // isTauri() 在 remote origin 下可能误判成浏览器，而 WKWebView 的
        // blob / createObjectURL / a[download] 又可能抛异常；此处任何异常
        // 只记 warn，绝不能冒泡成「下载失败」——否则后端明明成功，
        // 用户却再次看到「点了没反应 / 下载失败」而 Downloads 里已有文件。
        // 成功语义只由 res.ok + 响应头决定，下面照常读头并返回。
        console.warn(
          '[export] 兜底下载失败不影响导出结果，文件已由后端落盘（浏览器直连下载能力异常）',
          e
        );
        // 顺手清理可能残留的 DOM 节点与 blob URL，清理失败同样忽略
        try {
          if (anchor && anchor.parentNode) anchor.parentNode.removeChild(anchor);
        } catch {
          /* ignore */
        }
        if (objectUrl) {
          try {
            URL.revokeObjectURL(objectUrl);
          } catch {
            /* ignore */
          }
        }
      }
    } else {
      // 桌面端只等响应结束、不关心字节内容（文件已由后端落盘）。
      // 即使 30s 超时中断了 body 读取，响应头已到手就说明后端已完成，
      // 不因此把一次成功的导出误报成失败。
      await res.arrayBuffer().catch(() => {});
    }

    const filename = res.headers.get('X-Exported-File') || null;
    const dirRaw = res.headers.get('X-Exported-Dir') || '';
    let dir = null;
    if (dirRaw) {
      // 目录是 percent-encoded 的绝对路径；还原失败说明响应头不符合契约，
      // 此时宁可返回 null 让上层提示「未确认保存位置」，也不要展示一个乱码路径。
      try {
        dir = decodeURIComponent(dirRaw);
      } catch {
        dir = null;
      }
    }
    return { filename, savedPath: joinSavedPath(dir, filename) };
  } catch (e) {
    if (e instanceof ApiError) throw e;
    if (e?.name === 'AbortError') {
      throw new ApiError(
        `下载失败：导出超时（超过 ${Math.round(EXPORT_TIMEOUT_MS / 1000)} 秒），请稍后重试`,
        { kind: 'timeout' }
      );
    }
    throw new ApiError(
      '下载失败：' + (e?.message || '网络异常，无法连接服务器'),
      { kind: 'network' }
    );
  } finally {
    clearTimeout(timer);
  }
}

/**
 * 将外部图片 URL 改写为后端同源代理地址。
 * 移动端 / 桌面 APP 的 WebView 无法直接加载 Ozon/1688 等外链图片
 * （iOS ATS 拦截 http、Android 网络/防盗链限制、桌面 WebView 跨域限制），
 * 统一经 /api/proxy-image 由 Rust 后端拉取后回传，规避平台限制。
 *
 * 策略：
 * 1. 非字符串 / 非 http(s) URL 原样返回，避免空链导致无效请求；
 * 2. 已指向本地代理的 URL 不再重复编码；
 * 3. 其他情况编码后返回 /api/proxy-image?url=...。
 *
 * @param {string} url
 * @returns {string}
 */
export function proxyImg(url) {
  if (typeof url !== 'string') return url;
  const trimmed = url.trim();
  if (!trimmed) return '';
  // 若已是本地代理地址，直接复用（防止重复 encode 导致 url 参数被二次编码）
  if (trimmed.startsWith('/api/proxy-image')) return trimmed;
  if (!/^https?:\/\//i.test(trimmed)) return trimmed;
  return `/api/proxy-image?url=${encodeURIComponent(trimmed)}`;
}

/**
 * 通过同源后端打开链接，不依赖 Tauri IPC / 插件权限 / WebView 注入。
 *
 * 打包后的窗口加载 http://127.0.0.1:8000（axum 托管），Tauri 判为远程 origin，
 * capability 未放行时 opener/shell 插件的 invoke 会被 ACL 拒绝。这条路径只走
 * fetch + 后端调系统默认浏览器，dev 与打包态都成立。
 *
 * @param {string} url 已补全协议的绝对 URL
 * @returns {Promise<boolean>} 后端是否确认已发起打开
 */
async function openViaBackend(url) {
  const res = await req('POST', '/open-external', { url });
  return res?.ok === true;
}

/**
 * 打包态没有 devtools，全部策略失败时给一条可见反馈，避免「点了没反应」。
 * @param {string} url
 * @param {string} reason
 */
function notifyOpenFailure(url, reason) {
  try {
    const el = document.createElement('div');
    const brief = String(url || '').slice(0, 80);
    el.setAttribute('role', 'alert');
    el.textContent = `打开链接失败：${reason}${brief ? ` · ${brief}` : ''}`;
    Object.assign(el.style, {
      position: 'fixed',
      right: '20px',
      bottom: '20px',
      zIndex: '2147483647',
      maxWidth: '420px',
      padding: '12px 16px',
      borderRadius: '8px',
      background: '#3a1f24',
      color: '#ffd7dc',
      border: '1px solid #8c3b48',
      font: '13px/1.5 -apple-system, system-ui, sans-serif',
      boxShadow: '0 8px 24px rgba(0,0,0,.35)',
      wordBreak: 'break-all',
    });
    document.body.appendChild(el);
    setTimeout(() => el.remove(), 5000);
  } catch (e) {
    console.error('[openExternal] 无法显示失败提示:', e);
  }
}

/**
 * 安全打开外部链接（Ozon 商品页、1688 货源页等）。
 *
 * 调用层级（越靠前越优先）：
 * 1. Tauri v2 官方插件 @tauri-apps/plugin-opener 的 openUrl；
 * 2. Tauri v1/v2 兼容的 @tauri-apps/plugin-shell 的 open；
 * 3. 同源后端 /api/open-external（仅 Tauri 环境，绕过插件权限问题）；
 * 4. 浏览器环境使用 <a> 程序化点击；
 * 5. 最后回退 window.open。
 *
 * @param {string} url
 * @returns {Promise<boolean>} 是否成功发起了打开动作
 */
export async function openExternal(url) {
  if (!url || typeof url !== 'string') {
    console.warn('[openExternal] 空链接，取消打开');
    return false;
  }

  // 统一补全协议：无协议时默认按 https 处理
  let target = url.trim();
  if (!/^https?:\/\//i.test(target) && !target.startsWith('mailto:')) {
    target = 'https://' + target;
  }

  const tauri = isTauri();

  // 策略 1：Tauri v2 opener 插件
  if (tauri) {
    try {
      const mod = await import('@tauri-apps/plugin-opener');
      if (mod && typeof mod.openUrl === 'function') {
        await mod.openUrl(target);
        console.log('[openExternal] opener.openUrl 成功:', target);
        return true;
      }
    } catch (e) {
      console.warn('[openExternal] opener 插件调用失败:', e);
    }
  }

  // 策略 2：Tauri shell 插件兜底
  if (tauri) {
    try {
      const mod = await import('@tauri-apps/plugin-shell');
      if (mod && typeof mod.open === 'function') {
        await mod.open(target);
        console.log('[openExternal] shell.open 成功:', target);
        return true;
      }
    } catch (e) {
      console.warn('[openExternal] shell 插件调用失败:', e);
    }
  }

  // 策略 3：同源后端兜底（只依赖 fetch，不依赖 Tauri capability）
  if (tauri) {
    try {
      if (await openViaBackend(target)) {
        console.log('[openExternal] 后端打开成功:', target);
        return true;
      }
      console.warn('[openExternal] 后端未确认打开:', target);
    } catch (e) {
      console.warn('[openExternal] 后端打开失败:', e);
    }
  }

  // 策略 4：浏览器 / WebView 使用 <a> 程序化点击
  try {
    const a = document.createElement('a');
    a.href = target;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.style.display = 'none';
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    console.log('[openExternal] <a> click 成功:', target);
    return true;
  } catch (e) {
    console.warn('[openExternal] <a> click 失败:', e);
  }

  // 策略 5：最后回退 window.open
  try {
    const win = window.open(target, '_blank', 'noopener');
    if (win) {
      console.log('[openExternal] window.open 成功:', target);
      return true;
    }
    console.warn('[openExternal] window.open 被拦截或返回 null:', target);
  } catch (e) {
    console.warn('[openExternal] window.open 失败:', e);
  }

  const reason = '所有打开方式均失败，请检查系统默认浏览器设置';
  console.error('[openExternal]', reason, target);
  notifyOpenFailure(target, reason);
  return false;
}

export const api = {
  health: () => req('GET', '/health'),
  getBrowserDriverHealth: () => req('GET', '/browser-driver/health'),
  resumeEgoLite: () => req('POST', '/browser-driver/ego/resume'),
  getConfig: () => req('GET', '/config'),
  setConfig: (c) => req('POST', '/config', c),

  listTasks: () => req('GET', '/tasks'),
  createTask: (t) => req('POST', '/tasks', t),
  getTask: (id) => req('GET', `/tasks/${id}`),
  runTask: (id, enableAi = false) => req('POST', `/tasks/${id}/run`, { enable_ai: !!enableAi }),
  stopTask: (id) => req('POST', `/tasks/${id}/stop`),
  copyTask: (id) => req('POST', `/tasks/${id}/copy`),
  deleteTask: (id) => req('DELETE', `/tasks/${id}`),

  listProducts: (params = {}) => {
    const q = new URLSearchParams();
    Object.entries(params).forEach(([k, v]) => {
      if (v !== undefined && v !== null && v !== '') q.set(k, String(v));
    });
    const s = q.toString();
    return req('GET', '/products' + (s ? `?${s}` : ''));
  },
  clearProducts: (taskId) =>
    req('DELETE', '/products' + (taskId ? `?task_id=${taskId}` : '')),
  // 已知遗留问题（本次不修）：products/export 仍用 window.open 打开 attachment，
  // 在打包 APP 里同样拿不到文件。刻意不改的原因：
  // 1) 该后端接口没有 X-Exported-File / X-Exported-Dir，也不会写盘到下载目录，
  //    改成 fetch 后桌面端仍无文件，反而丢了「错误时新窗口里能看到 JSON」这点反馈；
  // 2) Collection.jsx 是 fire-and-forget 调用、未 await/未 catch，改成 async 会变成
  //    未处理的 Promise rejection，用户更看不到错误。
  // 后续要修需三处一起：本接口 + products/export 后端补响应头与落盘 + Collection.jsx 加反馈。
  // 可复用上面的 fetchAttachmentExport，勿在这里单独造轮子。
  exportProducts: (params = {}) => {
    const q = new URLSearchParams();
    Object.entries(params).forEach(([k, v]) => {
      if (v !== undefined && v !== null && v !== '') q.set(k, String(v));
    });
    const s = q.toString();
    window.open('/api/products/export' + (s ? `?${s}` : ''), '_blank');
  },
  deleteProduct: (id) => req('DELETE', `/products/${id}`),
  getProduct: (id) => req('GET', `/products/${id}`),
  getSources: (id) => req('GET', `/products/${id}/sources`),
  selectSource: (id, sourceId) =>
    req('POST', `/products/${id}/select-source`, { source_id: sourceId }),
  deleteSource: (id, sourceId) => req('DELETE', `/products/${id}/sources/${sourceId}`),
  clearSources: (id) => req('DELETE', `/products/${id}/sources`),
  addSource: (id, source) => req('POST', `/products/${id}/sources`, source),
  updatePricing: (id, body) => req('POST', `/products/${id}/pricing`, body),
  // 按目标净利率反推建议售价（纯计算，含进口 VAT 18.03%，仅供参考不自动覆盖）
  suggestPricing: (params) => req('POST', '/pricing/suggest', params),
  listProduct: (id, shopId, overrides) =>
    req('POST', `/products/${id}/list`, { shop_id: shopId, ...overrides }),
  batchList: (ids, shopId) =>
    req('POST', '/products/batch-list', { ids, shop_id: shopId }),
  // 按需深度采集：打开商品详情页补齐列表页拿不到的字段（价格体系/卖家/库存/变体等）。
  // 单商品约需数秒（含页面加载），多商品串行执行，故使用长超时。
  deepCollect: (productIds) =>
    req('POST', '/products/deep-collect', { product_ids: productIds }, { timeout: Math.max(1, productIds.length) * 600000 }),

  listShops: () => req('GET', '/shops'),
  createShop: (s) => req('POST', '/shops', s),
  deleteShop: (id) => req('DELETE', `/shops/${id}`),
  updateShopStockConfig: (id, cfg) => req('POST', `/shops/${id}/stock-config`, cfg),

  llmOptimize: (title, lang) =>
    req('POST', '/llm/optimize', { title, target_lang: lang }, { timeout: SLOW_TIMEOUT_MS }),

  getExchangeRate: () => req('GET', '/exchange-rate'),
  refreshExchangeRate: () => req('POST', '/exchange-rate'),

  listLogisticsProviders: () => req('GET', '/logistics/providers'),
  getLogisticsConfig: () => req('GET', '/logistics'),
  saveLogisticsConfig: (cfg) => req('PUT', '/logistics', cfg),
  // POST /api/logistics/sync → { ok, source, carriers_added, methods_added, rates_kept, carriers_total }
  // 把随包最新物流数据合并进当前配置；用户已填的费率不会被覆盖。
  syncLogisticsData: () => req('POST', '/logistics/sync', {}, { timeout: SLOW_TIMEOUT_MS }),
  calcLogisticsPrice: (provider, method, weight, dims) =>
    req('POST', '/logistics/calculate', {
      provider,
      method,
      weight,
      length: dims?.length || 0,
      width: dims?.width || 0,
      height: dims?.height || 0,
    }),
  // 尾程运费试算（俄罗斯境内末端配送）
  calcTailLogisticsPrice: (weight, dims, region) =>
    req('POST', '/logistics/calculate-tail', {
      weight,
      length: dims?.length || 0,
      width: dims?.width || 0,
      height: dims?.height || 0,
      region: region || '',
    }),
  getOzonCommissionRate: (category_id) =>
    req('POST', '/ozon/commission-rate', { category_id }),

  // ── AI 优化 ──
  optimizeText: (productId, field, context) =>
    req('POST', '/ai/text/optimize', { product_id: productId, field, context }, { timeout: SLOW_TIMEOUT_MS }),
  editImage: (params) => req('POST', '/ai/image/edit', params, { timeout: SLOW_TIMEOUT_MS }),

  // ── AI 属性智能填充 ──
  fillAttributes: (productInfo, shopId) =>
    req('POST', '/ai/attributes/fill', { product_info: productInfo, shop_id: shopId }, { timeout: SLOW_TIMEOUT_MS }),

  // ── AI 属性参数填充（「属性参数」面板补充字段） ──
  fillParams: (productInfo, productId, shopId) =>
    req('POST', '/ai/params/fill', {
      product_info: productInfo,
      product_id: productId,
      shop_id: shopId,
    }, { timeout: SLOW_TIMEOUT_MS }),

  // ── AI 一键填充（型号/主题标签/要点） ──
  fillMeta: (productInfo, productId) =>
    req('POST', '/ai/meta/fill', {
      product_info: productInfo,
      product_id: productId,
    }, { timeout: SLOW_TIMEOUT_MS }),

  // ── 采集补全与完整度 ──
  enrichProduct: (id) => req('POST', `/collection/${id}/enrich`, undefined, { timeout: SLOW_TIMEOUT_MS }),
  getCompleteness: (id) => req('GET', `/collection/${id}/completeness`, undefined, { timeout: SLOW_TIMEOUT_MS }),

  // ── 类目映射 ──
  recommendCategory: (sourceCategory) =>
    req('POST', '/category-mappings/recommend', { source_category: sourceCategory }),
  // 上下文叶子级推荐：传入商品完整上下文 + 视觉结果，返回带 type_id 的叶子类目配对。
  recommendCategoryContextual: (productInfo, visionJson) =>
    req('POST', '/category-mappings/recommend-contextual', { product_info: productInfo, vision_json: visionJson }),
  saveCategoryMapping: (mapping) => req('POST', '/category-mappings', mapping),
  listCategoryMappings: () => req('GET', '/category-mappings'),

  // ── 俄语类目匹配与属性库映射 ──
  // 采集俄语类目名/路径 → cid/type_id（词干召回 + 直通/AI 精排）
  matchCategoryRu: (payload) =>
    req('POST', '/category-mappings/match-ru', payload, { timeout: SLOW_TIMEOUT_MS }),
  confirmCategoryRu: (mapping) => req('POST', '/category-mappings/match-ru/confirm', mapping),
  // 采集特征 → Ozon 属性（AI 预填 + 人工确认）
  mapAttributesFromLibrary: (product, category, useAi = true) =>
    req('POST', '/ai/attributes/map-library', { product, category, use_ai: useAi }, { timeout: SLOW_TIMEOUT_MS }),

  // ── 一键 AI 优化（P3/P4：4 段编排 + reverse lookup）──
  // POST /api/ai/listing/optimize → 202 {ok, run_id, trace_id}
  listingOptimize: (productId, draftId, shopId, forceRerun = false) =>
    req('POST', '/ai/listing/optimize', {
      product_id: productId,
      draft_id: draftId,
      shop_id: shopId,
      force_rerun: forceRerun,
    }),
  // GET /api/ai/listing/optimize/:run_id → 200 {ok, run: {stages: {...}}}
  getOptimizeRun: (runId) => req('GET', `/ai/listing/optimize/${runId}`),
  // P4：独立视觉分析（受 vision_enabled flag 保护，关闭时 403 DISABLED）
  aiAnalyzeImage: (payload) =>
    req('POST', '/ai/vision/analyze', payload, { timeout: SLOW_TIMEOUT_MS }),
  // P4：卖点图三段链 Vision→Reason→Image（受 selling_point_image_enabled flag 保护）
  aiSellingPointImage: (payload) =>
    req('POST', '/ai/selling-point-image', payload, { timeout: SLOW_TIMEOUT_MS }),
  aiGetSellingPointImage: (traceId) =>
    req('GET', `/ai/selling-point-image/${encodeURIComponent(traceId)}`, undefined, { timeout: SLOW_TIMEOUT_MS }),
  // P4：批量改图（部分成功，按 results[i].ok 判断）
  aiEditImageBatch: (items) =>
    req('POST', '/ai/image/edit/batch', { items }, { timeout: SLOW_TIMEOUT_MS }),
  // POST /api/ai/listing/optimize/:run_id/rerun?stage=vision|category|attributes|params|complete|validate
  rerunOptimizeStage: (runId, stage) =>
    req('POST', `/ai/listing/optimize/${runId}/rerun?stage=${encodeURIComponent(stage)}`, undefined, { timeout: SLOW_TIMEOUT_MS }),
  // POST /api/ai/listing/:draft_id/complete-and-publish → 200 {ok, task_id, publish_readiness}
  // 一键补全（⑤⑥）+ 发布；校验未通过返回 {ok:false, blocked:true, publish_readiness}。
  completeAndPublish: (draftId, shopId) =>
    req('POST', `/ai/listing/${draftId}/complete-and-publish`, { shop_id: shopId }, { timeout: SLOW_TIMEOUT_MS }),
  // POST /api/ai/listing/batch/complete-and-publish → 200 {ok, success, fail, task_ids, passed, has_blocked, blocked_count, blocked_items[]}
  // 批量一键补全（⑤⑥）+ 发布：仅通过校验的草稿走单次 import_products_v3。
  batchCompleteAndPublish: (ids, shopId) =>
    req('POST', '/ai/listing/batch/complete-and-publish', { ids, shop_id: shopId }, { timeout: SLOW_TIMEOUT_MS }),
  // ── Ozon 类目目录（统一表 `ozon_category_catalog`，两源共用）──
  // GET /api/ozon/catalog/tree?language=zh&parent_id=0&search=&limit=50
  // 返回 { ok, mode: 'tree'|'search', nodes: [{ description_category_id, type_id, ... }] }
  getCatalogTree: (params = {}) => req('GET', '/ozon/catalog/tree', { params }),
  // GET /api/ozon/catalog/search?q=xxx —— 全局模糊搜索（叶子优先）
  getCatalogSearch: (params = {}) => req('GET', '/ozon/catalog/search', { params }),
  // GET /api/ozon/catalog/lookup?cid=&type_id=&language=zh
  // 复合键查询；type_id=0 时返回该 cid 下全部 type_id 行（一个 cid 可挂多个 type_id）
  getCatalogLookup: (params = {}) => req('GET', '/ozon/catalog/lookup', { params }),
  // GET /api/ozon/catalog/attributes?cid=&type_id= —— 读类目属性库
  getCatalogAttributes: (params = {}) => req('GET', '/ozon/catalog/attributes', { params }),
  // POST /api/ozon/catalog/sync { source: 'seller_api'|'seller_cookie', with_attributes }
  // 唯一同步入口（后台自动同步已移除），耗时波动大，用慢请求超时。
  syncCatalog: (payload = {}) =>
    req('POST', '/ozon/catalog/sync', payload, { timeout: SLOW_TIMEOUT_MS }),
  // GET /api/ozon/catalog/sync/status —— 同步进度 + 目录统计
  getCatalogSyncStatus: () => req('GET', '/ozon/catalog/sync/status'),

  // ── Ozon 上架后反馈 / 仓库配置 ──
  // POST /api/ozon/feedback/sync {shop_id?, offer_ids?} → 手动回拉一轮，耗时较长用慢超时。
  syncOzonFeedback: (payload = {}) =>
    req('POST', '/ozon/feedback/sync', payload, { timeout: SLOW_TIMEOUT_MS }),
  // GET /api/ozon/feedback?shop_id=&offer_id=&limit= → {ok, items}
  listOzonFeedback: (params = {}) => req('GET', '/ozon/feedback', { params }),
  getOzonFeedbackRun: (runId) => req('GET', `/ozon/feedback/runs/${encodeURIComponent(runId)}`),
  // GET /api/ozon/permissions → 逐个探测只读接口，返回 blocked / code 7 诊断。
  checkOzonPermissions: (shopId = 0) =>
    req('GET', '/ozon/permissions', { params: { shop_id: shopId } }),
  listOzonWarehouses: (shopId = 0) =>
    req('GET', '/ozon/warehouses', { params: { shop_id: shopId } }),
  // POST /api/ozon/warehouses/:id/stocks {shop_id, items:[{offer_id, stock}]}
  applyOzonStocks: (warehouseId, payload) =>
    req('POST', `/ozon/warehouses/${warehouseId}/stocks`, payload),

  // ── OGL carriage 发运单（人工触发，不做自动履约）──
  listOzonCarriageDeliveries: (shopId = 0) =>
    req('GET', '/ozon/carriage/deliveries', { params: { shop_id: shopId } }),
  listOzonCarriages: (shopId = 0, limit = 50) =>
    req('GET', '/ozon/carriages', { params: { shop_id: shopId, limit } }),
  getOzonCarriage: (id, shopId = 0) =>
    req('GET', `/ozon/carriages/${id}`, { params: { shop_id: shopId } }),
  createOzonCarriage: (payload) => req('POST', '/ozon/carriages', payload),
  approveOzonCarriage: (id, payload) => req('POST', `/ozon/carriages/${id}/approve`, payload),
  cancelOzonCarriage: (id, payload) => req('POST', `/ozon/carriages/${id}/cancel`, payload),
  createOzonCarriagePass: (id, payload) => req('POST', `/ozon/carriages/${id}/pass`, payload),
  getOzonCarriageLabels: (id, shopId = 0) =>
    req('GET', `/ozon/carriages/${id}/labels`, { params: { shop_id: shopId } }),

  // ── 上架草稿 ──
  generateDrafts: (productIds, shopId) =>
    req('POST', '/listing-drafts/generate', { product_ids: productIds, shop_id: shopId }, { timeout: SLOW_TIMEOUT_MS }),
  listDrafts: (filters = {}) => {
    const q = new URLSearchParams();
    Object.entries(filters).forEach(([k, v]) => {
      if (v !== undefined && v !== null && v !== '') q.set(k, String(v));
    });
    const s = q.toString();
    return req('GET', '/listing-drafts' + (s ? `?${s}` : ''));
  },
  getDraft: (id) => req('GET', `/listing-drafts/${id}`),
  updateDraft: (id, data) => req('PUT', `/listing-drafts/${id}`, data),
  submitDraft: (id) => req('POST', `/listing-drafts/${id}/submit`),
  submitDraftsBatch: (ids) => req('POST', '/listing-drafts/batch-submit', { ids }),
  retryDraft: (id) => req('POST', `/listing-drafts/${id}/retry`),
  deleteDraft: (id) => req('DELETE', `/listing-drafts/${id}`),
  deleteDraftsBatch: (ids) => req('POST', '/listing-drafts/batch-delete', { ids }),
  // 导出草稿为 Ozon 批量上传 xlsx（单条传 [id]，批量传 id 数组）。
  // type 为「类型*」列的显式取值，必须来自当前模板的字典，留空则后端不填该列。
  // 注意：打包 APP（WKWebView）里不能用 window.open 打开 attachment 响应，
  // 否则既拿不到文件、也看不到 400/500 的 JSON 错误。改走 fetchAttachmentExport：
  // 由 Rust 后端把 xlsx 写到下载目录，前端只负责把保存位置 / 错误反馈给用户。
  // @returns {Promise<{ filename: string|null, savedPath: string|null }>}
  exportDraftsXlsx: async (ids = [], type = '') => {
    const q = Array.isArray(ids) ? ids.join(',') : String(ids);
    let url = `${BASE}/listing-drafts/export-xlsx?ids=` + encodeURIComponent(q);
    if (type) url += '&type=' + encodeURIComponent(type);
    // 浏览器直连时由前端 <a download> 兜底下载，后端无需落盘副本（避免同机下载目录出现重复文件）；
    // Tauri 桌面端由后端落盘，前端不触发浏览器下载。
    if (!isTauri()) url += '&_browser=1';
    return fetchAttachmentExport(url);
  },
  // 逐 SKU 采集明细 xlsx（三价 / 变体维度 / 长宽高 / 重量），与官方模板分开下载。
  exportDraftDetailXlsx: async (ids = []) => {
    const q = Array.isArray(ids) ? ids.join(',') : String(ids);
    let url = `${BASE}/listing-drafts/export-detail-xlsx?ids=` + encodeURIComponent(q);
    if (!isTauri()) url += '&_browser=1';
    return fetchAttachmentExport(url);
  },
  getDraftTypeOptions: () => req('GET', '/listing-drafts/type-options'),

  // ── 素材增强（Enrichment）──
  getEnrichmentJobs: (productId) =>
    req('GET', `/enrichment-jobs?product_id=${productId}`),
  getEnrichmentReviews: (jobId, page = 1, pageSize = 20) =>
    req('GET', `/enrichment-jobs/${jobId}/reviews?page=${page}&page_size=${pageSize}`),
  retryEnrichment: (id) => req('POST', `/enrichment-jobs/${id}/retry`),
  stopEnrichment: (id) => req('POST', `/enrichment-jobs/${id}/stop`),

  // ── 评论 AI 总结洞察 ──
  getReviewSummary: (productId) => req('GET', `/products/${productId}/review-summary`, undefined, { timeout: SLOW_TIMEOUT_MS }),

  // ── 应用配置（数据库配置表）──
  getAppConfig: (key) => req('GET', `/app-config/${key}`),
  setAppConfig: (key, value, isEncrypted = false) =>
    req('POST', `/app-config/${key}`, { value, is_encrypted: isEncrypted }),
  migrateAppConfig: () => req('POST', '/app-config/migrate'),
};
