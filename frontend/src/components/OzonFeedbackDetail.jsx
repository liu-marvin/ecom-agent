import React from 'react';
import { Modal } from '../ui.jsx';

/** JSON 列从 DB 读回可能是数组，也可能是序列化字符串。 */
function asArray(v) {
  if (Array.isArray(v)) return v;
  if (typeof v === 'string' && v.trim()) {
    try {
      const a = JSON.parse(v);
      return Array.isArray(a) ? a : [];
    } catch {
      return [];
    }
  }
  return [];
}

const PRICE_INDEX_LABEL = {
  GREEN: '有利',
  YELLOW: '中等',
  RED: '不利',
  WITHOUT_INDEX: '无指数',
};

const Field = ({ label, value }) => (
  <div style={{ display: 'flex', gap: 8, padding: '4px 0', fontSize: 13 }}>
    <span className="muted" style={{ minWidth: 110 }}>{label}</span>
    <span>{value === null || value === undefined || value === '' ? '—' : value}</span>
  </div>
);

/** 把未满足的 conditions 汇总成「可补属性 ID」清单，直接对接草稿补全。 */
function improveIds(groups) {
  const ids = new Map();
  groups.forEach((g) => {
    (Array.isArray(g.conditions) ? g.conditions : []).forEach((c) => {
      if (c.fulfilled !== false) return;
      (Array.isArray(c.improve_attributes) ? c.improve_attributes : []).forEach((a) => {
        if (a?.id != null) ids.set(String(a.id), a.name || '');
      });
    });
  });
  return Array.from(ids.entries());
}

/**
 * Ozon 反馈明细：状态缺陷、内容评级构成、价格指数、库存、导入错误。
 * 数据来自 /api/ozon/feedback 的当前快照行。
 */
export default function OzonFeedbackDetail({ row, onClose }) {
  if (!row) return null;
  const groups = asArray(row.rating_groups_json);
  const importErrors = asArray(row.import_errors_json);
  const defects = groups.flatMap((g) =>
    (Array.isArray(g.conditions) ? g.conditions : [])
      .filter((c) => c.fulfilled === false)
      .map((c) => ({ ...c, group: g.name || g.key || '' }))
  );
  const ids = improveIds(groups);
  const rating = row.content_rating === null || row.content_rating === undefined
    ? '计算中 / 未取到'
    : Number(row.content_rating).toFixed(1);

  return (
    <Modal open title={`Ozon 反馈 · ${row.offer_id || ''}`} onClose={onClose}>
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: '0 24px' }}>
        <div>
          <Field label="Ozon 状态" value={row.status_state || row.visibility} />
          <Field label="状态说明" value={row.status_description} />
          <Field label="审核提示" value={row.status_tooltip} />
          <Field label="内容评级" value={rating} />
          <Field label="待优化项" value={row.defect_count ?? 0} />
          <Field label="Ozon product_id" value={row.ozon_product_id} />
          <Field label="Ozon sku" value={row.ozon_sku} />
        </div>
        <div>
          <Field
            label="价格指数"
            value={row.price_index_color
              ? `${PRICE_INDEX_LABEL[row.price_index_color] || row.price_index_color}${row.price_index_value != null ? ` (${row.price_index_value})` : ''}`
              : null}
          />
          <Field label="竞品最低价" value={row.competitor_min_price} />
          <Field label="币种" value={row.price_currency} />
          <Field label="可售库存合计" value={row.stock_total} />
          <Field label="同步时间" value={row.synced_at ? String(row.synced_at).slice(0, 19) : null} />
          <Field label="本次接口错误" value={row.last_error} />
        </div>
      </div>

      {ids.length > 0 && (
        <div style={{ marginTop: 14 }}>
          <b style={{ fontSize: 13 }}>可直接补的属性 ID（来自内容评级）</b>
          <div className="muted" style={{ fontSize: 12, margin: '4px 0' }}>
            这些是 Ozon 返回的真实属性 ID，不依赖已被停用的类目属性字典接口。
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {ids.map(([id, name]) => (
              <span key={id} className="badge" style={{ fontSize: 12 }}>
                {id}{name ? ` · ${name}` : ''}
              </span>
            ))}
          </div>
        </div>
      )}

      {defects.length > 0 && (
        <div style={{ marginTop: 14 }}>
          <b style={{ fontSize: 13 }}>未满足的内容条件</b>
          <ul style={{ margin: '6px 0 0', paddingLeft: 18, fontSize: 13 }}>
            {defects.map((c, i) => (
              <li key={`${c.key || i}-${i}`}>
                <span className="muted">[{c.group}]</span> {c.description || c.key}
                {c.cost != null && <span className="muted"> · 可加 {c.cost} 分</span>}
              </li>
            ))}
          </ul>
        </div>
      )}

      {importErrors.length > 0 && (
        <div style={{ marginTop: 14 }}>
          <b style={{ fontSize: 13 }}>导入错误</b>
          <ul style={{ margin: '6px 0 0', paddingLeft: 18, fontSize: 13 }}>
            {importErrors.map((e, i) => {
              if (typeof e === 'string') return <li key={i}>{e}</li>;
              // 展示 Ozon 字段级诊断：field / attribute_id / level + message，
              // 便于在编辑页定位到具体字段（不再只剩一句 message）。
              const field = e.field || e.code || '';
              const attr = e.attribute_id || e.attribute || '';
              const level = e.level || '';
              const meta = [field && `字段 ${field}`, attr && `属性ID ${attr}`, level].filter(Boolean).join(' · ');
              return (
                <li key={i} style={{ marginBottom: 4 }}>
                  {meta && <span style={{ color: 'var(--warning, #b45309)', marginRight: 6 }}>[{meta}]</span>}
                  {e.message || JSON.stringify(e)}
                </li>
              );
            })}
          </ul>
        </div>
      )}
    </Modal>
  );
}
