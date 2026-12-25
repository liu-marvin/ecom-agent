import { useEffect, useRef, useCallback } from 'react';
import { createPortal } from 'react-dom';
import { clsx } from 'clsx';
import { X } from 'lucide-react';
import { Button } from './Button';

export function Modal({
  isOpen,
  open,
  onClose,
  title,
  description,
  children,
  size = 'md',
  showClose = true,
  closeOnOverlayClick = true,
  closeOnEscape = true,
  footer,
  className,
  bodyClassName,
}) {
  const visible = isOpen ?? open ?? false;
  const overlayRef = useRef(null);
  const contentRef = useRef(null);
  const previousActiveElement = useRef(null);
  // 用 ref 持有最新的 onClose，避免调用方传入内联函数时每次 render 都改变
  // handleKeyDown 的引用，导致下方 effect 重跑、把正在输入的焦点抢走。
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const handleKeyDown = useCallback(
    (e) => {
      if (!closeOnEscape || e.key !== 'Escape') return;
      onCloseRef.current?.();
    },
    [closeOnEscape]
  );

  const handleOverlayClick = useCallback(
    (e) => {
      if (!closeOnOverlayClick) return;
      if (e.target === overlayRef.current) {
        onCloseRef.current?.();
      }
    },
    [closeOnOverlayClick]
  );

  const trapFocus = useCallback((e) => {
    if (e.key !== 'Tab' || !contentRef.current) return;

    const focusableElements = contentRef.current.querySelectorAll(
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
    );
    const firstElement = focusableElements[0];
    const lastElement = focusableElements[focusableElements.length - 1];

    if (e.shiftKey && document.activeElement === firstElement) {
      e.preventDefault();
      lastElement?.focus();
    } else if (!e.shiftKey && document.activeElement === lastElement) {
      e.preventDefault();
      firstElement?.focus();
    }
  }, []);

  useEffect(() => {
    if (visible) {
      previousActiveElement.current = document.activeElement;
      document.body.style.overflow = 'hidden';
      document.addEventListener('keydown', handleKeyDown);
      document.addEventListener('keydown', trapFocus);
      setTimeout(() => {
        if (contentRef.current && !contentRef.current.contains(document.activeElement)) {
          contentRef.current.focus();
        }
      }, 0);
    }
    return () => {
      if (visible) {
        document.body.style.overflow = '';
        document.removeEventListener('keydown', handleKeyDown);
        document.removeEventListener('keydown', trapFocus);
        previousActiveElement.current?.focus?.();
      }
    };
  }, [visible, handleKeyDown, trapFocus]);

  if (!visible) return null;

  const sizeStyles = {
    sm: 'max-w-[420px]',
    md: 'max-w-[580px]',
    lg: 'max-w-[780px]',
    xl: 'max-w-[980px]',
    wide: 'max-w-[1600px]',
    full: 'max-w-[calc(100vw-32px)]',
  };

  const modalContent = (
    <div
      ref={overlayRef}
      className="fixed inset-0 z-[400] flex items-center justify-center p-4"
      onMouseDown={handleOverlayClick}
      role="dialog"
      aria-modal="true"
      aria-labelledby={title ? 'modal-title' : undefined}
      aria-describedby={description ? 'modal-description' : undefined}
    >
      <div
        className="absolute inset-0 bg-black/60 backdrop-blur-[2px] animate-fade-in"
        aria-hidden="true"
        onClick={() => closeOnOverlayClick && onClose?.()}
      />
      <div
        ref={contentRef}
        tabIndex={-1}
        className={clsx(
          'relative w-full max-h-[90vh] flex flex-col bg-[var(--color-bg-elevated)] border border-[var(--color-border-strong)] rounded-[var(--radius-lg)] shadow-[var(--shadow-xl)] animate-fade-in',
          sizeStyles[size] || sizeStyles.md,
          className
        )}
      >
        {(title || showClose) && (
          <div className="flex items-start justify-between gap-4 px-5 py-4 border-b border-[var(--color-border)] flex-shrink-0">
            <div className="min-w-0">
              {title && (
                <h2 id="modal-title" className="text-[var(--text-h3)] font-semibold text-[var(--color-text)] truncate">
                  {title}
                </h2>
              )}
              {description && (
                <p id="modal-description" className="mt-1 text-[var(--text-sm)] text-[var(--color-text-muted)]">
                  {description}
                </p>
              )}
            </div>
            {showClose && (
              <Button
                variant="ghost"
                size="iconSm"
                onClick={onClose}
                aria-label="关闭"
                className="flex-shrink-0 -mt-1 -mr-1"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </Button>
            )}
          </div>
        )}
        <div className={clsx('p-5 overflow-y-auto flex-1', bodyClassName)}>{children}</div>
        {footer && (
          <div className="flex items-center justify-end gap-2.5 px-5 py-3.5 border-t border-[var(--color-border)] bg-[var(--color-surface)] rounded-b-[var(--radius-lg)] flex-shrink-0">
            {footer}
          </div>
        )}
      </div>
    </div>
  );

  if (typeof window === 'undefined') return null;
  return createPortal(modalContent, document.body);
}

export function ConfirmDialog({
  isOpen,
  open,
  onClose,
  onConfirm,
  title = '确认操作',
  message,
  children,
  confirmText = '确认',
  cancelText = '取消',
  variant = 'danger',
  loading,
}) {
  return (
    <Modal
      isOpen={isOpen ?? open}
      onClose={() => !loading && onClose?.()}
      title={title}
      size="sm"
      footer={
        <>
          <Button variant="ghost" onClick={onClose} disabled={loading}>
            {cancelText}
          </Button>
          <Button variant={variant} onClick={onConfirm} loading={loading}>
            {confirmText}
          </Button>
        </>
      }
    >
      {message && (
        <p className="text-[var(--text-body)] text-[var(--color-text-muted)] leading-relaxed whitespace-pre-line">
          {message}
        </p>
      )}
      {children}
    </Modal>
  );
}
