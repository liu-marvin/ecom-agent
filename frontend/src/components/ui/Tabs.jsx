import React, { useState } from 'react';
import { cn } from '../../lib/utils';
import { Icon } from './Icon';

export function Tabs({
  defaultValue,
  value,
  onChange,
  children,
  variant = 'line',
  className,
  ...props
}) {
  const [activeValue, setActiveValue] = useState(defaultValue);
  const isControlled = value !== undefined;
  const currentValue = isControlled ? value : activeValue;

  const handleChange = (val) => {
    if (!isControlled) setActiveValue(val);
    onChange?.(val);
  };

  const tabs = React.Children.toArray(children).filter(
    (child) => React.isValidElement(child) && child.type === TabList
  );

  const panels = React.Children.toArray(children).filter(
    (child) => React.isValidElement(child) && child.type === TabPanel
  );

  return (
    <div className={cn('w-full', className)} {...props}>
      {tabs.map((tabList, index) =>
        React.cloneElement(tabList, {
          key: tabList.key || index,
          value: currentValue,
          onChange: handleChange,
          variant,
        })
      )}
      {panels.map((panel, index) =>
        React.cloneElement(panel, {
          key: panel.key || index,
          activeValue: currentValue,
        })
      )}
    </div>
  );
}

export function TabList({ value, onChange, variant = 'line', children, className }) {
  const tabs = React.Children.toArray(children).filter(
    (child) => React.isValidElement(child) && child.type === Tab
  );

  const variantStyles = {
    line: 'border-b border-[var(--color-border)]',
    enclosed: 'bg-[var(--color-surface-elevated)] rounded-[var(--radius-sm)] p-1 border border-[var(--color-border)]',
    soft: 'bg-transparent gap-1.5',
  };

  return (
    <div
      role="tablist"
      className={cn('flex items-center gap-1 overflow-x-auto', variantStyles[variant] || variantStyles.line, className)}
      aria-orientation="horizontal"
    >
      {tabs.map((tab, index) =>
        React.cloneElement(tab, {
          key: tab.props.value || index,
          selected: tab.props.value === value,
          onSelect: onChange,
          variant,
        })
      )}
    </div>
  );
}

export function Tab({
  value,
  children,
  icon,
  disabled,
  selected,
  onSelect,
  variant = 'line',
  className,
  badge,
}) {
  const handleClick = () => {
    if (!disabled) onSelect?.(value);
  };

  const handleKeyDown = (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      if (!disabled) onSelect?.(value);
    }
  };

  const variants = {
    line: `
      border-b-2 -mb-px
      data-[selected=true]:border-[var(--color-primary)] data-[selected=true]:text-[var(--color-primary)]
      data-[selected=false]:border-transparent data-[selected=false]:text-[var(--color-text-muted)] hover:text-[var(--color-text)]
    `,
    enclosed: `
      rounded-[4px]
      data-[selected=true]:bg-[var(--color-bg-elevated)] data-[selected=true]:text-[var(--color-text)] data-[selected=true]:shadow-sm
      data-[selected=false]:text-[var(--color-text-muted)] hover:text-[var(--color-text)]
    `,
    soft: `
      rounded-[var(--radius-sm)]
      data-[selected=true]:bg-[var(--color-primary-weak)] data-[selected=true]:text-[var(--color-primary)]
      data-[selected=false]:text-[var(--color-text-muted)] hover:bg-[var(--color-surface-elevated)] hover:text-[var(--color-text)]
    `,
  };

  return (
    <button
      type="button"
      role="tab"
      aria-selected={selected}
      aria-disabled={disabled}
      id={`tab-${value}`}
      onClick={handleClick}
      onKeyDown={handleKeyDown}
      disabled={disabled}
      className={cn(
        'relative px-3.5 py-2 text-[var(--text-sm)] font-medium whitespace-nowrap cursor-pointer',
        'transition-colors duration-[var(--duration-fast)]',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-focus-ring)]',
        'disabled:opacity-50 disabled:cursor-not-allowed',
        variants[variant] || variants.line,
        className
      )}
      data-selected={selected}
    >
      <span className="flex items-center gap-1.5">
        {icon && <Icon name={icon} size={15} className="flex-shrink-0" />}
        {children}
        {badge !== undefined && badge !== null && (
          <span
            className={cn(
              'ml-1 px-1.5 py-0.5 text-[11px] font-data font-medium rounded-full',
              selected
                ? 'bg-[var(--color-primary-weak)] text-[var(--color-primary)]'
                : 'bg-[var(--color-surface-elevated)] text-[var(--color-text-muted)]'
            )}
          >
            {badge}
          </span>
        )}
      </span>
    </button>
  );
}

export function TabPanel({ value, activeValue, children, className }) {
  if (value !== undefined && activeValue !== undefined && value !== activeValue) {
    return null;
  }

  return (
    <div role="tabpanel" className={cn('mt-4 animate-fade-in', className)}>
      {children}
    </div>
  );
}

export function SimpleTabs({
  tabs = [],
  activeKey,
  onChange,
  variant = 'line',
  className,
}) {
  return (
    <Tabs defaultValue={activeKey} value={activeKey} onChange={onChange} variant={variant} className={className}>
      <TabList>
        {tabs.map((tab, index) => (
          <Tab key={tab.key || index} value={tab.key} icon={tab.icon} disabled={tab.disabled} badge={tab.badge}>
            {tab.label}
          </Tab>
        ))}
      </TabList>
      {tabs.map((tab, index) => (
        <TabPanel key={tab.key || index} value={tab.key}>
          {tab.content}
        </TabPanel>
      ))}
    </Tabs>
  );
}
