/**
 * 拦截池漏斗弹窗：顶部漏斗可视化，下方筛选拦截列表（默认蓝海分降序 + 分页）与人工捞回表单。
 * 严格 TypeScript：零 any、零非空断言、无随意强转；所有数据与操作经强类型 client 调用后端。
 */
import { useCallback, useEffect, useState } from 'react';
import { openExternal } from '../../api.js';
import {
  getTaskFunnel,
  listTaskRejections,
  overrideRejection,
} from '../../clients/selectionClient';
import type { RejectionRecordDto, TaskFunnelSummaryDto } from '../../contracts/selection';
import Icon from '../Icon.jsx';

export interface RejectionsModalProps {
  open: boolean;
  taskId: number;
  taskName?: string;
  onClose: () => void;
  onOverridden?: () => void;
}

interface Filters {
  stage: string;
  reject_code: string;
  overridden: string;
  redesignOnly: boolean;
}

const EMPTY_FILTERS: Filters = {
  stage: '',
  reject_code: '',
  overridden: '',
  redesignOnly: false,
};
const PAGE_SIZE = 20;

function parseStageFilter(raw: string): 'pre_source' | 'post_source' | undefined {
  if (raw === 'pre_source' || raw === 'post_source') return raw;
  return undefined;
}

/** 商品详情页链接：优先拦截记录自带 URL，缺失时按平台商品 ID 兜底。 */
function resolveProductUrl(item: RejectionRecordDto): string {
  const direct = item.item_url.trim();
  if (direct) return direct;
  const id = item.item_id.trim();
  if (!id) return '';
  return `https://www.ozon.ru/product/${encodeURIComponent(id)}/`;
}

export default function RejectionsModal({
  open,
  taskId,
  taskName = '',
  onClose,
  onOverridden,
}: RejectionsModalProps) {
  const [funnel, setFunnel] = useState<TaskFunnelSummaryDto | null>(null);
  const [items, setItems] = useState<RejectionRecordDto[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [filters, setFilters] = useState<Filters>(EMPTY_FILTERS);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [reasonByItem, setReasonByItem] = useState<Record<number, string>>({});
  const [fetchSourcesByItem, setFetchSourcesByItem] = useState<Record<number, boolean>>({});
  const [busyId, setBusyId] = useState<number | null>(null);
  const [actionError, setActionError] = useState('');

  const load = useCallback(() => {
    setLoading(true);
    setError('');
    Promise.all([
      getTaskFunnel(taskId),
      listTaskRejections(taskId, {
        stage: parseStageFilter(filters.stage),
        reject_code: filters.reject_code.trim() || undefined,
        overridden: filters.overridden === '' ? undefined : filters.overridden === '1',
        redesign_only: filters.redesignOnly ? true : undefined,
        sort_by: 'blue_ocean_score',
        sort_order: 'desc',
        page,
        page_size: PAGE_SIZE,
      }),
    ])
      .then(([funnelResult, pageRes]) => {
        setFunnel(funnelResult);
        setItems(pageRes.items);
        setTotal(pageRes.total);
      })
      .catch((e: unknown) => {
        setError(e instanceof Error ? e.message : '拦截池加载失败');
      })
      .finally(() => setLoading(false));
  }, [taskId, filters, page]);

  useEffect(() => {
    if (open) load();
  }, [open, load]);

  useEffect(() => {
    if (!open) {
      setReasonByItem({});
      setFetchSourcesByItem({});
      setActionError('');
      setPage(1);
    }
  }, [open]);

  const updateFilter = (patch: Partial<Filters>) => {
    setFilters((prev) => ({ ...prev, ...patch }));
    setPage(1);
  };

  const handleOverride = async (item: RejectionRecordDto) => {
    const reason = (reasonByItem[item.id] ?? '').trim();
    if (!reason) {
      setActionError('人工捞回必须填写理由');
      return;
    }
    const fetchSources =
      item.stage === 'pre_source' ? (fetchSourcesByItem[item.id] ?? true) : false;
    setBusyId(item.id);
    setActionError('');
    try {
      await overrideRejection(item.id, { reason, fetch_sources: fetchSources });
      setReasonByItem((prev) => ({ ...prev, [item.id]: '' }));
      load();
      onOverridden?.();
    } catch (e: unknown) {
      setActionError(e instanceof Error ? e.message : '人工捞回失败');
    } finally {
      setBusyId(null);
    }
  };

  if (!open) return null;

  const totalPages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const funnelSteps: Array<[string, number | undefined]> = [
    ['采集', funnel?.seen],
    ['0销量丢弃', funnel?.zero_sales],
    ['搜前拦截', funnel?.pre_rejected],
    ['搜后拦截', funnel?.post_rejected],
    ['入库', funnel?.inserted],
    ['捞回', funnel?.overridden],
  ];

  return (
    <div className="rejection-modal-backdrop">
      <div className="rejection-modal" role="dialog" aria-modal="true" aria-label="拦截池漏斗">
        <div className="rejection-modal-head">
          <h3>拦截池漏斗 {taskName ? `· ${taskName}` : ''}</h3>
          <button
            type="button"
            className="rejection-modal-close"
            onClick={onClose}
            aria-label="关闭"
          >
            ×
          </button>
        </div>

        <div className="rejection-modal-body">
          <div className="rejection-funnel">
            {funnelSteps.map(([label, value], index) => (
              <span key={label} className="rejection-funnel-step">
                <b>{label}</b>
                <span>{value ?? '—'}</span>
                {index < funnelSteps.length - 1 ? <i>→</i> : null}
              </span>
            ))}
          </div>

          <div className="rejection-filters">
            <label>
              阶段
              <select
                value={filters.stage}
                onChange={(event) => updateFilter({ stage: event.target.value })}
              >
                <option value="">全部</option>
                <option value="pre_source">搜前拦截</option>
                <option value="post_source">搜后拦截</option>
              </select>
            </label>
            <label>
              拦截码
              <input
                value={filters.reject_code}
                placeholder="如 low_monthly_sales"
                onChange={(event) => updateFilter({ reject_code: event.target.value })}
              />
            </label>
            <label>
              捞回状态
              <select
                value={filters.overridden}
                onChange={(event) => updateFilter({ overridden: event.target.value })}
              >
                <option value="">全部</option>
                <option value="1">已捞回</option>
                <option value="0">未捞回</option>
              </select>
            </label>
            <label className="rejection-redesign-check">
              <input
                type="checkbox"
                checked={filters.redesignOnly}
                onChange={(event) => updateFilter({ redesignOnly: event.target.checked })}
              />
              仅看可改造高潜
            </label>
            <button type="button" onClick={load}>
              刷新
            </button>
          </div>

          {loading ? (
            <p className="rejection-hint">加载中…</p>
          ) : error ? (
            <p className="rejection-error" role="alert">
              {error}
            </p>
          ) : items.length === 0 ? (
            <p className="rejection-hint">当前筛选条件下暂无拦截记录</p>
          ) : (
            <ul className="rejection-list">
              {items.map((item) => (
                <li key={item.id} className="rejection-item">
                  <div className="rejection-item-main">
                    {(() => {
                      const url = resolveProductUrl(item);
                      const label = item.title || item.item_id;
                      return url ? (
                        <a
                          className="rejection-title-link"
                          href={url}
                          title={label}
                          onClick={(event) => {
                            event.preventDefault();
                            void openExternal(url);
                          }}
                        >
                          {label}
                        </a>
                      ) : (
                        <span className="rejection-title-link" title={label}>
                          {label}
                        </span>
                      );
                    })()}
                    <span className="rejection-meta">
                      {item.stage === 'pre_source' ? '搜前' : '搜后'} · {item.reject_code} · 蓝海{' '}
                      {item.blue_ocean_score ?? '—'}（{item.blue_ocean_grade || '—'}）· 月销{' '}
                      {item.monthly_sales}
                      {item.redesign_candidate ? (
                        <span className="rejection-redesign-tag"> · 可改造高潜</span>
                      ) : null}
                    </span>
                    <span className="rejection-reason">{item.reject_reason}</span>
                  </div>
                  {item.overridden ? (
                    <span className="rejection-overridden">已捞回：{item.override_reason}</span>
                  ) : (
                    <div className="rejection-override">
                      {item.stage === 'pre_source' ? (
                        <label className="rejection-fetch-check">
                          <input
                            type="checkbox"
                            checked={fetchSourcesByItem[item.id] ?? true}
                            onChange={(event) =>
                              setFetchSourcesByItem((prev) => ({
                                ...prev,
                                [item.id]: event.target.checked,
                              }))
                            }
                          />
                          自动找货源
                        </label>
                      ) : null}
                      <div className="rejection-override-row">
                        <input
                          type="text"
                          className="rejection-reason-input"
                          value={reasonByItem[item.id] ?? ''}
                          placeholder="输入捞回理由（必填）"
                          onChange={(event) =>
                            setReasonByItem((prev) => ({ ...prev, [item.id]: event.target.value }))
                          }
                          onKeyDown={(event) => {
                            if (event.key === 'Enter' && busyId === null) {
                              event.preventDefault();
                              void handleOverride(item);
                            }
                          }}
                        />
                        <button
                          type="button"
                          className="rejection-override-btn"
                          aria-label={busyId === item.id ? '捞回中' : '人工捞回'}
                          title={busyId === item.id ? '捞回中…' : '人工捞回'}
                          disabled={busyId !== null}
                          onClick={() => void handleOverride(item)}
                        >
                          <Icon name={busyId === item.id ? 'loader-2' : 'check'} size={15} />
                        </button>
                      </div>
                    </div>
                  )}
                </li>
              ))}
            </ul>
          )}

          {total > PAGE_SIZE ? (
            <div className="rejection-pagination">
              <button
                type="button"
                disabled={page <= 1 || loading}
                onClick={() => setPage((p) => Math.max(1, p - 1))}
              >
                上一页
              </button>
              <span>
                第 {page} / {totalPages} 页（共 {total} 条）
              </span>
              <button
                type="button"
                disabled={page >= totalPages || loading}
                onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
              >
                下一页
              </button>
            </div>
          ) : null}

          {actionError ? (
            <p className="rejection-error" role="alert">
              {actionError}
            </p>
          ) : null}
        </div>
      </div>
    </div>
  );
}
