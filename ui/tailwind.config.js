// Chromium 109 (Windows 7 / 8.1 WebView2 v109.0.1518.140) compatible alpha helpers.
// Uses CSS Color 4 rgb(var(...) / alpha) instead of Chromium 111+ color-mix.
const withAlpha = (cssVar) => `rgb(var(${cssVar}-rgb) / <alpha-value>)`;
const withGlassAlpha = (cssVar) =>
  `rgb(var(${cssVar}-rgb) / calc(var(${cssVar}-alpha) * <alpha-value>))`;

/** @type {import('tailwindcss').Config} */
export default {
  content: [
    "./index.html",
    "./src/**/*.{js,ts,jsx,tsx}",
  ],
  darkMode: ['selector', '[data-theme="dark"]'],
  theme: {
    extend: {
      backgroundImage: {
        'gradient-progress': 'var(--gradient-progress)',
        'gradient-accent': 'var(--gradient-accent)',
        'gradient-accent-hover': 'var(--gradient-accent-hover)',
        'gradient-glass': 'var(--gradient-glass)',
      },
      colors: {
        base: withAlpha('--bg-base'),
        surface: {
          DEFAULT: withGlassAlpha('--glass-surface'),
          hover: withGlassAlpha('--glass-surface-hover'),
          active: withGlassAlpha('--glass-surface-active'),
        },
        border: {
          DEFAULT: withGlassAlpha('--glass-border'),
          hover: withGlassAlpha('--glass-border-hover'),
          focus: withGlassAlpha('--glass-border-focus'),
        },
        content: {
          primary: withAlpha('--text-primary'),
          secondary: withAlpha('--text-secondary'),
          muted: withAlpha('--text-muted'),
        },
        accent: {
          primary: withAlpha('--accent-primary'),
          hover: withAlpha('--accent-hover'),
          secondary: withAlpha('--accent-secondary'),
        },
        status: {
          success: withAlpha('--success'),
          warning: withAlpha('--warning'),
          error: withAlpha('--error'),
          downloading: withAlpha('--status-downloading'),
          completed: withAlpha('--status-completed'),
          paused: withAlpha('--status-paused'),
          failed: withAlpha('--status-failed'),
          queued: withAlpha('--status-queued'),
        },
      },
      fontFamily: {
        sans: ['Inter', '-apple-system', 'BlinkMacSystemFont', 'Segoe UI', 'Roboto', 'sans-serif'],
        mono: ['JetBrains Mono', 'Consolas', 'Courier New', 'monospace'],
      },
      borderRadius: {
        card: '12px',
        control: '8px',
        pill: '9999px',
      },
      backdropBlur: {
        glass: '20px',
      },
      boxShadow: {
        glass: '0 8px 32px 0 rgba(0, 0, 0, 0.25)',
        'glass-sm': '0 4px 16px 0 rgba(0, 0, 0, 0.15)',
        'glass-glow': '0 0 20px -5px var(--accent-primary)',
      },
      keyframes: {
        pulseSubtle: {
          '0%, 100%': { opacity: 1 },
          '50%': { opacity: 0.6 },
        },
      },
      animation: {
        'pulse-subtle': 'pulseSubtle 2s cubic-bezier(0.4, 0, 0.6, 1) infinite',
      },
    },
  },
  plugins: [],
};
