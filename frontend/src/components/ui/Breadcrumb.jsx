import { cn } from '../../lib/utils';
import { Icon } from './Icon';

/**
 * 面包屑导航组件
 */
export function Breadcrumb({ items = [], separator = '/', className, ...props }) {
  return (
    <nav className={cn('flex items-center gap-1.5 text-[var(--text-xs)]', className)} aria-label="面包屑导航" {...props}>
      <ol className="flex items-center gap-1.5 flex-wrap list-none m-0 p-0" role="list">
        {items.map((item, index) => {
          const isLast = index === items.length - 1;
          const isFirst = index === 0;
          const clickable = !isLast && (item.onClick || item.href);

          return (
            <li key={item.label || index} className="flex items-center gap-1.5">
              {!isFirst && (
                <span className="text-[var(--color-text-subtle)]" aria-hidden="true">
                  {separator}
                </span>
              )}
              {clickable ? (
                <button
                  type="button"
                  onClick={(e) => {
                    e.preventDefault();
                    item.onClick?.();
                  }}
                  className={cn(
                    'text-[var(--color-text-muted)] hover:text-[var(--color-primary)] transition-colors cursor-pointer',
                    'flex items-center gap-1 bg-transparent border-none p-0 font-inherit'
                  )}
                >
                  {item.icon && <Icon name={item.icon} size={13} />}
                  {item.label}
                </button>
              ) : (
                <span
                  className={cn(
                    'flex items-center gap-1',
                    isLast ? 'text-[var(--color-text)] font-medium' : 'text-[var(--color-text-muted)]'
                  )}
                  aria-current={isLast ? 'page' : undefined}
                >
                  {item.icon && <Icon name={item.icon} size={13} />}
                  {item.label}
                </span>
              )}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}

export function AutoBreadcrumb({ routes = [], className, ...props }) {
  return <Breadcrumb items={routes} className={className} {...props} />;
}

export function PageHeader({
  title,
  subtitle,
  breadcrumb,
  action,
  backAction,
  className,
  ...props
}) {
  return (
    <header className={cn('mb-5', className)} {...props}>
      {breadcrumb && <div className="mb-2">{breadcrumb}</div>}
      {(title || action || backAction) && (
        <div className="flex items-center justify-between gap-4 flex-wrap">
          <div className="flex items-center gap-3 min-w-0">
            {backAction && (
              <button
                type="button"
                onClick={backAction.onClick}
                className="p-2 rounded-[var(--radius-sm)] bg-[var(--color-surface)] border border-[var(--color-border)] text-[var(--color-text-muted)] hover:text-[var(--color-text)] hover:bg-[var(--color-surface-elevated)] transition-colors cursor-pointer"
                aria-label={backAction.label || '返回'}
              >
                <Icon name="arrow-left" size={16} />
              </button>
            )}
            <div className="min-w-0">
              {title && (
                <h1 className="text-[var(--text-h2)] font-semibold text-[var(--color-text)] tracking-tight truncate">
                  {title}
                </h1>
              )}
              {subtitle && (
                <p className="mt-0.5 text-[var(--text-sm)] text-[var(--color-text-muted)]">{subtitle}</p>
              )}
            </div>
          </div>
          {action && <div className="flex items-center gap-2 flex-wrap">{action}</div>}
        </div>
      )}
    </header>
  );
}
