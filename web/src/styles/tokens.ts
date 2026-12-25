/**
 * Design System Tokens
 * Single source of truth for all visual constants.
 * Import from here instead of hardcoding values in components.
 */

// ─── Color Palette ───────────────────────────────────────────────────────────

export const palette = {
  // Brand
  violet50:  '#f5f3ff',
  violet100: '#ede9fe',
  violet200: '#ddd6fe',
  violet300: '#c4b5fd',
  violet400: '#a78bfa',
  violet500: '#8b5cf6',
  violet600: '#7c3aed',
  violet700: '#6d28d9',
  violet800: '#5b21b6',
  violet900: '#4c1d95',

  // Neutral (dark-first)
  neutral0:   '#ffffff',
  neutral50:  '#f8fafc',
  neutral100: '#f1f5f9',
  neutral200: '#e2e8f0',
  neutral300: '#cbd5e1',
  neutral400: '#94a3b8',
  neutral500: '#64748b',
  neutral600: '#475569',
  neutral700: '#334155',
  neutral800: '#1e293b',
  neutral850: '#141c2e',
  neutral900: '#0f172a',
  neutral950: '#080e1a',

  // Surface layers
  surface0: '#07090f',   // app background
  surface1: '#0d1117',   // base card
  surface2: '#131920',   // elevated card
  surface3: '#1a2232',   // hover / active

  // Semantic
  green400:  '#4ade80',
  green500:  '#22c55e',
  green600:  '#16a34a',
  amber400:  '#fbbf24',
  amber500:  '#f59e0b',
  red400:    '#f87171',
  red500:    '#ef4444',
  blue400:   '#60a5fa',
  blue500:   '#3b82f6',
} as const

// ─── Semantic Tokens ─────────────────────────────────────────────────────────

export const color = {
  // Brand
  primary:        palette.violet500,
  primaryHover:   palette.violet400,
  primaryActive:  palette.violet600,
  primarySubtle:  'rgba(139,92,246,0.12)',
  primaryBorder:  'rgba(139,92,246,0.30)',

  // Backgrounds
  bgApp:          palette.surface0,
  bgBase:         palette.surface1,
  bgElevated:     palette.surface2,
  bgHover:        palette.surface3,
  bgOverlay:      'rgba(7,9,15,0.85)',

  // Borders
  borderSubtle:   'rgba(255,255,255,0.06)',
  borderDefault:  'rgba(255,255,255,0.10)',
  borderStrong:   'rgba(255,255,255,0.18)',

  // Text
  textPrimary:    palette.neutral50,
  textSecondary:  palette.neutral400,
  textTertiary:   '#8290a6',
  textDisabled:   palette.neutral600,
  textInverse:    palette.neutral900,

  // Status
  success:        palette.green500,
  successSubtle:  'rgba(34,197,94,0.10)',
  successBorder:  'rgba(34,197,94,0.25)',
  warning:        palette.amber500,
  warningSubtle:  'rgba(245,158,11,0.10)',
  warningBorder:  'rgba(245,158,11,0.25)',
  error:          palette.red500,
  errorSubtle:    'rgba(239,68,68,0.10)',
  errorBorder:    'rgba(239,68,68,0.25)',
  info:           palette.blue500,
  infoSubtle:     'rgba(59,130,246,0.10)',
  infoBorder:     'rgba(59,130,246,0.25)',
} as const

// ─── Typography ──────────────────────────────────────────────────────────────

export const font = {
  family: "-apple-system, BlinkMacSystemFont, 'Inter', 'Segoe UI', Roboto, 'Helvetica Neue', Arial, sans-serif",
  familyMono: "'JetBrains Mono', 'Fira Code', 'Cascadia Code', Menlo, Monaco, 'Courier New', monospace",

  size: {
    xs:   11,
    sm:   12,
    base: 13,
    md:   14,
    lg:   15,
    xl:   16,
    '2xl': 18,
    '3xl': 20,
    '4xl': 24,
  },

  weight: {
    normal:   400,
    medium:   500,
    semibold: 600,
    bold:     700,
  },

  lineHeight: {
    tight:  1.3,
    normal: 1.5,
    loose:  1.75,
  },
} as const

// ─── Spacing ─────────────────────────────────────────────────────────────────

export const space = {
  0:   0,
  1:   4,
  2:   8,
  3:   12,
  4:   16,
  5:   20,
  6:   24,
  7:   28,
  8:   32,
  10:  40,
  12:  48,
  16:  64,
} as const

// ─── Border Radius ───────────────────────────────────────────────────────────

export const radius = {
  sm:   4,
  md:   6,
  lg:   8,
  xl:   10,
  '2xl': 12,
  '3xl': 16,
  full: 9999,
} as const

// ─── Shadows ─────────────────────────────────────────────────────────────────

export const shadow = {
  sm:  '0 1px 2px rgba(0,0,0,0.4)',
  md:  '0 4px 12px rgba(0,0,0,0.5)',
  lg:  '0 8px 24px rgba(0,0,0,0.6)',
  xl:  '0 16px 48px rgba(0,0,0,0.7)',
  glow: '0 0 20px rgba(139,92,246,0.25)',
} as const

// ─── Transitions ─────────────────────────────────────────────────────────────

export const transition = {
  fast:   'all 0.12s ease',
  base:   'all 0.18s ease',
  slow:   'all 0.28s ease',
  spring: 'all 0.22s cubic-bezier(0.34,1.56,0.64,1)',
} as const

// ─── Layout ──────────────────────────────────────────────────────────────────

export const layout = {
  headerHeight:   56,
  sidebarWidth:   220,
  contentMaxWidth: 1200,
  contentPadding: 32,
} as const

// ─── Ant Design Theme Tokens ─────────────────────────────────────────────────

export interface ThemePalette {
  primary: string
  primaryHover: string
  primaryActive: string
  primarySubtle: string
  bgApp: string
  bgBase: string
  bgElevated: string
  bgHover: string
  borderSubtle: string
  borderDefault: string
  borderStrong: string
  textPrimary: string
  textSecondary: string
  textTertiary: string
  textDisabled: string
  success: string
  warning: string
  error: string
  info: string
  successSubtle: string
  successBorder: string
  warningSubtle: string
  warningBorder: string
  errorSubtle: string
  errorBorder: string
  infoSubtle: string
  infoBorder: string
}

export const darkThemePalette: ThemePalette = {
  primary: color.primary,
  primaryHover: color.primaryHover,
  primaryActive: color.primaryActive,
  primarySubtle: color.primarySubtle,
  bgApp: color.bgApp,
  bgBase: color.bgBase,
  bgElevated: color.bgElevated,
  bgHover: color.bgHover,
  borderSubtle: color.borderSubtle,
  borderDefault: color.borderDefault,
  borderStrong: color.borderStrong,
  textPrimary: color.textPrimary,
  textSecondary: color.textSecondary,
  textTertiary: color.textTertiary,
  textDisabled: color.textDisabled,
  success: color.success,
  warning: color.warning,
  error: color.error,
  info: color.info,
  successSubtle: color.successSubtle,
  successBorder: color.successBorder,
  warningSubtle: color.warningSubtle,
  warningBorder: color.warningBorder,
  errorSubtle: color.errorSubtle,
  errorBorder: color.errorBorder,
  infoSubtle: color.infoSubtle,
  infoBorder: color.infoBorder,
}

export const lightThemePalette: ThemePalette = {
  primary: '#7c3aed',
  primaryHover: '#6d28d9',
  primaryActive: '#5b21b6',
  primarySubtle: 'rgba(124,58,237,0.09)',
  bgApp: '#f4f5f9',
  bgBase: '#f8f9fc',
  bgElevated: '#ffffff',
  bgHover: '#eef0f6',
  borderSubtle: 'rgba(15,23,42,0.07)',
  borderDefault: 'rgba(15,23,42,0.13)',
  borderStrong: 'rgba(15,23,42,0.22)',
  textPrimary: '#172033',
  textSecondary: '#526078',
  textTertiary: '#66748a',
  textDisabled: '#a4adbd',
  success: '#15803d',
  warning: '#b45309',
  error: '#dc2626',
  info: '#2563eb',
  successSubtle: 'rgba(22,163,74,0.08)',
  successBorder: 'rgba(22,163,74,0.24)',
  warningSubtle: 'rgba(217,119,6,0.09)',
  warningBorder: 'rgba(217,119,6,0.25)',
  errorSubtle: 'rgba(220,38,38,0.08)',
  errorBorder: 'rgba(220,38,38,0.24)',
  infoSubtle: 'rgba(37,99,235,0.08)',
  infoBorder: 'rgba(37,99,235,0.24)',
}

export function getAntdTokens(c: ThemePalette) {
  return {
    colorPrimary:       c.primary,
    colorLink:          c.primaryHover,
    colorSuccess:       c.success,
    colorWarning:       c.warning,
    colorError:         c.error,
    colorInfo:          c.info,

    borderRadius:       radius.lg,
    borderRadiusSM:     radius.md,
    borderRadiusLG:     radius.xl,

    fontFamily:         font.family,
    fontSize:           font.size.md,
    fontSizeSM:         font.size.base,
    fontSizeLG:         font.size.lg,

    controlHeight:      36,
    controlHeightSM:    28,
    controlHeightLG:    44,

    colorBgContainer:   c.bgElevated,
    colorBgElevated:    c.bgElevated,
    colorBgLayout:      c.bgApp,
    colorBgSpotlight:   c.bgHover,

    colorBorder:        c.borderDefault,
    colorBorderSecondary: c.borderSubtle,

    colorText:          c.textPrimary,
    colorTextSecondary: c.textSecondary,
    colorTextTertiary:  c.textTertiary,
    colorTextDisabled:  c.textDisabled,

    colorFill:          c.bgHover,
    colorFillSecondary: c.bgBase,
    colorFillTertiary:  c.bgHover,

    lineWidth:          1,
    lineType:           'solid',

    motionDurationFast: '0.12s',
    motionDurationMid:  '0.18s',
    motionDurationSlow: '0.28s',
  }
}

export function getAntdComponentTokens(c: ThemePalette) {
  return {
    Card: {
      paddingLG:        20,
      headerBg:         'transparent',
      colorBorderSecondary: c.borderSubtle,
    },
    Button: {
      controlHeight:    40,
      controlHeightSM:  30,
      controlHeightLG:  44,
      fontWeight:       font.weight.medium,
      primaryShadow:    'none',
      defaultShadow:    'none',
      dangerShadow:     'none',
    },
    Menu: {
      itemBg:           'transparent',
      itemSelectedBg:   c.primarySubtle,
      itemHoverBg:      c.bgHover,
      horizontalItemSelectedColor: c.primary,
      itemSelectedColor: c.primary,
      itemColor:        c.textSecondary,
      itemHoverColor:   c.textPrimary,
      activeBarBorderWidth: 0,
    },
    Input: {
      colorBgContainer: c.bgBase,
      activeBorderColor: c.primary,
      hoverBorderColor: c.borderStrong,
    },
    Select: {
      colorBgContainer: c.bgBase,
      optionSelectedBg: c.primarySubtle,
    },
    Slider: {
      trackBg:          c.primary,
      trackHoverBg:     c.primaryHover,
      handleColor:      c.primary,
      handleActiveColor: c.primaryHover,
      railBg:           c.bgHover,
      railHoverBg:      c.borderDefault,
    },
    Progress: {
      defaultColor:     c.primary,
    },
    Alert: {
      colorInfoBg:      c.infoSubtle,
      colorInfoBorder:  c.infoBorder,
      colorSuccessBg:   c.successSubtle,
      colorSuccessBorder: c.successBorder,
      colorWarningBg:   c.warningSubtle,
      colorWarningBorder: c.warningBorder,
      colorErrorBg:     c.errorSubtle,
      colorErrorBorder: c.errorBorder,
    },
    Collapse: {
      colorBgContainer: c.bgElevated,
      headerBg:         c.bgElevated,
      contentBg:        c.bgBase,
    },
    Descriptions: {
      colorSplit:       c.borderSubtle,
      labelBg:          c.bgBase,
    },
    Tag: {
      defaultBg:        c.bgHover,
      defaultColor:     c.textSecondary,
    },
    Badge: {
      colorBgContainer: c.bgElevated,
    },
    Steps: {
      colorPrimary:     c.primary,
      colorSplit:       c.borderSubtle,
    },
    Tabs: {
      inkBarColor:      c.primary,
      itemSelectedColor: c.primary,
      itemHoverColor:   c.textPrimary,
      itemColor:        c.textSecondary,
      cardBg:           c.bgElevated,
    },
    Modal: {
      contentBg:        c.bgElevated,
      headerBg:         c.bgElevated,
      footerBg:         c.bgElevated,
    },
    Drawer: {
      colorBgElevated:  c.bgElevated,
    },
    Table: {
      colorBgContainer: c.bgElevated,
      headerBg:         c.bgBase,
      rowHoverBg:       c.bgHover,
      borderColor:      c.borderSubtle,
    },
    Form: {
      labelColor:       c.textSecondary,
      labelFontSize:    font.size.base,
    },
  }
}
