import React, { useCallback, useEffect, useState } from 'react';
import { Modal } from '../ui.jsx';
import { api } from '../api.js';

/**
 * OGL carriage 发运单面板（人工触发）。
 *
 * 红线：不自动创建/确认发运单；创建前必须确认已剔除未备货订单。
 * 上门揽收在圆通/中通外部系统预约，Seller API 无此能力，本面板不涉及。
 * 接口尚未联调（账户 Seller API 被停），配送方式解析按常见形态宽松兼容，
 * 并保留手动填写 delivery_method_id 的兜底入口。
 */

function extractDeliveries(res) {
  const d = res?.data ?? res ?? {};
  const candidates = [d?.result, d?.deliveries, d?.delivery_methods, d];
  for (const c of candidates) {
    if (Array.isArray(c)) return c;
    if (Array.isArray(c?.delivery_methods)) return c.delivery_methods;
    if (Array.isArray(c?.items)) return c.items;
  }
  return [];
}

const ACTION_LABEL = {
  detail: '查询详情',
  approve: '确认发运',
  cancel: '取消发运',
  pass: '创建通行证',
  labels: '获取大包标签',
};

export default function OzonCarriageModal({ shopId, onClose }) {
  const sid = Number(shopId) || 0;
  const [deliveries, setDeliveries] = useState([]);
  const [rows, setRows] = useState([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [blocked, setBlocked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState(null);
  const [confirmed, setConfirmed] = useState(false);
  // 自送集运仓的通行证参数：官方要求车牌/司机信息，未联调阶段由用户手填后透传。
  const [passInfo, setPassInfo] = useState({ vehicle_number: '', driver_name: '', driver_phone: '' });
  const [form, setForm] = useState({
    delivery_method_id: '',
    warehouse_id: 0,
    warehouse_name: '',
    is_ogl: false,
    first_mile_date: '',
    from: '09:00',
    to: '18:00',
    comment: '',
  });

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const [d, c] = await Promise.all([
        api.listOzonCarriageDeliveries(sid),
        api.listOzonCarriages(sid, 50),
      ]);
      setDeliveries(d?.ok ? extractDeliveries(d) : []);
      setRows(c?.ok && Array.isArray(c.items) ? c.items : []);
      if (d?.blocked || c?.blocked) setBlocked(true);
      if (!d?.ok && d?.error) setError(d.error);
    } catch (e) {
      setError(String(e?.message || e));
    } finally {
      setLoading(false);
    }
  }, [sid]);

  useEffect(() => { load(); }, [load]);

  const setField = (k, v) => setForm((prev) => ({ ...prev, [k]: v }));

  const pickDelivery = (val) => {
    const d = deliveries.find((x) => String(x.delivery_method_id) === String(val));
    setForm((prev) => ({
      ...prev,
      delivery_method_id: val,
      warehouse_id: d?.warehouse_id ?? prev.warehouse_id,
      warehouse_name: d?.warehouse_name ?? d?.name ?? prev.warehouse_name,
      is_ogl: d?.is_ogl ?? prev.is_ogl,
    }));
  };

  const run = async (fn, label) => {
    setBusy(true);
    setError('');
    setResult(null);
    try {
      const res = await fn();
      setResult({ label, ...(res || {}) });
      if (res?.blocked) setBlocked(true);
      await load();
    } catch (e) {
      setError(String(e?.message || e));
    } finally {
      setBusy(false);
    }
  };

  const create = () => {
    const dm = Number(form.delivery_method_id);
    if (!dm) {
      setError('请选择配送方式，或手动填写 delivery_method_id');
      return;
    }
    if (!confirmed) return;
    run(
      () => api.createOzonCarriage({
        shop_id: sid,
        delivery_method_id: dm,
        warehouse_id: Number(form.warehouse_id) || 0,
        warehouse_name: form.warehouse_name,
        is_ogl: !!form.is_ogl,
        first_mile_date: form.first_mile_date,
        first_mile_from_time: form.from,
        first_mile_to_time: form.to,
        comment: form.comment,
        confirmed: true,
      }),
      '创建发运单',
    );
  };

  const act = (id, kind) => {
    if ((kind === 'approve' || kind === 'cancel') && !window.confirm(`确认${ACTION_LABEL[kind]} ${id}？发运单确认后订单与货位数不可修改。`)) return;
    const payload = { shop_id: sid };
    const fn = {
      approve: () => api.approveOzonCarriage(id, payload),
      cancel: () => api.cancelOzonCarriage(id, payload),
      pass: () => api.createOzonCarriagePass(id, { ...payload, ...passInfo }),
      labels: () => api.getOzonCarriageLabels(id, sid),
      detail: () => api.getOzonCarriage(id, sid),
    }[kind];
    run(fn, ACTION_LABEL[kind]);
  };

  return (
    <Modal
      open
      title="OGL 发运单（人工操作）"
      onClose={onClose}
      footer={
        <>
          <button className="btn ghost" onClick={onClose}>关闭</button>
          <button className="btn ghost" onClick={load} disabled={busy}>刷新</button>
          <button className="btn primary" onClick={create} disabled={busy || !confirmed || loading}>
            {busy ? '处理中…' : '创建发运单'}
          </button>
        </>
      }
    >
      {blocked && (
        <div className="pe-readiness-panel pe-readiness-blocked" style={{ marginBottom: 10 }}>
          Seller API 返回 403（code 7 / Api access disabled）：整个账户的 API 被停用，OGL 接口同样不可用。
          请到 seller.ozon.ru → 设置 → Seller API 检查密钥角色与有效期，必要时提交工单。
        </div>
      )}
      {error && <div className="error-cell" style={{ marginBottom: 10 }}>{error}</div>}
      {loading && <div className="muted">正在加载配送方式与发运单…</div>}

      {!loading && (
        <>
          <div className="muted" style={{ fontSize: 12, marginBottom: 10 }}>
            OGL 仓主体需在卖家后台「物流 → 创建仓库 → 选 OGL 方案」人工创建（中通广州仓 / 圆通嘉兴仓）。
            交仓签收才算履约完成；自送需通行证，上门揽收需在圆通/中通系统自行预约。
          </div>

          <div style={{ display: 'grid', gap: 8, gridTemplateColumns: '1fr 1fr' }}>
            <label className="muted" style={{ fontSize: 12 }}>
              OGL 配送方式
              <select value={form.delivery_method_id} onChange={(e) => pickDelivery(e.target.value)} style={{ width: '100%' }}>
                <option value="">请选择（或右侧手动填写 ID）</option>
                {deliveries.map((d, i) => (
                  <option key={`${d.delivery_method_id}-${i}`} value={d.delivery_method_id}>
                    {d.name || d.warehouse_name || `配送方式 ${d.delivery_method_id}`}
                  </option>
                ))}
              </select>
            </label>
            <label className="muted" style={{ fontSize: 12 }}>
              delivery_method_id（兜底手填）
              <input value={form.delivery_method_id} onChange={(e) => setField('delivery_method_id', e.target.value)} style={{ width: '100%' }} />
            </label>
            <label className="muted" style={{ fontSize: 12 }}>
              交仓日期
              <input type="date" value={form.first_mile_date} onChange={(e) => setField('first_mile_date', e.target.value)} style={{ width: '100%' }} />
            </label>
            <label className="muted" style={{ fontSize: 12 }}>
              备注
              <input value={form.comment} onChange={(e) => setField('comment', e.target.value)} style={{ width: '100%' }} />
            </label>
            <label className="muted" style={{ fontSize: 12 }}>
              收货时段起
              <input value={form.from} onChange={(e) => setField('from', e.target.value)} placeholder="09:00" style={{ width: '100%' }} />
            </label>
            <label className="muted" style={{ fontSize: 12 }}>
              收货时段止
              <input value={form.to} onChange={(e) => setField('to', e.target.value)} placeholder="18:00" style={{ width: '100%' }} />
            </label>
          </div>

          <label style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 10, fontSize: 13 }}>
            <input type="checkbox" checked={confirmed} onChange={(e) => setConfirmed(e.target.checked)} />
            我已剔除未备货订单，确认本批发运的订单与货位数（确认后不可修改）
          </label>

          <div style={{ marginTop: 12, padding: 10, border: '1px solid var(--border, #eee)', borderRadius: 6 }}>
            <div style={{ fontSize: 12, fontWeight: 500 }}>自送集运仓通行证参数</div>
            <div className="muted" style={{ fontSize: 11, margin: '4px 0 8px' }}>
              仅「自送」时需要，上门揽收无需填写。点击下方某个发运单的「创建通行证」时随请求透传；
              各集运仓要求的字段名可能不同，未联调阶段不做前端强校验。
            </div>
            <div style={{ display: 'grid', gap: 8, gridTemplateColumns: '1fr 1fr 1fr' }}>
              {[
                ['vehicle_number', '车牌号'],
                ['driver_name', '司机姓名'],
                ['driver_phone', '司机电话'],
              ].map(([key, label]) => (
                <label key={key} className="muted" style={{ fontSize: 12 }}>
                  {label}
                  <input
                    value={passInfo[key]}
                    onChange={(e) => setPassInfo((prev) => ({ ...prev, [key]: e.target.value }))}
                    style={{ width: '100%' }}
                  />
                </label>
              ))}
            </div>
          </div>

          {result && (
            <div className={`pe-readiness-panel ${result.ok ? 'pe-readiness-ok' : 'pe-readiness-blocked'}`} style={{ marginTop: 10 }}>
              {result.label}：{result.ok ? '成功' : '失败'}
              {result.carriage_id ? ` · carriage_id ${result.carriage_id}` : ''}
              {result.error && <div className="muted">{result.error}</div>}
              {result.local_saved === false && (
                <div className="muted">发运单已在 Ozon 侧执行，但本地留痕失败：{result.local_error}</div>
              )}
              {result.errors?.length > 0 && (
                <div className="muted">{JSON.stringify(result.errors)}</div>
              )}
            </div>
          )}

          <div style={{ marginTop: 16, fontWeight: 500, fontSize: 13 }}>本工具发起过的发运单</div>
          {rows.length === 0 && <div className="muted" style={{ fontSize: 12, marginTop: 4 }}>暂无记录</div>}
          <div style={{ maxHeight: 220, overflow: 'auto', marginTop: 6 }}>
            {rows.map((r) => (
              <div key={r.id || r.carriage_id} style={{ borderBottom: '1px solid var(--border, #eee)', padding: '6px 0' }}>
                <div style={{ fontSize: 13 }}>
                  #{r.carriage_id} · {r.status || '状态未知'} · {r.warehouse_name || `仓 ${r.warehouse_id}`}
                  {r.is_ogl ? ' · OGL' : ''}
                </div>
                <div className="muted" style={{ fontSize: 11 }}>
                  最近操作 {r.last_action || '—'} · {r.first_mile_from_time || '—'}~{r.first_mile_to_time || '—'} · {r.updated_at || ''}
                </div>
                <div style={{ display: 'flex', gap: 6, marginTop: 4, flexWrap: 'wrap' }}>
                  {['detail', 'approve', 'cancel', 'pass', 'labels'].map((k) => (
                    <button key={k} className="btn ghost" style={{ fontSize: 11, padding: '2px 6px' }} onClick={() => act(r.carriage_id, k)} disabled={busy}>
                      {ACTION_LABEL[k]}
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </>
      )}
    </Modal>
  );
}
