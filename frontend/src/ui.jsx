import { createContext, useContext, useState, useEffect, useRef, useCallback } from 'react';
import { proxyImg } from './api.js';

export function money(n, d = 2) {
  if (n == null || isNaN(n)) return '-';
  return Number(n).toLocaleString('zh-CN', {
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  });
}
export function moneyRub(n, d = 2) {
  if (n == null || isNaN(n)) return '-';
  return `₽${Number(n).toLocaleString('zh-CN', {
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  })}`;
}
export function moneyCny(n, d = 2) {
  if (n == null || isNaN(n)) return '-';
  return `¥${Number(n).toLocaleString('zh-CN', {
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  })}`;
}
export function moneyBoth(rub, rate, d = 2) {
  if (rub == null || isNaN(rub)) return '-';
  if (!rate || rate <= 0) return moneyRub(rub, d);
  const cny = rub * rate;
  return (
    <>
      {moneyRub(rub, d)}
      <br />
      {moneyCny(cny, d)}
    </>
  );
}

export function moneyBoth2(cny, rate,profit_margin, d = 2) {
  if (cny == null || isNaN(cny)) return '-';
  if (!rate || rate <= 0) return moneyCny(cny, d);
  const rub = cny / rate;
  const profit=cny * profit_margin
  return (
    <>
      {moneyRub(rub, d)}
      <br />
       {moneyCny(cny, d)}
       <br />
       {moneyCny(profit, d)}
    </>
  );
}
export function pct(n) {
  if (n == null || isNaN(n)) return '-';
  return `${Math.round(Number(n) * 100)}%`;
}

const STATUS_LABEL = {
  idle: '空闲',
  running: '采集中',
  done: '已完成',
  stopped: '已停止',
  pending: '待上架',
  listed: '已上架',
  archived: '已归档',
};

export function Badge({ status }) {
  const cls = ['idle', 'running', 'done', 'stopped', 'pending', 'listed', 'archived'].includes(status)
    ? status
    : 'idle';
  return <span className={`badge ${cls}`}>{STATUS_LABEL[status] || status}</span>;
}

export function Modal({ open, title, onClose, children, footer }) {
  if (!open) return null;
  return (
    <div
      className="modal-mask open"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal">
        <div className="m-head">{title}</div>
        <div className="m-body">{children}</div>
        {footer && <div className="m-foot">{footer}</div>}
      </div>
    </div>
  );
}

export function Drawer({ open, title, onClose, children, width }) {
  if (!open) return null;
  return (
    <>
      <div className="drawer-mask open" onClick={onClose} />
      <div className="drawer open" style={width ? { width, maxWidth: '95vw' } : undefined}>
        <div className="d-head">
          <strong style={{ fontSize: 15 }}>{title}</strong>
          <button
            className="btn ghost sm"
            style={{ marginLeft: 'auto' }}
            onClick={onClose}
          >
            关闭
          </button>
        </div>
        <div className="d-body">{children}</div>
      </div>
    </>
  );
}

const ToastCtx = createContext(() => {});
export function ToastProvider({ children }) {
  const [msg, setMsg] = useState('');
  const [show, setShow] = useState(false);
  // useCallback 保持 toast 引用稳定：setMsg/setShow 是稳定的 setState 函数，
  // 空依赖确保 ToastProvider 每次重渲染时 toast 身份不变，避免把 toast 放进
  // 依赖数组的 useCallback/useEffect（如 ProductEditor 的 loadData）被无谓重建/重跑。
  const toast = useCallback((m) => {
    setMsg(m);
    setShow(true);
    setTimeout(() => setShow(false), 2600);
  }, []);
  return (
    <ToastCtx.Provider value={toast}>
      {children}
      <div className={`toast ${show ? 'show' : ''}`}>{msg}</div>
    </ToastCtx.Provider>
  );
}
export const useToast = () => useContext(ToastCtx);

/**
 * 安全图片组件：统一处理图片加载失败、外链代理与占位显示。
 *
 * 加载策略：
 * 1. 先使用 proxyImg 生成的同源代理地址（规避 APP WebView 外链限制）；
 * 2. 若代理失败（onError），尝试直接使用原始外链地址加载；
 * 3. 若原始地址也失败，显示占位符（默认文字或传入 fallback）。
 *
 * 该组件同时用于商品列表、1688 货源抽屉、详情弹窗与图片预览，
 * 确保打包后的 APP 在桌面 / 移动端 WebView 中均能稳定展示图片。
 */
export function SafeImage({
  src,
  alt = '',
  className = '',
  fallback = null,
  placeholderText = '图',
  loading = 'lazy',
  onClick,
  title,
}) {
  const [currentSrc, setCurrentSrc] = useState(() => proxyImg(src));
  const [failed, setFailed] = useState(false);
  const imgRef = useRef(null);

  // src 变化时重置状态并重新生成代理地址
  useEffect(() => {
    setCurrentSrc(proxyImg(src));
    setFailed(false);
  }, [src]);

  if (!src) {
    return (
      <span className={`thumb-placeholder ${className}`} title={title}>
        {fallback || placeholderText}
      </span>
    );
  }

  const handleError = () => {
    if (failed) return;
    // 代理失败后，尝试直接加载原始地址（部分 WebView 对同域代理响应处理异常时可能成功）
    const raw = typeof src === 'string' ? src.trim() : '';
    if (currentSrc !== raw && raw) {
      console.warn('[SafeImage] 代理加载失败，尝试原始地址:', raw);
      setCurrentSrc(raw);
    } else {
      console.warn('[SafeImage] 原始地址也失败:', raw);
      setFailed(true);
    }
  };

  return (
    <>
      {!failed ? (
        <img
          ref={imgRef}
          src={currentSrc}
          alt={alt}
          className={className}
          loading={loading}
          onError={handleError}
          onClick={onClick}
          title={title}
          style={onClick ? { cursor: 'pointer' } : undefined}
        />
      ) : (
        <span className={`thumb-placeholder ${className}`} title={title}>
          {fallback || placeholderText}
        </span>
      )}
    </>
  );
}

