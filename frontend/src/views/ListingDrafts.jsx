import React, { useState, useEffect, useCallback, useMemo } from 'react';
import Icon from '../components/Icon.jsx';
import { api } from '../api.js';
import { useToast, Modal, SafeImage } from '../ui.jsx';
import OzonFeedbackDetail from '../components/OzonFeedbackDetail.jsx';
import OzonWarehouseModal from '../components/OzonWarehouseModal.jsx';
import OzonCarriageModal from '../components/OzonCarriageModal.jsx';

/** 价格展示随币种联动（CNY=¥ / RUB=₽），不写死卢布。 */
const currencySymbol = (code) =>
  ({ RUB: '₽', CNY: '¥', USD: '$', KZT: '₸', EUR: '€' })[String(code || 'RUB').toUpperCase()] ||
  String(code || '₽');

const STATUS_LABEL = {
  pending: '待编辑',
  ready: '待提交',
  queued: '排队中',
  importing: '提交中',
  success: '已上架',
  partial: '部分成功',
  error: '失败',
};

const STATUS_OPTIONS = [
  { value: '', label: '全部状态' },
  { value: 'pending', label: '待编辑' },
  { value: 'ready', label: '待提交' },
  { value: 'importing', label: '提交中' },
  { value: 'success', label: '已上架' },
  { value: 'error', label: '失败' },
];

/**
 * 上架草稿列表页。
 *
 * 功能：
 * - 按店铺 / 状态筛选草稿；
 * - 表格展示草稿关键字段与状态；
 * - 单行操作：编辑（回到商品编辑页）、提交、重试、删除；
 * - 批量选择 + 批量提交 / 批量删除（提交自动按店铺分组并走后端 batch-submit）。
 */
export default function ListingDrafts({ onBack, onEditDraft }) {
  const toast = useToast();
  const [shops, setShops] = useState([]);
  const [shopId, setShopId] = useState('');
  const [status, setStatus] = useState('');
  const [drafts, setDrafts] = useState([]);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState(new Set());
  const [confirm, setConfirm] = useState(null);
  const [previewImage, setPreviewImage] = useState(null);
  const [optimizing, setOptimizing] = useState(false);
  const [batchReadiness, setBatchReadiness] = useState(null);
  const [batchPublishing, setBatchPublishing] = useState(false);
  const [batchPublishResult, setBatchPublishResult] = useState(null);
  const [deleting, setDeleting] = useState(false);
  // Ozon 上架后反馈：按 offer_id 索引的当前快照 + 接口权限体检结果。
  const [feedbackMap, setFeedbackMap] = useState({});
  const [permission, setPermission] = useState(null);
  const [syncing, setSyncing] = useState(false);
  const [detailOffer, setDetailOffer] = useState(null);
  const [showWarehouse, setShowWarehouse] = useState(false);
  const [showCarriage, setShowCarriage] = useState(false);
  // 导出用：「类型*」是 Ozon 模板的字典列，合法值由后端从当前模板给出。
  // 不选就留空——代码不猜品类，避免类目错放导致商品封锁。
  const [typeOptions, setTypeOptions] = useState([]);
  const [exportType, setExportType] = useState('');
  // 导出请求进行中：禁用两处下载按钮并改文案，防止重复点击重复落盘。
  const [exporting, setExporting] = useState(false);

  useEffect(() => {
    api
      .getDraftTypeOptions()
      .then((res) => setTypeOptions(Array.isArray(res?.options) ? res.options : []))
      .catch(() => setTypeOptions([]));
  }, []);

  const loadShops = useCallback(async () => {
    const s = await api.listShops();
    setShops(Array.isArray(s) ? s : []);
  }, []);

  const loadDrafts = useCallback(async () => {
    setLoading(true);
    const filters = {};
    if (shopId) filters.shop_id = shopId;
    if (status) filters.status = status;
    const res = await api.listDrafts(filters);
    setDrafts(Array.isArray(res?.items) ? res.items : []);
    setSelected(new Set());
    setLoading(false);
  }, [shopId, status]);

  const loadFeedback = useCallback(async () => {
    const res = await api.listOzonFeedback({
      shop_id: shopId ? Number(shopId) : 0,
      limit: 500,
    });
    const map = {};
    (Array.isArray(res?.items) ? res.items : []).forEach((r) => {
      map[r.offer_id] = r;
    });
    setFeedbackMap(map);
  }, [shopId]);

  const checkPermissions = useCallback(async () => {
    const res = await api.checkOzonPermissions(shopId ? Number(shopId) : 0);
    setPermission(res);
  }, [shopId]);

  const handleSyncFeedback = async () => {
    setSyncing(true);
    try {
      const res = await api.syncOzonFeedback({ shop_id: shopId ? Number(shopId) : 0 });
      if (res?.ok) {
        toast(`反馈同步完成：成功 ${res.succeeded || 0} / ${res.total || 0}`);
        await loadFeedback();
      } else if (res?.blocked) {
        toast('Seller API 权限被停用：' + (res.error || ''));
        await checkPermissions();
      } else {
        toast('同步失败：' + (res?.error || ''));
      }
    } finally {
      setSyncing(false);
    }
  };

  useEffect(() => {
    loadShops();
  }, [loadShops]);

  useEffect(() => {
    loadDrafts();
  }, [loadDrafts]);

  useEffect(() => {
    loadFeedback();
  }, [loadFeedback]);

  useEffect(() => {
    checkPermissions();
  }, [checkPermissions]);

  const toggleSelect = (id) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (selected.size === drafts.length) {
      setSelected(new Set());
    } else {
      setSelected(new Set(drafts.map((d) => d.id)));
    }
  };

  const handleSubmit = async (id) => {
    const res = await api.submitDraft(id);
    if (res?.ok) {
      toast('提交成功');
    } else {
      toast('提交失败：' + (res?.error || ''));
    }
    loadDrafts();
  };

  const handleRetry = async (id) => {
    const res = await api.retryDraft(id);
    if (res?.ok) {
      toast('重试提交成功');
    } else {
      toast('重试失败：' + (res?.error || ''));
    }
    loadDrafts();
  };

  // 单条与批量删除共用：真实调用后端，失败给出明确提示，成功才刷新列表。
  const runDelete = async (ids) => {
    if (deleting) return;
    setDeleting(true);
    try {
      const res = ids.length === 1
        ? await api.deleteDraft(ids[0])
        : await api.deleteDraftsBatch(ids);
      if (res?.ok) {
        toast(`已删除 ${res.deleted ?? ids.length} 个草稿`);
        await loadDrafts();
      } else {
        toast('删除失败：' + (res?.error || '未知错误'));
      }
    } catch (e) {
      toast('删除失败：' + (e?.message || e));
    } finally {
      setDeleting(false);
    }
  };

  const handleDelete = (id) => {
    setConfirm({
      title: '删除草稿',
      content: '确定删除该上架草稿？仅删除本地草稿及其变体（SKU），不会删除采集商品，也不会下架 Ozon 上已上架的商品。',
      onOk: async () => {
        setConfirm(null);
        await runDelete([id]);
      },
    });
  };

  const handleBatchDelete = () => {
    const ids = Array.from(selected);
    if (!ids.length) return toast('请先选择草稿');
    setConfirm({
      title: '批量删除草稿',
      content: `确定删除选中的 ${ids.length} 个上架草稿？仅删除本地草稿及其变体（SKU），不影响采集商品和 Ozon 上已上架的商品。`,
      onOk: async () => {
        setConfirm(null);
        await runDelete(ids);
      },
    });
  };

  // 批量与单行下载共用。桌面端由后端把 xlsx 写到下载目录，
  // 这里只负责把「保存到哪 / 为什么失败」明确反馈给用户。
  const handleExport = async (ids, detail = false) => {
    const list = Array.isArray(ids) ? ids : [];
    if (!list.length) return toast('请先选择草稿');
    if (exporting) return;
    setExporting(true);
    const label = detail ? '采集明细' : '文件';
    try {
      const res = detail
        ? await api.exportDraftDetailXlsx(list)
        : await api.exportDraftsXlsx(list, exportType);
      if (res?.savedPath) {
        toast(label + '已保存到：' + res.savedPath);
      } else {
        // 后端写盘失败 / 未带响应头：文件已生成但位置不确定，不谎报成功
        toast(label + '已生成，但未确认保存位置，请检查下载目录');
      }
    } catch (e) {
      const msg = String(e?.message || e);
      // api 层抛出的错误已带「下载失败：」前缀，避免拼出「下载失败：下载失败：…」
      toast(msg.startsWith('下载失败') ? msg : '下载失败：' + msg);
    } finally {
      setExporting(false);
    }
  };

  const handleBatchSubmit = async () => {
    const ids = Array.from(selected);
    if (!ids.length) return toast('请先选择草稿');
    setConfirm({
      title: '批量提交',
      content: `确定批量提交 ${ids.length} 个草稿到 Ozon？`,
      onOk: async () => {
        setConfirm(null);
        const res = await api.submitDraftsBatch(ids);
        if (res?.ok) {
          toast(`批量提交完成：成功 ${res.success || 0}，失败 ${res.fail || 0}`);
        } else {
          toast('批量提交失败：' + (res?.error || ''));
        }
        loadDrafts();
      },
    });
  };

  // run 是否跑完（与 ProductEditor.isOptimizeRunFinished 对齐）。
  const isRunFinished = (stages) =>
    !!stages && Object.values(stages).every((s) => ['success', 'partial', 'failed'].includes(s?.status));

  // 同步轮询单个 run 直到完成，返回最终 stages（超时返回 null）。
  const waitOptimizeDoneBatch = async (runId, maxMs = 180000) => {
    const start = Date.now();
    while (Date.now() - start < maxMs) {
      try {
        const res = await api.getOptimizeRun(runId);
        if (res?.ok && res.run) {
          const stages = res.run.stages || {};
          if (isRunFinished(stages)) return stages;
        }
      } catch (e) {
        console.warn('[ListingDrafts] 等待优化完成失败', e);
      }
      // eslint-disable-next-line no-await-in-loop
      await new Promise((r) => setTimeout(r, 4000));
    }
    return null;
  };

  // 批量 AI 优化（⑤⑥ 含在内）：并发发起每个草稿的 6 段优化，轮询聚合 publish_readiness。
  const handleBatchOptimize = async () => {
    const sel = filteredDrafts.filter((d) => selected.has(d.id));
    if (!sel.length) return toast('请先选择草稿');
    setOptimizing(true);
    setBatchReadiness(null);
    setBatchPublishResult(null);
    try {
      const runs = await Promise.all(
        sel.map(async (d) => {
          try {
            const res = await api.listingOptimize(d.product_id, d.id, d.shop_id);
            return { draftId: d.id, runId: res?.run_id || null, error: res?.ok ? null : res?.error || '发起失败' };
          } catch (e) {
            return { draftId: d.id, runId: null, error: String(e?.message || e) };
          }
        })
      );
      const results = await Promise.all(
        runs.map(async (r) => {
          if (!r.runId) {
            return { draft_id: r.draftId, ok: false, publish_readiness: { ok: false }, error: r.error };
          }
          const stages = await waitOptimizeDoneBatch(r.runId);
          const readiness = stages?.validate?.output?.publish_readiness || { ok: false };
          return { draft_id: r.draftId, ok: !!readiness.ok, publish_readiness: readiness };
        })
      );
      const passed = results.filter((r) => r.ok).length;
      const blocked = results.length - passed;
      setBatchReadiness({ total: results.length, passed, blocked, results });
    } finally {
      setOptimizing(false);
    }
  };

  // 批量一键补全并发布：后端对每个草稿跑 ⑤⑥，仅通过校验者走单次 import_products_v3。
  const handleBatchPublish = async () => {
    const ids = Array.from(selected);
    if (!ids.length) return toast('请先选择草稿');
    const sid = shopId
      ? Number(shopId)
      : filteredDrafts.find((d) => selected.has(d.id))?.shop_id || 0;
    setConfirm({
      title: '一键补全并发布',
      content: `确定对选中的 ${ids.length} 个草稿执行 AI 补全（⑤⑥）并发布到 Ozon？仅通过校验的草稿会被上报。`,
      onOk: async () => {
        setConfirm(null);
        setBatchPublishing(true);
        try {
          const res = await api.batchCompleteAndPublish(ids, sid);
          setBatchPublishResult(res);
          if (res?.ok) {
            toast(`发布完成：成功 ${res.success || 0}，失败 ${res.fail || 0}，通过 ${res.passed || 0}，拦截 ${res.blocked_count || 0}`);
          } else if (res?.has_blocked) {
            toast(`部分草稿未通过校验被拦截：${res.blocked_count || 0} 个`);
          } else {
            toast('发布失败：' + (res?.error || ''));
          }
          loadDrafts();
        } finally {
          setBatchPublishing(false);
        }
      },
    });
  };

  const filteredDrafts = useMemo(() => {
    return drafts.map((d) => ({
      ...d,
      _shopName: shops.find((s) => s.id === d.shop_id)?.name || `店铺#${d.shop_id || ''}`,
      _images: safeJsonArray(d.images),
    }));
  }, [drafts, shops]);

  return (
    <div className="listing-drafts-page list-page">
      <div className="drafts-header page-header">
        <button className="btn ghost" onClick={onBack}><Icon name="arrowLeft" size={16} /> 返回采集箱</button>
        <h2 className="page-title">上架草稿</h2>
      </div>

      <div className="drafts-toolbar page-filter">
        <div className="filter-row">
          <div className="filter-group">
            <select value={shopId} onChange={(e) => setShopId(e.target.value)}>
              <option value="">全部店铺</option>
              {shops.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          </div>
          <div className="filter-group">
            <select value={status} onChange={(e) => setStatus(e.target.value)}>
              {STATUS_OPTIONS.map((o) => (
                <option key={o.value} value={o.value}>
                  {o.label}
                </option>
              ))}
            </select>
          </div>
          <button className="btn" onClick={loadDrafts} disabled={loading}>
            {loading ? '刷新中…' : '刷新'}
          </button>
        </div>
        <div className="filter-actions">
          <button
            className="btn"
            onClick={handleBatchOptimize}
            disabled={selected.size === 0 || optimizing}
          >
            {optimizing ? '优化中…' : `AI 优化选中 (${selected.size})`}
          </button>
          <button
            className="btn primary"
            onClick={handleBatchPublish}
            disabled={selected.size === 0 || batchPublishing}
          >
            {batchPublishing ? '发布中…' : `一键发布·已校验 (${selected.size})`}
          </button>
          <button
            className="btn"
            onClick={handleBatchSubmit}
            disabled={selected.size === 0}
          >
            批量提交（原）
          </button>
          <div className="filter-group" title="Ozon 模板「类型*」的合法下拉值；不选则该列留空">
            <select value={exportType} onChange={(e) => setExportType(e.target.value)}>
              <option value="">类型*（不指定）</option>
              {typeOptions.map((t) => (
                <option key={t} value={t}>{t}</option>
              ))}
            </select>
          </div>
          <button
            className="btn"
            onClick={() => handleExport(Array.from(selected))}
            disabled={selected.size === 0 || exporting}
          >
            {exporting ? '导出中…' : `下载选中 (${selected.size})`}
          </button>
          <button
            className="btn"
            onClick={() => handleExport(Array.from(selected), true)}
            disabled={selected.size === 0 || exporting}
            title="逐 SKU 导出划线价 / 黑标价 / 实际售价 / 变体维度 / 长宽高 / 重量"
          >
            {exporting ? '导出中…' : `采集明细 (${selected.size})`}
          </button>
          <button
            className="btn danger"
            onClick={handleBatchDelete}
            disabled={selected.size === 0 || deleting}
          >
            删除选中 ({selected.size})
          </button>
          <button className="btn" onClick={handleSyncFeedback} disabled={syncing}>
            {syncing ? '同步中…' : '同步 Ozon 反馈'}
          </button>
          <button
            className="btn"
            onClick={() => setShowWarehouse(true)}
            disabled={selected.size === 0}
          >
            配置仓库 ({selected.size})
          </button>
          <button className="btn" onClick={() => setShowCarriage(true)}>
            OGL 发运单
          </button>
          <button className="btn" onClick={checkPermissions}>检查 API 权限</button>
        </div>
      </div>

      {batchReadiness && (
        <div className={`pe-readiness-panel ${batchReadiness.blocked > 0 ? 'pe-readiness-blocked' : 'pe-readiness-review'}`}>
          <div className="pe-readiness-title">
            批量校验结果：共 {batchReadiness.total} 个，通过 {batchReadiness.passed} 个，被拦截 {batchReadiness.blocked} 个
          </div>
          {batchReadiness.blocked > 0 && (
            <ul className="pe-readiness-list">
              {batchReadiness.results.filter((r) => !r.ok).map((r) => (
                <li key={r.draft_id}>
                  <b>草稿#{r.draft_id}</b>
                  {r.publish_readiness?.missing_required?.length > 0 && (
                    <span> 缺失必填：{r.publish_readiness.missing_required.join('、')}</span>
                  )}
                  {r.publish_readiness?.missing_important?.length > 0 && (
                    <span> 缺失重要：{r.publish_readiness.missing_important.join('、')}</span>
                  )}
                  {r.error && <span> 错误：{r.error}</span>}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {batchPublishResult && (
        <div className={`pe-readiness-panel ${batchPublishResult.ok ? 'pe-readiness-ok' : 'pe-readiness-blocked'}`}>
          <div className="pe-readiness-title">
            发布结果：成功 {batchPublishResult.success || 0}，失败 {batchPublishResult.fail || 0}
            {batchPublishResult.blocked_count > 0 && `，被拦截 ${batchPublishResult.blocked_count}`}
          </div>
          {batchPublishResult.task_ids?.length > 0 && (
            <div className="muted">任务 ID：{batchPublishResult.task_ids.join('、')}</div>
          )}
        </div>
      )}

      {permission?.blocked && (
        <div className="pe-readiness-panel pe-readiness-blocked">
          <div className="pe-readiness-title">Ozon Seller API 当前不可用（403 code 7）</div>
          <div className="muted" style={{ fontSize: 12 }}>{permission.hint}</div>
        </div>
      )}

      <div className="card">
        {filteredDrafts.length === 0 ? (
          <div className="empty">暂无草稿，请先在采集箱点击「编辑/上架准备」生成草稿。</div>
        ) : (
          <div className="table-wrap">
            <table className="collection-table">
              <thead>
                <tr>
                  <th>
                    <input
                      type="checkbox"
                      checked={selected.size > 0 && selected.size === drafts.length}
                      onChange={toggleSelectAll}
                    />
                  </th>
                  <th>商品图片</th>
                  <th>标题 / offer_id</th>
                  <th>店铺</th>
                  <th>价格</th>
                  <th>类目 / 类型</th>
                  <th>状态</th>
                  <th>错误信息</th>
                  <th>Ozon 反馈</th>
                  <th>评级 / 价格指数</th>
                  <th>更新时间</th>
                  <th className="th-actions">操作</th>
                </tr>
              </thead>
              <tbody>
                {filteredDrafts.map((d) => (
                  <tr key={d.id}>
                    <td>
                      <input
                        type="checkbox"
                        checked={selected.has(d.id)}
                        onChange={() => toggleSelect(d.id)}
                      />
                    </td>
                    <td>
                      <div
                        className="thumb thumb-clickable"
                        onClick={() => d._images[0] && setPreviewImage(d._images[0])}
                      >
                        {d._images[0] ? (
                          <SafeImage src={d._images[0]} alt="" />
                        ) : (
                          '图'
                        )}
                      </div>
                    </td>
                    <td>
                      <div className="draft-title" title={d.name || ''}>{d.name || '未命名'}</div>
                      <div className="muted">{d.offer_id}</div>
                    </td>
                    <td>{d._shopName}</td>
                    <td className="num">
                      {d.price ? `${currencySymbol(d.currency_code)}${Number(d.price).toFixed(2)}` : '—'}
                    </td>
                    <td>
                      <div>{d.description_category_id || '—'}</div>
                      <div className="muted">{d.type_id || '—'}</div>
                    </td>
                    <td>
                      <span className={`badge ${d.status || 'pending'}`}>
                        {STATUS_LABEL[d.status] || d.status}
                      </span>
                    </td>
                    <td className="error-cell" title={d.error_message}>
                      {d.error_message || '—'}
                    </td>
                    <td>
                      {!feedbackMap[d.offer_id] ? (
                        <span className="muted">未同步</span>
                      ) : (
                        <button
                          className="btn sm ghost"
                          onClick={() => setDetailOffer(feedbackMap[d.offer_id])}
                        >
                          {feedbackMap[d.offer_id].status_state || feedbackMap[d.offer_id].visibility || '已同步'}
                          {feedbackMap[d.offer_id].defect_count > 0
                            ? ` · 缺陷 ${feedbackMap[d.offer_id].defect_count}` : ''}
                        </button>
                      )}
                    </td>
                    <td>
                      {!feedbackMap[d.offer_id] ? '—' : (
                        <div>
                          <div>
                            {feedbackMap[d.offer_id].content_rating == null
                              ? '计算中'
                              : `${Number(feedbackMap[d.offer_id].content_rating).toFixed(1)} 分`}
                          </div>
                          <div className="muted">
                            {feedbackMap[d.offer_id].price_index_color || '—'}
                            {feedbackMap[d.offer_id].competitor_min_price
                              ? ` · 竞品 ${feedbackMap[d.offer_id].competitor_min_price}` : ''}
                          </div>
                        </div>
                      )}
                    </td>
                    <td>{d.updated_at ? d.updated_at.slice(0, 16) : '—'}</td>
                    <td>
                      {/* 操作栏全部图标化，与采集箱保持一致的视觉语言，悬停显示 title */}
                      <div className="collection-actions">
                        <button
                          className="icon-btn ghost"
                          onClick={() => handleExport([d.id])}
                          disabled={exporting}
                          title={exporting ? '导出中…' : '下载'}
                          aria-label="下载"
                        >
                          <Icon name="download" size={15} />
                        </button>
                        <button
                          className="icon-btn ghost"
                          onClick={() => handleExport([d.id], true)}
                          disabled={exporting}
                          title="明细：逐 SKU 导出三价 / 变体维度 / 长宽高 / 重量"
                          aria-label="明细"
                        >
                          <Icon name="file-text" size={15} />
                        </button>
                        <button
                          className="icon-btn ghost"
                          onClick={() =>
                            onEditDraft?.({
                              productId: d.product_id,
                              draftId: d.id,
                              shopId: d.shop_id,
                            })
                          }
                          title="编辑"
                          aria-label="编辑"
                        >
                          <Icon name="edit-2" size={15} />
                        </button>
                        <button
                          className="icon-btn primary"
                          onClick={() => handleSubmit(d.id)}
                          disabled={d.status === 'success' || d.status === 'importing'}
                          title="提交"
                          aria-label="提交"
                        >
                          <Icon name="send" size={15} />
                        </button>
                        {d.status === 'error' && (
                          <button
                            className="icon-btn ghost"
                            onClick={() => handleRetry(d.id)}
                            title="重试"
                            aria-label="重试"
                          >
                            <Icon name="rotate-ccw" size={15} />
                          </button>
                        )}
                        <button
                          className="icon-btn danger"
                          onClick={() => handleDelete(d.id)}
                          disabled={deleting}
                          title="删除"
                          aria-label="删除"
                        >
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

      {confirm && (
        <Modal
          open
          title={confirm.title}
          onClose={() => setConfirm(null)}
          footer={
            <>
              <button className="btn ghost" onClick={() => setConfirm(null)}>
                取消
              </button>
              <button className="btn primary" onClick={confirm.onOk}>
                确定
              </button>
            </>
          }
        >
          {confirm.content}
        </Modal>
      )}

      {previewImage && (
        <Modal open title="图片预览" onClose={() => setPreviewImage(null)}>
          <SafeImage src={previewImage} alt="" style={{ maxWidth: '100%', maxHeight: '70vh' }} />
        </Modal>
      )}

      {detailOffer && (
        <OzonFeedbackDetail row={detailOffer} onClose={() => setDetailOffer(null)} />
      )}

      {showWarehouse && (
        <OzonWarehouseModal
          shopId={shopId ? Number(shopId) : 0}
          offers={filteredDrafts.filter((d) => selected.has(d.id))}
          onClose={() => setShowWarehouse(false)}
          onDone={loadFeedback}
        />
      )}

      {showCarriage && (
        <OzonCarriageModal
          shopId={shopId ? Number(shopId) : 0}
          onClose={() => setShowCarriage(false)}
        />
      )}
    </div>
  );
}

function safeJsonArray(v) {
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
