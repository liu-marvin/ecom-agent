import React, { useState, useEffect, useCallback, useRef } from 'react';
import Icon from '../components/Icon.jsx';
import { api } from '../api.js';
import { useToast, Modal, Badge } from '../ui.jsx';
import { PolicyPicker, PolicyImportExportModal, RejectionsModal } from '../components/selection';
import { listSelectionPolicies } from '../clients/selectionClient';

/** 内置策略展示名；未知 ID（含自定义策略）直接回显 ID，历史旧任务回退「默认策略」。 */
const POLICY_NAMES = {
  'ozon-conservative-v1': '保守（高毛利蓝海）',
  'ozon-balanced-v1': '均衡（默认推荐）',
  'ozon-aggressive-v1': '激进（走量扩品）',
};

function policyLabel(task, policyNames) {
  const id = task && task.policy_id;
  if (!id) return '默认策略';
  return policyNames[id] || POLICY_NAMES[id] || id;
}

/** 解析任务行漏斗摘要（兼容对象与 JSON 字符串），无统计数据返回 null。 */
function parseTaskFunnel(task) {
  const raw = task && task.funnel_stats_json;
  if (!raw) return null;
  let obj = raw;
  if (typeof raw === 'string') {
    const trimmed = raw.trim();
    if (!trimmed || trimmed === '{}') return null;
    try {
      obj = JSON.parse(trimmed);
    } catch {
      return null;
    }
  }
  if (!obj || typeof obj !== 'object') return null;
  const num = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : 0);
  // tasks.funnel_stats_json 仅持久化 seen / zero_sales / inserted；
  // 拦截与捞回聚合明细由弹窗调用 GET /api/tasks/:id/funnel 实时合并，避免行内徽标展示恒为 0 的假数字。
  const funnel = {
    seen: num(obj.seen),
    zeroSales: num(obj.zero_sales),
    inserted: num(obj.inserted),
  };
  if (funnel.seen === 0 && funnel.zeroSales === 0 && funnel.inserted === 0) {
    return null;
  }
  return funnel;
}

/** 高级覆盖初始为空字符串 = 不覆盖，提交时仅发送已填写项。 */
function defaultOverrides() {
  return {
    min_profit_margin: '',
    max_competition_count: '',
    min_deal_price_cny: '',
    max_deal_price_cny: '',
    max_weight_g: '',
    require_cross_border_followable: false,
  };
}

function defaultForm() {
  return {
    name: '',
    target_urls: '',
    target_count: 20,
    policy_id: 'ozon-balanced-v1',
    source_preference: 'both',
    strategy_overrides: defaultOverrides(),
  };
}

/** 把表单中的覆盖项收敛为后端 PolicyOverrides：跳过空值，百分比换算为小数。 */
function buildStrategyOverrides(src) {
  const out = {};
  const toNumber = (v) => (v === '' || v === null || v === undefined ? null : Number(v));
  const margin = toNumber(src.min_profit_margin);
  if (margin !== null && !Number.isNaN(margin)) out.min_profit_margin = margin / 100;
  for (const key of ['max_competition_count', 'min_deal_price_cny', 'max_deal_price_cny', 'max_weight_g']) {
    const n = toNumber(src[key]);
    if (n !== null && !Number.isNaN(n)) out[key] = n;
  }
  if (src.require_cross_border_followable) out.require_cross_border_followable = true;
  return out;
}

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

export default function Tasks({ onNavigate }) {
  const toast = useToast();
  const [tasks, setTasks] = useState([]);
  const [showCreate, setShowCreate] = useState(false);
  const [form, setForm] = useState(defaultForm());
  // 全局成本只读摘要（来自系统设置；新建任务时由后端固化进任务行）
  const [globalPricing, setGlobalPricing] = useState(null);
  const [runningId, setRunningId] = useState(null);
  const [logId, setLogId] = useState(null);
  const [confirmDlg, setConfirmDlg] = useState(null);
  const [showPicker, setShowPicker] = useState(false);
  const [policyModalOpen, setPolicyModalOpen] = useState(false);
  const [policyRefreshKey, setPolicyRefreshKey] = useState(0);
  const [policyNames, setPolicyNames] = useState({ ...POLICY_NAMES });
  const [rejectionTask, setRejectionTask] = useState(null);
  const pollRef = useRef(null);

  const load = useCallback(async () => {
    const t = await api.listTasks();
    setTasks(Array.isArray(t) ? t : []);
  }, []);

  useEffect(() => {
    load();
    api.getConfig()
      .then((c) => setGlobalPricing(c && c.pricing ? c.pricing : null))
      .catch(() => setGlobalPricing(null));
  }, [load]);

  useEffect(() => {
    listSelectionPolicies('ozon')
      .then((res) => {
        const names = { ...POLICY_NAMES };
        for (const item of res.items) names[item.policy_id] = item.name;
        setPolicyNames(names);
      })
      .catch((e) => console.warn('[Tasks] 加载策略名称失败', e));
  }, [policyRefreshKey]);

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
  const setOverride = useCallback(
    (k, v) =>
      setForm((f) => ({
        ...f,
        strategy_overrides: { ...f.strategy_overrides, [k]: v },
      })),
    []
  );

  async function submit() {
    const urls = form.target_urls
      .split('\n')
      .map((s) => s.trim())
      .filter(Boolean)
      .slice(0, 20);
    if (!form.name.trim()) return toast('请填写任务名称');
    if (urls.length === 0) return toast('请至少填写一个目标 URL（最多 20 个）');
    // T3-4：只提交极简主表单 + policy_id + strategy_overrides。
    // 成本/费率/物流商不提交，由后端从全局配置固化进任务行（T3-2），
    // 避免前端持有并重复下发成本参数（ADR-0006 瘦前端）。
    const payload = {
      name: form.name.trim(),
      target_urls: urls,
      target_count: Number(form.target_count),
      policy_id: form.policy_id,
      source_1688_config: { preference: form.source_preference },
      strategy_overrides: buildStrategyOverrides(form.strategy_overrides),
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
                      策略：{policyLabel(t, policyNames)}
                    </div>
                    <div className="task-funnel-row">
                      {(() => {
                        const funnel = parseTaskFunnel(t);
                        if (!funnel) return null;
                        return (
                          <span className="task-funnel-badge">
                            采集 {funnel.seen} · 0销 {funnel.zeroSales} · 入库 {funnel.inserted}
                          </span>
                        );
                      })()}
                      <button
                        type="button"
                        className="task-funnel-link"
                        onClick={() => setRejectionTask(t)}
                      >
                        查看拦截漏斗
                      </button>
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
                    {/* 状态由「状态」列 Badge 表达，这里只放动作：
                        采集/停止为主操作，复制/删除收成图标按钮，避免整列文字堆叠。 */}
                    <div className="task-actions">
                      {t.status === 'running' || runningId === t.id ? (
                        <button className="btn sm task-stop" onClick={() => stop(t.id)} title="停止采集">
                          <Icon name="square" size={13} /> 停止
                        </button>
                      ) : (
                        <>
                          <button className="btn sm ghost" onClick={() => run(t.id, false)}
                            title="普通采集（不启用 AI 商品指纹比对）">
                            <Icon name="play" size={13} /> 运行
                          </button>
                          <button className="btn sm primary" onClick={() => run(t.id, true)}
                            title="AI采集：叠加 LLM 商品指纹比对与视觉判定，剔除图搜错配货源">
                            <Icon name="sparkles" size={13} /> AI采集
                          </button>
                        </>
                      )}
                      <button className="icon-btn ghost" onClick={() => copy(t.id)} title="复制任务" aria-label="复制任务">
                        <Icon name="copy" size={15} />
                      </button>
                      <button className="icon-btn ghost danger" onClick={() => del(t.id)} title="删除任务" aria-label="删除任务">
                        <Icon name="trash-2" size={15} />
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
        size="lg"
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
              min="1"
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

        <label className="fld" style={{ marginTop: 12 }}>
          货源偏好
          <select
            value={form.source_preference}
            onChange={(e) => set('source_preference', e.target.value)}
          >
            <option value="both">1688 + 拼多多（双通道）</option>
            <option value="1688">仅 1688</option>
            <option value="pdd">仅拼多多</option>
          </select>
        </label>

        <div className="section-title" style={{ marginTop: 16 }}>选品策略包</div>
        <PolicyPicker
          value={form.policy_id}
          onChange={(id) => set('policy_id', id)}
          onManage={() => setPolicyModalOpen(true)}
          refreshKey={policyRefreshKey}
        />

        <div className="section-title" style={{ marginTop: 16 }}>全局成本摘要（只读）</div>
        {globalPricing ? (
          <div className="task-cost-summary">
            <span>国内物流 ¥{globalPricing.default_domestic_logistics ?? 0}</span>
            <span>货代 ¥{globalPricing.default_agent_fee ?? 0}</span>
            <span>其他 ¥{globalPricing.default_other_fee ?? 0}</span>
            <span>包材 ¥{globalPricing.default_packaging_fee ?? 0}</span>
            <span>VAT {((globalPricing.vat_rate ?? 0.1667) * 100).toFixed(2)}%</span>
            <span>目标利润率 {((globalPricing.default_target_margin ?? 0.2) * 100).toFixed(0)}%</span>
            {globalPricing.default_logistics_provider && globalPricing.default_shipping_method ? (
              <span>
                默认物流 {globalPricing.default_logistics_provider} / {globalPricing.default_shipping_method}
              </span>
            ) : (
              <span style={{ color: '#f87171', fontWeight: 600 }}>
                默认物流未配置（启动任务将被拦截，请先前往系统设置选择）
              </span>
            )}
          </div>
        ) : (
          <span className="hint" style={{ fontSize: 11, color: 'var(--text-3)' }}>全局成本暂不可用</span>
        )}
        <button
          type="button"
          className="btn ghost sm"
          style={{ marginTop: 8 }}
          onClick={() => {
            setShowCreate(false);
            if (typeof onNavigate === 'function') onNavigate('settings');
          }}
        >
          前往系统设置修改
        </button>

        <details className="task-advanced" style={{ marginTop: 16 }}>
          <summary>高级覆盖（默认折叠）</summary>
          <div className="grid-3" style={{ marginTop: 12 }}>
            <label className="fld">
              最低成交利润率(%)
              <input type="number" step="0.1" min="0"
                value={form.strategy_overrides.min_profit_margin}
                onChange={(e) => setOverride('min_profit_margin', e.target.value)}
              />
            </label>
            <label className="fld">
              最大跟卖人数
              <input type="number" min="0"
                value={form.strategy_overrides.max_competition_count}
                onChange={(e) => setOverride('max_competition_count', e.target.value)}
              />
            </label>
            <label className="fld">
              最大重量(g)
              <input type="number" min="0"
                value={form.strategy_overrides.max_weight_g}
                onChange={(e) => setOverride('max_weight_g', e.target.value)}
              />
            </label>
            <label className="fld">
              成交价下限(¥)
              <input type="number" min="0" step="0.01"
                value={form.strategy_overrides.min_deal_price_cny}
                onChange={(e) => setOverride('min_deal_price_cny', e.target.value)}
              />
            </label>
            <label className="fld">
              成交价上限(¥)
              <input type="number" min="0" step="0.01"
                value={form.strategy_overrides.max_deal_price_cny}
                onChange={(e) => setOverride('max_deal_price_cny', e.target.value)}
              />
            </label>
            <label className="check" style={{ alignSelf: 'end', paddingBottom: 8 }}>
              <input type="checkbox"
                checked={form.strategy_overrides.require_cross_border_followable}
                onChange={(e) => setOverride('require_cross_border_followable', e.target.checked)}
              />
              仅中国跨境可跟卖
            </label>
          </div>
          <span className="hint" style={{ display: 'block', marginTop: 8, fontSize: 11, color: 'var(--text-3)' }}>
            覆盖项将写入该任务的不可变策略快照；留空表示完全采用所选策略包。
          </span>
        </details>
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

      <PolicyImportExportModal
        open={policyModalOpen}
        onClose={() => setPolicyModalOpen(false)}
        onChanged={() => setPolicyRefreshKey((k) => k + 1)}
      />

      <RejectionsModal
        open={Boolean(rejectionTask)}
        taskId={rejectionTask?.id ?? 0}
        taskName={rejectionTask?.name ?? ''}
        onClose={() => setRejectionTask(null)}
        onOverridden={load}
      />
    </div>
  );
}
