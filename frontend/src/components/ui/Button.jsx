import { forwardRef } from 'react';
import { clsx } from 'clsx';
import { Icon } from './Icon';

export const Button = forwardRef(function Button(
  {
    children,
    variant = 'primary',
    size = 'md',
    type = 'button',
    disabled,
    loading,
    fullWidth,
    icon,
    leftIcon,
    rightIcon,
    className,
    'aria-label': ariaLabel,
    ...props
  },
  ref
) {
  const baseStyles = `
    inline-flex items-center justify-center font-medium tabular-nums
    rounded-[var(--radius-sm)] cursor-pointer whitespace-nowrap
    transition-colors duration-[var(--duration-fast)] ease-[var(--ease-out)]
    focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-focus-ring)] focus-visible:ring-offset-2 focus-visible:ring-offset-[var(--color-bg)]
    disabled:opacity-50 disabled:cursor-not-allowed
    select-none
  `;

  const variantStyles = {
    primary: `
      bg-[var(--color-primary)] text-[var(--color-primary-foreground)]
      hover:bg-[color-mix(in_srgb,_var(--color-primary)_88%,_black)]
      active:bg-[color-mix(in_srgb,_var(--color-primary)_78%,_black)]
    `,
    secondary: `
      bg-[var(--color-surface-elevated)] text-[var(--color-text)]
      border border-[var(--color-border-strong)]
      hover:bg-[var(--color-surface-overlay)]
      active:bg-[var(--color-bg-hover)]
    `,
    outline: `
      bg-transparent text-[var(--color-text)]
      border border-[var(--color-border-strong)]
      hover:bg-[var(--color-surface-elevated)]
    `,
    ghost: `
      bg-transparent text-[var(--color-text-muted)]
      hover:bg-[var(--color-surface-elevated)] hover:text-[var(--color-text)]
      active:bg-[var(--color-surface-overlay)]
    `,
    danger: `
      bg-[var(--color-danger)] text-white
      hover:bg-[color-mix(in_srgb,_var(--color-danger)_88%,_black)]
      active:bg-[color-mix(in_srgb,_var(--color-danger)_78%,_black)]
    `,
    dangerGhost: `
      bg-transparent text-[var(--color-danger)]
      hover:bg-[var(--color-danger-weak)] hover:text-[var(--color-danger)]
      active:bg-[var(--color-danger-weak)]
    `,
  };

  const sizeStyles = {
    xs: 'h-7 px-2.5 text-[12px] gap-1',
    sm: 'h-8 px-3 text-[var(--text-sm)] gap-1.5',
    md: 'h-9 px-3.5 text-[var(--text-body)] gap-2',
    lg: 'h-11 px-5 text-[var(--text-h3)] gap-2',
    icon: 'h-9 w-9 p-0',
    iconSm: 'h-8 w-8 p-0',
  };

  const resolvedLeftIcon = leftIcon || (children ? icon : null);
  const iconOnly = !children && icon;
  const iconSize = size === 'xs' || size === 'sm' || size === 'iconSm' ? 15 : 16;

  const renderIcon = (ic) => {
    if (!ic) return null;
    if (typeof ic === 'string') {
      return <Icon name={ic} size={iconSize} />;
    }
    return ic;
  };

  return (
    <button
      ref={ref}
      type={type}
      className={clsx(
        baseStyles,
        variantStyles[variant] || variantStyles.primary,
        sizeStyles[size] || sizeStyles.md,
        fullWidth && 'w-full',
        className
      )}
      disabled={disabled || loading}
      aria-label={ariaLabel}
      aria-busy={loading}
      {...props}
    >
      {loading ? (
        <Icon name="loader-2" size={iconSize} className="animate-spin" />
      ) : (
        renderIcon(iconOnly || resolvedLeftIcon)
      )}
      {children}
      {!loading && renderIcon(rightIcon)}
    </button>
  );
});

Button.displayName = 'Button';

export const IconButton = forwardRef(function IconButton(
  {
    children,
    variant = 'ghost',
    size = 'icon',
    disabled,
    'aria-label': ariaLabel,
    className,
    ...props
  },
  ref
) {
  return (
    <Button
      ref={ref}
      variant={variant}
      size={size}
      disabled={disabled}
      aria-label={ariaLabel}
      className={clsx('p-0', className)}
      {...props}
    >
      {children}
    </Button>
  );
});

IconButton.displayName = 'IconButton';
