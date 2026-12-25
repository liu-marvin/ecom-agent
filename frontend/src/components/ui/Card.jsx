import { forwardRef } from 'react';
import { clsx } from 'clsx';
import { Icon } from './Icon';

export const Card = forwardRef(function Card(
  {
    children,
    className,
    padded = true,
    hoverable = false,
    bordered = true,
    elevated = false,
    ...props
  },
  ref
) {
  return (
    <div
      ref={ref}
      className={clsx(
        'bg-[var(--color-surface)] rounded-[var(--radius-md)] transition-all duration-[var(--duration-normal)] ease-[var(--ease-out)]',
        bordered && 'border border-[var(--color-border)]',
        elevated && 'shadow-[var(--shadow-card)]',
        padded && 'p-5',
        hoverable &&
          'hover:bg-[var(--color-surface-elevated)] hover:border-[var(--color-border-strong)] hover:shadow-[var(--shadow-card-hover)]',
        className
      )}
      {...props}
    >
      {children}
    </div>
  );
});

Card.displayName = 'Card';

export const CardHeader = forwardRef(function CardHeader({ children, className, ...props }, ref) {
  return (
    <div ref={ref} className={clsx('mb-4', className)} {...props}>
      {children}
    </div>
  );
});

CardHeader.displayName = 'CardHeader';

export const CardTitle = forwardRef(function CardTitle({ children, className, ...props }, ref) {
  return (
    <h3
      ref={ref}
      className={clsx('text-[var(--text-h3)] font-semibold text-[var(--color-text)] tracking-tight', className)}
      {...props}
    >
      {children}
    </h3>
  );
});

CardTitle.displayName = 'CardTitle';

export const CardDescription = forwardRef(function CardDescription({ children, className, ...props }, ref) {
  return (
    <p
      ref={ref}
      className={clsx('mt-1 text-[var(--text-sm)] text-[var(--color-text-muted)]', className)}
      {...props}
    >
      {children}
    </p>
  );
});

CardDescription.displayName = 'CardDescription';

export const CardContent = forwardRef(function CardContent({ children, className, ...props }, ref) {
  return (
    <div ref={ref} className={clsx(className)} {...props}>
      {children}
    </div>
  );
});

CardContent.displayName = 'CardContent';

export const CardFooter = forwardRef(function CardFooter({ children, className, ...props }, ref) {
  return (
    <div
      ref={ref}
      className={clsx('mt-4 pt-4 border-t border-[var(--color-border)] flex items-center gap-3', className)}
      {...props}
    >
      {children}
    </div>
  );
});

CardFooter.displayName = 'CardFooter';

export function StatCard({
  label,
  value,
  hint,
  icon,
  tone = 'neutral',
  className,
  onClick,
  active = false,
}) {
  const toneColors = {
    neutral: 'text-[var(--color-text-muted)] bg-[var(--color-surface-elevated)]',
    primary: 'text-[var(--color-primary)] bg-[var(--color-primary-weak)]',
    success: 'text-[var(--color-success)] bg-[var(--color-success-weak)]',
    warning: 'text-[var(--color-warning)] bg-[var(--color-warning-weak)]',
    danger: 'text-[var(--color-danger)] bg-[var(--color-danger-weak)]',
  };

  return (
    <Card
      padded={false}
      hoverable={!!onClick}
      onClick={onClick}
      className={clsx(
        'p-4 flex items-center justify-between gap-3',
        onClick && 'cursor-pointer',
        active && 'border-[var(--color-primary)] bg-[var(--color-primary-weak)]',
        className
      )}
    >
      <div className="min-w-0">
        <div className="text-[var(--text-xs)] text-[var(--color-text-muted)] font-medium truncate">
          {label}
        </div>
        <div className="mt-1 text-[22px] font-semibold text-[var(--color-text)] tabular-nums font-data leading-tight">
          {value}
        </div>
        {hint && (
          <div className="mt-1 text-[var(--text-xs)] text-[var(--color-text-subtle)] truncate">
            {hint}
          </div>
        )}
      </div>
      {icon && (
        <div
          className={clsx(
            'w-10 h-10 rounded-[var(--radius-sm)] flex items-center justify-center flex-shrink-0',
            toneColors[tone] || toneColors.neutral
          )}
        >
          <Icon name={icon} size={18} />
        </div>
      )}
    </Card>
  );
}
