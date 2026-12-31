/**
 * 蓝海评分徽章：显示 S/A/B/C 与分数；点击展开 5 维得分进度条、权重与中文理由。
 * 人工捞回商品叠加「人工捞回」标识与理由。
 *
 * 严格 TypeScript：零 any、零非空断言；仅展示后端下发数据，不做任何评分计算（ADR-0006）。
 */
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import type { BlueOceanDetailDto } from '../../contracts/selection';

interface DetailPos {
  left: number;
  top: number;
}

const DETAIL_WIDTH = 280;
const DETAIL_GAP = 6;

/** 当前已展开弹窗的关闭回调，保证同一时刻仅有一个蓝海评分弹窗可见。 */
let activeClose: (() => void) | null = null;

export interface BlueOceanBadgeProps {
  score?: number | string | null;
  grade?: string;
  detail?: BlueOceanDetailDto | null;
  loading?: boolean;
  error?: string;
  /** 点击查看更详细评分（由父级异步加载后回传 detail） */
  onLoadDetail?: () => void;
  isManualOverride?: boolean;
  overrideReason?: string;
}

const GRADE_COLOR: Record<string, string> = {
  S: '#22c55e',
  A: '#3b82f6',
  B: '#f59e0b',
  C: '#ef4444',
};

const DIMENSION_LABELS: Record<string, string> = {
  demand: '需求热度',
  price_space: '价格空间',
  competition: '竞争健康',
  fulfillment: '履约友好',
  risk_health: '售后经营',
};

function parseScore(value: number | string | null | undefined): number {
  if (value === null || value === undefined || value === '') return Number.NaN;
  return Number(value);
}

export default function BlueOceanBadge({
  score,
  grade = '',
  detail = null,
  loading = false,
  error = '',
  onLoadDetail,
  isManualOverride = false,
  overrideReason = '',
}: BlueOceanBadgeProps) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<DetailPos>({ left: 0, top: 0 });
  const badgeRef = useRef<HTMLButtonElement>(null);
  const detailRef = useRef<HTMLSpanElement>(null);
  const closeSelf = useCallback(() => setOpen(false), []);

  useEffect(() => {
    if (!open) return;
    const prevClose = activeClose;
    activeClose = closeSelf;
    prevClose?.();
    const closeOnScroll = () => closeSelf();
    window.addEventListener('scroll', closeOnScroll, true);
    window.addEventListener('resize', closeOnScroll);
    return () => {
      if (activeClose === closeSelf) activeClose = null;
      window.removeEventListener('scroll', closeOnScroll, true);
      window.removeEventListener('resize', closeOnScroll);
    };
  }, [open, closeSelf]);

  // 弹窗内容不设高度上限，按真实高度定位：始终在徽章左侧，
  // 底部空间不足时向上展开，并夹在可视区内，避免任何滚动条或裁切。
  useLayoutEffect(() => {
    if (!open) return;
    const badge = badgeRef.current;
    const detailEl = detailRef.current;
    if (!badge || !detailEl) return;
    const updatePos = () => {
      const rect = badge.getBoundingClientRect();
      const height = detailEl.getBoundingClientRect().height;
      const wrap = badge.closest('.table-wrap')?.getBoundingClientRect();
      const topBound = Math.max(wrap?.top ?? 0, 0);
      const bottomBound = Math.min(wrap?.bottom ?? window.innerHeight, window.innerHeight);
      const spaceBelow = bottomBound - rect.bottom;
      const spaceAbove = rect.top - topBound;
      const up = spaceBelow < height && spaceAbove > spaceBelow;
      const idealTop = up ? rect.bottom - height : rect.top;
      const left = Math.max(8, rect.left - DETAIL_WIDTH - DETAIL_GAP);
      const top = Math.max(8, Math.min(idealTop, bottomBound - height));
      setPos((prev) => (prev.left === left && prev.top === top ? prev : { left, top }));
    };
    updatePos();
    const observer = new ResizeObserver(updatePos);
    observer.observe(detailEl);
    return () => observer.disconnect();
  }, [open]);

  const numericScore = parseScore(score);

  if (!Number.isFinite(numericScore)) {
    return (
      <span className="blue-ocean-badge-wrap">
        <span className="blue-ocean-badge blue-ocean-badge--empty">—</span>
        {isManualOverride ? (
          <span className="blue-ocean-manual" title={overrideReason}>
            人工捞回
          </span>
        ) : null}
      </span>
    );
  }

  const toggle = () => {
    if (open) {
      closeSelf();
      return;
    }
    setOpen(true);
    if (!detail) onLoadDetail?.();
  };

  return (
    <span className="blue-ocean-badge-wrap">
      <button
        ref={badgeRef}
        type="button"
        className="blue-ocean-badge"
        style={{ color: GRADE_COLOR[grade] ?? '#a1a1aa' }}
        onClick={toggle}
        aria-expanded={open}
      >
        {grade ? <strong>{grade}</strong> : null}
        {numericScore.toFixed(0)}
      </button>
      {isManualOverride ? (
        <span className="blue-ocean-manual" title={overrideReason}>
          人工捞回
        </span>
      ) : null}
      {open
        ? createPortal(
            <span ref={detailRef} className="blue-ocean-detail" style={pos}>
              {error ? (
                <span className="blue-ocean-reason" style={{ color: '#f87171' }}>
                  {error}
                </span>
              ) : loading ? (
                <span className="blue-ocean-reason">评分明细加载中…</span>
              ) : detail ? (
                <>
                  {detail.dimensions.map((dimension) => (
                    <span key={dimension.name} className="blue-ocean-dim">
                      <span className="blue-ocean-dim-head">
                        <b>{DIMENSION_LABELS[dimension.name] ?? dimension.name}</b>
                        <span>
                          {Number(dimension.score).toFixed(0)} / 权重{' '}
                          {(Number(dimension.weight) * 100).toFixed(0)}%
                        </span>
                      </span>
                      <span className="blue-ocean-track">
                        <span
                          className="blue-ocean-fill"
                          style={{
                            width: `${Math.max(0, Math.min(100, Number(dimension.score)))}%`,
                          }}
                        />
                      </span>
                      <span className="blue-ocean-reason">{dimension.reason}</span>
                    </span>
                  ))}
                  {detail.penalties && detail.penalties.length > 0 ? (
                    <span className="blue-ocean-penalties">
                      <b>风险梯度扣分</b>
                      {detail.penalties.map((penalty) => (
                        <span
                          key={`${penalty.dimension}-${penalty.code}`}
                          className="blue-ocean-reason"
                        >
                          {`· ${DIMENSION_LABELS[penalty.dimension] ?? penalty.dimension} -${penalty.points}：${penalty.reason}`}
                        </span>
                      ))}
                    </span>
                  ) : null}
                </>
              ) : (
                <span className="blue-ocean-reason">暂无评分维度明细</span>
              )}
            </span>,
            document.body,
          )
        : null}
    </span>
  );
}
