import { forwardRef, useId } from 'react';
import { clsx } from 'clsx';

export const Select = forwardRef(function Select(
  {
    label,
    error,
    hint,
    size = 'md',
    disabled,
    options = [],
    placeholder,
    children,
    className,
    containerClassName,
    id,
    'aria-describedby': ariaDescribedBy,
    ...props
  },
  ref
) {
  const autoId = useId();
  const selectId = id || autoId;
  const errorId = error ? `${selectId}-error` : undefined;
  const hintId = hint ? `${selectId}-hint` : undefined;
  const describedBy = [ariaDescribedBy, errorId, hintId].filter(Boolean).join(' ') || undefined;

  const sizeStyles = {
    xs: 'h-7 px-2 pr-7 text-[12px]',
    sm: 'h-8 px-2.5 pr-8 text-[var(--text-sm)]',
    md: 'h-9 px-3 pr-9 text-[var(--text-body)]',
    lg: 'h-10 px-3.5 pr-10 text-[var(--text-body)]',
  };

  return (
    <div className={clsx('w-full', containerClassName)}>
      {label && (
        <label
          htmlFor={selectId}
          className="block text-[var(--text-sm)] text-[var(--color-text-muted)] mb-1.5 font-medium"
        >
          {label}
        </label>
      )}
      <select
        ref={ref}
        id={selectId}
        disabled={disabled}
        aria-invalid={error ? 'true' : 'false'}
        aria-describedby={describedBy}
        className={clsx(
          `
            w-full
            bg-[var(--color-bg-elevated)]
            text-[var(--color-text)]
            border border-[var(--color-border-strong)]
            rounded-[var(--radius-sm)]
            appearance-none cursor-pointer
            transition-colors duration-[var(--duration-fast)] ease-[var(--ease-out)]
            focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-focus-ring)] focus-visible:border-[var(--color-primary)]
            disabled:opacity-50 disabled:cursor-not-allowed
          `,
          sizeStyles[size] || sizeStyles.md,
          error && 'border-[var(--color-danger)] focus-visible:ring-[var(--color-danger)]',
          className
        )}
        style={{
          backgroundImage: `url("data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' fill='none' viewBox='0 0 20 20'%3e%3cpath stroke='%2394a3b8' stroke-linecap='round' stroke-linejoin='round' stroke-width='1.5' d='M6 8l4 4 4-4'/%3e%3c/svg%3e")`,
          backgroundPosition: 'right 8px center',
          backgroundRepeat: 'no-repeat',
          backgroundSize: '15px 15px',
        }}
        {...props}
      >
        {placeholder && <option value="">{placeholder}</option>}
        {children ||
          options.map((opt, i) => (
            <option key={opt.value ?? i} value={opt.value} disabled={opt.disabled}>
              {opt.label}
            </option>
          ))}
      </select>
      {error && (
        <p id={errorId} className="mt-1.5 text-[var(--text-xs)] text-[var(--color-danger)]" role="alert">
          {error}
        </p>
      )}
      {hint && !error && (
        <p id={hintId} className="mt-1.5 text-[var(--text-xs)] text-[var(--color-text-subtle)]">
          {hint}
        </p>
      )}
    </div>
  );
});

Select.displayName = 'Select';

export const SelectOption = ({ value, label, disabled }) => (
  <option value={value} disabled={disabled}>
    {label}
  </option>
);
