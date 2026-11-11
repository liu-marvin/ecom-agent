import React, { useState, useEffect, useCallback, useRef } from 'react';
import Icon from '../components/Icon.jsx';
import { api } from '../api.js';
import { useToast, Modal, Badge } from '../ui.jsx';

function defaultRules() {
  return {
    brand_option: 'any',
    monthly_sales_min: '', monthly_sales_max: '',
    monthly_amount_min: '', monthly_amount_max: '',
    price_min: '', price_max: '',
    weight_min: '', weight_max: '',
    shelf_days_min: '', shelf_days_max: '',
    weekly_turnover_min: '', weekly_turnover_max: '',
    ad_spend_ratio_min: '', ad_spend_ratio_max: '',
    promotion_days_min: '', promotion_days_max: '',
    promotion_discount_min: '', promotion_discount_max: '',
    promotion_conversion_min: '', promotion_conversion_max: '',
    paid_promo_days_min: '', paid_promo_days_max: '',
    card_views_min: '', card_views_max: '',
    card_cart_rate_min: '', card_cart_rate_max: '',
    search_views_min: '', search_views_max: '',
    search_cart_rate_min: '', search_cart_rate_max: '',
    display_conversion_min: '', display_conversion_max: '',
    shipping_mode: 'any',
    return_cancel_rate_min: '', return_cancel_rate_max: '',
    follower_count_min: '', follower_count_max: '',
    follow_lowest_price_min: '', follow_lowest_price_max: '',
  };
}

function defaultSource1688Config() {
  return {
    sort_by: 'default',
    filters: {
      experience_score: '',
      response_24h: '',
      response_48h: '',
      other: [],
    },
  };
}

function defaultForm() {
  return {
    name: '',
    target_urls: '',
    target_count: 20,
    min_profit_margin: 0.3,
    domestic_logistics: 0,
    other_fee: 0,
    agent_fee: 0,
    price_basis: 'collection_price',
    selection_type: 'ai',
    logistics_provider: 'ogl',
    shipping_method: '',
    source_1688_config: defaultSource1688Config(),
    custom_rules: defaultRules(),
  };
}

const OTHER_OPTIONS = [
  { id: 'certified_factory', label: '认证工厂' },
  { id: 'same_day_ship', label: '当日发货' },
  { id: '24h_ship', label: '24小时发货' },
  { id: '48h_ship', label: '48小时发货' },
  { id: '7_day_return', label: '7天无理由退货' },
  { id: 'dropshipping', label: '支持一件代发' },
  { id: 'free_shipping', label: '支持包邮' },
  { id: 'new_7d', label: '7天上新' },
  { id: 'new_30d', label: '30天上新' },
  { id: 'yanxuan', label: '严选' },
  { id: 'global_yanxuan', label: '全球严选' },
  { id: 'refund_5_10', label: '近30天品质退款率5~10%' },
  { id: 'refund_1_5', label: '近30天品质退款率1~5%' },
  { id: 'refund_0_1', label: '近30天品质退款率0.1~1%' },
  { id: 'refund_0', label: '近30天品质退款率0%' },
];

function CategoryPickerModal({ open, onClose, onApply }) {
  const [level, setLevel] = useState('1');
  const [data, setData] = useState([]);
  const [l1, setL1] = useState(null);
  const [l2, setL2] = useState(null);
  const [selectedUrl, setSelectedUrl] = useState('');

  useEffect(() => {
    if (!open) return;
    fetch('/ozon_categories.json')
      .then((r) => r.json())
      .then((d) => setData(Array.isArray(d) ? d : []))
      .catch(() => setData([]));
  }, [open]);

  const level2 = l1 ? l1.children || [] : [];
  const level3 = l2 ? l2.children || [] : [];

  const items =
    level === '1' ? data : level === '2' ? level2 : level3;

  const title =
    level === '1' ? '请选择一级类目' : level === '2' ? '请选择二级类目' : '请选择三级类目';

  const handleSelect = (item) => {
    const url = item?.url || '';
    if (level === '1') {
      setL1(item);
      setL2(null);
      setSelectedUrl(url);
      if (url) setLevel('2');
    } else if (level === '2') {
      setL2(item);
      setSelectedUrl(url);
      if ((item?.children || []).length > 0) {
        setLevel('3');
      }
    } else {
      setSelectedUrl(url);
    }
  };

  const reset = () => {
    setL1(null);
    setL2(null);
    setSelectedUrl('');
    setLevel('1');
  };

  return (
    <Modal
      open={open}
      title="选择目标URL"
      onClose={onClose}
      footer={
        <>
          <button className="btn ghost" onClick={onClose}>取消</button>
          <button
            className="btn primary"
            disabled={!selectedUrl}
            onClick={() => onApply(selectedUrl)}
          >
            应用
          </button>
        </>
      }
    >
      <div className="cat-picker">
        <div className="cat-picker-levels">
          {[
            { id: '1', label: '一级类目' },
            { id: '2', label: '二级类目' },
            { id: '3', label: '三级类目' },
          ].map((x) => (
            <label key={x.id} className="cat-picker-radio">
              <input
                type="radio"
                value={x.id}
                checked={level === x.id}
                onChange={() => {
                  setLevel(x.id);
                  if (x.id === '1') reset();
                  if (x.id === '2') { setL2(null); setSelectedUrl(l1?.url || ''); }
                  if (x.id === '3') { setSelectedUrl(l2?.url || ''); }
                }}
              />
              {x.label}
            </label>
          ))}
        </div>
        <div className="cat-picker-title">{title}</div>
        <div className="cat-picker-list">
          {items.length === 0 ? (
            <div className="cat-picker-empty">该层级暂无类目</div>
          ) : (
            items.map((item) => {
              const active =
                (level === '1' && l1?.id === item.id) ||
                (level === '2' && l2?.id === item.id) ||
                (level === '3' && selectedUrl === item.url);
              return (
                <div
                  key={item.id}
                  className={`cat-picker-item ${active ? 'active' : ''}`}
                  onClick={() => handleSelect(item)}
                >
                  {item.title}
                </div>
              );
            })
          )}
        </div>
      </div>
    </Modal>
  );
}

function RangeField({ label, suffix, minKey, maxKey, suffixMin = suffix, suffixMax = suffix, rules, onChange }) {
  return (
    <div className="fld" style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
      <span>{label}</span>
      <div className="grid-2" style={{ gap: 8 }}>
        <input
          type="number"
          placeholder={`最小${suffixMin}`}
          value={rules[minKey]}
          onChange={(e) => onChange(minKey, e.target.value === '' ? '' : Number(e.target.value))}
        />
        <input
          type="number"
          placeholder={`最大${suffixMax}`}
          value={rules[maxKey]}
          onChange={(e) => onChange(maxKey, e.target.value === '' ? '' : Number(e.target.value))}
        />
      </div>
    </div>
  );
}

export default function Tasks() {
  const toast = useToast();
  const [tasks, setTasks] = useState([]);
  const [showCreate, setShowCreate] = useState(false);
  const [form, setForm] = useState(defaultForm());
  const [providers, setProviders] = useState([]);
  const [runningId, setRunningId] = useState(null);
  const [logId, setLogId] = useState(null);
  const [confirmDlg, setConfirmDlg] = useState(null);
  const [showPicker, setShowPicker] = useState(false);
  const pollRef = useRef(null);

  const load = useCallback(async () => {
    const t = await api.listTasks();
    setTasks(Array.isArray(t) ? t : []);
  }, []);

  useEffect(() => {
    load();
    api.listLogisticsProviders().then((r) => {
      if (Array.isArray(r)) setProviders(r);
    });
  }, [load]);

  useEffect(() => {
    if (!runningId) {
      if (pollRef.current) clearInterval(pollRef.current);
      pollRef.current = null;
      return;
    }
    pollRef.current = setInterval(async () => {
      const t = await api.getTask(runningId);
      if (!t || !t.id) return;
      setTasks((prev) => prev.map((x) => (x.id === runningId ? t : x)));
      if (t.status === 'done' || t.status === 'failed' || t.status === 'stopped') {
        clearInterval(pollRef.current);
        pollRef.current = null;
        const finalId = runningId;
        setRunningId(null);
        if (t.status === 'done') {
          toast(`任务「${t.name}」采集完成`);
        } else if (t.status === 'stopped') {
          toast(`任务「${t.name}」已停止`);
        } else {
          toast('任务运行失败：' + (t.error_msg || '未知错误'));
          setLogId(finalId);
        }
        load();
      }
    }, 1500);
    return () => clearInterval(pollRef.current);
  }, [runningId, load, toast]);

  const set = useCallback((k, v) => setForm((f) => ({ ...f, [k]: v })), []);

  const setRule = useCallback(
    (k, v) => setForm((f) => ({ ...f, custom_rules: { ...f.custom_rules, [k]: v } })),
    []
  );

  const setSourceConfig = useCallback(
    (k, v) => setForm((f) => ({ ...f, source_1688_config: { ...f.source_1688_config, [k]: v } })),
    []
  );

  const setSourceFilter = useCallback(
    (k, v) =>
      setForm((f) => ({
        ...f,
        source_1688_config: {
          ...f.source_1688_config,
          filters: { ...f.source_1688_config.filters, [k]: v },
        },
      })),
    []
  );

  const toggleSourceOther = useCallback((id) => {
    setForm((f) => {
      const cur = f.source_1688_config.filters.other || [];
      const next = cur.includes(id) ? cur.filter((x) => x !== id) : [...cur, id];
      return {
        ...f,
        source_1688_config: {
          ...f.source_1688_config,
          filters: { ...f.source_1688_config.filters, other: next },
        },
      };
    });
  }, []);

  const selectedProvider = providers.find((p) => p.id === form.logistics_provider);
  const methods = selectedProvider?.methods || [];

  async function submit() {
    const urls = form.target_urls
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean)
      .slice(0, 20);
    if (!form.name.trim()) return toast('请填写任务名称');
    if (urls.length === 0) return toast('请至少填写一个目标 URL（最多 20 个）');
    const payload = {
      ...form,
      target_urls: urls,
      target_count: Number(form.target_count),
      custom_rules: form.custom_rules,
      source_1688_config: form.source_1688_config,
    };
    const r = await api.createTask(payload);
    if (r && r.id) {
      toast('任务已创建');
      setShowCreate(false);
      setForm(defaultForm());
      load();
    } else {
      toast('创建失败：' + (r?.error || '未知错误'));
    }
  }

  async function run(id, enableAi = false) {
    const t = await api.getTask(id);
    if (t?.status === 'running') {
      toast('任务已在运行中');
      return;
    }
    if (t?.status === 'done') {
      toast('任务已完成，无法重复运行');
      return;
    }
    setConfirmDlg({
      message: enableAi
        ? '确认执行 AI 采集？在基础品类/型号/价格筛选之外，叠加 LLM 商品指纹比对与图像判定；AI 能力不可用时会自动降级，不中断采集。'
        : '确认对所选 URL 执行真实采集（抓取 Ozon 商品与 1688 货源）？',
      onConfirm: async () => {
        setRunningId(id);
        const r = await api.runTask(id, enableAi);
        if (!r?.ok) {
          setRunningId(null);
          toast('启动失败：' + (r?.error || JSON.stringify(r)));
        }
      },
    });
  }

  async function stop(id) {
    const r = await api.stopTask(id);
    if (r?.ok) {
      toast('任务已停止');
      const t = await api.getTask(id);
      setTasks((prev) => prev.map((x) => (x.id === id ? t : x)));
      if (runningId === id) setRunningId(null);
    } else {
      toast('停止失败：' + (r?.error || '未知错误'));
    }
  }

  async function copy(id) {
    setConfirmDlg({
      message: '确认复制该任务？',
      onConfirm: async () => {
        await api.copyTask(id);
        toast('已复制任务');
        load();
      },
    });
  }
  async function del(id) {
    setConfirmDlg({
      message: '删除任务会同时删除采集箱中的采集数据',
      onConfirm: async () => {
        await api.deleteTask(id);
        toast('已删除');
        load();
      },
    });
  }

  return (
    <div className="tasks-page list-page">
      <header className="page-header">
        <h2 className="page-title">选品任务</h2>
        <div className="page-header-actions">
          <span className="crumb">{tasks.length} 个任务</span>
          <button className="btn primary" onClick={() => setShowCreate(true)}>
            <Icon name="plus" size={16} /> 新建任务
          </button>
        </div>
      </header>

      <div className="kpi">
        <div className="box">
          <div className="v">{tasks.length}</div>
          <div className="l">总任务</div>
        </div>
        <div className="box">
          <div className="v">{tasks.filter((t) => t.status === 'running').length}</div>
          <div className="l">采集中</div>
        </div>
        <div className="box">
          <div className="v">{tasks.filter((t) => t.status === 'done').length}</div>
          <div className="l">已完成</div>
        </div>
      </div>

      <div className="card">
        {tasks.length === 0 ? (
          <div className="empty">还没有任务，点击「新建任务」开始选品</div>
        ) : (
          <div className="table-wrap">
          <table className="collection-table">
            <thead>
              <tr>
                <th>任务</th>
                <th>状态</th>
                <th className="num">目标数</th>
                <th className="num">目标利润率</th>
                <th>创建时间</th>
                <th className="th-actions" />
              </tr>
            </thead>
            <tbody>
              {tasks.map((t) => (
                <tr key={t.id}>
                  <td>
                    <div style={{ fontWeight: 600 }}>{t.name}</div>
                    <div style={{ color: 'var(--text-3)', fontSize: 12 }}>
                      {t.selection_type === 'ai' ? 'AI 选品' : '自定义选品'}
                    </div>
                  </td>
                  <td>
                    <Badge status={t.status} />
                    {t.status === 'running' && (
                      <div style={{ marginTop: 6, width: 120 }}>
                        <div className="progress-track">
                          <div
                            className="progress-fill"
                            style={{ width: `${Math.round((t.progress || 0) * 100) / 100}%` }}
                          />
                        </div>
                        <div className="progress-text">
                          {Math.round((t.progress || 0) * 100) / 100}% ({t.processed || 0}/{t.total || 0})
                        </div>
                      </div>
                    )}
                    {t.status === 'failed' && (
                      <div className="err-hint" onClick={() => setLogId(t.id)}>
                        查看错误
                      </div>
                    )}
                  </td>
                  <td className="num">{t.target_count}</td>
                  <td className="num">{Math.round((t.min_profit_margin || 0) * 100)}%</td>
                  <td style={{ color: 'var(--text-3)' }}>{t.created_at}</td>
                  <td>
                    <div className="row-actions">
                      {t.status === 'running' || runningId === t.id ? (
                        <>
                          <button className="btn sm" disabled>
                            运行中…
                          </button>
                          <button className="btn sm danger" onClick={() => stop(t.id)}>
                            停止
                          </button>
                        </>
                      ) : t.status === 'done' ? (
                        <button className="btn sm" disabled>
                          已完成
                        </button>
                      ) : (
                        <>
                          <button className="btn sm" onClick={() => run(t.id, false)}>
                            运行
                          </button>
                          <button className="btn sm primary" onClick={() => run(t.id, true)}
                            title="叠加 LLM 商品指纹比对与视觉判定，剔除图搜错配货源">
                            AI采集
                          </button>
                        </>
                      )}
                      <button className="btn sm ghost" onClick={() => copy(t.id)}>
                        复制
                      </button>
                      <button className="btn sm danger" onClick={() => del(t.id)}>
                        删除
                      </button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          </div>
        )}
      </div>

      <Modal
        open={showCreate}
        title="新建选品任务"
        onClose={() => setShowCreate(false)}
        footer={
          <>
            <button className="btn ghost" onClick={() => setShowCreate(false)}>
              取消
            </button>
            <button className="btn primary" onClick={submit}>
              创建并采集
            </button>
          </>
        }
      >
        <div className="grid-2">
          <label className="fld">
            任务名称
            <input
              value={form.name}
              onChange={(e) => set('name', e.target.value)}
              placeholder="如：家居类目周选"
            />
          </label>
          <label className="fld">
            采集数量（每个 URL）
            <input
              type="number"
              value={form.target_count}
              onChange={(e) => set('target_count', e.target.value)}
            />
          </label>
        </div>
        <label className="fld" style={{ marginTop: 12 }}>
          目标 URL（每行一个，最多 20 个；支持 Ozon 商品 / 类目 / 搜索页）
          <div className="url-input-wrap">
            <textarea
              value={form.target_urls}
              onChange={(e) => set('target_urls', e.target.value)}
              placeholder={'https://www.ozon.ru/product/...\nhttps://www.ozon.ru/category/...'}
            />
            <button
              type="button"
              className="url-picker-btn"
              title="快速选择类目链接"
              onClick={() => setShowPicker(true)}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71" />
                <path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71" />
              </svg>
            </button>
          </div>
        </label>

        <div className="section-title" style={{ marginTop: 16 }}>
          商品定价
        </div>
        <div className="grid-3">
          <label className="fld">
            最低利润率(%)
            <input
              type="number"
              value={Math.round(form.min_profit_margin * 100)}
              onChange={(e) => set('min_profit_margin', Number(e.target.value) / 100)}
            />
            <span className="hint">只保留利润率不低于此值的商品；售价按采集价与跟卖最低价的平均价定，不按此值定价</span>
          </label>
          <label className="fld">
            国际物流
            <select
              value={form.logistics_provider}
              onChange={(e) => {
                set('logistics_provider', e.target.value);
                set('shipping_method', '');
              }}
            >
              <option value="">请选择</option>
              {providers.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <span className="hint">按最低物流费用计算</span>
          </label>
          <label className="fld">
            运输方式
            <select
              value={form.shipping_method}
              onChange={(e) => set('shipping_method', e.target.value)}
              disabled={!form.logistics_provider}
            >
              <option value="">请选择</option>
              <option value="auto">自动匹配（按体积/重量选最便宜合规档位）</option>
              {methods.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}
                </option>
              ))}
            </select>
            <span className="hint">自动匹配：每个商品按尺寸/重量单独选档，固定费高的大件渠道不会被套用到小件上</span>
          </label>
        </div>
        <div className="grid-3" style={{ marginTop: 12 }}>
          <label className="fld">
            国内运费
            <input
              type="number"
              value={form.domestic_logistics}
              onChange={(e) => set('domestic_logistics', Number(e.target.value))}
            />
          </label>
          <label className="fld">
            其他费用
            <input
              type="number"
              value={form.other_fee}
              onChange={(e) => set('other_fee', Number(e.target.value))}
            />
          </label>
          <label className="fld">
            代采/其他费
            <input
              type="number"
              value={form.agent_fee}
              onChange={(e) => set('agent_fee', Number(e.target.value))}
            />
          </label>
        </div>

        <div className="section-title" style={{ marginTop: 16 }}>
          核价方式
        </div>
        <div className="seg">
          <button
            type="button"
            className={form.price_basis === 'collection_price' ? 'active' : ''}
            onClick={() => set('price_basis', 'collection_price')}
          >
            采集价
          </button>
          <button
            type="button"
            className={form.price_basis === 'follow_lowest' ? 'active' : ''}
            onClick={() => set('price_basis', 'follow_lowest')}
          >
            跟卖最低价
          </button>
        </div>
        <span
          className="hint"
          style={{ display: 'block', marginTop: 8, fontSize: 11, color: 'var(--text-3)' }}
        >
          仅用于手动核价；自动入库定价固定取两者的平均价作为上限
        </span>

        <div className="section-title" style={{ marginTop: 16 }}>
          1688货源
        </div>
        <div className="card" style={{ background: 'var(--surface-2)', padding: 16 }}>
          <div style={{ marginBottom: 12 }}>
            <div className="section-title" style={{ marginTop: 0 }}>排序类型</div>
            <div className="seg">
              {[
                { id: 'default', label: '默认' },
                { id: 'price_asc', label: '价格从低到高' },
                { id: 'sales_desc', label: '月销量从高到低' },
              ].map((x) => (
                <button
                  key={x.id}
                  type="button"
                  className={form.source_1688_config.sort_by === x.id ? 'active' : ''}
                  onClick={() => setSourceConfig('sort_by', x.id)}
                >
                  {x.label}
                </button>
              ))}
            </div>
          </div>

          <div className="section-title" style={{ marginTop: 0 }}>筛选类型</div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <div>
              <div style={{ fontSize: 12, color: 'var(--text-2)', marginBottom: 8 }}>综合体验分</div>
              <div className="seg">
                {[
                  { id: '', label: '不限' },
                  { id: '5', label: '5星' },
                  { id: '4.5-5', label: '4.5星-5星' },
                  { id: '4-4.5', label: '4星-4.5星' },
                  { id: 'below4', label: '4星以下' },
                ].map((x) => (
                  <button
                    key={x.id}
                    type="button"
                    className={form.source_1688_config.filters.experience_score === x.id ? 'active' : ''}
                    onClick={() => setSourceFilter('experience_score', x.id)}
                  >
                    {x.label}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div style={{ fontSize: 12, color: 'var(--text-2)', marginBottom: 8 }}>24小时揽收率</div>
              <div className="seg">
                {[
                  { id: '', label: '不限' },
                  { id: '<95', label: '<95%' },
                  { id: '>=95', label: '>=95%' },
                  { id: '>=99', label: '>=99%' },
                ].map((x) => (
                  <button
                    key={x.id}
                    type="button"
                    className={form.source_1688_config.filters.response_24h === x.id ? 'active' : ''}
                    onClick={() => setSourceFilter('response_24h', x.id)}
                  >
                    {x.label}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div style={{ fontSize: 12, color: 'var(--text-2)', marginBottom: 8 }}>48小时揽收率</div>
              <div className="seg">
                {[
                  { id: '', label: '不限' },
                  { id: '<95', label: '<95%' },
                  { id: '>=95', label: '>=95%' },
                  { id: '>=99', label: '>=99%' },
                ].map((x) => (
                  <button
                    key={x.id}
                    type="button"
                    className={form.source_1688_config.filters.response_48h === x.id ? 'active' : ''}
                    onClick={() => setSourceFilter('response_48h', x.id)}
                  >
                    {x.label}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <div style={{ fontSize: 12, color: 'var(--text-2)', marginBottom: 8 }}>其他</div>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                {OTHER_OPTIONS.map((opt) => {
                  const checked = form.source_1688_config.filters.other.includes(opt.id);
                  return (
                    <label
                      key={opt.id}
                      className="check"
                      style={{
                        padding: '6px 10px',
                        borderRadius: 8,
                        background: checked ? 'var(--primary-weak)' : 'var(--surface)',
                        border: '1px solid ' + (checked ? 'var(--primary)' : 'var(--border)'),
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleSourceOther(opt.id)}
                      />
                      {opt.label}
                    </label>
                  );
                })}
              </div>
            </div>
          </div>
        </div>

        <div className="grid-2" style={{ marginTop: 16 }}>
          <label className="fld">
            选品方式
            <select
              value={form.selection_type}
              onChange={(e) => set('selection_type', e.target.value)}
            >
              <option value="ai">AI 选品</option>
              <option value="custom">自定义选品</option>
            </select>
          </label>
        </div>

        {form.selection_type === 'custom' && (
          <div className="card" style={{ marginTop: 16, background: 'var(--surface-2)' }}>
            <div className="section-title">选品条件</div>

            <div style={{ marginBottom: 14 }}>
              <div style={{ fontSize: 12, color: 'var(--text-2)', marginBottom: 8 }}>品牌选项</div>
              <div className="seg">
                {[
                  { id: 'brand', label: '有品牌' },
                  { id: 'no_brand', label: '无品牌' },
                  { id: 'any', label: '不限' },
                ].map((x) => (
                  <button
                    key={x.id}
                    type="button"
                    className={form.custom_rules.brand_option === x.id ? 'active' : ''}
                    onClick={() => setRule('brand_option', x.id)}
                  >
                    {x.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="grid-3">
              <RangeField rules={form.custom_rules} onChange={setRule} label="月销量范围" minKey="monthly_sales_min" maxKey="monthly_sales_max" suffix="" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="月销售额范围" minKey="monthly_amount_min" maxKey="monthly_amount_max" suffix="" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="价格范围" minKey="price_min" maxKey="price_max" suffix="¥" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="重量范围" minKey="weight_min" maxKey="weight_max" suffix="g" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="上架时间" minKey="shelf_days_min" maxKey="shelf_days_max" suffix="天" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="月周转动态" minKey="weekly_turnover_min" maxKey="weekly_turnover_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="广告费占比" minKey="ad_spend_ratio_min" maxKey="ad_spend_ratio_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="参与促销天数" minKey="promotion_days_min" maxKey="promotion_days_max" suffix="天" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="参与促销的折扣" minKey="promotion_discount_min" maxKey="promotion_discount_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="促销活动的转化率" minKey="promotion_conversion_min" maxKey="promotion_conversion_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="付费推广天数" minKey="paid_promo_days_min" maxKey="paid_promo_days_max" suffix="天" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="商品卡浏览量" minKey="card_views_min" maxKey="card_views_max" suffix="" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="商品卡加购率" minKey="card_cart_rate_min" maxKey="card_cart_rate_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="搜索目录浏览量" minKey="search_views_min" maxKey="search_views_max" suffix="" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="搜索目录加购率" minKey="search_cart_rate_min" maxKey="search_cart_rate_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="展示转化率" minKey="display_conversion_min" maxKey="display_conversion_max" suffix="%" />
            </div>

            <div className="grid-3" style={{ marginTop: 12 }}>
              <label className="fld">
                发货模式
                <select
                  value={form.custom_rules.shipping_mode}
                  onChange={(e) => setRule('shipping_mode', e.target.value)}
                >
                  <option value="any">不限</option>
                  <option value="fbo">FBO</option>
                  <option value="fbs">FBS</option>
                  <option value="fbm">FBM</option>
                </select>
              </label>
              <RangeField rules={form.custom_rules} onChange={setRule} label="退货取消率" minKey="return_cancel_rate_min" maxKey="return_cancel_rate_max" suffix="%" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="跟卖人数" minKey="follower_count_min" maxKey="follower_count_max" suffix="人" />
              <RangeField rules={form.custom_rules} onChange={setRule} label="跟卖最低价" minKey="follow_lowest_price_min" maxKey="follow_lowest_price_max" suffix="¥" />
            </div>
          </div>
        )}
      </Modal>

      <CategoryPickerModal
        open={showPicker}
        onClose={() => setShowPicker(false)}
        onApply={(url) => {
          setForm((f) => {
            const base = (f.target_urls || '').trim();
            const next = base ? base + '\n' + url : url;
            return { ...f, target_urls: next };
          });
          setShowPicker(false);
        }}
      />

      {logId && (
        <Modal
          open={Boolean(logId)}
          title="执行日志"
          onClose={() => setLogId(null)}
          footer={
            <button className="btn ghost" onClick={() => setLogId(null)}>
              关闭
            </button>
          }
        >
          <div className="log-box">
            {(() => {
              const t = tasks.find((x) => x.id === logId);
              const log = t?.log || t?.error_msg || '无日志';
              return log.split('\n').map((line, i) => (
                <div key={i} className={line.includes('失败') || line.includes('error') ? 'log-err' : 'log-line'}>
                  {line}
                </div>
              ));
            })()}
          </div>
        </Modal>
      )}

      {confirmDlg && (
        <Modal
          open={Boolean(confirmDlg)}
          title="确认操作"
          onClose={() => setConfirmDlg(null)}
          footer={
            <>
              <button className="btn ghost" onClick={() => setConfirmDlg(null)}>
                取消
              </button>
              <button
                className="btn primary"
                onClick={async () => {
                  const fn = confirmDlg.onConfirm;
                  setConfirmDlg(null);
                  try {
                    await fn();
                  } catch (e) {
                    toast('操作失败：' + (e?.message || e));
                  }
                }}
              >
                确认
              </button>
            </>
          }
        >
          <p style={{ lineHeight: 1.7 }}>{confirmDlg.message}</p>
        </Modal>
      )}
    </div>
  );
}
