import React, { useState, useEffect, useCallback, useRef } from 'react';
import { api } from '../api.js';
import { useToast } from '../ui.jsx';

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
const EMPTY_IMAGE_PROVIDER = {
  provider: 'openai',
  api_key: '',
  model: 'dall-e-3',
};
const EMPTY_IMAGE_HOST = {
  provider: 'imgbb',
  api_key: '',
};
const EMPTY_BROWSER = { electron_app_path: '' };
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
    pricing: { withdrawal_fee_rate: 0 },
    source: {
      top_x: 1, pdd_enabled: false, pdd_top_x: 1, candidate_multiplier: 3,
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
  const [dbSaving, setDbSaving] = useState({ llm: false, imageProvider: false, imageHost: false });
  const [dbDirty, setDbDirty] = useState({ llm: false, imageProvider: false, imageHost: false });
  const [migrating, setMigrating] = useState(false);

  const markDirty = (key) => {
    changed.current[key] = true;
    setDirty(true);
  };

  /* ─── 加载所有配置 ─── */
  const load = useCallback(async () => {
    // 本地配置
    const c = await api.getConfig();
    setCfg({
      ozon: c?.ozon || EMPTY_OZON,
      browser: c?.browser || EMPTY_BROWSER,
      pricing: c?.pricing || { withdrawal_fee_rate: 0 },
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
      const [llmCfg, imgCfg, hostCfg] = await Promise.all([
        api.getAppConfig('llm'),
        api.getAppConfig('image_provider'),
        api.getAppConfig('image_host'),
      ]);
      setLlm((prev) => ({ ...prev, ...(llmCfg && typeof llmCfg === 'object' ? llmCfg : {}) }));
      setImageProvider((prev) => ({ ...prev, ...(imgCfg && typeof imgCfg === 'object' ? imgCfg : {}) }));
      setImageHost((prev) => ({ ...prev, ...(hostCfg && typeof hostCfg === 'object' ? hostCfg : {}) }));
    } catch (e) {
      toast('数据库配置加载失败：' + (e.message || '未知错误'));
    } finally {
      setDbLoading(false);
      setDbDirty({ llm: false, imageProvider: false, imageHost: false });
    }
  }, [toast]);

  useEffect(() => { load(); }, [load]);

  /* ─── 本地字段 setter ─── */
  const setOzon = (k, v) => setCfg(c => ({ ...c, ozon: { ...c.ozon, [k]: v } }));
  const setBrowser = (k, v) => setCfg(c => ({ ...c, browser: { ...c.browser, [k]: v } }));
  const setPricing = (k, v) => setCfg(c => ({ ...c, pricing: { ...c.pricing, [k]: v } }));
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
      pricing: { withdrawal_fee_rate: cfg.pricing?.withdrawal_fee_rate || 0 },
      source: {
        top_x: cfg.source?.top_x || 1,
        pdd_enabled: !!cfg.source?.pdd_enabled,
        pdd_top_x: cfg.source?.pdd_top_x || 1,
        candidate_multiplier: cfg.source?.candidate_multiplier || 3,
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

  /* ─── 手动同步 Ozon 类目树 ───
     同步走「已保存」的凭证，避免用户改了 Client-Id/Api-Key 但没保存就点同步。 */
  async function syncCategories() {
    if (changed.current.client_id || changed.current.seller_api_key) {
      toast('Client-Id / Api-Key 有未保存的改动，请先保存本地配置再同步');
      return;
    }
    setCatSyncing(true);
    try {
      const r = await api.syncCategoryTree();
      if (r?.ok) toast(`类目已同步：${r.synced} 个节点`);
      else toast('同步失败：' + (r?.error || '未知错误'));
    } catch (e) {
      toast('同步失败：' + (e?.message || '请求异常'));
    } finally {
      setCatSyncing(false);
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

    if (id === 'llm') return (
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
          <StatusDot ok={!!llm.api_key || llm.has_key} />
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
      </div>
    );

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

        {/* 子区块：商品分类同步 */}
        <div className="cfg-sub">
          <h4>商品分类</h4>
          <p className="cfg-sub-desc">
            从 Ozon 全量拉取类目树（俄文 + 中文）写入本地库，供「选择商品分类」与 AI 推荐使用。
            同步使用上方已保存的凭证；类目树是平台级数据，与具体店铺无关。
          </p>
          <button className="btn" onClick={syncCategories} disabled={catSyncing}>
            <Icon d={ICONS.box} size={14} /> {catSyncing ? '同步中…' : '立即同步分类'}
          </button>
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

    if (id === 'pricing') return (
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
        <Field label="提现手续费率" hint="按「售价 × 费率」比例扣减，0 表示不扣">
          <div className="cfg-input-group">
            <input className="cfg-input cfg-input-num" type="number" step="0.1" min="0"
              value={feePct}
              onChange={e => {
                const pct = parseFloat(e.target.value);
                markDirty('withdrawal_fee_rate');
                setPricing('withdrawal_fee_rate', isNaN(pct) ? 0 : pct / 100);
              }} />
            <span className="cfg-input-suffix">%</span>
          </div>
        </Field>
      </div>
    );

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
        <Field label="Electron 应用路径" hint="修改后需重启服务生效">
          <input className="cfg-input cfg-mono"
            value={changed.current.electron_path ? cfg.browser.electron_app_path : ''}
            placeholder={cfg.browser.electron_app_path && !changed.current.electron_path
              ? cfg.browser.electron_app_path : '/path/to/electron-app'}
            onChange={e => { markDirty('electron_path'); setBrowser('electron_app_path', e.target.value); }}
            onFocus={() => { if (!changed.current.electron_path) setBrowser('electron_app_path', ''); }}
          />
        </Field>
        <div className="cfg-status-bar">
          <span>当前驱动</span>
          <span className="cfg-status-value">Electron</span>
          {cfg.browser?.electron_app_path && (
            <span className="cfg-status-value cfg-mono" style={{ marginLeft: 8 }}>
              {cfg.browser.electron_app_path}
            </span>
          )}
        </div>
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
                <div key={s.id} className="cfg-grid-item" style={{ animationDelay: `${(DB_SECTIONS.length + i) * 60}ms` }}>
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
    </div>
  );
}
