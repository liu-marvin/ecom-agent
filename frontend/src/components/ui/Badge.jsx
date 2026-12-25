import { clsx } from 'clsx';

export function Badge({
  children,
  variant = 'neutral',
  size = 'md',
  className,
  dot = false,
  ...props
}) {
  const variantStyles = {
    neutral: `
      bg-[var(--color-surface-elevated)] text-[var(--color-text-muted)]
      border border-[var(--color-border)]
    `,
    primary: `
      bg-[var(--color-primary-weak)] text-[var(--color-primary)]
      border border-[var(--color-primary-strong)]
    `,
    success: `
      bg-[var(--color-success-weak)] text-[var(--color-success)]
      border border-[color-mix(in_srgb,_var(--color-success)_28%,_transparent)]
    `,
    warning: `
      bg-[var(--color-warning-weak)] text-[var(--color-warning)]
      border border-[color-mix(in_srgb,_var(--color-warning)_28%,_transparent)]
    `,
    danger: `
      bg-[var(--color-danger-weak)] text-[var(--color-danger)]
      border border-[color-mix(in_srgb,_var(--color-danger)_28%,_transparent)]
    `,
    outline: `
      bg-transparent text-[var(--color-text-muted)]
      border border-[var(--color-border-strong)]
      hover:bg-[var(--color-surface)] hover:text-[var(--color-text)]
    `,
  };

  const sizeStyles = {
    xs: 'px-1.5 py-0.5 text-[11px] gap-1',
    sm: 'px-2 py-0.5 text-[11px] gap-1',
    md: 'px-2.5 py-0.5 text-[12px] gap-1.5',
    lg: 'px-3 py-1 text-[13px] gap-2',
  };

  const dotColors = {
    neutral: 'var(--color-status-idle)',
    primary: 'var(--color-status-pending)',
    success: 'var(--color-status-done)',
    warning: 'var(--color-status-running)',
    danger: 'var(--color-status-failed)',
    outline: 'var(--color-text-subtle)',
  };

  return (
    <span
      className={clsx(
        'inline-flex items-center font-medium rounded-[var(--radius-sm)] whitespace-nowrap',
        'transition-colors duration-[var(--duration-fast)] ease-[var(--ease-out)]',
        variantStyles[variant] || variantStyles.neutral,
        sizeStyles[size] || sizeStyles.md,
        className
      )}
      {...props}
    >
      {dot && (
        <span
          className={clsx('status-dot', variant === 'warning' && 'status-dot--running')}
          style={{ backgroundColor: dotColors[variant] || dotColors.neutral }}
          aria-hidden="true"
        />
      )}
      {children}
    </span>
  );
}

const DEFAULT_STATUS_MAP = {
  idle: { variant: 'neutral', label: '空闲', dot: true },
  pending: { variant: 'primary', label: '待处理', dot: true },
  ready: { variant: 'primary', label: '待提交', dot: true },
  queued: { variant: 'warning', label: '排队中', dot: true },
  running: { variant: 'warning', label: '采集中', dot: true },
  importing: { variant: 'warning', label: '提交中', dot: true },
  done: { variant: 'success', label: '已完成', dot: true },
  completed: { variant: 'success', label: '已完成', dot: true },
  listed: { variant: 'success', label: '已上架', dot: true },
  stopped: { variant: 'neutral', label: '已停止', dot: true },
  archived: { variant: 'neutral', label: '已归档', dot: false },
  partial: { variant: 'warning', label: '部分成功', dot: true },
  failed: { variant: 'danger', label: '失败', dot: true },
  success: { variant: 'success', label: '已上架', dot: true },
  error: { variant: 'danger', label: '失败', dot: true },
  warning: { variant: 'warning', label: '警告', dot: true },
  info: { variant: 'primary', label: '信息', dot: true },
  draft: { variant: 'neutral', label: '草稿', dot: false },
  published: { variant: 'success', label: '已发布', dot: false },
  submitted: { variant: 'primary', label: '已提交', dot: false },
  rejected: { variant: 'danger', label: '已驳回', dot: false },
  syncing: { variant: 'warning', label: '同步中', dot: true },
  synced: { variant: 'success', label: '已同步', dot: false },
};

export function StatusBadge({ status, label, size = 'sm', className, showText = true }) {
  const config = DEFAULT_STATUS_MAP[status] || { variant: 'neutral', label: status || '未知', dot: false };

  return (
    <Badge variant={config.variant} size={size} className={className} dot={config.dot}>
      {showText && (label || config.label)}
    </Badge>
  );
}
