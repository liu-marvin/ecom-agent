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
  listProduct: (id, shopId, overrides) =>
    req('POST', `/products/${id}/list`, { shop_id: shopId, ...overrides }),
  batchList: (ids, shopId) =>
    req('POST', '/products/batch-list', { ids, shop_id: shopId }),
  // 按需深度采集：打开商品详情页补齐列表页拿不到的字段（价格体系/卖家/库存/变体等）。
  // 单商品约需数秒（含页面加载），多商品串行执行，故使用长超时。
  deepCollect: (productIds) =>
    req('POST', '/products/deep-collect', { product_ids: productIds }, { timeout: SLOW_TIMEOUT_MS }),

  listShops: () => req('GET', '/shops'),
  createShop: (s) => req('POST', '/shops', s),
  deleteShop: (id) => req('DELETE', `/shops/${id}`),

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
  // POST /api/ai/listing/optimize/:run_id/rerun?stage=vision|category|attributes|params|complete|validate
  rerunOptimizeStage: (runId, stage) =>
    req('POST', `/ai/listing/optimize/${runId}/rerun?stage=${encodeURIComponent(stage)}`, undefined, { timeout: SLOW_TIMEOUT_MS }),
  // POST /api/ai/listing/:draft_id/complete-and-publish → 200 {ok, task_id, publish_readiness}
  // 一键补全（⑤⑥）+ 发布；校验未通过返回 {ok:false, blocked:true, publish_readiness}。
  completeAndPublish: (draftId, shopId) =>
    req('POST', `/ai/listing/${draftId}/complete-and-publish`, { shop_id: shopId }, { timeout: SLOW_TIMEOUT_MS }),
  // POST /api/ai/listing/batch/complete-and-publish → 200 {ok, success, fail, task_ids, passed, blocked[]}
  // 批量一键补全（⑤⑥）+ 发布：仅通过校验的草稿走单次 import_products_v3。
  batchCompleteAndPublish: (ids, shopId) =>
    req('POST', '/ai/listing/batch/complete-and-publish', { ids, shop_id: shopId }, { timeout: SLOW_TIMEOUT_MS }),
  // GET /api/ozon/categories/:id → 200 {ok, category: {name_zh, ...}}
  getCategoryName: (id) => req('GET', `/ozon/categories/${id}`),

  // ── 类目树浏览（手动选择降级）──
  // GET /api/ozon/category-tree?language=zh&parent_id=0&search=&limit=50
  // 返回 { ok, mode: 'tree'|'search', nodes: [{ description_category_id, ... }] }
  getCategoryTree: (params = {}) => req('GET', '/ozon/category-tree', { params }),
  // POST /api/ozon/category-tree/sync → { ok, synced } | { ok:false, error }
  // 全量拉取 Ozon 类目树（俄文+中文）并落库；全量请求耗时波动大，用慢请求超时。
  syncCategoryTree: () => req('POST', '/ozon/category-tree/sync', {}, { timeout: SLOW_TIMEOUT_MS }),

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
