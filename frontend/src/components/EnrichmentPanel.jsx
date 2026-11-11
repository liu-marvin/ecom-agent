import React, { useState, useEffect, useRef } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import Icon from './Icon.jsx';
import { api, openExternal } from '../api.js';
import { useToast } from '../ui.jsx';

const STATUS_LABEL = {
  pending: '待采集',
  running: '采集中',
  completed: '已完成',
  failed: '失败',
  stopped: '已停止',
};

const STATUS_COLOR = {
  pending: '#8a8a8a',
  running: '#2f80ed',
  completed: '#27ae60',
  failed: '#eb5757',
  stopped: '#f2994a',
};

const STAGE_LABEL = {
  init: '初始化',
  fetch_detail: '抓取商品图 / 描述',
  fetch_reviews: '抓取评论',
  saving: '保存中',
  done: '完成',
};

/**
 * 素材增强面板：挂载后每 3 秒轮询一次后端 enrichment-jobs 摘要，
 * 展示状态 / 阶段 / 进度 / 概览，并提供「重新采集」「停止」操作。
 *
 * 状态字符串契约（与后端严格一致，禁止拼写漂移）：
 * status ∈ {pending,running,completed,failed,stopped}
 * stage  ∈ {init,fetch_detail,fetch_reviews,saving,done}
 * progress 为 0–100 实数。
 */
export default function EnrichmentPanel({ productId }) {
  const [data, setData] = useState(null);
  const [busy, setBusy] = useState(false);
  const timerRef = useRef(null);
  const toast = useToast();

  const load = async () => {
    if (!productId) return;
    try {
      const res = await api.getEnrichmentJobs(productId);
      setData(res);
    } catch (e) {
      // 轮询失败不阻断界面，静默重试
      console.warn('[EnrichmentPanel] 轮询失败', e);
    }
  };

  useEffect(() => {
    load();
    timerRef.current = setInterval(load, 3000);
    return () => {
      if (timerRef.current) clearInterval(timerRef.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [productId]);

  const job = data?.job || null;
  const status = job?.status || null;
  const progress = job?.progress ?? 0;

  const showRetry =
    status === 'completed' || status === 'failed' || status === 'stopped';
  const showStop = status === 'running';

  const handleRetry = async () => {
    if (!job?.id || busy) return;
    setBusy(true);
    try {
      const res = await api.retryEnrichment(job.id);
      if (res?.ok) {
        toast?.success?.('重新采集已启动');
      } else {
        toast?.error?.(res?.error || '重新采集启动失败');
      }
      await load();
    } catch (e) {
      console.warn('[EnrichmentPanel] 重新采集失败', e);
      toast?.error?.('重新采集请求失败，请稍后重试');
    } finally {
      setBusy(false);
    }
  };

  const handleStop = async () => {
    if (!job?.id || busy) return;
    setBusy(true);
    try {
      await api.stopEnrichment(job.id);
      await load();
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="enr-panel">
      <div className="enr-head">
        <strong>素材增强（Ozon 详情 / 评论采集）</strong>
        {status && (
          <span
            className="enr-chip"
            style={{ background: STATUS_COLOR[status] || '#8a8a8a' }}
          >
            {STATUS_LABEL[status] || status}
          </span>
        )}
      </div>

      {!job && (
        <div className="enr-empty">
          暂无采集任务（利润核价通过后将自动触发）
        </div>
      )}

      {job && (
        <>
          <div className="enr-stage">
            {STAGE_LABEL[job.stage] || job.stage || '—'}
          </div>

          <div className="enr-progress">
            <div
              className="enr-progress-bar"
              style={{
                width: `${Math.max(0, Math.min(100, progress))}%`,
                background: STATUS_COLOR[status] || '#2f80ed',
              }}
            />
          </div>
          <div className="enr-progress-num">{Math.round(progress)}%</div>

          <div className="enr-stats">
            <div className="enr-stat">
              <span>图片</span>
              <b>{job.image_count ?? 0}</b> 张
            </div>
            <div className="enr-stat">
              <span>视频</span>
              <b>{job.video_count ?? 0}</b> 条
            </div>
            <div className="enr-stat">
              <span>描述</span>
              <b>{job.has_description ? <Icon name="check" size={14} style={{ color: 'var(--success)' }} /> : <Icon name="x" size={14} style={{ color: 'var(--text-3)' }} />}</b>
            </div>
            <div className="enr-stat">
              <span>评论</span>
              <b>{job.review_count ?? 0}</b> 条
            </div>
            <div className="enr-stat">
              <span>评论视频</span>
              <b>{job.video_review_count ?? 0}</b> 条
            </div>
          </div>

          {job.description ? (
            <div className="enr-desc">
              <div className="enr-desc-head">
              <span>描述（Markdown）</span>
              <b>{job.has_description ? <Icon name="check" size={14} style={{ color: 'var(--success)' }} /> : <Icon name="x" size={14} style={{ color: 'var(--text-3)' }} />}</b>
            </div>
              <div className="enr-desc-md">
                {/* 默认不开启原始 HTML 渲染（不加 rehype-raw），防止 XSS */}
                <ReactMarkdown remarkPlugins={[remarkGfm]}>{job.description}</ReactMarkdown>
              </div>
            </div>
          ) : null}

          {data?.buckets?.length > 0 && (
            <div className="enr-buckets">
              {data.buckets.map((b) => (
                <span key={b.bucket} className="enr-bucket">
                  {b.bucket}: {b.count}
                </span>
              ))}
            </div>
          )}

          {/* 采集到的商品主视频（Ozon <video-player>） */}
          {Array.isArray(job.videos_json) && job.videos_json.length > 0 && (
            <div className="enr-videos">
              <div className="enr-videos-head">
                <span>采集视频</span>
                <b>{job.videos_json.length}</b> 条
              </div>
              <div className="enr-videos-list">
                {job.videos_json.map((url, idx) => (
                  <div key={url + idx} className="enr-video-item">
                    <video
                      src={url}
                      controls
                      preload="metadata"
                      muted
                      playsInline
                      className="enr-video-player"
                    />
                    <a
                      href={url}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="enr-video-link"
                      title={url}
                      onClick={(e) => { e.preventDefault(); openExternal(url); }}
                    >
                      打开原视频
                    </a>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* 完成态不渲染错误：旧数据的 last_error 可能是采集来源标记（detail=dom,reviews=...），非真实错误 */}
          {job.last_error && status !== 'completed' ? (
            <div className="enr-error">错误：{job.last_error}</div>
          ) : null}

          <div className="enr-actions">
            {showRetry && (
              <button className="btn" disabled={busy} onClick={handleRetry}>
                重新采集
              </button>
            )}
            {showStop && (
              <button className="btn danger" disabled={busy} onClick={handleStop}>
                停止
              </button>
            )}
          </div>
        </>
      )}
    </div>
  );
}
