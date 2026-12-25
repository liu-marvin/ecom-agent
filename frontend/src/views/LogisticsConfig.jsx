import React, { useState, useEffect } from 'react';
import Icon from '../components/Icon.jsx';
import { api } from '../api.js';
import { useToast, Modal } from '../ui.jsx';
import { resolveLogisticsSelection } from '../utils/logisticsCascade.js';

function CarrierCard({ c, ci, setMethod, setCarrierName, addMethod, removeCarrier }) {
  const [showDrop, setShowDrop] = useState(false);
  const drops = c.drop_off_points || [];
  return (
    <div className="card" style={{ marginBottom: 14 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 12, flexWrap: 'wrap' }}>
        <input
          value={c.name}
          onChange={(e) => setCarrierName(ci, e.target.value)}
          style={{ fontWeight: 600, fontSize: 15, maxWidth: 240 }}
        />
        <span className="crumb">{c.id}</span>
        <span className="crumb">
          {c.methods.length} 档位 · {drops.length} 揽收点
        </span>
        <span className="grow" />
        {drops.length > 0 && (
          <button className="btn sm" onClick={() => setShowDrop((s) => !s)}>
            {showDrop ? '收起揽收点' : `查看揽收点 (${drops.length})`}
          </button>
        )}
        <button className="btn sm danger" onClick={() => removeCarrier(ci)}>
          删除物流商
        </button>
      </div>

      <table>
        <thead>
          <tr>
            <th>运输方式</th>
            <th>编码</th>
            <th className="num">固定费(¥)</th>
            <th className="num">每公斤费率(¥)</th>
            <th className="num">体积重系数</th>
          </tr>
        </thead>
        <tbody>
          {c.methods.map((m, mi) => (
            <tr key={mi}>
              <td>
                <input
                  value={m.name}
                  onChange={(e) => setMethod(ci, mi, 'name', e.target.value)}
                  style={{ maxWidth: 200 }}
                />
              </td>
              <td>
                <input
                  value={m.id}
                  onChange={(e) => setMethod(ci, mi, 'id', e.target.value)}
                  style={{ maxWidth: 140 }}
                />
              </td>
              <td className="num">
                <input
                  type="number"
                  value={m.fixed_fee_rmb}
                  onChange={(e) => setMethod(ci, mi, 'fixed_fee_rmb', Number(e.target.value))}
                  style={{ width: 90, textAlign: 'right' }}
                />
              </td>
              <td className="num">
                <input
                  type="number"
                  value={m.per_kg_rate_rmb}
                  onChange={(e) => setMethod(ci, mi, 'per_kg_rate_rmb', Number(e.target.value))}
                  style={{ width: 90, textAlign: 'right' }}
                />
              </td>
              <td className="num">
                <input
                  type="number"
                  value={m.volumetric_coeff}
                  onChange={(e) => setMethod(ci, mi, 'volumetric_coeff', Number(e.target.value))}
                  style={{ width: 90, textAlign: 'right' }}
                />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <button className="btn sm" style={{ marginTop: 10 }} onClick={() => addMethod(ci)}>
        <Icon name="plus" size={14} /> 新增运输方式
      </button>

      {showDrop && drops.length > 0 && (
        <div
          className="drop-list"
          style={{
            marginTop: 12,
            maxHeight: 260,
            overflowY: 'auto',
            border: '1px solid var(--border)',
            borderRadius: 8,
          }}
        >
          {drops.map((d, i) => (
            <div
              key={i}
              style={{ padding: '8px 10px', borderBottom: '1px solid var(--border)', fontSize: 12 }}
            >
              <div>
                <b>{d.city || '—'}</b>
                {d.hours ? ` · ${d.hours}` : ''}
              </div>
              <div style={{ color: 'var(--text-2)' }}>{d.address}</div>
              {d.contact ? <div style={{ color: 'var(--text-3)' }}>{d.contact}</div> : null}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export default function LogisticsConfig() {
  const toast = useToast();
  const [cfg, setCfg] = useState(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [syncing, setSyncing] = useState(false);

  const load = async () => {
    setLoading(true);
    const c = await api.getLogisticsConfig();
    if (c && c.carriers) {
      setCfg(c);
    } else {
      toast('未能加载物流配置');
    }
    setLoading(false);
  };

  useEffect(() => {
    load();
  }, []);

  const setMethod = (ci, mi, field, value) => {
    setCfg((prev) => {
      if (!prev) return prev;
      const next = JSON.parse(JSON.stringify(prev));
      next.carriers[ci].methods[mi][field] = value;
      return next;
    });
  };

  const setCarrierName = (ci, value) => {
    setCfg((prev) => {
      if (!prev) return prev;
      const next = JSON.parse(JSON.stringify(prev));
      next.carriers[ci].name = value;
      return next;
    });
  };

  const addCarrier = () => {
    setCfg((prev) => {
      const next = JSON.parse(JSON.stringify(prev));
      next.carriers.push({
        id: 'carrier_' + Date.now(),
        name: '新物流商',
        methods: [{ id: 'default', name: '默认', fixed_fee_rmb: 10, per_kg_rate_rmb: 20, volumetric_coeff: 12000 }],
        drop_off_points: [],
      });
      return next;
    });
  };

  const addMethod = (ci) => {
    setCfg((prev) => {
      const next = JSON.parse(JSON.stringify(prev));
      next.carriers[ci].methods.push({ id: 'm_' + Date.now(), name: '新方式', fixed_fee_rmb: 10, per_kg_rate_rmb: 20, volumetric_coeff: 12000 });
      return next;
    });
  };

  const removeCarrier = (ci) => {
    setCfg((prev) => {
      const next = JSON.parse(JSON.stringify(prev));
      next.carriers.splice(ci, 1);
      return next;
    });
  };

  const save = async () => {
    setSaving(true);
    const r = await api.saveLogisticsConfig(cfg);
    setSaving(false);
    if (r && r.ok) {
      toast('物流配置已保存');
    } else {
      toast('保存失败：' + (r?.error || '未知错误'));
    }
  };

  /** 同步随包最新物流数据：新增物流商/档位直接并入，已填费率不被覆盖。 */
  const syncData = async () => {
    setSyncing(true);
    const r = await api.syncLogisticsData();
    setSyncing(false);
    if (r?.ok) {
      toast(
        `已同步：新增 ${r.carriers_added} 个物流商、${r.methods_added} 个档位，保留 ${r.rates_kept} 项已填费率`
      );
      load();
    } else {
      toast('同步失败：' + (r?.error || '未知错误'));
    }
  };

  // 运费试算状态：国际运费 + 尾程运费共享重量/尺寸输入
  const [trial, setTrial] = useState({ provider: '', method: '', weight: 100, length: 0, width: 0, height: 0, region: '' });
  const [trialRes, setTrialRes] = useState(null);   // 国际运费结果
  const [tailRes, setTailRes] = useState(null);      // 尾程运费结果
  const [trialLoading, setTrialLoading] = useState(false);

  // 从配置中提取尾程区域列表（cfg 可能为 null，需防御）
  const tailRegions = (() => {
    const regions = cfg?.tail?.regions;
    if (!regions) return [];
    return Object.keys(regions);
  })();
  const defaultRegion = cfg?.tail?.default_region || '';

  // 同时试算国际运费 + 尾程运费
  const doTrial = async () => {
    if (!trial.provider || !trial.method) return toast('请先选择物流商与运输方式');
    setTrialLoading(true);
    setTrialRes(null);
    setTailRes(null);
    // 前端输入单位为克(g)，后端需要千克(kg)，除以1000转换
    const weightKg = Number(trial.weight) / 1000;
    const dims = {
      length: Number(trial.length),
      width: Number(trial.width),
      height: Number(trial.height),
    };
    const region = trial.region || defaultRegion;
    // 并行请求国际运费和尾程运费
    const [intlR, tailR] = await Promise.all([
      api.calcLogisticsPrice(trial.provider, trial.method, weightKg, dims),
      api.calcTailLogisticsPrice(weightKg, dims, region),
    ]);
    setTrialRes(intlR);
    setTailRes(tailR);
    setTrialLoading(false);
  };

  if (loading) return <div className="empty">加载中…</div>;
  if (!cfg) return <div className="empty">无配置</div>;

  return (
    <div>
      <div className="toolbar">
        <button className="btn primary" onClick={save} disabled={saving}>
          {saving ? '保存中…' : '保存配置'}
        </button>
        <button className="btn" onClick={addCarrier}>
          <Icon name="plus" size={16} /> 新增物流商
        </button>
        <span className="grow" />
        <button className="btn" onClick={syncData} disabled={syncing}>
          <Icon name="logistics" size={16} /> {syncing ? '同步中…' : '同步物流数据'}
        </button>
        <span className="crumb">体积重系数默认 {cfg.volumetric_coeff || 12000}</span>
      </div>

      <div className="card" style={{ background: 'var(--surface-2)', padding: 14, marginBottom: 14, fontSize: 13, color: 'var(--text-2)', lineHeight: 1.7 }}>
        <b>计费公式（与 Ozon 官方一致）</b>：运费 = 固定费(一票) + 计费重量(kg) × 每公斤费率。
        <br />
        Ozon 跨境现已<b>仅支持 OGL（Ozon Global Logistics）</b>。费率来自 Ozon 官方 OGL 费率表（OGL_ENG_CN_24_08_26_added_Pick-up，含 Pick-up 上门取件 / Self-Drop 卖家自送，两者跨境费率一致）。
        <br />
        计费重量：特小件/经济/标准小件/高端小件按<b>实际重量</b>；标准大件/高端大件按 <b>max(实际重量, 长×宽×高cm ÷ 12000)</b>。
        <br />
        <b>OGL 评分组按「货值 × 重量」分档</b>（经济 ≤1500₽ / 标准 1501–7000₽ / 高端 7001–250000₽），请按商品货值与重量手动选择对应档位，自动匹配对 OGL 已禁用。费率可按 Ozon 最新报价自行调整。
      </div>

      <div className="card" style={{ marginBottom: 14 }}>
        <div className="section-title">运费试算（验证体积重公式）</div>
        <div className="grid-3" style={{ marginTop: 10 }}>
          <label className="fld">
            物流商
            <select
              value={trial.provider}
              onChange={(e) => {
                const next = resolveLogisticsSelection(
                  cfg.carriers,
                  e.target.value,
                  trial.method,
                  { preferAuto: false },
                );
                setTrial({ ...trial, provider: next.provider, method: next.method });
              }}
            >
              <option value="">请选择</option>
              {cfg.carriers.map((c) => (
                <option key={c.id} value={c.id}>{c.name}</option>
              ))}
            </select>
          </label>
          <label className="fld">
            运输方式
            <select
              value={trial.method}
              onChange={(e) => setTrial({ ...trial, method: e.target.value })}
              disabled={!trial.provider}
            >
              <option value="">请选择</option>
              {(cfg.carriers.find((c) => c.id === trial.provider)?.methods || []).map((m) => (
                <option key={m.id} value={m.id}>{m.name}</option>
              ))}
            </select>
          </label>
          <label className="fld">
            实际重量(g)
            <input type="number" value={trial.weight} onChange={(e) => setTrial({ ...trial, weight: e.target.value })} />
          </label>
          <label className="fld">
            长(cm)
            <input type="number" value={trial.length} onChange={(e) => setTrial({ ...trial, length: e.target.value })} />
          </label>
          <label className="fld">
            宽(cm)
            <input type="number" value={trial.width} onChange={(e) => setTrial({ ...trial, width: e.target.value })} />
          </label>
          <label className="fld">
            高(cm)
            <input type="number" value={trial.height} onChange={(e) => setTrial({ ...trial, height: e.target.value })} />
          </label>
          <label className="fld">
            目的地区域（尾程）
            <select value={trial.region} onChange={(e) => setTrial({ ...trial, region: e.target.value })}>
              <option value="">使用默认 ({defaultRegion || '未配置'})</option>
              {tailRegions.map((r) => (
                <option key={r} value={r}>{r}</option>
              ))}
            </select>
          </label>
        </div>
        <button className="btn primary" style={{ marginTop: 10 }} onClick={doTrial} disabled={trialLoading}>
          {trialLoading ? '试算中…' : '试算运费'}
        </button>

        {/* 结果展示区：国际运费 + 尾程运费 + 总计 */}
        {(trialRes || tailRes) && (
          <div className="log-box" style={{ marginTop: 10 }}>
            {/* 国际运费 */}
            {trialRes && (
              <div style={{ marginBottom: 8, paddingBottom: 8, borderBottom: '1px dashed var(--border)' }}>
                <div style={{ fontWeight: 600, marginBottom: 4 }}> 国际运费</div>
                {trialRes.ok ? (
                  <div>
                    计费重量：{trialRes.chargeable_weight_kg} kg（{trialRes.used_volumetric ? '按体积重量计费' : '按实际重量计费'}）
                    <br />
                    运费：<b>¥ {trialRes.freight}</b>
                    {trialRes.note && <div className="log-err" style={{ marginTop: 4, fontSize: 12 }}>{trialRes.note}</div>}
                  </div>
                ) : (
                  <div className="log-err">{trialRes.error}</div>
                )}
              </div>
            )}
            {/* 尾程运费 */}
            {tailRes && (
              <div style={{ marginBottom: 8, paddingBottom: 8, borderBottom: '1px dashed var(--border)' }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontWeight: 600, marginBottom: 4 }}><Icon name="logistics" size={16} /> 尾程运费（俄罗斯境内）</div>
                {tailRes.ok ? (
                  <div>
                    计费重量：{tailRes.chargeable_weight_kg} kg（{tailRes.used_volumetric ? '按体积重量计费' : '按实际重量计费'}）
                    <br />
                    运费：<b>¥ {tailRes.freight}</b>
                  </div>
                ) : (
                  <div className="log-err">{tailRes.error || '未配置尾程费率'}</div>
                )}
              </div>
            )}
            {/* 总计 */}
            {trialRes?.ok && tailRes?.ok && (
              <div style={{ fontSize: 15, fontWeight: 700, paddingTop: 4 }}>
                 总计运费：<span style={{ color: 'var(--accent)', fontSize: 18 }}>¥ {(Number(trialRes.freight) + Number(tailRes.freight)).toFixed(2)}</span>
              </div>
            )}
          </div>
        )}
      </div>

      {cfg.carriers.map((c, ci) => (
        <CarrierCard
          key={c.id}
          c={c}
          ci={ci}
          setMethod={setMethod}
          setCarrierName={setCarrierName}
          addMethod={addMethod}
          removeCarrier={removeCarrier}
        />
      ))}
    </div>
  );
}
