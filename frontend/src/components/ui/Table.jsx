import { forwardRef } from 'react';
import { clsx } from 'clsx';
import { Badge } from './Badge';
import { Select } from './Select';
import { Button } from './Button';

export const Table = forwardRef(function Table({ children, className, containerClassName, ...props }, ref) {
  return (
    <div className={clsx('overflow-x-auto w-full', containerClassName)} {...props}>
      <table ref={ref} className={clsx('w-full border-collapse text-[var(--text-sm)]', className)}>
        {children}
      </table>
    </div>
  );
});

Table.displayName = 'Table';

export const TableHeader = forwardRef(function TableHeader({ children, className, ...props }, ref) {
  return (
    <thead
      ref={ref}
      className={clsx(
        'bg-[var(--color-surface)] [&_tr]:border-b [&_tr]:border-[var(--color-border-strong)]',
        className
      )}
      {...props}
    >
      {children}
    </thead>
  );
});

TableHeader.displayName = 'TableHeader';

export const TableBody = forwardRef(function TableBody({ children, className, ...props }, ref) {
  return (
    <tbody ref={ref} className={clsx('[&_tr:last-child]:border-0', className)} {...props}>
      {children}
    </tbody>
  );
});

TableBody.displayName = 'TableBody';

export const TableRow = forwardRef(function TableRow(
  { children, className, selected = false, clickable = false, ...props },
  ref
) {
  return (
    <tr
      ref={ref}
      className={clsx(
        'border-b border-[var(--color-border)] transition-colors duration-[var(--duration-fast)]',
        'hover:bg-[var(--color-surface)]',
        clickable && 'cursor-pointer hover:bg-[var(--color-surface-elevated)]',
        selected && 'bg-[var(--color-primary-weak)] hover:bg-[var(--color-primary-weak)]',
        className
      )}
      {...props}
    >
      {children}
    </tr>
  );
});

TableRow.displayName = 'TableRow';

export const TableHead = forwardRef(function TableHead(
  { children, className, align = 'left', width, ...props },
  ref
) {
  return (
    <th
      ref={ref}
      scope="col"
      className={clsx(
        'px-3.5 py-2.5 font-semibold text-[var(--text-label)] uppercase tracking-wider text-[var(--color-text-muted)] whitespace-nowrap text-left',
        align === 'center' && 'text-center',
        align === 'right' && 'text-right',
        className
      )}
      style={width ? { width, minWidth: width } : undefined}
      {...props}
    >
      {children}
    </th>
  );
});

TableHead.displayName = 'TableHead';

export const TableCell = forwardRef(function TableCell(
  { children, className, align = 'left', mono = false, nowrap = false, ...props },
  ref
) {
  return (
    <td
      ref={ref}
      className={clsx(
        'px-3.5 py-2.5 text-[var(--color-text)] align-middle',
        align === 'center' && 'text-center',
        align === 'right' && 'text-right',
        mono && 'tabular-nums font-data',
        nowrap && 'whitespace-nowrap',
        className
      )}
      {...props}
    >
      {children}
    </td>
  );
});

TableCell.displayName = 'TableCell';

export function TablePagination({
  currentPage,
  totalPages,
  totalItems,
  pageSize,
  onPageChange,
  onPageSizeChange,
  pageSizeOptions = [10, 20, 50, 100],
  className,
}) {
  if (totalItems <= 0) return null;

  const safePage = Math.max(1, Math.min(currentPage, Math.max(1, totalPages)));
  const startItem = (safePage - 1) * pageSize + 1;
  const endItem = Math.min(safePage * pageSize, totalItems);

  return (
    <div
      className={clsx(
        'flex flex-col sm:flex-row items-center justify-between gap-3 px-4 py-3 border-t border-[var(--color-border)] bg-[var(--color-surface)]',
        className
      )}
    >
      <div className="text-[var(--text-xs)] text-[var(--color-text-muted)]">
        显示 <span className="font-data font-medium text-[var(--color-text)]">{startItem}</span>–
        <span className="font-data font-medium text-[var(--color-text)]">{endItem}</span> / 共{' '}
        <span className="font-data font-medium text-[var(--color-text)]">{totalItems}</span> 条
      </div>
      <div className="flex items-center gap-3">
        {onPageSizeChange && (
          <Select
            size="sm"
            value={pageSize}
            onChange={(e) => onPageSizeChange(Number(e.target.value))}
            options={pageSizeOptions.map((n) => ({ value: n, label: `${n} 条/页` }))}
            containerClassName="!w-[116px]"
          />
        )}
        <div className="flex items-center gap-1">
          <Button
            variant="ghost"
            size="iconSm"
            onClick={() => onPageChange?.(1)}
            disabled={safePage <= 1}
            aria-label="第一页"
            icon="chevron-left"
          />
          <Button
            variant="ghost"
            size="iconSm"
            onClick={() => onPageChange?.(safePage - 1)}
            disabled={safePage <= 1}
            aria-label="上一页"
            icon="arrow-left"
          />
          <span className="px-2.5 text-[var(--text-xs)] text-[var(--color-text)] font-data tabular-nums">
            {safePage} / {Math.max(1, totalPages)}
          </span>
          <Button
            variant="ghost"
            size="iconSm"
            onClick={() => onPageChange?.(safePage + 1)}
            disabled={safePage >= totalPages}
            aria-label="下一页"
            icon="arrow-right"
          />
          <Button
            variant="ghost"
            size="iconSm"
            onClick={() => onPageChange?.(totalPages)}
            disabled={safePage >= totalPages}
            aria-label="最后一页"
            icon="chevron-right"
          />
        </div>
      </div>
    </div>
  );
}

export function TableSkeleton({ columns = 6, rows = 5 }) {
  return (
    <Table>
      <TableHeader>
        <TableRow>
          {Array.from({ length: columns }).map((_, i) => (
            <TableHead key={i}>
              <div className="h-3.5 w-3/4 shimmer rounded" />
            </TableHead>
          ))}
        </TableRow>
      </TableHeader>
      <TableBody>
        {Array.from({ length: rows }).map((_, rowIdx) => (
          <TableRow key={rowIdx}>
            {Array.from({ length: columns }).map((_, colIdx) => (
              <TableCell key={colIdx}>
                <div className="h-4 w-full shimmer rounded" />
              </TableCell>
            ))}
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}

export function StatusCell({ status, showText = true, size = 'md' }) {
  return (
    <Badge variant="neutral" size={size} dot>
      {showText && status}
    </Badge>
  );
}

export function StatusDotCell({ status }) {
  const colors = {
    idle: 'var(--color-status-idle)',
    pending: 'var(--color-status-pending)',
    running: 'var(--color-status-running)',
    done: 'var(--color-status-done)',
    success: 'var(--color-status-done)',
    failed: 'var(--color-status-failed)',
    error: 'var(--color-status-failed)',
  };

  return (
    <span className="status-dot" style={{ backgroundColor: colors[status] || colors.idle }} aria-label={status} />
  );
}
