import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Button, Drawer, Dropdown, Empty, Input, Modal, Select, Slider, Spin, Tooltip, message } from 'antd'
import type { MenuProps } from 'antd'
import {
  CheckCircleOutlined,
  CheckOutlined,
  CloseOutlined,
  CopyOutlined,
  DeleteOutlined,
  DragOutlined,
  FolderOpenOutlined,
  CaretRightOutlined,
  MoreOutlined,
  PauseOutlined,
  ReloadOutlined,
  RetweetOutlined,
  SearchOutlined,
  SettingOutlined,
  SoundFilled,
  SoundOutlined,
  StarFilled,
  StarOutlined,
  StepBackwardOutlined,
  StepForwardOutlined,
  SwapOutlined,
  UnorderedListOutlined,
} from '@ant-design/icons'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { useLocation } from 'react-router-dom'
import { outputsApi } from '@/api/outputs'
import type { OutputItem } from '@/api/outputs'
import { workspaceApi } from '@/api/workspace'
import { formatDuration } from '@/lib/formatBytes'
import { useI18n } from '@/i18n'
import { usePlayerStore } from '@/store/playerStore'
import PlayerLyrics from '@/components/PlayerLyrics'
import { moveLyricLink } from '@/lib/lyricLinks'

type SortKey = 'newest' | 'oldest' | 'name' | 'duration'
type DrawerTab = 'library' | 'queue'

interface PlayerRouteState {
  path?: string
  queue?: OutputItem[]
  autoplay?: boolean
}

function songName(item: OutputItem | null | undefined) {
  if (!item) return ''
  const raw = item.song || item.path.split(/[\\/]/).pop() || ''
  return raw.replace(/\.[^.]+$/, '').replace(/^\d+[\s._-]+/, '').replace(/_/g, ' ')
}

function TrackCover({ item, className = '' }: { item: OutputItem | null | undefined; className?: string }) {
  const candidates = useMemo(() => {
    if (!item) return []
    const stem = item.path.replace(/\.[^.]+$/, '')
    return ['.jpg', '.png', '.webp'].map((extension) => ({
      path: stem + extension,
      url: convertFileSrc(stem + extension),
    }))
  }, [item?.path])
  const [source, setSource] = useState('')

  useEffect(() => {
    let disposed = false
    setSource('')
    if (candidates.length === 0) return
    void (async () => {
      for (const candidate of candidates) {
        try {
          const result = await invoke<{ exists: boolean }>('file_exists', { path: candidate.path })
          if (disposed) return
          if (result.exists) {
            setSource(candidate.url)
            return
          }
        } catch {
          // 浏览器测试 mock 或文件权限不可用时使用缺省封面，不影响播放。
        }
      }
    })()
    return () => { disposed = true }
  }, [candidates])

  if (source) return <img className={className} src={source} alt="" />
  return <span className={`${className} player-cover-fallback`}>{songName(item).slice(0, 1) || 'V'}</span>
}

export default function PlayerPage() {
  const { t } = useI18n()
  const location = useLocation()
  const routeState = location.state as PlayerRouteState | null
  const [items, setItems] = useState<OutputItem[]>([])
  const [loading, setLoading] = useState(true)
  const [query, setQuery] = useState('')
  const [drawerTab, setDrawerTab] = useState<DrawerTab>('library')
  const [favoritesOnly, setFavoritesOnly] = useState(false)
  const [drawerOpen, setDrawerOpen] = useState(false)
  const [sort, setSort] = useState<SortKey>('newest')
  const [lyricsSettingsOpen, setLyricsSettingsOpen] = useState(false)
  const [selectMode, setSelectMode] = useState(false)
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set())
  const [draggedPath, setDraggedPath] = useState<string | null>(null)
  const dragOverPath = useRef<string | null>(null)

  const queue = usePlayerStore((s) => s.queue)
  const currentItem = usePlayerStore((s) => s.currentItem)
  const currentPath = usePlayerStore((s) => s.currentPath)
  const isPlaying = usePlayerStore((s) => s.isPlaying)
  const isLoading = usePlayerStore((s) => s.isLoading)
  const position = usePlayerStore((s) => s.position)
  const duration = usePlayerStore((s) => s.duration)
  const volume = usePlayerStore((s) => s.volume)
  const muted = usePlayerStore((s) => s.muted)
  const mode = usePlayerStore((s) => s.mode)
  const error = usePlayerStore((s) => s.error)

  const playQueue = usePlayerStore((s) => s.playQueue)
  const togglePlay = usePlayerStore((s) => s.togglePlay)
  const next = usePlayerStore((s) => s.next)
  const previous = usePlayerStore((s) => s.previous)
  const seek = usePlayerStore((s) => s.seek)
  const setVolume = usePlayerStore((s) => s.setVolume)
  const toggleMuted = usePlayerStore((s) => s.toggleMuted)
  const cycleMode = usePlayerStore((s) => s.cycleMode)
  const removeFromQueue = usePlayerStore((s) => s.removeItem)
  const replaceItem = usePlayerStore((s) => s.replaceItem)
  const updateItem = usePlayerStore((s) => s.updateItem)
  const syncItems = usePlayerStore((s) => s.syncItems)
  const clearError = usePlayerStore((s) => s.clearError)
  const addToQueue = usePlayerStore((s) => s.addToQueue)
  const playNext = usePlayerStore((s) => s.playNext)
  const moveItem = usePlayerStore((s) => s.moveItem)
  const clearQueue = usePlayerStore((s) => s.clearQueue)

  const load = useCallback(async () => {
    setLoading(true)
    try {
      const all = await outputsApi.list()
      const works = all.filter((item) => item.kind === 'mixed')
      const previousPath = usePlayerStore.getState().currentPath
      const currentRemoved = !!previousPath && !works.some((item) => item.path === previousPath)
      setItems(works)
      syncItems(works)
      setSelectedPaths((previous) => new Set([...previous].filter((path) => works.some((item) => item.path === path))))
      if (currentRemoved && (!routeState?.path || routeState.path === previousPath)) {
        message.warning(t('player.remove_missing'))
      }
      return works
    } catch (e) {
      message.error(t('player.load_failed', { msg: e instanceof Error ? e.message : String(e) }))
      return []
    } finally {
      setLoading(false)
    }
  }, [routeState?.path, syncItems, t])

  useEffect(() => {
    let disposed = false
    void (async () => {
      const works = await load()
      if (disposed) return
      if (routeState?.path) {
        const routeQueue = routeState.queue?.filter((item) => item.kind === 'mixed')
        const candidate = routeQueue?.some((item) => item.path === routeState.path) ? routeQueue : works
        playQueue(candidate, routeState.path, routeState.autoplay !== false)
      } else if (usePlayerStore.getState().queue.length === 0 && works.length > 0) {
        const sessionPath = localStorage.getItem('voxune-cover-player-session-v1')
        let restorePath: string | undefined
        try {
          restorePath = sessionPath ? (JSON.parse(sessionPath) as { path?: string }).path : undefined
        } catch { /* ignore */ }
        playQueue(works, restorePath && works.some((x) => x.path === restorePath) ? restorePath : works[0].path, false)
      }
    })()
    return () => { disposed = true }
    // 路由参数只在从作品库进入时消费一次；刷新列表不应重置正在播放的队列。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const sourceItems = drawerTab === 'queue' ? queue : items
  const visibleItems = useMemo(() => {
    const normalized = query.trim().toLocaleLowerCase()
    const filtered = sourceItems.filter((item) => {
      if (favoritesOnly && !item.starred) return false
      if (!normalized) return true
      return [item.song, item.voice, item.path].some((value) => (value || '').toLocaleLowerCase().includes(normalized))
    })
    if (drawerTab === 'queue' && !query && !favoritesOnly) return filtered
    return [...filtered].sort((a, b) => {
      if (sort === 'oldest') return a.created_at - b.created_at
      if (sort === 'name') return (a.song || a.path).localeCompare(b.song || b.path, 'zh-CN')
      if (sort === 'duration') return (b.duration_secs || 0) - (a.duration_secs || 0)
      return b.created_at - a.created_at
    })
  }, [sourceItems, query, sort, favoritesOnly, drawerTab])

  const selectedItems = useMemo(() => items.filter((item) => selectedPaths.has(item.path)), [items, selectedPaths])

  const handleStar = async (item: OutputItem, forced?: boolean) => {
    const nextStarred = forced ?? !item.starred
    try {
      await outputsApi.setStarred(item.id, nextStarred)
      const updated = { ...item, starred: nextStarred }
      setItems((prev) => prev.map((x) => x.id === item.id ? updated : x))
      updateItem(updated)
    } catch (e) {
      message.error(e instanceof Error ? e.message : String(e))
    }
  }

  const handleFinalize = async (item: OutputItem) => {
    try {
      const result = await outputsApi.finalize(item.id)
      const updated: OutputItem = { ...item, path: result.path, finalized: true }
      moveLyricLink(item.path, result.path)
      setItems((prev) => prev.map((x) => x.id === item.id ? updated : x))
      setSelectedPaths((previous) => {
        if (!previous.has(item.path)) return previous
        const next = new Set(previous)
        next.delete(item.path)
        next.add(result.path)
        return next
      })
      replaceItem(item.path, updated)
      message.success(t('library.finalized', { name: result.path.split('/').pop() || '' }))
    } catch (e) {
      message.error(t('library.finalize_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  const handleDelete = (item: OutputItem) => {
    Modal.confirm({
      title: t('player.delete_title_v2'),
      content: t('player.delete_confirm_v2', { name: songName(item) }),
      okText: t('player.move_to_trash'),
      okType: 'danger',
      cancelText: t('common.cancel'),
      centered: true,
      onOk: async () => {
        try {
          await outputsApi.remove(item.path)
          removeFromQueue(item.path)
          setItems((prev) => prev.filter((x) => x.path !== item.path))
          setSelectedPaths((previous) => {
            const next = new Set(previous)
            next.delete(item.path)
            return next
          })
          message.success(t('library.moved_to_trash'))
        } catch (e) {
          message.error(t('library.delete_failed', { msg: e instanceof Error ? e.message : String(e) }))
        }
      },
    })
  }

  const handleReveal = async (item: OutputItem) => {
    try {
      await workspaceApi.revealInFolder(item.path)
    } catch (e) {
      message.error(t('library.reveal_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  const handleCopyPath = async (path: string) => {
    try {
      await navigator.clipboard.writeText(path)
      message.success(t('player.path_copied'))
    } catch {
      // WebView 未授予剪贴板权限时，定位文件仍是可用的替代操作。
    }
  }

  const playVisible = (item: OutputItem) => {
    playQueue(visibleItems, item.path, true)
    setDrawerOpen(false)
  }

  const openDrawer = (tab: DrawerTab = 'library') => {
    setDrawerTab(tab)
    setDrawerOpen(true)
  }

  const toggleSelected = (path: string) => {
    setSelectedPaths((previous) => {
      const next = new Set(previous)
      if (next.has(path)) next.delete(path)
      else next.add(path)
      return next
    })
  }

  const handleBatchAdd = () => {
    if (selectedItems.length === 0) return message.info(t('player.no_selection_actions'))
    selectedItems.forEach(addToQueue)
    message.success(t('player.selected_added', { count: selectedItems.length }))
  }

  const handleBatchStar = async () => {
    if (selectedItems.length === 0) return message.info(t('player.no_selection_actions'))
    for (const item of selectedItems) await handleStar(item, true)
  }

  const handleBatchFinalize = async () => {
    if (selectedItems.length === 0) return message.info(t('player.no_selection_actions'))
    for (const item of selectedItems) {
      if (!item.finalized) await handleFinalize(item)
    }
  }

  const handleBatchDelete = () => {
    if (selectedItems.length === 0) return message.info(t('player.no_selection_actions'))
    const count = selectedItems.length
    Modal.confirm({
      title: t('player.batch_delete_title', { count }),
      content: t('player.batch_delete_confirm', { count }),
      okText: t('player.move_to_trash'),
      okType: 'danger',
      cancelText: t('common.cancel'),
      centered: true,
      onOk: async () => {
        let failed = 0
        for (const item of selectedItems) {
          try {
            await outputsApi.remove(item.path)
            removeFromQueue(item.path)
            setItems((prev) => prev.filter((x) => x.path !== item.path))
          } catch {
            failed += 1
          }
        }
        setSelectedPaths(new Set())
        if (failed > 0) message.error(t('player.batch_delete_failed', { count: failed }))
        else message.success(t('library.moved_to_trash'))
      },
    })
  }

  const confirmClearQueue = () => {
    Modal.confirm({
      title: t('player.clear_queue_title'),
      content: t('player.clear_queue_confirm'),
      okText: t('player.clear_queue'),
      okType: 'danger',
      cancelText: t('common.cancel'),
      centered: true,
      onOk: () => {
        clearQueue()
        message.success(t('player.queue_cleared'))
      },
    })
  }

  const trackMenu = (item: OutputItem, inQueue = false): MenuProps => ({
    items: [
      { key: 'next', icon: <StepForwardOutlined />, label: t('player.play_next'), onClick: () => playNext(item) },
      ...(!inQueue && !queue.some((x) => x.path === item.path)
        ? [{ key: 'add', icon: <UnorderedListOutlined />, label: t('player.add_queue'), onClick: () => addToQueue(item) }]
        : []),
      { key: 'star', icon: <StarOutlined />, label: item.starred ? t('player.unstar') : t('player.star'), onClick: () => void handleStar(item) },
      ...(!item.finalized
        ? [{ key: 'finalize', icon: <CheckCircleOutlined />, label: t('library.finalize_tip'), onClick: () => void handleFinalize(item) }]
        : [{ key: 'finalized', icon: <CheckOutlined />, label: t('player.finalized'), disabled: true }]),
      { key: 'reveal', icon: <FolderOpenOutlined />, label: t('library.reveal_in_folder'), onClick: () => void handleReveal(item) },
      { key: 'copy', icon: <CopyOutlined />, label: t('library.copy_path'), onClick: () => void handleCopyPath(item.path) },
      { type: 'divider' as const },
      ...(inQueue
        ? [{ key: 'remove-queue', icon: <CloseOutlined />, label: t('player.remove_queue'), onClick: () => removeFromQueue(item.path) }]
        : []),
      { key: 'delete', danger: true, icon: <DeleteOutlined />, label: t('player.move_to_trash'), onClick: () => handleDelete(item) },
    ],
  })

  const modeLabel = mode === 'single' ? t('player.mode_single') : mode === 'shuffle' ? t('player.mode_shuffle') : t('player.mode_list')
  const ModeIcon = mode === 'shuffle' ? SwapOutlined : RetweetOutlined
  const effectiveDuration = duration || currentItem?.duration_secs || 0
  const favoriteCount = items.filter((item) => item.starred).length
  const currentIndex = queue.findIndex((item) => item.path === currentPath)

  return (
    <div className={`v2-player animate-fade-in ${isPlaying ? 'is-playing' : ''}`}>
      <div className="v2-ambient" aria-hidden>
        {currentItem && <TrackCover item={currentItem} className="v2-ambient__cover" />}
      </div>
      <div className="v2-scrim" aria-hidden />

      <div className="v2-page-head">
        <span>{t('player.title')}</span>
        <p>{t('player.subtitle')}</p>
      </div>

      <main className="v2-stage">
        <section className="v2-disc-pane" aria-label={t('player.now_playing')}>
          <div className="v2-disc-glow" />
          <div className="v2-disc-wrap">
            <div className="v2-disc">
              <div className="v2-disc-grooves" />
              <div className="v2-disc-shine" />
              <div className="v2-disc-center">
                <TrackCover item={currentItem} />
                {!currentItem && <span className="v2-disc-brand">VOXUNE COVER</span>}
              </div>
              <span className="v2-disc-hole" />
            </div>
            <span className="v2-tonearm"><i /></span>
          </div>
          <div className="v2-song-meta">
            <h2 data-testid="now-playing-title" title={currentItem?.path}>
              {songName(currentItem) || t('player.no_selection')}
            </h2>
            <p>{t('player.unknown_artist')}</p>
            {currentItem ? (
              <div className="v2-song-meta__facts">
                {currentItem.voice && <span>{t('player.voice', { name: currentItem.voice })}</span>}
                <span>{t('player.transpose', { value: currentItem.transpose >= 0 ? `+${currentItem.transpose}` : currentItem.transpose })}</span>
                {currentItem.finalized && <span className="v2-finalized"><CheckOutlined />{t('player.finalized')}</span>}
              </div>
            ) : (
              <div className="v2-song-meta__facts"><span>Voxune Cover</span></div>
            )}
            {currentItem && (
              <div className="v2-song-actions">
                <button type="button" className={`v2-star-button ${currentItem.starred ? 'is-starred' : ''}`} data-testid="current-star" data-starred={currentItem.starred} onClick={() => void handleStar(currentItem)}>
                  {currentItem.starred ? <StarFilled /> : <StarOutlined />}
                  <span>{currentItem.starred ? t('player.unstar') : t('player.star')}</span>
                </button>
                <Tooltip title={t('library.reveal_tip')}>
                  <button type="button" className="v2-icon-button" aria-label={t('library.reveal_tip')} onClick={() => void handleReveal(currentItem)}><FolderOpenOutlined /></button>
                </Tooltip>
                <Tooltip title={t('player.copy_path')}>
                  <button type="button" className="v2-icon-button" aria-label={t('player.copy_path')} onClick={() => void handleCopyPath(currentItem.path)}><CopyOutlined /></button>
                </Tooltip>
                <Dropdown menu={trackMenu(currentItem, queue.some((x) => x.path === currentItem.path))} trigger={['click']} placement="topRight">
                  <button type="button" className="v2-icon-button" aria-label={t('player.more_actions')}><MoreOutlined /></button>
                </Dropdown>
              </div>
            )}
          </div>
        </section>

        <section className="v2-lyrics-pane">
          <PlayerLyrics
            item={currentItem}
            duration={effectiveDuration}
            onSeek={seek}
            variant="immersive"
            settingsOpen={lyricsSettingsOpen}
            onSettingsClose={() => setLyricsSettingsOpen(false)}
          />
        </section>
      </main>

      {error && (
        <div className="player-playback-error" role="alert">
          {t(error)}
          <Button type="link" size="small" onClick={() => { clearError(); if (currentItem) playQueue(queue, currentItem.path, true) }}>{t('player.retry')}</Button>
        </div>
      )}

      <footer
        className="v2-player-bar"
        data-testid="player-now"
        data-current-path={currentPath || ''}
        data-playing={isPlaying}
        data-position={position}
        data-duration={effectiveDuration}
        data-volume={volume}
        data-muted={muted}
        data-mode={mode}
        data-queue={queue.map((x) => x.path).join('|')}
        data-error={error || ''}
      >
        <div className="v2-bar-progress">
          <span>{formatDuration(position)}</span>
          <Slider aria-label={t('player.seek')} min={0} max={Math.max(effectiveDuration, 0.1)} step={0.1} value={Math.min(position, effectiveDuration || position)} onChange={seek} tooltip={{ formatter: (value) => formatDuration(value) }} disabled={!currentItem} />
          <span>{formatDuration(effectiveDuration)}</span>
        </div>

        <div className="v2-bar-song">
          <div className="v2-mini-disc"><TrackCover item={currentItem} /></div>
          <div className="v2-bar-song__text">
            <strong>{songName(currentItem) || t('player.no_selection')}</strong>
            <span>{currentItem?.voice ? `${currentItem.voice} · ` : ''}{t('player.transpose', { value: currentItem?.transpose && currentItem.transpose >= 0 ? `+${currentItem.transpose}` : currentItem?.transpose || 0 })}</span>
          </div>
          {currentItem && (
            <button type="button" className={`v2-icon-button v2-bar-star ${currentItem.starred ? 'is-starred' : ''}`} aria-label={currentItem.starred ? t('player.unstar') : t('player.star')} onClick={() => void handleStar(currentItem)}>
              {currentItem.starred ? <StarFilled /> : <StarOutlined />}
            </button>
          )}
        </div>

        <div className="v2-transport">
          <Tooltip title={modeLabel}>
            <button type="button" className={`v2-icon-button ${mode === 'list' ? 'is-active' : 'is-on'}`} aria-label={modeLabel} onClick={cycleMode}><ModeIcon /></button>
          </Tooltip>
          <Tooltip title={t('player.previous')}>
            <button type="button" className="v2-icon-button" aria-label={t('player.previous')} onClick={previous} disabled={!currentItem}><StepBackwardOutlined /></button>
          </Tooltip>
          <Tooltip title={isPlaying ? t('player.pause') : t('player.play')}>
            <button type="button" className="v2-play-button" aria-label={isPlaying ? t('player.pause') : t('player.play')} onClick={togglePlay} disabled={!currentItem}>
              {isLoading ? <ReloadOutlined spin /> : isPlaying ? <PauseOutlined /> : <CaretRightOutlined />}
            </button>
          </Tooltip>
          <Tooltip title={t('player.next')}>
            <button type="button" className="v2-icon-button" aria-label={t('player.next')} onClick={() => next(false)} disabled={!currentItem}><StepForwardOutlined /></button>
          </Tooltip>
        </div>

        <div className="v2-bar-right">
          <Tooltip title={muted ? t('player.unmute') : t('player.mute')}>
            <button type="button" className="v2-icon-button" aria-label={muted ? t('player.unmute') : t('player.mute')} onClick={toggleMuted}>{muted || volume === 0 ? <SoundOutlined /> : <SoundFilled />}</button>
          </Tooltip>
          <Slider className="v2-volume" aria-label={t('player.volume')} min={0} max={1} step={0.01} value={muted ? 0 : volume} onChange={setVolume} tooltip={{ formatter: (value) => `${Math.round((value || 0) * 100)}%` }} />
          <Tooltip title={t('player.lyrics_settings')}>
            <button type="button" className={`v2-icon-button v2-lyrics-settings-button ${lyricsSettingsOpen ? 'is-on' : ''}`} aria-label={t('player.lyrics_settings')} aria-expanded={lyricsSettingsOpen} onClick={() => setLyricsSettingsOpen((open) => !open)}><SettingOutlined /></button>
          </Tooltip>
          <button type="button" className="v2-songs-button" aria-label={t('player.open_queue')} onClick={() => openDrawer('library')}>
            <UnorderedListOutlined /><span>{t('player.songs')}</span><b>{items.length}</b>
          </button>
        </div>
      </footer>

      <Drawer
        open={drawerOpen}
        onClose={() => setDrawerOpen(false)}
        placement="right"
        size={drawerTab === 'library' ? 760 : 440}
        className={`v2-drawer ${drawerTab === 'library' ? 'v2-drawer--wide' : ''}`}
        destroyOnHidden
        title={(
          <div className="v2-drawer-title">
            <h2>{drawerTab === 'library' ? t('player.all_works') : t('player.queue_title')}</h2>
            <p>{drawerTab === 'library' ? t('player.library_subtitle') : t('player.queue_subtitle')}</p>
          </div>
        )}
        closable={{ 'aria-label': t('player.close_queue') }}
      >
        <div className="v2-drawer-tabs" role="tablist" aria-label={t('player.library')}>
          <button type="button" role="tab" aria-selected={drawerTab === 'queue'} className={drawerTab === 'queue' ? 'is-active' : ''} onClick={() => setDrawerTab('queue')}>{t('player.queue')}<b>{queue.length}</b></button>
          <button type="button" role="tab" aria-selected={drawerTab === 'library'} className={drawerTab === 'library' ? 'is-active' : ''} onClick={() => setDrawerTab('library')}>{t('player.all_works')}<b>{items.length}</b></button>
        </div>

        {drawerTab === 'library' ? (
          <>
            <div className="v2-library-search">
              <SearchOutlined />
              <Input allowClear value={query} onChange={(event) => setQuery(event.target.value)} placeholder={t('player.search')} variant="borderless" />
              <Tooltip title={t('player.refresh')}>
                <button type="button" className="v2-icon-button" aria-label={t('player.refresh')} onClick={() => void load()}><ReloadOutlined spin={loading} /></button>
              </Tooltip>
            </div>
            <div className="v2-library-filters">
              <button type="button" aria-pressed={!favoritesOnly} className={!favoritesOnly ? 'is-active' : ''} onClick={() => setFavoritesOnly(false)}>{t('player.all_works')} {items.length}</button>
              <button type="button" aria-pressed={favoritesOnly} className={favoritesOnly ? 'is-active' : ''} onClick={() => setFavoritesOnly((value) => !value)}><StarFilled />{t('player.starred_only')} {favoriteCount}</button>
              <Select<SortKey> value={sort} onChange={setSort} variant="borderless" className="v2-sort-select" aria-label={t('player.sort')} options={[
                { value: 'newest', label: t('player.sort_newest') },
                { value: 'oldest', label: t('player.sort_oldest') },
                { value: 'name', label: t('player.sort_name') },
                { value: 'duration', label: t('player.sort_duration') },
              ]} />
              <button type="button" className="v2-select-toggle" onClick={() => { setSelectMode((value) => !value); setSelectedPaths(new Set()) }}>{selectMode ? t('player.done_select') : t('player.select')}</button>
            </div>
            <div className="v2-library-head" aria-hidden>
              {selectMode && <span />}<span>{t('library.works_title')} / {t('player.path')}</span><span>{t('player.voice_label')}</span><span>{t('player.duration_label')}</span><span>{t('player.actions_label')}</span>
            </div>
          </>
        ) : (
          <div className="v2-queue-toolbar"><span><DragOutlined />{t('player.drag_sort')}</span><span>{currentIndex >= 0 ? `${currentIndex + 1} / ${queue.length}` : ''}</span></div>
        )}

        <div className={`v2-track-list ${drawerTab === 'library' ? 'is-library' : 'is-queue'}`}>
          {loading && items.length === 0 ? <div className="v2-list-state"><Spin /></div> : visibleItems.length === 0 ? (
            <div className="v2-list-state">
              <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={query || favoritesOnly ? t('player.empty_search') : drawerTab === 'queue' ? t('player.queue_empty') : t('player.empty_title')}>
                {!query && !favoritesOnly && drawerTab === 'library' && items.length === 0 && <span className="player-empty-hint">{t('player.empty_hint')}</span>}
              </Empty>
            </div>
          ) : visibleItems.map((item, index) => {
            const active = item.path === currentPath
            const selected = selectedPaths.has(item.path)
            const inQueue = drawerTab === 'queue'
            return (
              <div
                key={item.id || item.path}
                role="button"
                tabIndex={0}
                aria-label={`播放 ${songName(item)}`}
                data-track-path={item.path}
                draggable={inQueue}
                onDragStart={(event) => { if (!inQueue) return; setDraggedPath(item.path); event.dataTransfer.effectAllowed = 'move'; event.dataTransfer.setData('text/plain', item.path) }}
                onDragOver={(event) => { if (!inQueue || !draggedPath) return; event.preventDefault(); dragOverPath.current = item.path }}
                onDrop={(event) => {
                  if (!inQueue) return
                  event.preventDefault()
                  const source = draggedPath || event.dataTransfer.getData('text/plain')
                  if (source && dragOverPath.current) moveItem(source, dragOverPath.current)
                  setDraggedPath(null)
                  dragOverPath.current = null
                }}
                onDragEnd={() => { setDraggedPath(null); dragOverPath.current = null }}
                onClick={(event) => {
                  if ((event.target as HTMLElement).closest('button,.ant-dropdown-trigger,input')) return
                  if (selectMode) toggleSelected(item.path)
                  else playVisible(item)
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' || event.key === ' ') {
                    event.preventDefault()
                    if (selectMode) toggleSelected(item.path)
                    else playVisible(item)
                  }
                }}
                className={`player-track-row v2-track-row ${active ? 'is-active' : ''} ${selected ? 'is-selected' : ''} ${draggedPath === item.path ? 'is-dragging' : ''}`}
              >
                {inQueue ? <DragOutlined className="v2-row-drag" /> : selectMode ? (
                  <button type="button" className={`v2-check ${selected ? 'is-checked' : ''}`} aria-label={t('player.select')} aria-pressed={selected} onClick={(event) => { event.stopPropagation(); toggleSelected(item.path) }}>{selected && <CheckOutlined />}</button>
                ) : <span className="v2-row-index">{active && isPlaying ? <span className="player-eq"><i /><i /><i /></span> : String(index + 1).padStart(2, '0')}</span>}
                <div className="v2-row-thumb"><TrackCover item={item} /></div>
                <div className="v2-row-name">
                  <b>{songName(item)}{item.finalized && <i><CheckOutlined />{t('player.finalized')}</i>}</b>
                  <span title={item.path}>{inQueue ? `${item.voice || 'Voxune'} · ${t('player.transpose', { value: item.transpose >= 0 ? `+${item.transpose}` : item.transpose })}` : item.path}</span>
                </div>
                {!inQueue && <span className="v2-row-voice">{item.voice || '—'}</span>}
                <time>{formatDuration(item.duration_secs)}</time>
                <div className="v2-row-actions">
                  {!inQueue && (
                    <button type="button" className={`v2-icon-button ${item.starred ? 'is-starred' : ''}`} aria-label={item.starred ? t('player.unstar') : t('player.star')} onClick={(event) => { event.stopPropagation(); void handleStar(item) }}>{item.starred ? <StarFilled /> : <StarOutlined />}</button>
                  )}
                  {!inQueue && (
                    <Tooltip title={t('library.reveal_tip')}><button type="button" className="v2-icon-button v2-row-reveal" aria-label={t('library.reveal_tip')} onClick={(event) => { event.stopPropagation(); void handleReveal(item) }}><FolderOpenOutlined /></button></Tooltip>
                  )}
                  <Dropdown menu={trackMenu(item, inQueue)} trigger={['click']} placement="bottomRight">
                    <button type="button" className="v2-icon-button" aria-label={t('player.more_actions')} onClick={(event) => event.stopPropagation()}><MoreOutlined /></button>
                  </Dropdown>
                </div>
              </div>
            )
          })}
        </div>

        {drawerTab === 'library' ? (
          <div className="v2-batch-bar">
            <span>{t('player.selected_count', { count: selectedPaths.size })}</span>
            <button type="button" onClick={handleBatchAdd}>{t('player.batch_add_queue')}</button>
            <button type="button" onClick={() => void handleBatchStar()}>{t('player.batch_star')}</button>
            <button type="button" onClick={() => void handleBatchFinalize()}>{t('player.batch_finalize')}</button>
            <button type="button" className="v2-danger-text" onClick={handleBatchDelete}>{t('player.batch_delete')}</button>
          </div>
        ) : (
          <div className="v2-queue-footer">
            <button type="button" onClick={() => {
              setDrawerTab('library')
              setSelectMode(true)
              setSelectedPaths(new Set())
            }}>{t('player.select')}</button>
            <button type="button" className="v2-danger-text" onClick={confirmClearQueue}>{t('player.clear_queue')}</button>
          </div>
        )}
      </Drawer>
    </div>
  )
}
