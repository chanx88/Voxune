import { create } from 'zustand'

export type ThemeMode = 'system' | 'light' | 'dark'
export type ResolvedTheme = 'light' | 'dark'

const STORAGE_KEY = 'voxune-theme-mode'

function getSystemTheme(): ResolvedTheme {
  return window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

function readMode(): ThemeMode {
  const saved = localStorage.getItem(STORAGE_KEY)
  return saved === 'light' || saved === 'dark' || saved === 'system' ? saved : 'system'
}

interface ThemeState {
  mode: ThemeMode
  resolved: ResolvedTheme
  setMode: (mode: ThemeMode) => void
  setSystemTheme: (theme: ResolvedTheme) => void
}

export const useThemeStore = create<ThemeState>((set, get) => ({
  mode: readMode(),
  resolved: readMode() === 'system' ? getSystemTheme() : readMode() as ResolvedTheme,
  setMode: (mode) => {
    localStorage.setItem(STORAGE_KEY, mode)
    set({ mode, resolved: mode === 'system' ? getSystemTheme() : mode })
  },
  setSystemTheme: (resolved) => {
    if (get().mode === 'system') set({ resolved })
  },
}))

/** 同步 <html> 属性，供普通 CSS 和内联样式中的语义变量使用。 */
export function applyThemeToDocument(resolved: ResolvedTheme) {
  document.documentElement.dataset.theme = resolved
  document.documentElement.style.colorScheme = resolved
}

let mediaQuery: MediaQueryList | null = null
let initialized = false

/** 主窗口与桌面歌词窗口都调用一次；监听器只初始化一次。 */
export function initThemeSync() {
  const { resolved, setSystemTheme } = useThemeStore.getState()
  applyThemeToDocument(resolved)

  if (initialized || !window.matchMedia) return
  initialized = true
  mediaQuery = window.matchMedia('(prefers-color-scheme: dark)')
  const onChange = (event: MediaQueryListEvent) => setSystemTheme(event.matches ? 'dark' : 'light')
  mediaQuery.addEventListener?.('change', onChange)

  useThemeStore.subscribe((state, previous) => {
    if (state.resolved !== previous.resolved) applyThemeToDocument(state.resolved)
  })
}
