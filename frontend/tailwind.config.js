/** @type {import('tailwindcss').Config} */
export default {
  content: [
    "./index.html",
    "./src/**/*.{js,ts,jsx,tsx}",
  ],
  theme: {
    extend: {
      colors: {
        // Design tokens - semantic colors
        bg: {
          DEFAULT: 'var(--color-bg)',
          deep: 'var(--color-bg-deep)',
          elevated: 'var(--color-bg-elevated)',
        },
        surface: {
          DEFAULT: 'var(--color-surface)',
          elevated: 'var(--color-surface-elevated)',
          overlay: 'var(--color-surface-overlay)',
        },
        border: {
          DEFAULT: 'var(--color-border)',
          strong: 'var(--color-border-strong)',
        },
        text: {
          DEFAULT: 'var(--color-text)',
          muted: 'var(--color-text-muted)',
          subtle: 'var(--color-text-subtle)',
          inverse: 'var(--color-text-inverse)',
        },
        primary: {
          DEFAULT: 'var(--color-primary)',
          weak: 'var(--color-primary-weak)',
          strong: 'var(--color-primary-strong)',
          foreground: 'var(--color-primary-foreground)',
        },
        secondary: {
          DEFAULT: 'var(--color-secondary)',
          weak: 'var(--color-secondary-weak)',
        },
        accent: {
          DEFAULT: 'var(--color-accent)',
          weak: 'var(--color-accent-weak)',
        },
        success: {
          DEFAULT: 'var(--color-success)',
          weak: 'var(--color-success-weak)',
        },
        warning: {
          DEFAULT: 'var(--color-warning)',
          weak: 'var(--color-warning-weak)',
        },
        danger: {
          DEFAULT: 'var(--color-danger)',
          weak: 'var(--color-danger-weak)',
        },
      },
      fontFamily: {
        heading: ['var(--font-heading)'],
        body: ['var(--font-body)'],
        data: ['var(--font-data)'],
      },
      fontSize: {
        'display': ['32px', { lineHeight: '1.2', fontWeight: '700' }],
        'h1': ['24px', { lineHeight: '1.3', fontWeight: '600' }],
        'h2': ['20px', { lineHeight: '1.3', fontWeight: '600' }],
        'h3': ['16px', { lineHeight: '1.4', fontWeight: '600' }],
        'body': ['14px', { lineHeight: '1.5', fontWeight: '400' }],
        'sm': ['13px', { lineHeight: '1.5', fontWeight: '400' }],
        'xs': ['12px', { lineHeight: '1.5', fontWeight: '400' }],
        'label': ['11px', { lineHeight: '1.4', fontWeight: '600' }],
        'caption': ['11px', { lineHeight: '1.4', fontWeight: '400' }],
      },
      spacing: {
        '0': '0',
        '1': '4px',
        '2': '8px',
        '3': '12px',
        '4': '16px',
        '5': '20px',
        '6': '24px',
        '8': '32px',
        '10': '40px',
        '12': '48px',
        '16': '64px',
      },
      borderRadius: {
        'none': '0',
        'sm': '6px',
        'DEFAULT': '10px',
        'md': '12px',
        'lg': '16px',
        'xl': '22px',
        'pill': '9999px',
      },
      boxShadow: {
        'sm': '0 1px 2px rgba(0,0,0,0.05), 0 1px 1px rgba(0,0,0,0.03)',
        'DEFAULT': '0 4px 12px rgba(0,0,0,0.15), 0 2px 4px rgba(0,0,0,0.08)',
        'md': '0 8px 24px rgba(0,0,0,0.18), 0 4px 8px rgba(0,0,0,0.1)',
        'lg': '0 16px 48px rgba(0,0,0,0.22), 0 8px 16px rgba(0,0,0,0.12)',
        'xl': '0 24px 64px rgba(0,0,0,0.28), 0 12px 24px rgba(0,0,0,0.15)',
        'card': '0 2px 8px rgba(0,0,0,0.12), inset 0 1px 0 rgba(255,255,255,0.05)',
        'card-hover': '0 8px 24px rgba(0,0,0,0.18), inset 0 1px 0 rgba(255,255,255,0.08)',
        'primary-glow': '0 0 16px rgba(var(--color-primary-rgb), 0.4), 0 0 32px rgba(var(--color-primary-rgb), 0.15)',
        'success-glow': '0 0 16px rgba(var(--color-success-rgb), 0.35)',
        'danger-glow': '0 0 16px rgba(var(--color-danger-rgb), 0.35)',
      },
      transitionDuration: {
        'fast': '120ms',
        'DEFAULT': '180ms',
        'slow': '280ms',
      },
      transitionTimingFunction: {
        'ease-out': 'cubic-bezier(0.16, 1, 0.3, 1)',
        'ease-in-out': 'cubic-bezier(0.4, 0, 0.2, 1)',
      },
      zIndex: {
        'dropdown': '100',
        'sticky': '200',
        'drawer': '300',
        'modal': '400',
        'popover': '500',
        'toast': '600',
        'tooltip': '700',
      },
      screens: {
        'xs': '480px',
        'sm': '640px',
        'md': '768px',
        'lg': '1024px',
        'xl': '1280px',
        '2xl': '1536px',
        'tablet': '900px',
      },
    },
  },
  plugins: [],
}