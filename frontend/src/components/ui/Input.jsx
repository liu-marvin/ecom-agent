import { forwardRef, useId } from 'react';
import { clsx } from 'clsx';

export const Input = forwardRef(function Input(
  {
    type = 'text',
    label,
    error,
    hint,
    size = 'md',
    disabled,
    readOnly,
    className,
    containerClassName,
    id,
    'aria-describedby': ariaDescribedBy,
    ...props
  },
  ref
) {
  const autoId = useId();
  const inputId = id || autoId;
  const errorId = error ? `${inputId}-error` : undefined;
  const hintId = hint ? `${inputId}-hint` : undefined;
  const describedBy = [ariaDescribedBy, errorId, hintId].filter(Boolean).join(' ') || undefined;

  const sizeStyles = {
    sm: 'h-8 px-2.5 text-[var(--text-sm)]',
    md: 'h-9 px-3 text-[var(--text-body)]',
    lg: 'h-10 px-3.5 text-[var(--text-body)]',
  };

  return (
    <div className={clsx('w-full', containerClassName)}>
      {label && (
        <label
          htmlFor={inputId}
          className="block text-[var(--text-sm)] text-[var(--color-text-muted)] mb-1.5 font-medium"
        >
          {label}
        </label>
      )}
      <input
        ref={ref}
        id={inputId}
        type={type}
        disabled={disabled}
        readOnly={readOnly}
        aria-invalid={error ? 'true' : 'false'}
        aria-describedby={describedBy}
        className={clsx(
          `
            w-full
            bg-[var(--color-bg-elevated)]
            text-[var(--color-text)]
            placeholder:text-[var(--color-text-subtle)]
            border border-[var(--color-border-strong)]
            rounded-[var(--radius-sm)]
            transition-colors duration-[var(--duration-fast)] ease-[var(--ease-out)]
            focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-focus-ring)] focus-visible:border-[var(--color-primary)]
            disabled:opacity-50 disabled:cursor-not-allowed
            selection:bg-[var(--color-primary-weak)] selection:text-[var(--color-primary)]
          `,
          sizeStyles[size] || sizeStyles.md,
          error && 'border-[var(--color-danger)] focus-visible:ring-[var(--color-danger)]',
          className
        )}
        {...props}
      />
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

Input.displayName = 'Input';

export const Textarea = forwardRef(function Textarea(
  {
    label,
    error,
    hint,
    disabled,
    readOnly,
    className,
    containerClassName,
    id,
    rows = 3,
    ...props
  },
  ref
) {
  const autoId = useId();
  const textareaId = id || autoId;
  const errorId = error ? `${textareaId}-error` : undefined;
  const hintId = hint ? `${textareaId}-hint` : undefined;
  const describedBy = [errorId, hintId].filter(Boolean).join(' ') || undefined;

  return (
    <div className={clsx('w-full', containerClassName)}>
      {label && (
        <label
          htmlFor={textareaId}
          className="block text-[var(--text-sm)] text-[var(--color-text-muted)] mb-1.5 font-medium"
        >
          {label}
        </label>
      )}
      <textarea
        ref={ref}
        id={textareaId}
        disabled={disabled}
        readOnly={readOnly}
        aria-invalid={error ? 'true' : 'false'}
        aria-describedby={describedBy}
        rows={rows}
        className={clsx(
          `
            w-full px-3 py-2
            bg-[var(--color-bg-elevated)]
            text-[var(--color-text)]
            placeholder:text-[var(--color-text-subtle)]
            border border-[var(--color-border-strong)]
            rounded-[var(--radius-sm)]
            transition-colors duration-[var(--duration-fast)] ease-[var(--ease-out)]
            focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-focus-ring)] focus-visible:border-[var(--color-primary)]
            disabled:opacity-50 disabled:cursor-not-allowed
            resize-y min-h-[76px]
            font-body text-[var(--text-body)] leading-[var(--leading-relaxed)]
            selection:bg-[var(--color-primary-weak)] selection:text-[var(--color-primary)]
          `,
          error && 'border-[var(--color-danger)] focus-visible:ring-[var(--color-danger)]',
          className
        )}
        {...props}
      />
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

Textarea.displayName = 'Textarea';
