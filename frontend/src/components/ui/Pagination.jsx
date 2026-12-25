import { cn } from '../../lib/utils';
import { Button } from './Button';
import { Icon } from './Icon';

/**
 * 分页组件
 */
export function Pagination({
  current = 1,
  total = 0,
  pageSize = 10,
  onChange,
  onPageSizeChange,
  pageSizeOptions = [10, 20, 50, 100],
  showTotal = true,
  showSizeChanger = true,
  showQuickJumper = false,
  className,
  ...props
}) {
  const totalPages = Math.ceil(total / pageSize) || 1;
  const clampedCurrent = Math.min(Math.max(1, current), totalPages);

  const startRecord = total === 0 ? 0 : (clampedCurrent - 1) * pageSize + 1;
  const endRecord = Math.min(clampedCurrent * pageSize, total);

  // 生成页码数组
  const getPageNumbers = () => {
    const pages = [];
    const maxVisible = 5;

    if (totalPages <= maxVisible) {
      for (let i = 1; i <= totalPages; i++) pages.push(i);
    } else {
      pages.push(1);
      if (clampedCurrent > 3) pages.push('...');

      const start = Math.max(2, clampedCurrent - 1);
      const end = Math.min(totalPages - 1, clampedCurrent + 1);
      for (let i = start; i <= end; i++) pages.push(i);

      if (clampedCurrent < totalPages - 2) pages.push('...');
      pages.push(totalPages);
    }
    return pages;
  };

  const pageNumbers = getPageNumbers();

  if (totalPages <= 1 && total === 0) return null;

  return (
    <nav
      className={cn('flex items-center justify-end gap-2 flex-wrap', className)}
      aria-label="分页导航"
      {...props}
    >
      {showTotal && (
        <span className="text-sm text-text-muted self-center px-2">
          共 {total} 条 / {totalPages} 页
        </span>
      )}

      <Button
        variant="ghost"
        size="sm"
        icon="chevron-left"
        onClick={() => onChange?.(clampedCurrent - 1)}
        disabled={clampedCurrent <= 1}
        aria-label="上一页"
      />

      <div className="flex items-center gap-1" role="navigation" aria-label="页码">
        {pageNumbers.map((page, index) => (
          page === '...' ? (
            <span key={`ellipsis-${index}`} className="px-2 text-text-subtle">…</span>
          ) : (
            <Button
              key={page}
              variant={page === clampedCurrent ? 'primary' : 'ghost'}
              size="sm"
              onClick={() => onChange?.(page)}
              disabled={page === clampedCurrent}
              aria-label={`第 ${page} 页`}
              aria-current={page === clampedCurrent ? 'page' : undefined}
              className="min-w-[32px]"
            >
              {page}
            </Button>
          )
        ))}
      </div>

      <Button
        variant="ghost"
        size="sm"
        icon="chevron-right"
        onClick={() => onChange?.(clampedCurrent + 1)}
        disabled={clampedCurrent >= totalPages}
        aria-label="下一页"
      />

      {showSizeChanger && (
        <div className="flex items-center gap-1.5 ml-2">
          <span className="text-sm text-text-muted">每页</span>
          <select
            value={pageSize}
            onChange={(e) => onPageSizeChange?.(Number(e.target.value))}
            className="h-8 px-2 text-sm bg-surface border border-border rounded-lg text-text focus:outline-none focus:ring-2 focus:ring-focus"
            aria-label="每页条数"
          >
            {pageSizeOptions.map((size) => (
              <option key={size} value={size}>{size} 条</option>
            ))}
          </select>
        </div>
      )}

      {showQuickJumper && totalPages > 1 && (
        <div className="flex items-center gap-1.5 ml-2">
          <span className="text-sm text-text-muted">跳转至</span>
          <input
            type="number"
            min={1}
            max={totalPages}
            defaultValue={clampedCurrent}
            onBlur={(e) => {
              const page = Math.min(Math.max(1, parseInt(e.target.value) || 1), totalPages);
              onChange?.(page);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                const page = Math.min(Math.max(1, parseInt(e.target.value) || 1), totalPages);
                onChange?.(page);
              }
            }}
            className="w-20 h-8 px-2 text-sm bg-surface border border-border rounded-lg text-text text-center focus:outline-none focus:ring-2 focus:ring-focus"
            aria-label="跳转页码"
          />
          <span className="text-sm text-text-muted">页</span>
        </div>
      )}
    </nav>
  );
}

/**
 * 简化分页 - 用于空间受限场景
 */
export function SimplePagination({
  current = 1,
  total = 0,
  pageSize = 10,
  onChange,
  className,
}) {
  const totalPages = Math.ceil(total / pageSize) || 1;
  const clampedCurrent = Math.min(Math.max(1, current), totalPages);

  return (
    <div className={cn('flex items-center gap-2', className)} role="navigation" aria-label="简单分页">
      <Button
        variant="ghost"
        size="sm"
        icon="chevron-left"
        onClick={() => onChange?.(clampedCurrent - 1)}
        disabled={clampedCurrent <= 1}
        aria-label="上一页"
      />
      <span className="text-sm text-text-muted">
        {clampedCurrent} / {totalPages}
      </span>
      <Button
        variant="ghost"
        size="sm"
        icon="chevron-right"
        onClick={() => onChange?.(clampedCurrent + 1)}
        disabled={clampedCurrent >= totalPages}
        aria-label="下一页"
      />
    </div>
  );
}