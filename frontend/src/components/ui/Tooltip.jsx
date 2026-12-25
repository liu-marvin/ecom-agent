import React, { useState, useRef, useEffect } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../lib/utils';

/**
 * Tooltip 组件 - Portal 固定定位，防止被父容器 overflow 裁剪
 */
export function Tooltip({
  children,
  content,
  position = 'top',
  delay = 220,
  hideDelay = 80,
  className,
  contentClassName,
  disabled = false,
  ...props
}) {
  const [visible, setVisible] = useState(false);
  const [coords, setCoords] = useState({ top: 0, left: 0 });
  const showTimeout = useRef(null);
  const hideTimeout = useRef(null);
  const triggerRef = useRef(null);
  const tooltipRef = useRef(null);

  const show = () => {
    if (disabled || !content) return;
    clearTimeout(hideTimeout.current);
    showTimeout.current = setTimeout(() => setVisible(true), delay);
  };

  const hide = () => {
    clearTimeout(showTimeout.current);
    hideTimeout.current = setTimeout(() => setVisible(false), hideDelay);
  };

  useEffect(() => {
    return () => {
      clearTimeout(showTimeout.current);
      clearTimeout(hideTimeout.current);
    };
  }, []);

  useEffect(() => {
    if (!visible || !triggerRef.current) return;

    const updatePos = () => {
      if (!triggerRef.current) return;
      const rect = triggerRef.current.getBoundingClientRect();
      const ttRect = tooltipRef.current?.getBoundingClientRect();
      const width = ttRect?.width || 220;
      const height = ttRect?.height || 36;
      const gap = 8;

      let top = rect.top - height - gap;
      let left = rect.left + rect.width / 2 - width / 2;

      if (position === 'bottom' || (position === 'top' && top < 8)) {
        top = rect.bottom + gap;
      } else if (position === 'left') {
        top = rect.top + rect.height / 2 - height / 2;
        left = rect.left - width - gap;
      } else if (position === 'right') {
        top = rect.top + rect.height / 2 - height / 2;
        left = rect.right + gap;
      }

      left = Math.max(8, Math.min(left, window.innerWidth - width - 8));
      top = Math.max(8, Math.min(top, window.innerHeight - height - 8));
      setCoords({ top, left });
    };

    updatePos();
    const raf = requestAnimationFrame(updatePos);

    const handleKeyDown = (e) => {
      if (e.key === 'Escape') setVisible(false);
    };
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [visible, position]);

  if (!content) return children;

  const tooltipEl = visible ? (
    <div
      ref={tooltipRef}
      style={{ position: 'fixed', top: coords.top, left: coords.left }}
      className={cn(
        'z-[700] px-2.5 py-1.5 max-w-[300px] whitespace-normal break-words',
        'text-[12px] leading-relaxed text-[var(--color-text-inverse)] bg-[var(--color-text)]',
        'rounded-[var(--radius-sm)] shadow-[var(--shadow-lg)] pointer-events-none animate-fade-in',
        contentClassName
      )}
      role="tooltip"
    >
      {content}
    </div>
  ) : null;

  return (
    <span
      ref={triggerRef}
      className={cn('inline-flex items-center', className)}
      onMouseEnter={show}
      onMouseLeave={hide}
      onFocus={show}
      onBlur={hide}
      {...props}
    >
      {children}
      {visible && typeof window !== 'undefined' && createPortal(tooltipEl, document.body)}
    </span>
  );
}

export function TextTooltip({ text, ...props }) {
  return <Tooltip content={text} {...props} />;
}
