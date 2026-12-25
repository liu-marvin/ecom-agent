import { useEffect, useRef, useCallback } from 'react';
import { createPortal } from 'react-dom';
import { clsx } from 'clsx';
import { X } from 'lucide-react';
import { Button } from './Button';

export function Drawer({
  isOpen,
  open,
  onClose,
  title,
  description,
  children,
  size = 'md',
  width,
  position = 'right',
  showClose = true,
  closeOnOverlayClick = true,
  closeOnEscape = true,
  footer,
  className,
}) {
  const visible = isOpen ?? open ?? false;
  const overlayRef = useRef(null);
  const contentRef = useRef(null);
  const previousActiveElement = useRef(null);

  const handleKeyDown = useCallback(
    (e) => {
      if (!closeOnEscape || e.key !== 'Escape') return;
      onClose?.();
    },
    [closeOnEscape, onClose]
  );

  const handleOverlayClick = useCallback(
    (e) => {
      if (!closeOnOverlayClick) return;
      if (e.target === overlayRef.current) {
        onClose?.();
      }
    },
    [closeOnOverlayClick, onClose]
  );

  useEffect(() => {
    if (visible) {
      previousActiveElement.current = document.activeElement;
      document.body.style.overflow = 'hidden';
      document.addEventListener('keydown', handleKeyDown);
      setTimeout(() => contentRef.current?.focus(), 0);
    }
    return () => {
      if (visible) {
        document.body.style.overflow = '';
        document.removeEventListener('keydown', handleKeyDown);
        previousActiveElement.current?.focus?.();
      }
    };
  }, [visible, handleKeyDown]);

  if (!visible) return null;

  const sizeStyles = {
    sm: 'w-[360px] max-w-[90vw]',
    md: 'w-[500px] max-w-[90vw]',
    lg: 'w-[680px] max-w-[92vw]',
    xl: 'w-[860px] max-w-[95vw]',
    full: 'w-full max-w-full',
  };

  const drawerContent = (
    <div
      ref={overlayRef}
      className={clsx(
        'fixed inset-0 z-[400] flex p-3',
        position === 'right' && 'justify-end',
        position === 'left' && 'justify-start'
      )}
      onMouseDown={handleOverlayClick}
      role="dialog"
      aria-modal="true"
      aria-labelledby={title ? 'drawer-title' : undefined}
      aria-describedby={description ? 'drawer-description' : undefined}
    >
      <div
        className="absolute inset-0 bg-black/55 backdrop-blur-[2px] animate-fade-in"
        aria-hidden="true"
        onClick={() => closeOnOverlayClick && onClose?.()}
      />
      <div
        ref={contentRef}
        tabIndex={-1}
        style={width ? { width, maxWidth: '94vw' } : undefined}
        className={clsx(
          'relative flex flex-col h-full bg-[var(--color-bg-elevated)] border border-[var(--color-border-strong)] shadow-[var(--shadow-xl)] rounded-[var(--radius-lg)]',
          !width && (sizeStyles[size] || sizeStyles.md),
          position === 'right' ? 'animate-slide-in-right' : 'animate-fade-in',
          className
        )}
      >
        {(title || showClose) && (
          <div className="flex items-start justify-between gap-4 px-5 py-4 border-b border-[var(--color-border)] flex-shrink-0">
            <div className="min-w-0">
              {title && (
                <h2 id="drawer-title" className="text-[var(--text-h3)] font-semibold text-[var(--color-text)] truncate">
                  {title}
                </h2>
              )}
              {description && (
                <p id="drawer-description" className="mt-1 text-[var(--text-sm)] text-[var(--color-text-muted)]">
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
        <div className="flex-1 overflow-y-auto p-5">{children}</div>
        {footer && (
          <div className="flex items-center justify-end gap-2.5 px-5 py-3.5 border-t border-[var(--color-border)] bg-[var(--color-surface)] rounded-b-[var(--radius-lg)] flex-shrink-0">
            {footer}
          </div>
        )}
      </div>
    </div>
  );

  if (typeof window === 'undefined') return null;
  return createPortal(drawerContent, document.body);
}
