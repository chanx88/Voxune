import { BrowserRouter, Routes, Route, Navigate, useNavigate, useLocation } from 'react-router-dom'
import { ConfigProvider, theme } from 'antd'
import zhCN from 'antd/locale/zh_CN'
import enUS from 'antd/locale/en_US'
import { useEffect } from 'react'
import { listen } from '@tauri-apps/api/event'
import './styles/antd-overrides.css'
import AppLayout from './components/AppLayout'
import CoverPage from './pages/Cover'
import PlayerPage from './pages/Player'
import TrainPage from './pages/Train'
import InferPage from './pages/Infer'
import UVRPage from './pages/UVR'
import LiveSingingPage from './pages/LiveSinging'
import DesktopLyricsPage from './pages/DesktopLyrics'
import SettingsPage from './pages/Settings'
import ModelsPage from './pages/Models'
import SongsPage from './pages/Songs'
import { getAntdTokens, getAntdComponentTokens, darkThemePalette, lightThemePalette } from './styles/tokens'
import { initThemeSync, useThemeStore } from './store/themeStore'
import { initModelDownloadSync } from './store/modelDownloadStore'
import { initSongDownloadSync } from './store/downloadStore'
import { LocaleProvider, useI18n, type Lang } from './i18n'

const antdLocales: Record<Lang, any> = { zh: zhCN, en: enUS }

/** 监听 Tauri 后端事件（navigate / dock-focused）并执行路由跳转
 *  仅在主窗口生效，桌面歌词窗口不响应 */
function TauriEventRouter() {
  const navigate = useNavigate()
  const location = useLocation()
  useEffect(() => {
    // ⚠️ 桌面歌词窗口不响应路由跳转事件
    if (location.pathname === '/desktop-lyrics') return
    const unlistens: Array<() => void> = []
    listen<string>('navigate', e => navigate(e.payload))
      .then(fn => unlistens.push(fn))
    return () => unlistens.forEach(fn => fn())
  }, [location.pathname])
  return null
}

function AppInner() {
  const { lang } = useI18n()
  const resolvedTheme = useThemeStore((s) => s.resolved)
  const palette = resolvedTheme === 'dark' ? darkThemePalette : lightThemePalette
  const antdTheme = {
    algorithm: resolvedTheme === 'dark' ? theme.darkAlgorithm : theme.defaultAlgorithm,
    token: getAntdTokens(palette),
    components: getAntdComponentTokens(palette),
  }

  // 静态方法（message.xxx / Modal.confirm）不经过 React 树，拿不到 ConfigProvider 的
  // 主题与语言；注册 holderRender 后它们也会套用当前主题/语言，且 antd 的
  // “Static function can not consume context” 开发警告随之消除。
  useEffect(() => {
    ConfigProvider.config({
      holderRender: (children) => (
        <ConfigProvider locale={antdLocales[lang]} theme={antdTheme}>
          {children}
        </ConfigProvider>
      ),
    })
  }, [lang, resolvedTheme])

  useEffect(() => {
    initThemeSync()
  }, [])

  // 全局订阅模型下载事件：进入模型页即可看到正在进行的下载进度
  useEffect(() => {
    void initModelDownloadSync()
  }, [])

  // 全局订阅曲库下载进度：任务在后台跑，切到别的页面再回来也能看到实时状态
  useEffect(() => {
    void initSongDownloadSync()
  }, [])

  return (
    <ConfigProvider locale={antdLocales[lang]} theme={antdTheme}>
      <BrowserRouter>
        <TauriEventRouter />
        <Routes>
          {/* ⚠️ 桌面歌词路由必须排第一，不共享任何 catch-all
               否则 URL 匹配失败时落到 * 渲染整个 AppLayout（侧边栏+顶栏） */}
          <Route path="/desktop-lyrics" element={<DesktopLyricsPage />} />
          <Route path="*" element={
            <AppLayout>
              <Routes>
                <Route path="/" element={<CoverPage />} />
                <Route path="/cover" element={<CoverPage />} />
                <Route path="/songs" element={<SongsPage />} />
                <Route path="/player" element={<PlayerPage />} />
                <Route path="/train" element={<TrainPage />} />
                <Route path="/infer" element={<InferPage />} />
                <Route path="/uvr" element={<UVRPage />} />
                <Route path="/live" element={<LiveSingingPage />} />
                <Route path="/models" element={<ModelsPage />} />
                <Route path="/settings" element={<SettingsPage />} />
                <Route path="*" element={<Navigate to="/" replace />} />
              </Routes>
            </AppLayout>
          } />
        </Routes>
      </BrowserRouter>
    </ConfigProvider>
  )
}

export default function App() {
  return (
    <LocaleProvider>
      <AppInner />
    </LocaleProvider>
  )
}
