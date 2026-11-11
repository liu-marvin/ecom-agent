import React, { useEffect, useState } from 'react';
import { Modal } from '../ui.jsx';
import { api } from '../api.js';

/**
 * FBS / rFBS 仓库配置：选仓库 → 给选中草稿设置库存。
 *
 * 仓库主体（地址/时段）只能在 Seller 后台创建，这里只做「列仓库 + 写库存」。
 * 平台严查虚假库存，提交前强制勾选真实备货确认。
 */
export default function OzonWarehouseModal({ shopId, offers, onClose, onDone }) {
  const [warehouses, setWarehouses] = useState([]);
  const [warehouseId, setWarehouseId] = useState('');
  const [stocks, setStocks] = useState({});
  const [confirmed, setConfirmed] = useState(false);
  const [loading, setLoading] = useState(true);
  const [truncated, setTruncated] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');
  const [result, setResult] = useState(null);

  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const res = await api.listOzonWarehouses(shopId);
        if (!alive) return;
        if (res?.ok) {
          setWarehouses(Array.isArray(res.warehouses) ? res.warehouses : []);
          setTruncated(!!res.truncated);
        } else {
          setError(res?.error || '仓库列表加载失败');
        }
      } catch (e) {
        if (alive) setError(String(e?.message || e));
      } finally {
        if (alive) setLoading(false);
      }
    })();
    return () => { alive = false; };
  }, [shopId]);

  const submit = async () => {
    if (!warehouseId || !confirmed) return;
    setSubmitting(true);
    setError('');
    try {
      const items = offers
        .filter((d) => d.offer_id)
        .map((d) => ({ offer_id: d.offer_id, stock: Number(stocks[d.offer_id] ?? 0) }));
      const res = await api.applyOzonStocks(Number(warehouseId), {
        shop_id: Number(shopId) || 0,
        items,
      });
      setResult(res);
      if (res?.ok) onDone?.();
    } catch (e) {
      setError(String(e?.message || e));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Modal
      open
      title="配置 Ozon 仓库与库存"
      onClose={onClose}
      footer={
        <>
          <button className="btn ghost" onClick={onClose}>关闭</button>
          <button
            className="btn primary"
            onClick={submit}
            disabled={!warehouseId || !confirmed || submitting || loading || !!error}
          >
            {submitting ? '提交中…' : '写入库存'}
          </button>
        </>
      }
    >
      {loading && <div className="muted">正在加载仓库列表…</div>}
      {error && <div className="error-cell">仓库列表不可用：{error}</div>}
      {!loading && !error && (
        <>
          <div style={{ marginBottom: 10 }}>
            <label className="muted" style={{ display: 'block', marginBottom: 4 }}>选择仓库</label>
            <select
              value={warehouseId}
              onChange={(e) => setWarehouseId(e.target.value)}
              style={{ width: '100%' }}
            >
              <option value="">请选择 FBS / rFBS / OGL 仓库</option>
              {warehouses.map((w) => (
                <option key={w.warehouse_id} value={w.warehouse_id}>
                  {w.name || `仓库 ${w.warehouse_id}`}
                  {w.is_ogl ? ' · OGL 集运仓' : w.is_rfbs ? ' · rFBS' : ' · FBS'}
                  {w.first_mile ? ` · ${w.first_mile}` : ''}
                </option>
              ))}
            </select>
            {truncated && (
              <div className="muted" style={{ marginTop: 6 }}>
                仓库数量超过单页上限，列表可能不完整，请到卖家后台核对。
              </div>
            )}
            {warehouses.length === 0 && (
              <div className="muted" style={{ marginTop: 6 }}>
                没有可用仓库。OGL 仓需先在 Ozon 卖家后台「物流 → 物流管理 → 创建仓库 → 选择 OGL 方案」人工创建一次（中通广州仓 / 圆通嘉兴仓），Seller API 不提供创建仓库主体的接口。
              </div>
            )}
          </div>

          <div style={{ maxHeight: 260, overflow: 'auto' }}>
            {offers.map((d) => (
              <div
                key={d.id || d.offer_id}
                style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '4px 0' }}
              >
                <span style={{ flex: 1, fontSize: 13 }} className="muted">{d.offer_id}</span>
                <input
                  type="number"
                  min="0"
                  step="1"
                  value={stocks[d.offer_id] ?? 0}
                  onChange={(e) => setStocks((prev) => ({ ...prev, [d.offer_id]: e.target.value }))}
                  style={{ width: 100 }}
                />
              </div>
            ))}
          </div>

          <label style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 12, fontSize: 13 }}>
            <input
              type="checkbox"
              checked={confirmed}
              onChange={(e) => setConfirmed(e.target.checked)}
            />
            我已核对：以上为真实可售库存（虚报库存会被 Ozon 处罚）
          </label>

          {result && (
            <div className={result.ok ? 'pe-readiness-panel pe-readiness-ok' : 'pe-readiness-panel pe-readiness-blocked'} style={{ marginTop: 12 }}>
              成功 {result.updated || 0} 条，失败 {result.failed || 0} 条
              {!result.ok && (result.error || result.errors?.length > 0) && (
                <div className="muted" style={{ marginTop: 4 }}>
                  {result.error || JSON.stringify(result.errors)}
                </div>
              )}
            </div>
          )}
        </>
      )}
    </Modal>
  );
}
