import { useState, useEffect, useRef } from 'react'
import { Link, useLocation } from 'react-router-dom'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  ThunderboltOutlined,
  SoundOutlined,
  ScissorOutlined,
  SettingOutlined,
  AppstoreOutlined,
  CustomerServiceFilled,
  CloudDownloadOutlined,
  DownOutlined,
} from '@ant-design/icons'

import { useI18n } from '../i18n'
import { VoxMark } from './VoxMark'
import UpdateButton from './UpdateButton'

/**
 * 顶栏导航。全部用 `<Link>`：标题栏整条是拖拽区，`startDragging()` 在 Windows 上会吃掉
 * 这次 mousedown 之后的 click，所以下拉菜单 / 弹层这类二级入口不可靠（Windows 用户反馈
 * 「高级模式」里的人声分离与语音转换点了没反应，就是这个链路脆弱）。`<a>` 命中
 * NON_DRAG_SELECTOR 里的 `a`，既不触发拖拽也不经过任何弹层判定。
 * 顺序：主流程 → 分隔线 → 手动分步（弱化）→ 设置固定末尾。
 */
type NavItem = {
  key: string
  navKey: string
  icon: React.ReactNode
  /** 手动分步的老流程，视觉上弱于主流程 */
  muted?: boolean
}

const ADVANCED_ITEMS: NavItem[] = [
  { key: '/train', navKey: 'nav.train', icon: <ThunderboltOutlined /> },
  { key: '/models', navKey: 'nav.models', icon: <AppstoreOutlined /> },
  { key: '/uvr', navKey: 'nav.uvr', icon: <ScissorOutlined /> },
  { key: '/infer', navKey: 'nav.infer', icon: <SoundOutlined /> },
]

const navItemStyle = (isActive: boolean, muted = false): React.CSSProperties => ({
  display: 'flex',
  alignItems: 'center',
  gap: 6,
  padding: '5px 10px',
  borderRadius: 'var(--radius-md)',
  fontSize: 12.5,
  fontWeight: isActive ? 600 : 400,
  color: isActive
    ? 'var(--color-primary-hover)'
    : muted
      ? 'var(--color-text-tertiary)'
      : 'var(--color-text-secondary)',
  background: isActive ? 'var(--color-primary-subtle)' : 'transparent',
  textDecoration: 'none',
  transition: 'var(--transition-fast)',
  border: isActive ? '1px solid var(--color-primary-border)' : '1px solid transparent',
  cursor: 'pointer',
  whiteSpace: 'nowrap',
})

const isMac = navigator.platform.toUpperCase().indexOf('MAC') >= 0

/** 落在这些元素上不发起窗口拖动 */
const NON_DRAG_SELECTOR = 'a,button,input,select,textarea,[role="button"],[role="combobox"],[data-no-drag],.ant-btn,.ant-dropdown-trigger,.ant-popover,.ant-dropdown'

/** 两次按下间隔小于这个值且位置几乎不变，视为双击标题栏 */
const DOUBLE_CLICK_MS = 400

export default function TitleBar() {
  const location = useLocation()
  const { t } = useI18n()
  const active = location.pathname
  /** 首页与 `/cover` 是同一个页面，高亮一并处理。 */
  const coverActive = active === '/' || active === '/cover'
  const [maximized, setMaximized] = useState(false)
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const advancedRef = useRef<HTMLDivElement>(null)
  const lastPressRef = useRef({ x: 0, y: 0, at: 0 })
  const isPlayer = active === '/player'

  useEffect(() => {
    if (!advancedOpen) return
    const closeOnOutside = (event: MouseEvent) => {
      if (!advancedRef.current?.contains(event.target as Node)) setAdvancedOpen(false)
    }
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setAdvancedOpen(false)
    }
    document.addEventListener('mousedown', closeOnOutside)
    document.addEventListener('keydown', closeOnEscape)
    return () => {
      document.removeEventListener('mousedown', closeOnOutside)
      document.removeEventListener('keydown', closeOnEscape)
    }
  }, [advancedOpen])

  useEffect(() => {
    const win = getCurrentWindow()
    win
      .isMaximized()
      .then(setMaximized)
      .catch(() => {})
    const unsub = win.onResized(() => {
      win
        .isMaximized()
        .then(setMaximized)
        .catch(() => {})
    })
    return () => {
      unsub.then((fn) => fn()).catch(() => {})
    }
  }, [])

  // 权限缺失或系统拒绝时静默失败即可，不能留 unhandled rejection
  const handleMinimize = () => {
    getCurrentWindow()
      .minimize()
      .catch(() => {})
  }
  const handleMaximize = () => {
    getCurrentWindow()
      .toggleMaximize()
      .catch(() => {})
  }
  const handleClose = () => {
    getCurrentWindow()
      .close()
      .catch(() => {})
  }

  /**
   * 无边框窗口拖动。`data-tauri-drag-region` 与 Windows 上的系统文件拖放互斥
   * （开启拖放后拖不动窗口），所以统一走 startDragging，双击最大化在 JS 侧判定。
   */
  const handleWindowDrag = (event: React.MouseEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    if ((event.target as HTMLElement).closest(NON_DRAG_SELECTOR)) return

    const previous = lastPressRef.current
    const now = Date.now()
    const doubleClick =
      now - previous.at < DOUBLE_CLICK_MS &&
      Math.abs(event.clientX - previous.x) < 6 &&
      Math.abs(event.clientY - previous.y) < 6
    lastPressRef.current = { x: event.clientX, y: event.clientY, at: now }

    if (doubleClick) {
      lastPressRef.current.at = 0
      handleMaximize()
      return
    }
    getCurrentWindow()
      .startDragging()
      .catch(() => {})
  }

  return (
    <div
      onMouseDown={handleWindowDrag}
      style={{
        position: 'sticky',
        top: 0,
        zIndex: 100,
        display: 'flex',
        alignItems: 'center',
        height: isPlayer ? 64 : 48,
        padding: isMac ? '0 12px 0 0' : '0 12px',
        background: 'var(--color-titlebar-bg)',
        backdropFilter: 'blur(16px)',
        WebkitBackdropFilter: 'blur(16px)',
        borderBottom: '1px solid var(--color-border-subtle)',
        userSelect: 'none',
      }}
    >
      {/* macOS traffic lights */}
      {isMac && (
        <div
          style={{
            display: 'flex',
            gap: 8,
            paddingLeft: 14,
            paddingRight: 16,
            flexShrink: 0,
            alignItems: 'center',
          }}
        >
          <WindowButton color="#ff5f57" onClick={handleClose} label={t('common.close')} icon="✕" />
          <WindowButton color="#febc2e" onClick={handleMinimize} label={t('shell.win_minimize')} icon="─" />
          <WindowButton color="#28c840" onClick={handleMaximize} label={maximized ? t('shell.win_restore') : t('shell.win_maximize')} icon="▢" />
        </div>
      )}

      {/* Logo */}
      <Link
        to="/"
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          textDecoration: 'none',
          flexShrink: 0,
          marginRight: 28,
        }}
      >
        <div style={{ filter: 'drop-shadow(0 2px 6px rgba(99,102,241,0.45))' }}>
          <VoxMark size={26} />
        </div>
        <span
          style={{
            fontSize: 14,
            fontWeight: 600,
            color: 'var(--color-text-primary)',
            letterSpacing: '-0.01em',
          }}
        >
          Voxune
        </span>
      </Link>

      {/* Nav 用 flex:1 撑开，右侧大片空白靠事件冒泡交给外层 handleWindowDrag */}
      <nav
        className="app-titlebar-nav"
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 2,
          flex: 1,
          minWidth: 0,
          alignSelf: 'stretch',
        }}
      >
        <Link to="/player" style={navItemStyle(isPlayer)} className={isPlayer ? 'app-nav-main-link' : undefined}>
          {isPlayer && <CustomerServiceFilled />}{t('nav.play')}
        </Link>
        <Link to="/cover" style={navItemStyle(coverActive)} className={coverActive ? 'app-nav-main-link' : undefined}>
          {t('nav.cover')}
        </Link>
        <Link
          to="/songs"
          style={navItemStyle(active === '/songs')}
          className={`app-songs-nav${active === '/songs' ? ' app-nav-main-link' : ''}`}
        >
          {active === '/songs' && <CloudDownloadOutlined />}{t('nav.songs')}
        </Link>
        <Link to="/live" style={navItemStyle(active === '/live')} className={active === '/live' ? 'app-nav-main-link' : undefined}>
          {t('nav.ai_sing')}
        </Link>
        <div className="app-advanced-nav" ref={advancedRef} data-no-drag>
          <button
            type="button"
            aria-haspopup="menu"
            aria-expanded={advancedOpen}
            className={`app-advanced-trigger ${ADVANCED_ITEMS.some((item) => item.key === active) ? 'has-active-child' : ''}`}
            style={navItemStyle(ADVANCED_ITEMS.some((item) => item.key === active))}
            onClick={() => setAdvancedOpen((open) => !open)}
          >
            {t('nav.advanced')}<DownOutlined className={advancedOpen ? 'is-open' : ''} />
          </button>
          {advancedOpen && (
            <div className="app-advanced-menu" role="menu">
              {ADVANCED_ITEMS.map((item) => (
                <Link
                  key={item.key}
                  to={item.key}
                  role="menuitem"
                  className={active === item.key ? 'is-active' : ''}
                  onClick={() => setAdvancedOpen(false)}
                >
                  {item.icon}
                  <span><strong>{t(item.navKey)}</strong><small>{t(`nav.${item.key.slice(1)}_desc` as never)}</small></span>
                </Link>
              ))}
            </div>
          )}
        </div>
      </nav>

      <div data-no-drag style={{ flexShrink: 0, marginRight: 4 }}>
        <Link
          to="/settings"
          className="app-settings-link"
          aria-label={t('nav.settings')}
          title={t('nav.settings')}
          data-testid="app-settings-nav"
        >
          <SettingOutlined />
        </Link>
      </div>

      {/* 播放器顶栏只保留最右侧设置；更新实例保持挂载以延续检查和下载状态。 */}
      <div data-no-drag style={{ flexShrink: 0, marginLeft: 8, marginRight: isMac ? 4 : 0, display: isPlayer ? 'none' : 'block' }}>
        <UpdateButton />
      </div>

      {/* Windows/Linux window controls */}
      {!isMac && (
        <div style={{ display: 'flex', gap: 0, flexShrink: 0, marginLeft: 8 }}>
          <WinButton onClick={handleMinimize}>─</WinButton>
          <WinButton onClick={handleMaximize}>{maximized ? '❐' : '□'}</WinButton>
          <WinButton onClick={handleClose} hoverColor="#e81123">
            ✕
          </WinButton>
        </div>
      )}
    </div>
  )
}

function WindowButton({ color, onClick, label, icon }: { color: string; onClick: () => void; label: string; icon: string }) {
  const [hover, setHover] = useState(false)
  return (
    <div
      role="button"
      aria-label={label}
      onClick={onClick}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      style={{
        width: 12,
        height: 12,
        borderRadius: '50%',
        background: color,
        cursor: 'pointer',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        fontSize: 8,
        lineHeight: 1,
        color: 'rgba(0,0,0,0.5)',
        fontWeight: 700,
        transition: 'opacity 0.1s',
      }}
    >
      {hover && icon}
    </div>
  )
}

function WinButton({ onClick, children, hoverColor }: { onClick: () => void; children: React.ReactNode; hoverColor?: string }) {
  const [hover, setHover] = useState(false)
  return (
    <div
      role="button"
      onClick={onClick}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      style={{
        width: 44,
        height: 48,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        cursor: 'pointer',
        fontSize: 11,
        color: hover ? '#fff' : 'var(--color-text-secondary)',
        background: hover ? hoverColor || 'var(--color-bg-hover)' : 'transparent',
        transition: 'var(--transition-fast)',
      }}
    >
      {children}
    </div>
  )
}
