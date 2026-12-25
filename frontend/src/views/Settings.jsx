import React, { useState, useEffect, useCallback, useRef } from 'react';
import { api } from '../api.js';
import { useToast } from '../ui.jsx';
import { PolicyImportExportModal } from '../components/selection';
import {
  getProviderOptions,
  getMethodOptions,
  resolveLogisticsSelection,
} from '../utils/logisticsCascade.js';

/* ─── 默认值 ─── */
const EMPTY_LLM = {
  provider: 'deepseek',
  api_key: '',
  base_url: 'https://api.deepseek.com/v1',
  model: 'deepseek-chat',
  text_model: 'deepseek-chat',
  image_model: 'dall-e-3',
  has_key: false,
};
const DEFAULT_AI_FLAGS = {
  llm_enabled: true,
  vision_enabled: false,
  selling_point_image_enabled: false,
};
const EMPTY_IMAGE_PROVIDER = {
  provider: 'openai',
  api_key: '',
  model: 'dall-e-3',
};
const EMPTY_IMAGE_HOST = {
  provider: 'imgbb',
  api_key: '',
};
const EMPTY_BROWSER = {
  driver: 'electron',
  electron_app_path: '',
  egolite_profile_id: '',
  egolite_space_name: 'ai-product-tool-collect',
  egolite_timeout_ms: 120000,
  egolite_keep_pages: false,
  egolite_handoff_wait_secs: 300,
};
/* T3-2 全局定价默认值：与后端 config::default_cfg().pricing 一一对应 */
const EMPTY_PRICING = {
  withdrawal_fee_rate: 0,
  payment_processing_fee_rate: 0,
  default_domestic_logistics: 0,
  default_agent_fee: 0,
  default_other_fee: 0,
  default_packaging_fee: 0,
  default_ad_fee_rate: 0.05,
  default_return_reserve_rate: 0,
  default_fx_buffer_rate: 0,
  default_logistics_provider: '',
  default_shipping_method: '',
  default_target_margin: 0.2,
  vat_rate: 0.1667,
};

/* T4-3：蓝海 5 维默认权重（仅编辑与透传，前端不参与评分计算） */
const EMPTY_SELECTION = {
  blue_ocean_weights: {
    demand: 25,
    price_space: 30,
    competition: 25,
    fulfillment: 10,
    risk_health: 10,
  },
};

const EMPTY_OZON = {
  has_session_cookie: false,
  has_client_id: false,
  has_api_key: false,
  has_a1688_cookie: false,
  has_maozi_credentials: false,
  has_pdd_cookie: false,
  pdd_cookie: '',
  maozi_phone: '',
  maozi_password: '',
};

/* ─── 图标 ─── */
const Icon = ({ d, size = 18 }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none"
    stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
    <path d={d} />
  </svg>
);
const ICONS = {
  brain: 'M12 2a7 7 0 0 1 7 7c0 2.38-1.19 4.47-3 5.74V17a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2v-2.26C6.19 13.47 5 11.38 5 9a7 7 0 0 1 7-7zM9 21h6M10 17v4M14 17v4',
  image: 'M21 19V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2zM8.5 10a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3zM21 15l-5-5-4 4-3-3-6 6',
  cloud: 'M18 10h-1.26A8 8 0 1 0 9 20h9a5 5 0 0 0 0-10z',
  cookie: 'M12 2a10 10 0 1 0 10 10A10 10 0 0 0 12 2zm-1 6a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3zm4 3a1 1 0 1 1 0 2 1 1 0 0 1 0-2zm-2 4a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3zm-3-7a1 1 0 1 1 0 2 1 1 0 0 1 0-2z',
  lock: 'M5 11h14v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V11zM8 11V7a4 4 0 0 1 8 0v4',
  money: 'M12 2v20M17 5H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6',
  box: 'M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16zM3.27 6.96L12 12.01l8.73-5.05M12 22.08V12',
  browser: 'M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM2 10h20M7 15h.01M11 15h2',
  check: 'M20 6L9 17l-5-5',
  save: 'M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2zM17 21v-8H7v8M7 3v5h8',
  eye: 'M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z',
  eyeOff: 'M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19m-6.72-1.07a3 3 0 1 1-4.24-4.24M1 1l22 22',
};

/* ─── 模块级辅助组件 ───
   必须定义在组件外：若定义在 Settings 内部，每次 re-render 都会生成新的组件类型，
   React 会将其当作“不同类型的元素”而卸载/重挂载整棵子树，导致输入框每输一个字符
   就失去焦点（用户反馈的“毛子 ERP 输入框频繁丢焦点”根因）。提升到模块作用域后
   组件类型稳定，受控输入框可正常保持焦点。 */

const StatusDot = ({ ok }) => (
  <span className="cfg-status-dot" style={{ background: ok ? '#10b981' : '#52525b' }}>
    {ok && <Icon d={ICONS.check} size={10} />}
  </span>
);

const Field = ({ label, hint, children, className, horizontal = true }) => (
  <div className={`cfg-field ${horizontal ? 'cfg-field-h' : ''} ${hint ? 'cfg-field--hint' : ''} ${className || ''}`}>
    <label className="cfg-field-label">{label}</label>
    <div className="cfg-field-body">
      {hint && <span className="cfg-field-hint">{hint}</span>}
      {children}
    </div>
  </div>
);

/* T3-3：利润参数输入控件提升到模块作用域，避免每次 re-render 重挂载导致输入丢焦点 */
const PricingPercentField = ({ label, hint, value, onChange, step = '0.1' }) => (
  <Field label={label} hint={hint}>
    <div className="cfg-input-group">
      <input className="cfg-input cfg-input-num" type="number" step={step} min="0"
        value={value}
        onChange={e => {
          const pct = parseFloat(e.target.value);
          onChange(Number.isNaN(pct) ? 0 : pct / 100);
        }} />
      <span className="cfg-input-suffix">%</span>
    </div>
  </Field>
);

const PricingAmountField = ({ label, hint, value, onChange }) => (
  <Field label={label} hint={hint}>
    <div className="cfg-input-group">
      <input className="cfg-input cfg-input-num" type="number" step="0.01" min="0"
        value={value}
        onChange={e => {
          const amount = parseFloat(e.target.value);
          onChange(Number.isNaN(amount) || amount < 0 ? 0 : amount);
        }} />
      <span className="cfg-input-suffix">¥</span>
    </div>
  </Field>
);

const PasswordInput = ({
  value, onChange, placeholder, trackKey, configured = false,
  showKey, onToggleShow, markDirty, changedRef,
}) => {
  // 后端不下发明文凭据：configured=true 时输入框恒为空，仅用占位提示「已配置」。
  // 聚焦后直接输入即视为改动（markDirty），保存时才会覆盖。无需 onFocus 清空等技巧，
  // 避免焦点抖动。
  const isChanged = !!(changedRef && changedRef.current[trackKey]);
  const ph = isChanged
    ? (placeholder || '')
    : (configured ? '● 已配置，点击此处重新输入' : (placeholder || ''));
  return (
    <div className="cfg-pwd-wrap">
      <input
        type={showKey ? 'text' : 'password'}
        value={value ?? ''}
        placeholder={ph}
        onChange={e => { markDirty(trackKey); onChange(e.target.value); }}
        className="cfg-input cfg-pwd-input"
      />
      <button type="button" className="cfg-eye-btn" onClick={onToggleShow}
        title={showKey ? '隐藏' : '显示'}>
        <Icon d={showKey ? ICONS.eyeOff : ICONS.eye} size={15} />
      </button>
    </div>
  );
};

/* ─── 配置区段定义 ───
   将 AI/OSS 数据库存储配置与本地 config.json 配置整合到一个页面，
   通过 storage 字段区分保存位置与策略。 */
const DB_SECTIONS = [
  { id: 'llm', label: 'LLM 智能服务', icon: 'brain', color: '#f59e0b',
    desc: '标题/描述优化、选品分析；敏感字段加密存储到数据库' },
  { id: 'imageProvider', label: 'AI 图片生成', icon: 'image', color: '#8b5cf6',
    desc: '商品图生成、翻译、替换背景；敏感字段加密存储到数据库' },
  { id: 'imageHost', label: '图床 / OSS', icon: 'cloud', color: '#06b6d4',
    desc: 'AI 生成图片上传后获得公开 URL，供 Ozon 使用；敏感字段加密存储到数据库' },
];

const LOCAL_SECTIONS = [
  { id: 'ozon', label: 'Ozon 平台凭证', icon: 'cookie', color: '#06b6d4',
    desc: '商城会话、Seller API、1688 货源 Cookie' },
  { id: 'maozi', label: '毛子 ERP 登录', icon: 'lock', color: '#a855f7',
    desc: '自动登录 ozon.maozierp.com' },
  { id: 'pricing', label: '利润计算参数', icon: 'money', color: '#10b981',
    desc: '提现手续费率等财务参数' },
  { id: 'source', label: '货源采集', icon: 'box', color: '#f97316',
    desc: '1688 按图搜索取前 N 条；拼多多独立开关、条数与自动登录账号' },
  { id: 'browser', label: '浏览器驱动', icon: 'browser', color: '#3b82f6',
    desc: 'Electron 浏览器自动化方式' },
];

export default function Settings() {
  const toast = useToast();

  /* ─── 本地配置状态 ─── */
  const [cfg, setCfg] = useState({
    ozon: EMPTY_OZON, browser: EMPTY_BROWSER,
    pricing: { ...EMPTY_PRICING },
    selection: { ...EMPTY_SELECTION, blue_ocean_weights: { ...EMPTY_SELECTION.blue_ocean_weights } },
    export: { xlsx_template_path: '' },
    source: {
      top_x: 1, pdd_enabled: false, pdd_top_x: 1, candidate_multiplier: 3,
      maozi_wait_all: true, maozi_wait_all_timeout_ms: 10000, maozi_wait_all_interval_ms: 500,
      relevance: { enabled: true, price_ratio_limit: 5 },
    },
  });
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [showKey, setShowKey] = useState(false);
  const [catSyncing, setCatSyncing] = useState(false);
  const changed = useRef({});

  /* ─── 数据库存储配置状态 ─── */
  const [llm, setLlm] = useState(EMPTY_LLM);
  const [imageProvider, setImageProvider] = useState(EMPTY_IMAGE_PROVIDER);
  const [imageHost, setImageHost] = useState(EMPTY_IMAGE_HOST);
  const [dbLoading, setDbLoading] = useState(true);
  const [dbSaving, setDbSaving] = useState({ llm: false, imageProvider: false, imageHost: false, ai: false });
  const [dbDirty, setDbDirty] = useState({ llm: false, imageProvider: false, imageHost: false, ai: false });
  // P4 AI 新能力开关与 LLM 请求总开关（存于 app_config['ai'].flags）
  const [aiCfg, setAiCfg] = useState({ flags: { ...DEFAULT_AI_FLAGS } });
  const [migrating, setMigrating] = useState(false);
  const [driverHealth, setDriverHealth] = useState(null);
  // 类目目录统一同步状态（两源共用 `ozon_category_catalog`）
  const [catalogStat, setCatalogStat] = useState(null);
  // T3-3：策略包管理弹窗开关
  const [policyModalOpen, setPolicyModalOpen] = useState(false);
  // 物流默认二级联动数据（来自后端 /api/logistics/providers）
  const [logisticsProviders, setLogisticsProviders] = useState([]);
  const [logisticsLoading, setLogisticsLoading] = useState(true);
  const [logisticsError, setLogisticsError] = useState('');

  const loadLogisticsProviders = useCallback(async () => {
    setLogisticsLoading(true);
    setLogisticsError('');
    try {
      const list = await api.listLogisticsProviders();
      if (!Array.isArray(list)) {
        throw new Error('物流商列表返回格式异常');
      }
      setLogisticsProviders(list);
    } catch (e) {
      setLogisticsProviders([]);
      setLogisticsError(e?.message || '未知错误');
    } finally {
      setLogisticsLoading(false);
    }
  }, []);

  // EgoLite 模式复用用户浏览器 Profile 登录态，不需要任何账密/Cookie。
  const isEgoLite = cfg?.browser?.driver === 'egolite';

  useEffect(() => {
    api.getBrowserDriverHealth?.()
      .then(setDriverHealth)
      .catch(() => setDriverHealth(null));
    loadCatalogStat();
  }, [cfg?.browser?.driver]);

  const markDirty = (key) => {
    changed.current[key] = true;
    setDirty(true);
  };

  /* ─── 加载所有配置 ─── */
  const load = useCallback(async () => {
    // 异步刷新可选物流商与运输方式列表（不阻断主配置加载）
    loadLogisticsProviders();
    // 本地配置
    const c = await api.getConfig();
    setCfg({
      ozon: c?.ozon || EMPTY_OZON,
      browser: { ...EMPTY_BROWSER, ...(c?.browser || {}) },
      pricing: { ...EMPTY_PRICING, ...(c?.pricing || {}) },
      selection: {
        blue_ocean_weights: {
          ...EMPTY_SELECTION.blue_ocean_weights,
          ...(c?.selection?.blue_ocean_weights || {}),
        },
      },
      export: { ...(c?.export || { xlsx_template_path: '' }) },
      source: {
        top_x: 1, pdd_enabled: false, pdd_top_x: 1, candidate_multiplier: 3,
        relevance: { enabled: true, price_ratio_limit: 5 },
        ...(c?.source || {}),
      },
    });
    changed.current = {};
    setDirty(false);

    // 数据库存储配置
    setDbLoading(true);
    try {
      const [llmCfg, imgCfg, hostCfg, aiCfgRaw] = await Promise.all([
        api.getAppConfig('llm'),
        api.getAppConfig('image_provider'),
        api.getAppConfig('image_host'),
        api.getAppConfig('ai'),
      ]);
      setLlm((prev) => ({ ...prev, ...(llmCfg && typeof llmCfg === 'object' ? llmCfg : {}) }));
      setImageProvider((prev) => ({ ...prev, ...(imgCfg && typeof imgCfg === 'object' ? imgCfg : {}) }));
      setImageHost((prev) => ({ ...prev, ...(hostCfg && typeof hostCfg === 'object' ? hostCfg : {}) }));
      if (aiCfgRaw && typeof aiCfgRaw === 'object') {
        setAiCfg((prev) => ({
          ...prev,
          ...aiCfgRaw,
          flags: { ...DEFAULT_AI_FLAGS, ...(prev.flags || {}), ...(aiCfgRaw.flags || {}) },
        }));
      }
    } catch (e) {
      toast('数据库配置加载失败：' + (e.message || '未知错误'));
    } finally {
      setDbLoading(false);
      setDbDirty({ llm: false, imageProvider: false, imageHost: false, ai: false });
    }
  }, [toast, loadLogisticsProviders]);

  useEffect(() => { load(); }, [load]);

  /* ─── 本地字段 setter ─── */
  const setOzon = (k, v) => setCfg(c => ({ ...c, ozon: { ...c.ozon, [k]: v } }));
  const setBrowser = (k, v) => setCfg(c => ({ ...c, browser: { ...c.browser, [k]: v } }));
  const setPricing = (k, v) => setCfg(c => ({ ...c, pricing: { ...c.pricing, [k]: v } }));
  const setPricingPatch = (patch) => setCfg(c => ({ ...c, pricing: { ...c.pricing, ...patch } }));
  const setWeight = (k, v) => setCfg(c => ({
    ...c,
    selection: {
      ...c.selection,
      blue_ocean_weights: { ...(c.selection?.blue_ocean_weights || {}), [k]: v },
    },
  }));
  const setExport = (k, v) => setCfg(c => ({ ...c, export: { ...c.export, [k]: v } }));
  const setSource = (k, v) => setCfg(c => ({ ...c, source: { ...c.source, [k]: v } }));
  const setRelevance = (k, v) => setCfg(c => ({
    ...c,
    source: { ...c.source, relevance: { ...(c.source?.relevance || {}), [k]: v } },
  }));

  /* ─── 保存本地配置 ─── */
  async function saveAll() {
    setSaving(true);
    const ch = changed.current;
    const payload = {
      ozon: {}, browser: {},
      // 必须整体下发 pricing：早期只提交 withdrawal_fee_rate 会抹掉其余全局成本快照
      pricing: {
        withdrawal_fee_rate: Number(cfg.pricing?.withdrawal_fee_rate ?? 0),
        payment_processing_fee_rate: Number(cfg.pricing?.payment_processing_fee_rate ?? 0),
        default_domestic_logistics: Number(cfg.pricing?.default_domestic_logistics ?? 0),
        default_agent_fee: Number(cfg.pricing?.default_agent_fee ?? 0),
        default_other_fee: Number(cfg.pricing?.default_other_fee ?? 0),
        default_packaging_fee: Number(cfg.pricing?.default_packaging_fee ?? 0),
        default_ad_fee_rate: Number(cfg.pricing?.default_ad_fee_rate ?? 0.05),
        default_return_reserve_rate: Number(cfg.pricing?.default_return_reserve_rate ?? 0),
        default_fx_buffer_rate: Number(cfg.pricing?.default_fx_buffer_rate ?? 0),
        default_logistics_provider: cfg.pricing?.default_logistics_provider || '',
        default_shipping_method: cfg.pricing?.default_shipping_method || '',
        default_target_margin: Number(cfg.pricing?.default_target_margin ?? 0.2),
        vat_rate: Number(cfg.pricing?.vat_rate ?? 0.1667),
      },
      selection: { blue_ocean_weights: cfg.selection?.blue_ocean_weights || EMPTY_SELECTION.blue_ocean_weights },
      export: { xlsx_template_path: cfg.export?.xlsx_template_path || '' },
      source: {
        top_x: cfg.source?.top_x || 1,
        pdd_enabled: !!cfg.source?.pdd_enabled,
        pdd_top_x: cfg.source?.pdd_top_x || 1,
        candidate_multiplier: cfg.source?.candidate_multiplier || 3,
        maozi_wait_all: cfg.source?.maozi_wait_all !== false,
        maozi_wait_all_timeout_ms: Number(cfg.source?.maozi_wait_all_timeout_ms ?? 10000),
        maozi_wait_all_interval_ms: Number(cfg.source?.maozi_wait_all_interval_ms ?? 500),
        relevance: {
          ...(cfg.source?.relevance || {}),
          enabled: cfg.source?.relevance?.enabled !== false,
          price_ratio_limit: Number(cfg.source?.relevance?.price_ratio_limit ?? 5),
        },
      },
    };
    payload.ozon.session_cookie = ch.session_cookie ? cfg.ozon.session_cookie : '';
    payload.ozon.client_id = ch.client_id ? cfg.ozon.client_id : '';
    payload.ozon.api_key = ch.seller_api_key ? cfg.ozon.api_key : '';
    payload.ozon.a1688_cookie = ch.a1688_cookie ? cfg.ozon.a1688_cookie : '';
    payload.ozon.maozi_phone = ch.maozi_phone ? cfg.ozon.maozi_phone : '';
    payload.ozon.maozi_password = ch.maozi_password ? cfg.ozon.maozi_password : '';
    // 拼多多 Cookie：与 1688 同源，基于 Cookie 鉴权（无需账号密码 / 短信验证码）。
    // 未改动时**不下发**该键，避免空串把已保存的 cookie 抹掉。
    if (ch.pdd_cookie) payload.ozon.pdd_cookie = cfg.ozon.pdd_cookie || '';
    // 采集引擎切换即时生效：driver 与其它 egolite_* 均为非敏感项，整体下发。
    payload.browser.driver = cfg.browser?.driver === 'egolite' ? 'egolite' : 'electron';
    payload.browser.egolite_profile_id = cfg.browser?.egolite_profile_id || '';
    payload.browser.egolite_space_name =
      (cfg.browser?.egolite_space_name ?? '').trim() || 'ai-product-tool-collect';
    payload.browser.egolite_timeout_ms = Number(cfg.browser?.egolite_timeout_ms) || 120000;
    payload.browser.egolite_keep_pages = !!cfg.browser?.egolite_keep_pages;
    payload.browser.egolite_handoff_wait_secs =
      Number(cfg.browser?.egolite_handoff_wait_secs) || 300;
    payload.browser.electron_app_path = ch.electron_path ? cfg.browser.electron_app_path : '';

    const r = await api.setConfig(payload);
    if (r?.ok) {
      toast('本地配置已保存');
      changed.current = {};
      setDirty(false);
      load();
    } else {
      toast('保存失败：' + (r?.error || '未知错误'));
    }
    setSaving(false);
  }

  /* ─── 类目目录统一同步（唯一入口，后台自动同步已移除）───
     两个数据源写**同一张表** `ozon_category_catalog`，仅 source 字段区分。
     同步走「已保存」的凭证，避免用户改了 Client-Id/Api-Key 但没保存就点同步。 */
  async function loadCatalogStat() {
    try {
      const r = await api.getCatalogSyncStatus();
      if (r?.ok) setCatalogStat(r);
    } catch { /* 状态不可用时静默 */ }
  }

  /**
   * 触发类目目录同步。
   *
   * @param {string} source 'seller_api' | 'seller_cookie'
   * @param {boolean} withAttributes 是否抓属性
   * @param {boolean} reset **先清空本地目录再全量重抓**（从 0 开始，不复用任何已有数据）
   *
   * 始终从 0 开始全量抓取（`start=0, count=0`）——旧实现默认 `start=20, count=3138`
   * 会跳过前 20 个类目且只覆盖部分，导致「目标类目不在候选集」。
   */
  async function syncCatalog(source, withAttributes = true, reset = false) {
    if (source === 'seller_api' && (changed.current.client_id || changed.current.seller_api_key)) {
      toast('Client-Id / Api-Key 有未保存的改动，请先保存本地配置再同步');
      return;
    }
    if (source === 'seller_cookie' && cfg?.browser?.driver !== 'egolite') {
      toast('Cookie 同步需使用 EgoLite 引擎且已登录卖家后台，请先在「采集引擎」切换');
      return;
    }
    if (reset) {
      const rows = catalogStat?.stats?.rows ?? 0;
      const attrs = catalogStat?.stats?.attributes ?? 0;
      const ok = window.confirm(
        `确认从 0 全量重抓？\n\n` +
          `这会先清空本地目录（当前 ${rows} 行 / ${attrs} 个属性），` +
          `再从 Ozon 完整重新获取。\n\n` +
          `全量抓取耗时较长（每批 ${20} 个类目），期间请勿关闭服务。\n` +
          `此操作不可撤销。`
      );
      if (!ok) return;
    }
    setCatSyncing(true);
    try {
      // start/count 不传 → 后端用默认的全量（start=0, count=0）。
      const r = await api.syncCatalog({
        source,
        with_attributes: withAttributes,
        reset,
      });
      if (r?.ok) {
        toast(
          (reset ? `已清空 ${r.cleared_rows ?? 0} 行并从 0 重抓：` : '同步完成：') +
            `类目 ${r.tree_nodes ?? 0} 个节点` +
            (withAttributes
              ? `，属性成功 ${r.attrs_ok ?? 0} / 失败 ${r.attrs_fail ?? 0}`
              : '（未抓属性）')
        );
      } else {
        toast('同步失败：' + (r?.error || '未知错误'));
      }
    } catch (e) {
      toast('同步失败：' + (e?.message || '请求异常'));
    } finally {
      setCatSyncing(false);
      await loadCatalogStat();
    }
  }

  /* ─── 保存数据库存储配置 ─── */
  const saveDbConfig = async (key, value) => {
    setDbSaving((s) => ({ ...s, [key]: true }));
    try {
      const res = await api.setAppConfig(key, value, true);
      if (res?.ok) {
        toast(`${key} 已保存到数据库`);
        setDbDirty((d) => ({ ...d, [key]: false }));
      } else {
        toast('保存失败：' + (res?.error || '未知错误'));
      }
    } finally {
      setDbSaving((s) => ({ ...s, [key]: false }));
    }
  };

  /* ─── P4 AI 新能力开关 & LLM 请求总开关 ─── */
  const toggleAiFlag = (key) => {
    setAiCfg((prev) => ({
      ...prev,
      flags: { ...DEFAULT_AI_FLAGS, ...(prev.flags || {}), [key]: !prev.flags?.[key] },
    }));
    setDbDirty((d) => ({ ...d, ai: true }));
  };
  const saveAiFlags = async () => {
    // 只覆盖 flags，保留 ai 段其它键（text/image 等三路配置）。
    await saveDbConfig('ai', { ...aiCfg, flags: { ...DEFAULT_AI_FLAGS, ...(aiCfg.flags || {}) } });
  };
  const handleToggleLlmEnabled = async () => {
    if (dbLoading || dbSaving.ai) return;
    const prevAiCfg = aiCfg;
    const prevEnabled = aiCfg.flags?.llm_enabled !== false;
    const nextEnabled = !prevEnabled;
    const nextAiCfg = {
      ...aiCfg,
      flags: {
        ...DEFAULT_AI_FLAGS,
        ...(aiCfg.flags || {}),
        llm_enabled: nextEnabled,
      },
    };
    setAiCfg(nextAiCfg);
    setDbSaving((s) => ({ ...s, ai: true }));
    try {
      const res = await api.setAppConfig('ai', nextAiCfg, true);
      if (res?.ok) {
        setDbDirty((d) => ({ ...d, ai: false }));
        toast(
          nextEnabled
            ? '已启用 LLM 请求（实时生效）'
            : '已关闭 LLM 请求，文本与视觉请求将立即停止发送'
        );
      } else {
        setAiCfg(prevAiCfg);
        toast('切换失败：' + (res?.error || '未知错误'));
      }
    } catch (e) {
      setAiCfg(prevAiCfg);
      toast('切换失败：' + (e?.message || '未知错误'));
    } finally {
      setDbSaving((s) => ({ ...s, ai: false }));
    }
  };

  /* ─── 从 config.json 迁移到数据库 ─── */
  const handleMigrate = async () => {
    setMigrating(true);
    const res = await api.migrateAppConfig();
    setMigrating(false);
    if (res?.ok) {
      toast('配置已从 config.json 迁移到数据库');
      load();
    } else {
      toast('迁移失败：' + (res?.error || '未知错误'));
    }
  };

  const feePct = Number(((cfg.pricing?.withdrawal_fee_rate || 0) * 100).toFixed(4));

  /* ─── 辅助：状态徽章 ─── */
  /* ─── 数据库配置卡片 ─── */
  const renderDbCard = (section) => {
    const { id, label, icon, color, desc } = section;

    if (id === 'llm') {
      const llmEnabled = aiCfg.flags?.llm_enabled !== false;
      return (
        <div className="cfg-card" style={{ '--accent': color }}>
          <div className="cfg-card-head">
            <div className="cfg-card-title-row">
              <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
                <Icon d={ICONS[icon]} />
              </span>
              <div>
                <h3>{label}</h3>
                <p>{desc}</p>
              </div>
            </div>
            <StatusDot ok={llmEnabled && (!!llm.api_key || llm.has_key)} />
          </div>
          <div className="cfg-row cfg-row-between" style={{ paddingTop: 4, paddingBottom: 12, marginBottom: 12, borderBottom: '1px solid var(--border)' }}>
            <div>
              <div className="cfg-row-title" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <span>启用 LLM 请求</span>
                <span style={{ fontSize: 11, fontWeight: 500, color: llmEnabled ? 'var(--success)' : 'var(--text-3)' }}>
                  {llmEnabled ? '已启用' : '已关闭'}
                </span>
              </div>
              <div className="cfg-row-hint">
                {llmEnabled
                  ? '点击可一键关闭文本与视觉 LLM 请求（即时生效，无需再点下方保存按钮）；不影响独立「AI 图片生成」服务'
                  : '已关闭：所有文本与视觉 LLM 请求将立即拦截，采集自动降级为基础规则（保留独立「AI 图片生成」可用，下方已填参数不会丢失）'}
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-label="启用 LLM 请求"
              aria-checked={llmEnabled}
              disabled={dbLoading || dbSaving.ai}
              className={`cfg-switch ${llmEnabled ? 'on' : ''}`}
              onClick={handleToggleLlmEnabled}
            >
              <span className="cfg-switch-knob" />
            </button>
          </div>
        <Field label="服务商">
          <select className="cfg-input cfg-select"
            value={llm.provider}
            onChange={(e) => { setLlm({ ...llm, provider: e.target.value }); setDbDirty(d => ({ ...d, llm: true })); }}>
            <option value="deepseek">DeepSeek</option>
            <option value="openai">OpenAI</option>
          </select>
        </Field>
        <Field label="Base URL">
          <input className="cfg-input" value={llm.base_url}
            onChange={(e) => { setLlm({ ...llm, base_url: e.target.value }); setDbDirty(d => ({ ...d, llm: true })); }} />
        </Field>
        <Field label="API Key" hint="敏感字段，将加密存储">
          <div className="cfg-pwd-wrap">
            <input type={showKey ? 'text' : 'password'} className="cfg-input cfg-pwd-input"
              value={llm.api_key}
              placeholder={llm.api_key ? '已配置' : 'sk-...'}
              onChange={(e) => { setLlm({ ...llm, api_key: e.target.value }); setDbDirty(d => ({ ...d, llm: true })); }}
              onFocus={(e) => e.target.select()} />
            <button type="button" className="cfg-eye-btn" onClick={() => setShowKey(s => !s)}
              title={showKey ? '隐藏' : '显示'}>
              <Icon d={showKey ? ICONS.eyeOff : ICONS.eye} size={15} />
            </button>
          </div>
        </Field>
        <Field label="文本模型">
          <input className="cfg-input" value={llm.model}
            placeholder="deepseek-chat / gpt-4o-mini"
            onChange={(e) => { setLlm({ ...llm, model: e.target.value }); setDbDirty(d => ({ ...d, llm: true })); }} />
        </Field>
        <Field label="图片模型（OpenAI 模式下生效）">
          <input className="cfg-input" value={llm.image_model}
            placeholder="dall-e-3"
            onChange={(e) => { setLlm({ ...llm, image_model: e.target.value }); setDbDirty(d => ({ ...d, llm: true })); }} />
        </Field>
        <div className="cfg-card-actions">
          <button className="cfg-btn cfg-btn-primary" onClick={() => saveDbConfig('llm', llm)} disabled={dbSaving.llm || !dbDirty.llm}>
            {dbSaving.llm ? '保存中…' : <><Icon d={ICONS.save} size={14} /> 保存 LLM 配置</>}
          </button>
        </div>
        {/* P4 新能力开关（默认关闭，开启后即时生效） */}
        <div className="cfg-divider" style={{ marginTop: 16, marginBottom: 12 }} />
        <Field label="视觉卖点分析 / 卖点图" hint="开启后可在商品编辑页使用「视觉分析 / 俄语卖点图 / 批量改图」。会产生多模态与生图计费，请确认模型额度。">
          <label className="cfg-check-row" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <input type="checkbox" checked={!!aiCfg.flags?.vision_enabled}
              onChange={() => toggleAiFlag('vision_enabled')} /> 启用视觉读图（vision_enabled）
          </label>
          <label className="cfg-check-row" style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 6 }}>
            <input type="checkbox" checked={!!aiCfg.flags?.selling_point_image_enabled}
              onChange={() => toggleAiFlag('selling_point_image_enabled')} /> 启用卖点图三段链（selling_point_image_enabled）
          </label>
        </Field>
        <div className="cfg-card-actions">
          <button className="cfg-btn cfg-btn-primary" onClick={saveAiFlags} disabled={dbSaving.ai || !dbDirty.ai}>
            {dbSaving.ai ? '保存中…' : <><Icon d={ICONS.save} size={14} /> 保存 AI 能力开关</>}
          </button>
        </div>
      </div>
      );
    }

    if (id === 'imageProvider') return (
      <div className="cfg-card" style={{ '--accent': color }}>
        <div className="cfg-card-head">
          <div className="cfg-card-title-row">
            <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
              <Icon d={ICONS[icon]} />
            </span>
            <div>
              <h3>{label}</h3>
              <p>{desc}</p>
            </div>
          </div>
          <StatusDot ok={!!imageProvider.api_key} />
        </div>
        <Field label="服务商">
          <select className="cfg-input cfg-select"
            value={imageProvider.provider}
            onChange={(e) => { setImageProvider({ ...imageProvider, provider: e.target.value }); setDbDirty(d => ({ ...d, imageProvider: true })); }}>
            <option value="openai">OpenAI</option>
          </select>
        </Field>
        <Field label="API Key" hint="若与 LLM 相同可留空，使用 LLM 配置">
          <div className="cfg-pwd-wrap">
            <input type={showKey ? 'text' : 'password'} className="cfg-input cfg-pwd-input"
              value={imageProvider.api_key}
              placeholder={imageProvider.api_key ? '已配置' : 'sk-...'}
              onChange={(e) => { setImageProvider({ ...imageProvider, api_key: e.target.value }); setDbDirty(d => ({ ...d, imageProvider: true })); }}
              onFocus={(e) => e.target.select()} />
            <button type="button" className="cfg-eye-btn" onClick={() => setShowKey(s => !s)}
              title={showKey ? '隐藏' : '显示'}>
              <Icon d={showKey ? ICONS.eyeOff : ICONS.eye} size={15} />
            </button>
          </div>
        </Field>
        <Field label="图片模型">
          <input className="cfg-input" value={imageProvider.model}
            placeholder="dall-e-3"
            onChange={(e) => { setImageProvider({ ...imageProvider, model: e.target.value }); setDbDirty(d => ({ ...d, imageProvider: true })); }} />
        </Field>
        <div className="cfg-card-actions">
          <button className="cfg-btn cfg-btn-primary" onClick={() => saveDbConfig('image_provider', imageProvider)} disabled={dbSaving.imageProvider || !dbDirty.imageProvider}>
            {dbSaving.imageProvider ? '保存中…' : <><Icon d={ICONS.save} size={14} /> 保存图片配置</>}
          </button>
        </div>
      </div>
    );

    if (id === 'imageHost') return (
      <div className="cfg-card" style={{ '--accent': color }}>
        <div className="cfg-card-head">
          <div className="cfg-card-title-row">
            <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
              <Icon d={ICONS[icon]} />
            </span>
            <div>
              <h3>{label}</h3>
              <p>{desc}</p>
            </div>
          </div>
          <StatusDot ok={!!imageHost.api_key} />
        </div>
        <Field label="服务商">
          <select className="cfg-input cfg-select"
            value={imageHost.provider}
            onChange={(e) => { setImageHost({ ...imageHost, provider: e.target.value }); setDbDirty(d => ({ ...d, imageHost: true })); }}>
            <option value="imgbb">ImgBB</option>
          </select>
        </Field>
        <Field label="API Key" hint="敏感字段，将加密存储">
          <div className="cfg-pwd-wrap">
            <input type={showKey ? 'text' : 'password'} className="cfg-input cfg-pwd-input"
              value={imageHost.api_key}
              placeholder={imageHost.api_key ? '已配置' : 'api-key...'}
              onChange={(e) => { setImageHost({ ...imageHost, api_key: e.target.value }); setDbDirty(d => ({ ...d, imageHost: true })); }}
              onFocus={(e) => e.target.select()} />
            <button type="button" className="cfg-eye-btn" onClick={() => setShowKey(s => !s)}
              title={showKey ? '隐藏' : '显示'}>
              <Icon d={showKey ? ICONS.eyeOff : ICONS.eye} size={15} />
            </button>
          </div>
        </Field>
        <div className="cfg-card-actions">
          <button className="cfg-btn cfg-btn-primary" onClick={() => saveDbConfig('image_host', imageHost)} disabled={dbSaving.imageHost || !dbDirty.imageHost}>
            {dbSaving.imageHost ? '保存中…' : <><Icon d={ICONS.save} size={14} /> 保存图床配置</>}
          </button>
        </div>
      </div>
    );

    return null;
  };

  /* ─── 本地配置卡片 ─── */
  const renderLocalCard = (section) => {
    const { id, label, icon, color, desc } = section;

    if (id === 'ozon') return (
      <div className="cfg-card" style={{ '--accent': color }}>
        <div className="cfg-card-head">
          <div className="cfg-card-title-row">
            <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
              <Icon d={ICONS[icon]} />
            </span>
            <div>
              <h3>{label}</h3>
              <p>{desc}</p>
            </div>
          </div>
        </div>

        {/* 子区块：商城 Cookie */}
        <div className="cfg-sub">
          <h4>商城会话 Cookie</h4>
          <p className="cfg-sub-desc">
            采集 Ozon 商品用。匿名请求会被反爬拦截（403），请粘贴浏览器里 ozon.ru 的 Cookie。
          </p>
          <PasswordInput
            value={cfg.ozon.session_cookie}
            onChange={v => setOzon('session_cookie', v)}
            placeholder="粘贴 ozon.ru Cookie"
            trackKey="session_cookie"
            configured={cfg.ozon.has_session_cookie}
            showKey={showKey}
            onToggleShow={() => setShowKey(s => !s)}
            markDirty={markDirty}
            changedRef={changed}
          />
        </div>

        {/* 子区块：Seller API */}
        <div className="cfg-sub">
          <h4>Seller API 凭证</h4>
          <p className="cfg-sub-desc">
            按类目 ID 实时查佣金率。在 Ozon Seller 后台 → 设置 → API 获取。不填则用 Excel 费率兜底。
          </p>
          <Field label="Client-ID">
            <PasswordInput
              value={cfg.ozon.client_id}
              onChange={v => setOzon('client_id', v)}
              placeholder="your-client-id"
              trackKey="client_id"
              configured={cfg.ozon.has_client_id}
              showKey={showKey}
              onToggleShow={() => setShowKey(s => !s)}
              markDirty={markDirty}
              changedRef={changed}
            />
          </Field>
          <Field label="Api-Key">
            <PasswordInput
              value={cfg.ozon.api_key}
              onChange={v => setOzon('api_key', v)}
              placeholder="your-api-key"
              trackKey="seller_api_key"
              configured={cfg.ozon.has_api_key}
              showKey={showKey}
              onToggleShow={() => setShowKey(s => !s)}
              markDirty={markDirty}
              changedRef={changed}
            />
          </Field>
        </div>

        {/* 子区块：类目目录统一同步（两源写同一张表） */}
        <div className="cfg-sub">
          <h4>类目目录（类目 + 属性）</h4>
          <p className="cfg-sub-desc">
            两个数据源写入<strong>同一张本地表</strong>，存储结构完全一致，仅数据来源不同。
            编辑页的「手动选择类目」「匹配俄语类目」「AI 推荐类目」「属性库映射」全部读这张表。
            同步只在点击下方按钮时执行，无后台自动同步。
            <br />
            每次同步都<strong>从 0 开始全量抓取</strong>（不跳过前 N 个类目、不限制数量）。
          </p>
          <div className="cfg-status-bar">
            <span className="cfg-status-label">本地目录</span>
            <span className="cfg-status-value">
              {catalogStat?.ok
                ? `${catalogStat.stats?.rows ?? 0} 行 / ${catalogStat.stats?.leaves ?? 0} 可选类目 / ` +
                  `${catalogStat.stats?.covered ?? 0} 已抓属性 / 共 ${catalogStat.stats?.attributes ?? 0} 属性`
                : '未同步'}
            </span>
          </div>
          {catalogStat?.stats?.by_source?.length > 0 && (
            <div className="cfg-status-bar">
              <span className="cfg-status-label">数据来源</span>
              <span className="cfg-status-value">
                {catalogStat.stats.by_source
                  .map((s) => `${s.source === 'seller_api' ? 'Seller API' : s.source === 'seller_cookie' ? 'Cookie' : s.source} ${s.rows} 行`)
                  .join(' / ')}
              </span>
            </div>
          )}
          {catalogStat?.state?.last_error ? (
            <p className="cfg-sub-desc" style={{ color: 'var(--danger, #c0392b)' }}>
              上次同步失败：{catalogStat.state.last_error}
            </p>
          ) : null}

          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginTop: 8 }}>
            <button
              className="btn"
              onClick={() => syncCatalog('seller_api', true)}
              disabled={catSyncing}
              title="用上方已保存的 Client-Id / Api-Key 全量拉取类目树与属性"
            >
              <Icon d={ICONS.box} size={14} /> {catSyncing ? '同步中…' : 'Seller API 全量同步'}
            </button>
            <button
              className="btn"
              onClick={() => syncCatalog('seller_cookie', true)}
              disabled={catSyncing}
              title="需先在「采集引擎」切换为 EgoLite 并登录卖家后台"
            >
              <Icon d={ICONS.box} size={14} /> {catSyncing ? '同步中…' : 'Cookie 全量同步'}
            </button>
            <button
              className="btn"
              onClick={() => syncCatalog('seller_api', false)}
              disabled={catSyncing}
              title="只同步类目树，不抓属性（快速修复类目名）"
            >
              <Icon d={ICONS.box} size={14} /> 仅同步类目树
            </button>
          </div>

          {/* 从 0 彻底重建：数据不同步时用，会清空本地目录 */}
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginTop: 8 }}>
            <button
              className="btn"
              onClick={() => syncCatalog('seller_api', true, true)}
              disabled={catSyncing}
              title="先清空本地目录，再从 Ozon 完整重新获取全部类目与属性（不可撤销）"
            >
              <Icon d={ICONS.box} size={14} /> {catSyncing ? '同步中…' : 'Seller API 从 0 重抓'}
            </button>
            <button
              className="btn"
              onClick={() => syncCatalog('seller_cookie', true, true)}
              disabled={catSyncing}
              title="先清空本地目录，再用 Cookie 从卖家后台完整重新获取（不可撤销）"
            >
              <Icon d={ICONS.box} size={14} /> {catSyncing ? '同步中…' : 'Cookie 从 0 重抓'}
            </button>
          </div>
          <p className="cfg-sub-desc" style={{ marginTop: 6 }}>
            「从 0 重抓」会先清空本地目录再完整重新获取，用于类目与属性数据不同步时彻底重建。
            全量抓取耗时较长（每批 20 个类目），期间请勿关闭服务。
          </p>
        </div>
      </div>
    );

    if (id === 'maozi') return (
      <div className="cfg-card" style={{ '--accent': color }}>
        <div className="cfg-card-head">
          <div className="cfg-card-title-row">
            <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
              <Icon d={ICONS[icon]} />
            </span>
            <div>
              <h3>{label}</h3>
              <p>{desc}</p>
            </div>
          </div>
          <StatusDot ok={cfg.ozon.has_maozi_credentials} />
        </div>
        <Field label="手机号">
          <PasswordInput
            value={cfg.ozon.maozi_phone}
            onChange={v => setOzon('maozi_phone', v)}
            placeholder="your-phone"
            trackKey="maozi_phone"
            configured={cfg.ozon.has_maozi_credentials}
            showKey={showKey}
            onToggleShow={() => setShowKey(s => !s)}
            markDirty={markDirty}
            changedRef={changed}
          />
        </Field>
        <Field label="密码">
          <PasswordInput
            value={cfg.ozon.maozi_password}
            onChange={v => setOzon('maozi_password', v)}
            placeholder="your-password"
            trackKey="maozi_password"
            configured={cfg.ozon.has_maozi_credentials}
            showKey={showKey}
            onToggleShow={() => setShowKey(s => !s)}
            markDirty={markDirty}
            changedRef={changed}
          />
        </Field>
      </div>
    );

    if (id === 'pricing') {
      const setP = (key, v) => { markDirty(key); setPricing(key, v); };
      const currentProvider = cfg.pricing?.default_logistics_provider || '';
      const currentMethod = cfg.pricing?.default_shipping_method || '';
      const providerOptions = getProviderOptions(logisticsProviders, currentProvider);
      const methodState = getMethodOptions(logisticsProviders, currentProvider, currentMethod, { includeAuto: true });
      const sub = (text) => (
        <div style={{ fontWeight: 600, margin: '18px 0 6px', color: '#a1a1aa', fontSize: 12 }}>
          {text}
        </div>
      );
      return (
        <div className="cfg-card" style={{ '--accent': color }}>
          <div className="cfg-card-head">
            <div className="cfg-card-title-row">
              <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
                <Icon d={ICONS[icon]} />
              </span>
              <div>
                <h3>{label}</h3>
                <p>{desc}</p>
              </div>
            </div>
          </div>

          {sub('固定成本（人民币）')}
          <PricingAmountField label="国内物流费" hint="发货至集运仓的国内段成本"
            value={cfg.pricing?.default_domestic_logistics ?? 0}
            onChange={v => setP('default_domestic_logistics', v)} />
          <PricingAmountField label="货代费" hint="货代服务费"
            value={cfg.pricing?.default_agent_fee ?? 0}
            onChange={v => setP('default_agent_fee', v)} />
          <PricingAmountField label="其他杂费" hint="其它一次性成本"
            value={cfg.pricing?.default_other_fee ?? 0}
            onChange={v => setP('default_other_fee', v)} />
          <PricingAmountField label="包材费" hint="包装材料成本"
            value={cfg.pricing?.default_packaging_fee ?? 0}
            onChange={v => setP('default_packaging_fee', v)} />

          {sub('物流默认')}
          <Field label="默认物流商" hint="新建任务未指定时使用；数据来自「物流配置」">
            <select
              className="cfg-input cfg-select"
              value={currentProvider}
              disabled={logisticsLoading && providerOptions.length === 0}
              onChange={(e) => {
                const next = resolveLogisticsSelection(
                  logisticsProviders,
                  e.target.value,
                  currentMethod,
                  { preferAuto: true },
                );
                markDirty('default_logistics_provider');
                markDirty('default_shipping_method');
                setPricingPatch({
                  default_logistics_provider: next.provider,
                  default_shipping_method: next.method,
                });
              }}
            >
              <option value="">{logisticsLoading ? '加载物流商中…' : '不指定'}</option>
              {providerOptions.map((opt) => (
                <option key={opt.value} value={opt.value}>{opt.label}</option>
              ))}
            </select>
            {logisticsError && (
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 6, fontSize: 12, color: '#f87171' }}>
                <span>物流商列表加载失败：{logisticsError}</span>
                <button type="button" className="cfg-btn cfg-btn-ghost" onClick={loadLogisticsProviders}>
                  重试
                </button>
              </div>
            )}
            {!logisticsLoading && !logisticsError && logisticsProviders.length === 0 && (
              <div style={{ marginTop: 6, fontSize: 12, color: '#a1a1aa' }}>
                暂无可用物流商，请先前往「物流配置」添加或同步物流数据
              </div>
            )}
          </Field>
          <Field label="默认运输方式" hint="随所选默认物流商联动；支持自动匹配时可选「自动匹配最优档位 (auto)」">
            <select
              className="cfg-input cfg-select"
              value={methodState.disabled ? '' : currentMethod}
              disabled={methodState.disabled}
              onChange={(e) => setP('default_shipping_method', e.target.value)}
            >
              <option value="">{methodState.disabled ? '请先选择默认物流商' : '不指定'}</option>
              {methodState.options.map((opt) => (
                <option key={opt.value} value={opt.value}>{opt.label}</option>
              ))}
            </select>
          </Field>

          {sub('各项费率')}
          <PricingPercentField label="提现手续费率" hint="按「售价 × 费率」比例扣减，0 表示不扣"
            value={feePct}
            onChange={v => setP('withdrawal_fee_rate', v)} />
          <PricingPercentField label="支付处理费率" hint="买家付款时平台扣除的手续费"
            value={Number(((cfg.pricing?.payment_processing_fee_rate ?? 0) * 100).toFixed(4))}
            onChange={v => setP('payment_processing_fee_rate', v)} />
          <PricingPercentField label="退货准备金率" hint="按成交价预留的退货风险准备金"
            value={Number(((cfg.pricing?.default_return_reserve_rate ?? 0) * 100).toFixed(4))}
            onChange={v => setP('default_return_reserve_rate', v)} />
          <PricingPercentField label="汇损缓冲率" hint="汇率波动缓冲，按成交价比例预留"
            value={Number(((cfg.pricing?.default_fx_buffer_rate ?? 0) * 100).toFixed(4))}
            onChange={v => setP('default_fx_buffer_rate', v)} />
          <PricingPercentField label="默认广告费率" hint="新建任务未指定时使用的广告费率"
            value={Number(((cfg.pricing?.default_ad_fee_rate ?? 0.05) * 100).toFixed(4))}
            onChange={v => setP('default_ad_fee_rate', v)} />
          <PricingPercentField label="默认目标利润率" hint="仅作准入门槛参考，不参与定价计算"
            value={Number(((cfg.pricing?.default_target_margin ?? 0.2) * 100).toFixed(4))}
            onChange={v => setP('default_target_margin', v)} />
          <PricingPercentField label="增值税率 (VAT)" hint="售价扣减口径；可用下方快捷预设一键切换"
            value={Number(((cfg.pricing?.vat_rate ?? 0.1667) * 100).toFixed(4))}
            onChange={v => setP('vat_rate', v)} />
          <Field label="VAT 快捷预设" hint="仅写入 vat_rate，前端不做任何税额计算">
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              <button type="button" className="cfg-btn cfg-btn-ghost"
                onClick={() => setP('vat_rate', 0.1803)}>18.03% 进口 VAT</button>
              <button type="button" className="cfg-btn cfg-btn-ghost"
                onClick={() => setP('vat_rate', 0.1667)}>16.67% 旧 NDS</button>
            </div>
          </Field>

          {sub('选品策略包')}
          <Field label="策略包管理" hint="查看 / 导入 / 导出 / 克隆策略包；选择策略在新建任务页完成">
            <button type="button" className="cfg-btn cfg-btn-ghost"
              onClick={() => setPolicyModalOpen(true)}>管理策略包</button>
          </Field>
          {sub('蓝海评分默认权重')}
          {[
            ['demand', '需求热度'],
            ['price_space', '价格空间'],
            ['competition', '竞争健康'],
            ['fulfillment', '履约友好'],
            ['risk_health', '售后经营'],
          ].map(([key, label]) => (
            <Field key={key} label={label} hint="默认权重；实际评分以任务策略包为准">
              <input className="cfg-input cfg-input-num" type="number" min="0" step="1"
                value={cfg.selection?.blue_ocean_weights?.[key] ?? 0}
                onChange={e => {
                  markDirty(`weight_${key}`);
                  const n = parseInt(e.target.value, 10);
                  setWeight(key, Number.isNaN(n) || n < 0 ? 0 : n);
                }} />
            </Field>
          ))}

          <Field label="Excel 导出模板路径" hint="自定义 Ozon 官方 .xlsx 模板的文件名（放在 data 目录）；留空使用内置 22 家居类目模板。切换后「类型*」下拉自动从模板解析">
            <input className="cfg-input cfg-mono"
              value={cfg.export?.xlsx_template_path || ''}
              placeholder="留空=内置模板，如 ozon_3c_template.xlsx"
              onChange={e => { markDirty('xlsx_template_path'); setExport('xlsx_template_path', e.target.value); }}
            />
          </Field>
        </div>
      );
    }

    if (id === 'source') return (
      <div className="cfg-card" style={{ '--accent': color }}>
        <div className="cfg-card-head">
          <div className="cfg-card-title-row">
            <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
              <Icon d={ICONS[icon]} />
            </span>
            <div>
              <h3>{label}</h3>
              <p>{desc}</p>
            </div>
          </div>
        </div>
        <Field label="采集条数 (Top X)" hint="最终入库的合格货源条数；相关性不合格的候选会被丢弃，不占名额">
          <div className="cfg-input-group">
            <input className="cfg-input cfg-input-num" type="number" min="1" step="1"
              value={cfg.source?.top_x ?? 1}
              onChange={e => {
                const n = parseInt(e.target.value, 10);
                markDirty('top_x');
                setSource('top_x', isNaN(n) || n < 1 ? 1 : n);
              }} />
            <span className="cfg-input-suffix">条</span>
          </div>
        </Field>

        <Field label="召回候选倍率" hint={`实际抓取 Top X × 倍率 条详情，过滤后取前 Top X 条入库；越大越全但越慢，默认 3`}>
          <div className="cfg-input-group">
            <input className="cfg-input cfg-input-num" type="number" min="1" max="10" step="1"
              value={cfg.source?.candidate_multiplier ?? 3}
              onChange={e => {
                const n = parseInt(e.target.value, 10);
                markDirty('candidate_multiplier');
                setSource('candidate_multiplier', isNaN(n) || n < 1 ? 1 : Math.min(n, 10));
              }} />
            <span className="cfg-input-suffix">倍</span>
          </div>
        </Field>

        <div className="cfg-subsection">
          <div className="cfg-subsection-head">毛子面板就绪等待</div>
          <div className="cfg-row cfg-row-between">
            <div>
              <div className="cfg-row-title">每屏等待面板全部就绪</div>
              <div className="cfg-row-hint">
                开启后每一屏都等本屏所有 SKU 的毛子面板数据加载完成才进入采集判定；超时未就绪的按未加载处理，下一轮重采（不丢弃、不放行）
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={cfg.source?.maozi_wait_all !== false}
              className={`cfg-switch ${cfg.source?.maozi_wait_all !== false ? 'on' : ''}`}
              onClick={() => {
                markDirty('maozi_wait_all');
                setSource('maozi_wait_all', cfg.source?.maozi_wait_all === false);
              }}
            >
              <span className="cfg-switch-knob" />
            </button>
          </div>

          <Field label="单屏等待超时" hint="每屏最多等待毫秒数，超时后未就绪 SKU 延后到下一轮重采；默认 10000">
            <div className="cfg-input-group">
              <input className="cfg-input cfg-input-num" type="number" min="1000" max="60000" step="500"
                disabled={cfg.source?.maozi_wait_all === false}
                value={cfg.source?.maozi_wait_all_timeout_ms ?? 10000}
                onChange={e => {
                  const n = parseInt(e.target.value, 10);
                  markDirty('maozi_wait_all_timeout_ms');
                  setSource('maozi_wait_all_timeout_ms', isNaN(n) ? 10000 : Math.min(60000, Math.max(1000, n)));
                }} />
              <span className="cfg-input-suffix">ms</span>
            </div>
          </Field>

          <Field label="面板轮询间隔" hint="等待期间每次重新读取面板数据的间隔；默认 500ms">
            <div className="cfg-input-group">
              <input className="cfg-input cfg-input-num" type="number" min="100" max="5000" step="100"
                disabled={cfg.source?.maozi_wait_all === false}
                value={cfg.source?.maozi_wait_all_interval_ms ?? 500}
                onChange={e => {
                  const n = parseInt(e.target.value, 10);
                  markDirty('maozi_wait_all_interval_ms');
                  setSource('maozi_wait_all_interval_ms', isNaN(n) ? 500 : Math.min(5000, Math.max(100, n)));
                }} />
              <span className="cfg-input-suffix">ms</span>
            </div>
          </Field>
        </div>

        <Field label="货源价差倍数阈值" hint="货源价与 Ozon 商品价相差超过该倍数（双向）判为不相关并丢弃，默认 5">
          <div className="cfg-input-group">
            <input className="cfg-input cfg-input-num" type="number" min="1" max="50" step="1"
              value={cfg.source?.relevance?.price_ratio_limit ?? 5}
              onChange={e => {
                const n = parseFloat(e.target.value);
                markDirty('relevance_price_ratio');
                setRelevance('price_ratio_limit', isNaN(n) || n < 1 ? 5 : Math.min(n, 50));
              }} />
            <span className="cfg-input-suffix">倍</span>
          </div>
        </Field>

        {/* 子区块：1688 货源 Cookie（随 1688 货源采集逻辑归位到「货源采集」卡片） */}
        <div className="cfg-sub">
          <h4>1688 货源 Cookie</h4>
          <p className="cfg-sub-desc">
            1688 反爬极严，需登录态 Cookie。DevTools → Network → 任意请求 → Request Headers → Cookie。
            采集 1688 货源时自动注入登录态，未配置则图搜会被拦截。
          </p>
          <textarea className="cfg-input cfg-textarea" rows={3}
            value={changed.current.a1688_cookie ? cfg.ozon.a1688_cookie : ''}
            placeholder={cfg.ozon.has_a1688_cookie && !changed.current.a1688_cookie ? '● 已配置，点击此处重新输入' : '粘贴 1688 Cookie'}
            onChange={e => { markDirty('a1688_cookie'); setOzon('a1688_cookie', e.target.value); }}
            onFocus={() => { if (!changed.current.a1688_cookie) setOzon('a1688_cookie', ''); }}
          />
          <div className="cfg-status-bar">
            <span>登录方式</span>
            <span className="cfg-status-value">
              {cfg.ozon.has_a1688_cookie
                ? '已配置 Cookie，采集时自动注入登录态'
                : '未配置，1688 图搜将被禁用'}
            </span>
          </div>
        </div>

        <div className="cfg-subsection">
          <div className="cfg-subsection-head">拼多多货源采集</div>

          <div className="cfg-row cfg-row-between">
            <div>
              <div className="cfg-row-title">启用拼多多采集</div>
              <div className="cfg-row-hint">
                关闭时完全不走拼多多链路；开启后与 1688 并行采集，两者互不干扰
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={!!cfg.source?.pdd_enabled}
              className={`cfg-switch ${cfg.source?.pdd_enabled ? 'on' : ''}`}
              onClick={() => {
                markDirty('pdd_enabled');
                setSource('pdd_enabled', !cfg.source?.pdd_enabled);
              }}
            >
              <span className="cfg-switch-knob" />
            </button>
          </div>

          <Field
            label="拼多多采集条数 (Top X)"
            hint={`独立于 1688 的 ${cfg.source?.top_x ?? 1} 条；按相似度取前 N 条，默认 1`}
          >
            <div className="cfg-input-group">
              <input className="cfg-input cfg-input-num" type="number" min="1" step="1"
                disabled={!cfg.source?.pdd_enabled}
                value={cfg.source?.pdd_top_x ?? 1}
                onChange={e => {
                  const n = parseInt(e.target.value, 10);
                  markDirty('pdd_top_x');
                  setSource('pdd_top_x', isNaN(n) || n < 1 ? 1 : n);
                }} />
              <span className="cfg-input-suffix">条</span>
            </div>
          </Field>

          <div className="cfg-sub">
            <h4>拼多多货源 Cookie</h4>
            <p className="cfg-sub-desc">
              拼多多反爬极严，图搜结果页需登录态。请粘贴浏览器里 pifa.pinduoduo.com 的 Cookie
              （DevTools → Network → 任意请求 → Request Headers → Cookie）。与 1688 同源，基于
              Cookie 鉴权，无需账号密码 / 短信验证码。
            </p>
            <textarea className="cfg-input cfg-textarea" rows={3}
              value={changed.current.pdd_cookie ? cfg.ozon.pdd_cookie : ''}
              placeholder={cfg.ozon.has_pdd_cookie && !changed.current.pdd_cookie ? '● 已配置，点击此处重新输入' : '粘贴拼多多批发站 Cookie'}
              onChange={e => { markDirty('pdd_cookie'); setOzon('pdd_cookie', e.target.value); }}
              onFocus={() => { if (!changed.current.pdd_cookie) setOzon('pdd_cookie', ''); }}
            />
            <div className="cfg-status-bar">
              <span>登录方式</span>
              <span className="cfg-status-value">
                {cfg.ozon.has_pdd_cookie
                  ? '已配置 Cookie，采集时自动注入登录态'
                  : (cfg.source?.pdd_enabled ? '未配置，图搜将被禁用' : '未启用')}
              </span>
            </div>
          </div>
        </div>
      </div>
    );

    if (id === 'browser') return (
      <div className="cfg-card" style={{ '--accent': color }}>
        <div className="cfg-card-head">
          <div className="cfg-card-title-row">
            <span className="cfg-icon-wrap" style={{ background: color + '18', color }}>
              <Icon d={ICONS[icon]} />
            </span>
            <div>
              <h3>{label}</h3>
              <p>{desc}</p>
            </div>
          </div>
        </div>
        <Field label="采集引擎" hint="切换即时生效，无需重启；EgoLite 复用浏览器登录态，无需账密/Cookie">
          <select className="cfg-input"
            value={cfg.browser?.driver || 'electron'}
            onChange={e => { markDirty('driver'); setBrowser('driver', e.target.value); }}>
            <option value="electron">Electron（程序化登录 / Cookie 注入）</option>
            <option value="egolite">EgoLite（真实浏览器 / 免登录）</option>
          </select>
        </Field>
        {isEgoLite ? (
          <>
            <Field label="浏览器 Profile ID" hint="由 ego-browser import 导入后获得；留空则使用默认 Profile">
              <input className="cfg-input cfg-mono"
                value={cfg.browser?.egolite_profile_id || ''}
                placeholder="默认 Profile"
                onChange={e => { markDirty('egolite_profile_id'); setBrowser('egolite_profile_id', e.target.value); }}
              />
            </Field>
            <Field label="TaskSpace 名称" hint="采集会话空间名；留空保存将恢复默认 ai-product-tool-collect">
              <input className="cfg-input"
                value={cfg.browser?.egolite_space_name ?? ''}
                placeholder="ai-product-tool-collect"
                onChange={e => { markDirty('egolite_space_name'); setBrowser('egolite_space_name', e.target.value); }}
              />
            </Field>
            <Field label="命令超时 (ms)" hint="ego-browser 单条命令超时">
              <input className="cfg-input" type="number" min="1000" step="1000"
                value={cfg.browser?.egolite_timeout_ms ?? ''}
                placeholder="120000"
                onChange={e => {
                  markDirty('egolite_timeout_ms');
                  setBrowser('egolite_timeout_ms', e.target.value === '' ? '' : Number(e.target.value));
                }}
              />
            </Field>
            <Field label="人工验证等待 (秒)" hint="命中滑块/登录页时等待人工处理的超时">
              <input className="cfg-input" type="number" min="1" step="10"
                value={cfg.browser?.egolite_handoff_wait_secs ?? ''}
                placeholder="300"
                onChange={e => {
                  markDirty('egolite_handoff_wait_secs');
                  setBrowser('egolite_handoff_wait_secs', e.target.value === '' ? '' : Number(e.target.value));
                }}
              />
            </Field>
            <label className="cfg-check-row" style={{ display: 'flex', alignItems: 'center', gap: 8, margin: '8px 0' }}>
              <input type="checkbox"
                checked={!!cfg.browser?.egolite_keep_pages}
                onChange={e => { markDirty('egolite_keep_pages'); setBrowser('egolite_keep_pages', e.target.checked); }}
              />
              任务结束后保留采集页面（调试用）
            </label>
          </>
        ) : (
          <Field label="Electron 应用路径" hint="修改后需重启服务生效">
            <input className="cfg-input cfg-mono"
              value={changed.current.electron_path ? cfg.browser.electron_app_path : ''}
              placeholder={cfg.browser.electron_app_path && !changed.current.electron_path
                ? cfg.browser.electron_app_path : '/path/to/electron-app'}
              onChange={e => { markDirty('electron_path'); setBrowser('electron_app_path', e.target.value); }}
              onFocus={() => { if (!changed.current.electron_path) setBrowser('electron_app_path', ''); }}
            />
          </Field>
        )}
        <div className="cfg-status-bar">
          <span>当前驱动</span>
          <span className="cfg-status-value">{cfg.browser?.driver === 'egolite' ? 'EgoLite' : 'Electron'}</span>
          {driverHealth?.egolite && (
            <span className="cfg-status-value" style={{ marginLeft: 8 }}>
              ego-browser {driverHealth.egolite.available ? `v${driverHealth.egolite.version || '?'}` : '未安装'}
            </span>
          )}
          {driverHealth?.electron_ok !== undefined && (
            <span className="cfg-status-value" style={{ marginLeft: 8 }}>
              Electron {driverHealth.electron_ok ? '就绪' : '路径无效'}
            </span>
          )}
        </div>
        {isEgoLite && (
          <p className="cfg-hint" style={{ color: '#b45309', marginTop: 8 }}>
            EgoLite 模式复用浏览器已登录态：<b>无需</b> Ozon 会话 Cookie、1688/拼多多 Cookie、毛子 ERP 账密；
            但 <b>Seller API 的 Client-Id / Api-Key 仍需配置</b>（上架、库存下发等 API 调用无法由浏览器登录态替代）。
          </p>
        )}
      </div>
    );

    return null;
  };

  /* ─── 说明面板 ───
     合并了原「AI/OSS 配置」页的「配置说明」：数据库存储、加密、迁移口径
     与本地 config.json 的区别统一在此说明，避免两处说明不一致。 */
  const renderInfo = () => (
    <div className="cfg-card cfg-info-card">
      <ul className="cfg-info-list">
        <li><strong>数据库存储配置：</strong>LLM、AI 图片生成、图床等写入 SQLite <code>app_config</code> 表，随数据库迁移</li>
        <li><strong>敏感字段加密：</strong>API Key 等加密存储，避免明文落在 <code>config.json</code></li>
        <li><strong>从 config.json 迁移：</strong>把旧配置导入数据库，导入后可停用原文件</li>
        <li><strong>本地配置文件：</strong>Ozon 凭证、浏览器路径、采集与计算参数等非敏感项保存在 <code>config.json</code>，修改后即时生效</li>
        <li>AI 选品、标题俄文化由 LLM 完成，需配置可用 Key；未配置时相关接口返回真实错误提示，不伪造结果</li>
        <li>采集（Ozon / 1688 / 拼多多）与定价为本地真实计算，不依赖 LLM</li>
        <li>所有数据存储在本地 <code>data/app.db</code>，不上传云端</li>
      </ul>
    </div>
  );

  return (
    <div className="cfg-page">
      {/* 页面标题 */}
      <div className="cfg-header">
        <div>
          <h1>系统配置</h1>
          <p className="cfg-header-sub">统一管理 AI/OSS 凭证、平台接口与本地服务参数</p>
        </div>
        <div className="cfg-header-actions">
          <button className="cfg-btn cfg-btn-ghost" onClick={handleMigrate} disabled={migrating || dbLoading}>
            {migrating ? '迁移中…' : '从 config.json 迁移'}
          </button>
          {dirty && (
            <div className="cfg-dirty-badge">
              <span className="cfg-dirty-dot" />
              有未保存的本地更改
            </div>
          )}
        </div>
      </div>

      {dbLoading ? (
        <div className="empty">加载配置中…</div>
      ) : (
        <>
          {/* AI / OSS 数据库存储配置 */}
          <section className="cfg-section">
            <div className="cfg-section-title">
              <span className="cfg-section-marker" style={{ background: '#f59e0b' }} />
              <div>
                <h2>AI 与 OSS 配置</h2>
                <p>敏感字段将加密存储到数据库 app_config 表</p>
              </div>
            </div>
            <div className="cfg-grid">
              {DB_SECTIONS.map((s, i) => (
                <div key={s.id} className="cfg-grid-item" style={{ animationDelay: `${i * 60}ms` }}>
                  {renderDbCard(s)}
                </div>
              ))}
            </div>
          </section>

          {/* 本地服务配置 */}
          <section className="cfg-section">
            <div className="cfg-section-title">
              <span className="cfg-section-marker" style={{ background: '#3b82f6' }} />
              <div>
                <h2>本地服务配置</h2>
                <p>保存到 config.json，修改后即时生效</p>
              </div>
            </div>
            <div className="cfg-grid">
              {LOCAL_SECTIONS.map((s, i) => (
                <div
                  key={s.id}
                  className="cfg-grid-item"
                  style={{ animationDelay: `${(DB_SECTIONS.length + i) * 60}ms` }}
                >
                  {renderLocalCard(s)}
                </div>
              ))}
            </div>
          </section>

          {/* 配置说明：由原「AI/OSS 配置」页合并而来 */}
          <section className="cfg-section">
            <div className="cfg-section-title">
              <span className="cfg-section-marker" style={{ background: '#71717a' }} />
              <div>
                <h2>配置说明</h2>
                <p>数据库存储与 config.json 的区别、数据与安全策略</p>
              </div>
            </div>
            {renderInfo()}
          </section>
        </>
      )}

      {/* 底部操作栏：仅针对本地配置 */}
      <div className={`cfg-action-bar ${dirty ? 'cfg-action-bar--dirty' : ''}`}>
        <div className="cfg-action-left">
          {dirty && <span className="cfg-dirty-indicator">● 有未保存的本地更改</span>}
          {!dirty && <span className="cfg-saved-indicator"><Icon d={ICONS.check} size={10} /> 本地配置已同步</span>}
        </div>
        <div className="cfg-action-right">
          <button className="cfg-btn cfg-btn-ghost" onClick={load} disabled={saving || dbLoading}>
            放弃更改
          </button>
          <button className={`cfg-btn cfg-btn-primary ${saving ? 'cfg-btn--loading' : ''}`}
            onClick={saveAll} disabled={!dirty || saving}>
            {saving ? (
              <span className="cfg-spinner" />
            ) : (
              <Icon d={ICONS.save} size={16} />
            )}
            {saving ? '保存中…' : '保存本地配置'}
          </button>
        </div>
      </div>

      {/* T3-3：策略包导入导出弹窗（严格 TS 组件，最小局部挂载） */}
      <PolicyImportExportModal
        open={policyModalOpen}
        onClose={() => setPolicyModalOpen(false)}
      />
    </div>
  );
}
