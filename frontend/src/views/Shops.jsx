import React, { useState, useEffect, useCallback } from 'react';
import Icon from '../components/Icon.jsx';
import { api } from '../api.js';
import { useToast, Modal } from '../ui.jsx';

export default function Shops() {
  const toast = useToast();
  const [shops, setShops] = useState([]);
  const [show, setShow] = useState(false);
  const [form, setForm] = useState({ name: '', client_id: '', api_key: '' });
  // 删除确认：Tauri WebView 不支持原生 confirm()，必须用项目内 Modal 承接二次确认。
  const [delTarget, setDelTarget] = useState(null);
  const [deleting, setDeleting] = useState(false);
  // 默认仓库初始库存配置：按店铺缓存仓库列表与草稿值。
  const [stockDraft, setStockDraft] = useState({});
  const [warehouseLists, setWarehouseLists] = useState({});

  const loadWarehouses = useCallback(async (shopId) => {
    if (warehouseLists[shopId]) return;
    try {
      const r = await api.listOzonWarehouses(shopId);
      const list = Array.isArray(r?.warehouses) ? r.warehouses : (Array.isArray(r) ? r : []);
      setWarehouseLists((prev) => ({ ...prev, [shopId]: list }));
    } catch {
      setWarehouseLists((prev) => ({ ...prev, [shopId]: [] }));
    }
  }, [warehouseLists]);

  const setStock = (shopId, key, val) =>
    setStockDraft((prev) => ({ ...prev, [shopId]: { ...(prev[shopId] || {}), [key]: val } }));

  async function saveStockConfig(shop) {
    const d = stockDraft[shop.id] || {};
    const warehouseId = Number(d.default_warehouse_id ?? shop.default_warehouse_id ?? 0);
    const stock = Number(d.default_initial_stock ?? shop.default_initial_stock ?? 0);
    const r = await api.updateShopStockConfig(shop.id, {
      default_warehouse_id: warehouseId,
      default_initial_stock: stock,
    });
    if (r?.ok) {
      toast(warehouseId > 0 && stock > 0 ? '库存自动下发配置已保存' : '已关闭库存自动下发');
      load();
    } else {
      toast('保存失败：' + (r?.error || '未知错误'));
    }
  }

  const load = useCallback(async () => {
    const s = await api.listShops();
    setShops(Array.isArray(s) ? s : []);
  }, []);
  useEffect(() => {
    load();
  }, [load]);

  const set = (k, v) => setForm((f) => ({ ...f, [k]: v }));
  async function submit() {
    if (!form.name.trim() || !form.client_id.trim() || !form.api_key.trim())
      return toast('请填写店铺名、Client-Id、Api-Key');
    const r = await api.createShop(form);
    if (r?.id) {
      toast('店铺已添加');
      setShow(false);
      setForm({ name: '', client_id: '', api_key: '' });
      load();
    } else toast('添加失败');
  }
  async function del() {
    if (!delTarget || deleting) return;
    setDeleting(true);
    const r = await api.deleteShop(delTarget.id);
    setDeleting(false);
    if (r?.ok) {
      toast('店铺已删除');
      setDelTarget(null);
      load();
    } else {
      // 后端会区分「记录不存在」与「DB 失败」，原样透出，避免静默失败。
      toast('删除失败：' + (r?.error || '未知错误'));
    }
  }

  return (
    <div>
      <div className="toolbar">
        <button className="btn primary" onClick={() => setShow(true)}>
          <Icon name="plus" size={16} /> 添加店铺
        </button>
        <span className="grow" />
        <span className="crumb">{shops.length} 个店铺</span>
      </div>
      <div className="card">
        {shops.length === 0 ? (
          <div className="empty">
            还没有配置 Ozon 店铺。在 Ozon 卖家后台「API 设置」生成 Client-Id 与
            Api-Key。
          </div>
        ) : (
          <table>
            <thead>
              <tr>
                <th>店铺</th>
                <th>Client-Id</th>
                <th>密钥</th>
                <th>默认仓库 / 初始库存（上架后自动下发）</th>
                <th>创建时间</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {shops.map((s) => {
                const d = stockDraft[s.id]?.default_warehouse_id;
                const d2 = stockDraft[s.id]?.default_initial_stock;
                return (
                <tr key={s.id}>
                  <td style={{ fontWeight: 600 }}>{s.name}</td>
                  <td style={{ fontVariantNumeric: 'tabular-nums' }}>{s.client_id}</td>
                  <td>{s.has_key ? <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4, color: 'var(--success)' }}><Icon name="check" size={12} /> 已配置</span> : '— 未配置'}</td>
                  <td>
                    <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }} onFocus={() => loadWarehouses(s.id)}>
                      <select
                        value={d != null ? d : (s.default_warehouse_id || '')}
                        onChange={(e) => setStock(s.id, 'default_warehouse_id', e.target.value)}
                        style={{ maxWidth: 160 }}
                      >
                        <option value="">{s.default_warehouse_id ? `仓库 ${s.default_warehouse_id}` : '选择仓库'}</option>
                        {(warehouseLists[s.id] || []).map((w) => (
                          <option key={w.warehouse_id ?? w.id} value={w.warehouse_id ?? w.id}>
                            {w.name || w.warehouse_id || w.id}
                          </option>
                        ))}
                      </select>
                      <input
                        type="number"
                        min="0"
                        title="0 表示关闭自动下发"
                        value={d2 != null ? d2 : (s.default_initial_stock ?? 0)}
                        onChange={(e) => setStock(s.id, 'default_initial_stock', e.target.value)}
                        style={{ width: 72 }}
                      />
                      <button className="btn sm" onClick={() => saveStockConfig(s)}>保存</button>
                    </div>
                  </td>
                  <td style={{ color: 'var(--text-3)' }}>{s.created_at}</td>
                  <td>
                    <button className="btn sm danger" onClick={() => setDelTarget(s)}>
                      删除
                    </button>
                  </td>
                </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
      <Modal
        open={show}
        title="添加 Ozon 店铺"
        onClose={() => setShow(false)}
        footer={
          <>
            <button className="btn ghost" onClick={() => setShow(false)}>
              取消
            </button>
            <button className="btn primary" onClick={submit}>
              保存
            </button>
          </>
        }
      >
        <label className="fld">
          店铺名称
          <input
            value={form.name}
            onChange={(e) => set('name', e.target.value)}
            placeholder="如：我的 Ozon 店"
          />
        </label>
        <label className="fld" style={{ marginTop: 12 }}>
          Client-Id
          <input
            value={form.client_id}
            onChange={(e) => set('client_id', e.target.value)}
            placeholder="Ozon 后台生成的 Client-Id"
          />
        </label>
        <label className="fld" style={{ marginTop: 12 }}>
          Api-Key
          <input
            type="password"
            value={form.api_key}
            onChange={(e) => set('api_key', e.target.value)}
            placeholder="Ozon 后台生成的 Api-Key"
          />
        </label>
        <p
          style={{ color: 'var(--text-3)', fontSize: 12, marginTop: 10 }}
        >
          密钥仅保存在本地 SQLite，不会上传。
        </p>
      </Modal>

      <Modal
        open={!!delTarget}
        title="删除店铺"
        onClose={() => !deleting && setDelTarget(null)}
        footer={
          <>
            <button className="btn ghost" onClick={() => setDelTarget(null)} disabled={deleting}>
              取消
            </button>
            <button className="btn danger" onClick={del} disabled={deleting}>
              {deleting ? '删除中…' : '确认删除'}
            </button>
          </>
        }
      >
        <p style={{ margin: 0, lineHeight: 1.7 }}>
          确认删除店铺 <b>{delTarget?.name}</b>（Client-Id {delTarget?.client_id}）？
        </p>
        <p style={{ color: 'var(--text-3)', fontSize: 12, marginTop: 8 }}>
          该店铺的 Api-Key 会一并删除；已关联此店铺的商品草稿会保留，但店铺信息显示为空。
        </p>
      </Modal>
    </div>
  );
}
