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
        base: 'var(--bg-base)',
        surface: {
          DEFAULT: 'var(--glass-surface)',
          hover: 'var(--glass-surface-hover)',
          active: 'var(--glass-surface-active)',
        },
        border: {
          DEFAULT: 'var(--glass-border)',
          hover: 'var(--glass-border-hover)',
          focus: 'var(--glass-border-focus)',
        },
        content: {
          primary: 'var(--text-primary)',
          secondary: 'var(--text-secondary)',
          muted: 'var(--text-muted)',
        },
        accent: {
          primary: 'var(--accent-primary)',
          hover: 'var(--accent-hover)',
          secondary: 'var(--accent-secondary)',
        },
        status: {
          success: 'var(--success)',
          warning: 'var(--warning)',
          error: 'var(--error)',
          downloading: 'var(--status-downloading)',
          completed: 'var(--status-completed)',
          paused: 'var(--status-paused)',
          failed: 'var(--status-failed)',
          queued: 'var(--status-queued)',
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
