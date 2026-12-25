import { useEffect } from 'react'
import { Layout } from 'antd'
import { useLocation } from 'react-router-dom'
import { listen } from '@tauri-apps/api/event'
import TitleBar from './TitleBar'
import OnboardingBanner from './OnboardingBanner'
import OnboardingWizard from './OnboardingWizard'
import DataDirGuard from './DataDirGuard'
import DataDirSetup from './DataDirSetup'
import AboutDialog from './AboutDialog'
import { useAboutStore } from '@/store/aboutStore'

const { Content } = Layout

interface Props {
  children: React.ReactNode
}

export default function AppLayout({ children }: Props) {
  const location = useLocation()
  const isPlayer = location.pathname === '/player'
  // macOS 菜单栏的「关于 Voxune」是原生菜单项，只能靠事件回传，挂在全局才在任何页面都能打开
  useEffect(() => {
    let unlisten: (() => void) | undefined
    listen('open-about', () => useAboutStore.getState().show()).then((fn) => {
      unlisten = fn
    })
    return () => unlisten?.()
  }, [])

  return (
    <Layout style={{ minHeight: '100vh', background: 'var(--color-bg-app)' }}>
      <TitleBar />
      <DataDirSetup />
      <DataDirGuard />
      {/* 向导只在数据目录落定后出现，与 DataDirSetup 互斥，不会两个弹层叠着问 */}
      <OnboardingWizard />
      <AboutDialog />

      <Content
        className={isPlayer ? 'app-content--player' : undefined}
        style={isPlayer ? undefined : {
          padding: '28px 32px',
          maxWidth: 1200,
          margin: '0 auto',
          width: '100%',
        }}
      >
        <OnboardingBanner />
        {children}
      </Content>
    </Layout>
  )
}
