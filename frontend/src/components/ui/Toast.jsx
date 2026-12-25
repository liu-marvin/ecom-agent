import { useState, useCallback, createContext, useContext, useEffect, useMemo } from 'react';
import { createPortal } from 'react-dom';
import { clsx } from 'clsx';
import { X, CheckCircle, AlertCircle, Info, AlertTriangle } from 'lucide-react';

const ToastContext = createContext(null);

function inferToastType(message, explicitType) {
  if (explicitType) return explicitType;
  const text = String(message || '');
  if (text.includes('失败') || text.includes('错误') || text.includes('异常') || text.includes('被拦截')) {
    return 'error';
  }
  if (text.includes('成功') || text.includes('已保存') || text.includes('已添加') || text.includes('已删除') || text.includes('已完成') || text.includes('已启动')) {
    return 'success';
  }
  return 'info';
}

export function ToastProvider({ children, position = 'top-right' }) {
  const [toasts, setToasts] = useState([]);

  const addToast = useCallback((item) => {
    const id = Math.random().toString(36).slice(2, 9);
    const resolvedType = inferToastType(item.message, item.type);
    const newToast = { id, ...item, type: resolvedType };
    setToasts((prev) => [...prev.slice(-4), newToast]);
    return id;
  }, []);

  const removeToast = useCallback((id) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  const toast = useCallback(
    (message, options = {}) => {
      return addToast({ message, ...options });
    },
    [addToast]
  );

  // 同时兼容函数调用 toast('...')、链式 toast.success('...') 与解构 { toast }
  // 注意：不可将易变状态数组 toasts 放入依赖，否则每次弹出/自动消失通知都会导致
  // contextValue 引用变化，进而触发消费方（如 ProductEditor.loadData）重复重载表单。
  const contextValue = useMemo(() => {
    const fn = (message, options) => toast(message, options);
    fn.toast = toast;
    fn.addToast = addToast;
    fn.removeToast = removeToast;
    fn.success = (message, options = {}) => addToast({ message, ...options, type: 'success' });
    fn.error = (message, options = {}) => addToast({ message, ...options, type: 'error' });
    fn.warning = (message, options = {}) => addToast({ message, ...options, type: 'warning' });
    fn.info = (message, options = {}) => addToast({ message, ...options, type: 'info' });
    return fn;
  }, [toast, addToast, removeToast]);

  return (
    <ToastContext.Provider value={contextValue}>
      {children}
      <ToastContainer toasts={toasts} onRemove={removeToast} position={position} />
    </ToastContext.Provider>
  );
}

export function useToast() {
  const context = useContext(ToastContext);
  if (!context) {
    const noop = () => {};
    noop.toast = noop;
    noop.success = noop;
    noop.error = noop;
    noop.warning = noop;
    noop.info = noop;
    return noop;
  }
  return context;
}

export function useToastHelpers() {
  return useToast();
}

function ToastContainer({ toasts, onRemove, position }) {
  const positionStyles = {
    'top-right': 'top-4 right-4',
    'top-left': 'top-4 left-4',
    'bottom-right': 'bottom-4 right-4',
    'bottom-left': 'bottom-4 left-4',
    'top-center': 'top-4 left-1/2 -translate-x-1/2',
    'bottom-center': 'bottom-4 left-1/2 -translate-x-1/2',
  };

  if (toasts.length === 0) return null;

  return createPortal(
    <div
      className={clsx(
        'fixed z-[600] flex flex-col gap-2 pointer-events-none',
        positionStyles[position] || positionStyles['top-right']
      )}
      role="region"
      aria-label="通知"
      aria-live="polite"
    >
      {toasts.map((t) => (
        <ToastItem key={t.id} toast={t} onRemove={onRemove} />
      ))}
    </div>,
    document.body
  );
}

function ToastItem({ toast: item, onRemove }) {
  const { message, type = 'info', duration = 3500, action, className } = item;

  useEffect(() => {
    if (duration <= 0) return;
    const timer = setTimeout(() => onRemove(item.id), duration);
    return () => clearTimeout(timer);
  }, [item.id, duration, onRemove]);

  const typeStyles = {
    info: 'border-[var(--color-border-strong)] border-l-[3px] border-l-[var(--color-primary)]',
    success: 'border-[var(--color-border-strong)] border-l-[3px] border-l-[var(--color-success)]',
    warning: 'border-[var(--color-border-strong)] border-l-[3px] border-l-[var(--color-warning)]',
    error: 'border-[var(--color-border-strong)] border-l-[3px] border-l-[var(--color-danger)]',
  };

  const iconMap = {
    info: <Info className="h-4 w-4 text-[var(--color-primary)]" />,
    success: <CheckCircle className="h-4 w-4 text-[var(--color-success)]" />,
    warning: <AlertTriangle className="h-4 w-4 text-[var(--color-warning)]" />,
    error: <AlertCircle className="h-4 w-4 text-[var(--color-danger)]" />,
  };

  return (
    <div
      className={clsx(
        'pointer-events-auto flex items-start gap-2.5 px-3.5 py-2.5 min-w-[280px] max-w-[440px]',
        'bg-[var(--color-bg-elevated)] rounded-[var(--radius-md)] border shadow-[var(--shadow-lg)]',
        'animate-slide-in-right',
        typeStyles[type] || typeStyles.info,
        className
      )}
      role="alert"
      aria-live="assertive"
    >
      <div className="flex-shrink-0 mt-0.5">{iconMap[type] || iconMap.info}</div>
      <div className="flex-1 min-w-0">
        <p className="text-[var(--text-sm)] text-[var(--color-text)] leading-relaxed break-words">{message}</p>
        {action && (
          <button
            type="button"
            onClick={() => {
              action.onClick?.();
              onRemove(item.id);
            }}
            className="mt-1.5 text-[var(--text-xs)] font-medium text-[var(--color-primary)] hover:underline cursor-pointer"
          >
            {action.label}
          </button>
        )}
      </div>
      <button
        type="button"
        onClick={() => onRemove(item.id)}
        className="flex-shrink-0 p-1 text-[var(--color-text-subtle)] hover:text-[var(--color-text)] transition-colors cursor-pointer"
        aria-label="关闭"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

export function toast(message, options = {}) {
  return { message, ...options };
}
