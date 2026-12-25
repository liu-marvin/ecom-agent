import { useState, useEffect } from 'react';
import { clsx } from 'clsx';
import { FileImage } from 'lucide-react';
import { proxyImg } from '../../api.js';

/**
 * 安全图片组件：统一处理同源外链代理 -> 原始地址回退 -> 占位图。
 */
export function SafeImage({
  src,
  alt = '',
  width,
  height,
  className,
  fallbackSrc,
  placeholderText,
  loading = 'lazy',
  onLoad,
  onError,
  onClick,
  style,
  title,
  ...props
}) {
  const [currentSrc, setCurrentSrc] = useState(() => (src ? proxyImg(src) : ''));
  const [hasError, setHasError] = useState(!src);

  useEffect(() => {
    if (!src) {
      setCurrentSrc('');
      setHasError(true);
      return;
    }
    setCurrentSrc(proxyImg(src));
    setHasError(false);
  }, [src]);

  const handleError = (e) => {
    const raw = typeof src === 'string' ? src.trim() : '';
    if (currentSrc !== raw && raw) {
      setCurrentSrc(raw);
      return;
    }
    if (fallbackSrc && currentSrc !== fallbackSrc) {
      setCurrentSrc(fallbackSrc);
      return;
    }
    setHasError(true);
    onError?.(e);
  };

  if (hasError || !src) {
    return (
      <div
        className={clsx(
          'inline-flex items-center justify-center bg-[var(--color-surface-elevated)] border border-[var(--color-border)] rounded-[var(--radius-sm)] text-[var(--color-text-subtle)] text-xs overflow-hidden',
          className
        )}
        style={{ width, height, ...style }}
        role="img"
        title={title}
        aria-label={alt || '暂无图片'}
      >
        {placeholderText || <FileImage className="h-4 w-4" aria-hidden="true" />}
      </div>
    );
  }

  return (
    <img
      src={currentSrc}
      alt={alt}
      loading={loading}
      onLoad={onLoad}
      onError={handleError}
      onClick={onClick}
      title={title}
      style={{ width, height, ...(onClick ? { cursor: 'pointer' } : {}), ...style }}
      className={clsx('object-cover rounded-[var(--radius-sm)]', className)}
      {...props}
    />
  );
}

export function Avatar({ src, alt, name, size = 32, className, ...props }) {
  const initials = name
    ? name
        .split(' ')
        .map((n) => n[0])
        .join('')
        .toUpperCase()
        .slice(0, 2)
    : '?';

  return (
    <div
      className={clsx(
        'relative inline-flex items-center justify-center bg-[var(--color-primary-weak)] rounded-full overflow-hidden flex-shrink-0',
        'text-[var(--color-primary)] font-medium',
        {
          'h-8 w-8 text-xs': size === 32,
          'h-10 w-10 text-sm': size === 40,
          'h-12 w-12 text-base': size === 48,
        },
        className
      )}
      {...props}
    >
      {src ? (
        <img src={proxyImg(src)} alt={alt || name || '头像'} className="w-full h-full object-cover" />
      ) : (
        <span aria-hidden="true">{initials}</span>
      )}
    </div>
  );
}
