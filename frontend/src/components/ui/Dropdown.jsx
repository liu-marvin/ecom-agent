import { useState, useRef, useEffect, useId } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../lib/utils';
import { Icon } from './Icon';
import { Button } from './Button';

/**
 * 下拉菜单组件（Portal 浮层定位，防止在横向滚动表格中被 overflow 裁剪）
 */
export function Dropdown({
  trigger,
  items = [],
  align = 'right',
  offset = 6,
  className,
  ...props
}) {
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState({ top: 0, left: 0, openUp: false });
  const triggerRef = useRef(null);
  const menuRef = useRef(null);
  const menuId = useId();

  useEffect(() => {
    if (!open) return;

    const updatePosition = () => {
      if (!triggerRef.current) return;
      const rect = triggerRef.current.getBoundingClientRect();
      const menuHeight = menuRef.current?.offsetHeight || 220;
      const menuWidth = menuRef.current?.offsetWidth || 180;
      const spaceBelow = window.innerHeight - rect.bottom;
      const openUp = spaceBelow < menuHeight + 16 && rect.top > menuHeight + 16;

      let left = align === 'left' ? rect.left : rect.right - menuWidth;
      left = Math.max(8, Math.min(left, window.innerWidth - menuWidth - 8));
      const top = openUp ? rect.top - offset : rect.bottom + offset;

      setCoords({ top, left, openUp });
    };

    updatePosition();
    const raf = requestAnimationFrame(updatePosition);

    const handleClickOutside = (event) => {
      if (
        triggerRef.current &&
        !triggerRef.current.contains(event.target) &&
        menuRef.current &&
        !menuRef.current.contains(event.target)
      ) {
        setOpen(false);
      }
    };

    const handleKeyDown = (event) => {
      if (event.key === 'Escape') {
        setOpen(false);
        triggerRef.current?.focus();
      }
    };

    const handleScroll = () => updatePosition();

    document.addEventListener('mousedown', handleClickOutside);
    document.addEventListener('keydown', handleKeyDown);
    window.addEventListener('scroll', handleScroll, true);
    window.addEventListener('resize', handleScroll);

    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('mousedown', handleClickOutside);
      document.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('scroll', handleScroll, true);
      window.removeEventListener('resize', handleScroll);
    };
  }, [open, align, offset]);

  const handleItemClick = (item) => {
    if (item.disabled) return;
    item.onClick?.();
    if (!item.keepOpen) setOpen(false);
  };

  const handleTriggerKeyDown = (e) => {
    if (e.key === 'Enter' || e.key === ' ' || e.key === 'ArrowDown') {
      e.preventDefault();
      setOpen((prev) => !prev);
    }
  };

  const menuEl = open ? (
    <div
      ref={menuRef}
      id={menuId}
      role="menu"
      style={{
        position: 'fixed',
        top: coords.openUp ? undefined : coords.top,
        bottom: coords.openUp ? window.innerHeight - coords.top : undefined,
        left: coords.left,
      }}
      className={cn(
        'z-[500] min-w-[168px] max-w-[260px]',
        'rounded-[var(--radius-md)] border border-[var(--color-border-strong)]',
        'bg-[var(--color-bg-elevated)] shadow-[var(--shadow-lg)]',
        'animate-fade-in py-1'
      )}
    >
      {items.map((item, index) => {
        if (item.type === 'divider') {
          return (
            <div
              key={`divider-${index}`}
              className="h-px bg-[var(--color-border)] my-1"
              role="separator"
            />
          );
        }
        if (item.type === 'label') {
          return (
            <div
              key={`label-${index}`}
              className="px-3 py-1 text-[11px] font-semibold text-[var(--color-text-subtle)] uppercase tracking-wider"
            >
              {item.label}
            </div>
          );
        }
        return (
          <button
            key={item.key || index}
            type="button"
            role="menuitem"
            tabIndex={-1}
            onClick={(e) => {
              e.stopPropagation();
              handleItemClick(item);
            }}
            disabled={item.disabled}
            className={cn(
              'w-full px-3 py-2 text-left text-[var(--text-sm)] flex items-center gap-2 cursor-pointer',
              'transition-colors duration-[var(--duration-fast)]',
              item.danger
                ? 'text-[var(--color-danger)] hover:bg-[var(--color-danger-weak)]'
                : 'text-[var(--color-text)] hover:bg-[var(--color-surface-elevated)]',
              'disabled:opacity-45 disabled:cursor-not-allowed',
              'focus:outline-none focus:bg-[var(--color-surface-elevated)]',
              item.className
            )}
          >
            {item.icon && (
              <Icon
                name={item.icon}
                size={15}
                className={cn(
                  'flex-shrink-0',
                  item.danger ? 'text-[var(--color-danger)]' : 'text-[var(--color-text-muted)]'
                )}
              />
            )}
            <span className="flex-1 truncate">{item.label}</span>
            {item.shortcut && (
              <span className="text-[11px] text-[var(--color-text-subtle)] font-data">
                {item.shortcut}
              </span>
            )}
          </button>
        );
      })}
    </div>
  ) : null;

  return (
    <div className={cn('relative inline-flex', className)} {...props}>
      <div
        ref={triggerRef}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((prev) => !prev);
        }}
        onKeyDown={handleTriggerKeyDown}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={menuId}
        className="inline-flex"
      >
        {trigger}
      </div>
      {open && typeof window !== 'undefined' && createPortal(menuEl, document.body)}
    </div>
  );
}

export function DropdownMenu({ trigger, items, align = 'right', className, ...props }) {
  return <Dropdown trigger={trigger} items={items} align={align} className={className} {...props} />;
}

export function SelectMenu({
  value,
  onChange,
  options = [],
  placeholder = '请选择',
  trigger,
  className,
  ...props
}) {
  const selectedOption = options.find((opt) => opt.value === value);

  const items = options.map((opt) => ({
    key: opt.value,
    label: opt.label,
    icon: opt.icon,
    disabled: opt.disabled,
    onClick: () => onChange?.(opt.value),
  }));

  const defaultTrigger = (
    <Button
      variant="outline"
      size="sm"
      rightIcon="chevron-down"
      className={cn('w-full justify-between', className)}
    >
      <span className={cn('truncate', !selectedOption && 'text-[var(--color-text-subtle)]')}>
        {selectedOption?.label || placeholder}
      </span>
    </Button>
  );

  return (
    <Dropdown
      trigger={trigger || defaultTrigger}
      items={items}
      align="left"
      className={className}
      {...props}
    />
  );
}
