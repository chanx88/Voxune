import { useCallback, useEffect, useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import {
  Alert,
  Button,
  Checkbox,
  Dropdown,
  Empty,
  Input,
  List,
  Modal,
  Progress,
  Segmented,
  Spin,
  Table,
  Tag,
  Tooltip,
  Typography,
  message,
} from 'antd'
import type { ColumnsType } from 'antd/es/table'
import {
  CloudDownloadOutlined,
  CustomerServiceOutlined,
  DeleteOutlined,
  FolderOpenOutlined,
  ImportOutlined,
  LoadingOutlined,
  MoreOutlined,
  PlayCircleOutlined,
  ReloadOutlined,
  SearchOutlined,
  StopOutlined,
  ThunderboltOutlined,
} from '@ant-design/icons'
import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import { songDownloadApi } from '@/api/songDownload'
import type { DownloadedSong, DownloadTaskInfo, LyricSearchSong, SongSearchItem } from '@/api/songDownload'
import { workspaceApi } from '@/api/workspace'
import { useDownloadStore } from '@/store/downloadStore'
import { useCoverStore } from '@/store/coverStore'
import { formatBytes, formatDuration } from '@/lib/formatBytes'
import { useI18n } from '@/i18n'

type TabKey = 'downloaded' | 'covered' | 'tasks'

const TERMINAL = new Set(['done', 'failed', 'cancelled'])

const isActiveTask = (t: DownloadTaskInfo) => !TERMINAL.has(t.status)

/** 音质标签：来自索引，可能为空 */
function qualityText(quality: string, fallback: string): string {
  return quality && quality.trim() ? quality : fallback
}

/** 在线歌曲来源的中文/英文名；未知来源原样展示 */
function sourceLabel(source: string | null | undefined, t: (key: string) => string): string {
  switch (source) {
    case 'netease': return t('songs.source_netease')
    case 'kuwo': return t('songs.source_kuwo')
    case 'kugou': return t('songs.source_kugou')
    default: return source || t('songs.detail_source_local')
  }
}

/** 歌曲封面的首字方块（沿用播放器的首字封面思路，不依赖网络图片） */
function CoverBadge({ title, size = 38 }: { title: string; size?: number }) {
  const ch = (title || '♪').trim().charAt(0) || '♪'
  return (
    <div
      aria-hidden
      style={{
        width: size,
        height: size,
        flexShrink: 0,
        borderRadius: Math.round(size * 0.26),
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        fontWeight: 700,
        fontSize: Math.round(size * 0.42),
        color: 'var(--color-primary-hover)',
        background: 'var(--color-primary-subtle)',
        border: '1px solid var(--color-primary-border)',
        userSelect: 'none',
      }}
    >
      {ch}
    </div>
  )
}

function LyricTag({ status }: { status: string }) {
  const { t } = useI18n()
  if (status === 'timed') return <Tag color="green" style={{ marginInlineEnd: 0 }}>{t('songs.lyric_timed')}</Tag>
  if (status === 'text') return <Tag color="gold" style={{ marginInlineEnd: 0 }}>{t('songs.lyric_text')}</Tag>
  if (status === 'missing') return <Tag style={{ marginInlineEnd: 0 }}>{t('songs.lyric_missing')}</Tag>
  return <Tag style={{ marginInlineEnd: 0 }}>{t('songs.lyric_unknown')}</Tag>
}

/** 歌词搜索弹窗：复用 live 的 search_lyrics / download_song_lyrics */
function LyricsSearchDialog({
  open: visible,
  audioPath,
  defaultQuery,
  onClose,
  onDone,
}: {
  open: boolean
  audioPath: string
  defaultQuery: string
  onClose: () => void
  onDone: () => void
}) {
  const { t } = useI18n()
  const [query, setQuery] = useState(defaultQuery)
  const [results, setResults] = useState<LyricSearchSong[]>([])
  const [searching, setSearching] = useState(false)
  const [savingId, setSavingId] = useState<number | null>(null)

  useEffect(() => {
    if (!visible) return
    setQuery(defaultQuery)
    setResults([])
  }, [visible, defaultQuery])

  const doSearch = async (q: string) => {
    const keyword = q.trim()
    if (!keyword) return
    setSearching(true)
    try {
      const list = await songDownloadApi.searchLyrics(keyword)
      setResults(list)
    } catch (e) {
      message.error(t('songs.lyrics_search_failed', { msg: e instanceof Error ? e.message : String(e) }))
    } finally {
      setSearching(false)
    }
  }

  const apply = async (song: LyricSearchSong) => {
    setSavingId(song.id)
    try {
      const res = await songDownloadApi.downloadLyrics(song.id, audioPath)
      if (res.lyric_status === 'timed') {
        message.success(t('songs.lyrics_saved', { lines: res.line_count }))
      } else {
        message.success(t('songs.lyrics_saved_plain'))
      }
      onDone()
      onClose()
    } catch (e) {
      message.error(t('songs.lyrics_fetch_failed', { msg: e instanceof Error ? e.message : String(e) }))
    } finally {
      setSavingId(null)
    }
  }

  return (
    <Modal open={visible} title={t('songs.lyrics_search_title')} onCancel={onClose} footer={null} width={560} destroyOnClose>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
        <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>{t('songs.lyrics_search_hint')}</div>
        <div style={{ display: 'flex', gap: 8 }}>
          <Input
            value={query}
            placeholder={t('songs.lyrics_search_placeholder')}
            onChange={(e) => setQuery(e.target.value)}
            onPressEnter={() => void doSearch(query)}
            prefix={<SearchOutlined style={{ color: 'var(--color-text-tertiary)' }} />}
          />
          <Button type="primary" loading={searching} onClick={() => void doSearch(query)}>
            {t('songs.search_download')}
          </Button>
        </div>
        <List
          loading={searching}
          dataSource={results}
          locale={{ emptyText: <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={t('songs.lyrics_search_empty')} /> }}
          renderItem={(song) => (
            <List.Item
              actions={[
                <Button
                  key="apply"
                  type="primary"
                  size="small"
                  loading={savingId === song.id}
                  disabled={savingId !== null && savingId !== song.id}
                  onClick={() => void apply(song)}
                >
                  {t('songs.lyrics_search_apply')}
                </Button>,
              ]}
            >
              <List.Item.Meta
                avatar={<CoverBadge title={song.name} size={34} />}
                title={song.name}
                description={song.artist}
              />
            </List.Item>
          )}
        />
      </div>
    </Modal>
  )
}

/** 下载任务列表：进行中显示进度条与取消，完成显示播放/翻唱/定位，失败显示重试/移除 */
function TaskList({
  tasks,
  onOpenSong,
  onCover,
  onSearchLyric,
  onImportLrc,
}: {
  tasks: DownloadTaskInfo[]
  onOpenSong: (task: DownloadTaskInfo) => void
  onCover: (task: DownloadTaskInfo) => void
  onSearchLyric: (task: DownloadTaskInfo) => void
  onImportLrc: (task: DownloadTaskInfo) => void
}) {
  const { t } = useI18n()
  const cancelDownload = useDownloadStore((s) => s.cancelDownload)
  const retryTask = useDownloadStore((s) => s.retryTask)
  const removeTask = useDownloadStore((s) => s.removeTask)
  const reveal = async (path: string) => {
    try {
      await workspaceApi.revealInFolder(path)
    } catch (e) {
      message.error(t('library.reveal_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  if (tasks.length === 0) {
    return (
      <div className="ant-card" style={{ padding: 48, textAlign: 'center' }}>
        <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={t('songs.tasks_empty')} />
        <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)', marginTop: 8 }}>{t('songs.tasks_empty_hint')}</div>
      </div>
    )
  }

  const statusLabel = (status: string) => {
    switch (status) {
      case 'queued': return t('songs.task_queued')
      case 'downloading': return t('songs.task_downloading')
      case 'matching_lyrics': return t('songs.task_matching')
      case 'done': return t('songs.task_done')
      case 'failed': return t('songs.task_failed')
      case 'cancelled': return t('songs.task_cancelled')
      default: return status
    }
  }

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      {tasks.map((task) => {
        const active = isActiveTask(task)
        const done = task.status === 'done'
        const failed = task.status === 'failed'
        const cancelled = task.status === 'cancelled'
        const noLyric = done && task.lyric_status === 'missing'
        const percent = task.percent >= 0 ? Math.min(100, Math.round(task.percent)) : 0
        const sizeText = task.total_bytes > 0
          ? t('songs.task_progress', { downloaded: formatBytes(task.downloaded_bytes), total: formatBytes(task.total_bytes) })
          : t('songs.task_size_unknown', { downloaded: formatBytes(task.downloaded_bytes) })
        return (
          <div key={task.task_id} className="ant-card" style={{ padding: 0 }}>
            <div style={{ padding: '14px 18px', display: 'flex', gap: 14, alignItems: 'flex-start' }}>
              <CoverBadge title={task.title} size={40} />
              <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 8 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                  <span style={{ fontWeight: 600, fontSize: 14, color: 'var(--color-text-primary)' }}>{task.title}</span>
                  <span style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>{task.artist}</span>
                  {task.quality && <Tag style={{ marginInlineEnd: 0, fontSize: 10 }}>{task.quality}</Tag>}
                  <Tag
                    color={done ? (noLyric ? 'gold' : 'green') : failed ? 'red' : cancelled ? undefined : 'blue'}
                    style={{ marginInlineEnd: 0, marginLeft: 'auto' }}
                  >
                    {noLyric ? t('songs.task_done_no_lyric') : statusLabel(task.status)}
                  </Tag>
                </div>

                {active && (
                  <>
                    <Progress
                      percent={percent}
                      size="small"
                      status="active"
                      showInfo={task.status !== 'queued'}
                      trailColor="var(--color-bg-hover)"
                    />
                    <div style={{ display: 'flex', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap', fontSize: 12, color: 'var(--color-text-tertiary)' }}>
                      <span>{task.message || t('songs.task_queued_hint')}</span>
                      <span>{sizeText}</span>
                    </div>
                  </>
                )}

                {done && (
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap', fontSize: 12, color: 'var(--color-text-secondary)' }}>
                    <span>{task.message}</span>
                    {task.lyric_status === 'timed' && <Tag color="green" style={{ marginInlineEnd: 0 }}>{t('songs.lyric_timed')}</Tag>}
                    {task.lyric_status === 'text' && <Tag color="gold" style={{ marginInlineEnd: 0 }}>{t('songs.lyric_text')}</Tag>}
                    {task.lyric_status === 'missing' && <Tag style={{ marginInlineEnd: 0 }}>{t('songs.lyric_missing')}</Tag>}
                  </div>
                )}

                {(failed || cancelled) && (
                  <div style={{ fontSize: 12, color: failed ? 'var(--color-error)' : 'var(--color-text-tertiary)', wordBreak: 'break-word' }}>
                    {task.message}
                  </div>
                )}

                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  {active && (
                    <Button size="small" danger icon={<StopOutlined />} onClick={() => void cancelDownload(task.task_id)}>
                      {t('songs.task_cancel')}
                    </Button>
                  )}
                  {done && task.path && (
                    <>
                      <Button size="small" type="primary" icon={<PlayCircleOutlined />} onClick={() => onOpenSong(task)}>
                        {t('songs.task_play')}
                      </Button>
                      <Button size="small" icon={<CustomerServiceOutlined />} onClick={() => onCover(task)}>
                        {t('songs.cover')}
                      </Button>
                      <Button size="small" icon={<FolderOpenOutlined />} onClick={() => void reveal(task.path!)}>
                        {t('songs.task_reveal')}
                      </Button>
                    </>
                  )}
                  {noLyric && (
                    <>
                      <Button size="small" icon={<SearchOutlined />} onClick={() => onSearchLyric(task)}>
                        {t('songs.task_search_lyric')}
                      </Button>
                      <Button size="small" icon={<ImportOutlined />} onClick={() => onImportLrc(task)}>
                        {t('songs.task_import_lrc')}
                      </Button>
                    </>
                  )}
                  {(failed || cancelled) && (
                    <>
                      <Button size="small" type="primary" icon={<ReloadOutlined />} onClick={() => void retryTask(task)}>
                        {t('songs.task_retry')}
                      </Button>
                      <Button size="small" onClick={() => removeTask(task.task_id)}>
                        {t('songs.task_remove')}
                      </Button>
                    </>
                  )}
                  {done && (
                    <Button
                      size="small"
                      icon={<DeleteOutlined />}
                      onClick={() => {
                        removeTask(task.task_id)
                        message.success(t('songs.task_removed'))
                      }}
                    >
                      {t('songs.task_remove')}
                    </Button>
                  )}
                </div>
              </div>
            </div>
          </div>
        )
      })}
    </div>
  )
}

export default function SongsPage() {
  const { t } = useI18n()
  const navigate = useNavigate()

  const downloaded = useDownloadStore((s) => s.downloaded)
  const tasks = useDownloadStore((s) => s.tasks)
  const searchResults = useDownloadStore((s) => s.searchResults)
  const searchKeyword = useDownloadStore((s) => s.searchKeyword)
  const searching = useDownloadStore((s) => s.searching)
  const error = useDownloadStore((s) => s.error)
  const loadDownloaded = useDownloadStore((s) => s.loadDownloaded)
  const loadTasks = useDownloadStore((s) => s.loadTasks)
  const refresh = useDownloadStore((s) => s.refresh)
  const search = useDownloadStore((s) => s.search)
  const clearSearch = useDownloadStore((s) => s.clearSearch)
  const startDownload = useDownloadStore((s) => s.startDownload)
  const removeSong = useDownloadStore((s) => s.removeSong)
  const importFiles = useDownloadStore((s) => s.importFiles)
  const importLrc = useDownloadStore((s) => s.importLrc)
  const coverRunning = useCoverStore((s) => s.running)

  const [tab, setTab] = useState<TabKey>('downloaded')
  const [keyword, setKeyword] = useState('')
  /** 0 = 主页；>0 = 搜索与结果 */
  const [view, setView] = useState<'home' | 'search'>('home')
  const [detail, setDetail] = useState<DownloadedSong | null>(null)
  const [previewLines, setPreviewLines] = useState<{ time_secs: number; text: string }[]>([])
  const [previewLoading, setPreviewLoading] = useState(false)
  const [deleteTarget, setDeleteTarget] = useState<DownloadedSong | null>(null)
  const [deleteLyric, setDeleteLyric] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [lyricDialog, setLyricDialog] = useState<{ audioPath: string; query: string } | null>(null)
  const [pendingLyricTask, setPendingLyricTask] = useState<string | null>(null)
  const [playing, setPlaying] = useState<{ path: string; title: string } | null>(null)

  useEffect(() => {
    void refresh()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  // 下载完成后任务表与列表都会变：保持详情抽屉指向最新对象
  useEffect(() => {
    if (!detail) return
    const latest = downloaded.find((s) => s.path === detail.path)
    if (latest) setDetail(latest)
  }, [downloaded, detail])

  const activeCount = useMemo(() => tasks.filter(isActiveTask).length, [tasks])
  const doneCount = useMemo(() => tasks.filter((x) => x.status === 'done').length, [tasks])
  const totalBytes = useMemo(() => downloaded.reduce((sum, s) => sum + (s.bytes || 0), 0), [downloaded])
  const coveredSongs = useMemo(() => downloaded.filter((s) => s.cover_count > 0), [downloaded])

  const loadPreview = useCallback(async (song: DownloadedSong | null) => {
    if (!song?.lrc_path) {
      setPreviewLines([])
      return
    }
    setPreviewLoading(true)
    try {
      const lines = await invoke<{ time_secs: number; text: string }[]>('read_lrc_file', { lrcPath: song.lrc_path })
      setPreviewLines(Array.isArray(lines) ? lines.slice(0, 40) : [])
    } catch {
      setPreviewLines([])
    } finally {
      setPreviewLoading(false)
    }
  }, [])

  useEffect(() => {
    if (detail) void loadPreview(detail)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [detail?.path, detail?.lrc_path])

  const openDetail = (song: DownloadedSong) => {
    setDetail(song)
  }

  const closeDetail = () => {
    setDetail(null)
    setPreviewLines([])
  }

  /** 原曲试听：曲库里的源音频不是翻唱成品，不走 /player 的作品库，直接在页内用 audio 播放 */
  const playOriginal = (song: { path: string; title?: string }) => {
    setPlaying({ path: song.path, title: song.title || song.path.split(/[\\/]/).pop() || song.path })
  }

  const goCover = (path: string, lyricPath?: string | null) => {
    if (coverRunning) {
      message.warning(t('songs.cover_frozen'))
      return
    }
    navigate('/cover', { state: { songPath: path, lyricPath: lyricPath || undefined } })
  }

  const runSearch = async (value?: string) => {
    const q = (value ?? keyword).trim()
    if (!q) {
      message.warning(t('songs.search_empty_keyword'))
      return
    }
    setKeyword(q)
    setView('search')
    await search(q)
  }

  const handleSearchChange = (value: string) => {
    setKeyword(value)
    if (!value.trim()) {
      // 清空搜索框回到曲库主页
      setView('home')
      clearSearch()
    }
  }

  const handleDownload = async (item: SongSearchItem) => {
    const task = await startDownload({
      source: item.source,
      song_id: item.id,
      title: item.name,
      artist: item.artist,
      album: item.album,
      duration_ms: item.duration_ms,
    })
    if (task) message.success(t('songs.download_started', { title: item.name }))
    else message.error(t('songs.download_start_failed', { msg: useDownloadStore.getState().error }))
  }

  const handleImport = async () => {
    try {
      const selected = await open({
        directory: false,
        multiple: true,
        title: t('songs.import_dialog_title'),
        filters: [{ name: 'Audio', extensions: ['mp3', 'wav', 'flac', 'm4a', 'ogg', 'aac'] }],
      })
      const paths = Array.isArray(selected) ? selected : typeof selected === 'string' ? [selected] : []
      if (paths.length === 0) return
      const res = await importFiles(paths)
      message.success(
        t('songs.import_done', { count: res.imported }) + (res.skipped > 0 ? t('songs.import_skipped', { count: res.skipped }) : ''),
      )
      setTab('downloaded')
    } catch (e) {
      message.error(t('songs.import_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  const handleImportLrcFor = async (audioPath: string, after?: () => void) => {
    try {
      const selected = await open({
        directory: false,
        multiple: false,
        title: t('songs.import_lrc'),
        filters: [{ name: 'LRC', extensions: ['lrc'] }],
      })
      const lrcPath = typeof selected === 'string' ? selected : ''
      if (!lrcPath) return
      await importLrc(audioPath, lrcPath)
      message.success(t('songs.lyrics_imported', { name: lrcPath.split(/[\\/]/).pop() || lrcPath }))
      after?.()
    } catch (e) {
      message.error(t('songs.lyrics_import_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  const handleDeleteConfirm = async () => {
    if (!deleteTarget) return
    setDeleting(true)
    try {
      const freed = await removeSong(deleteTarget.path, deleteLyric)
      message.success(t('songs.deleted', { size: formatBytes(freed) }))
      setDeleteTarget(null)
      if (detail?.path === deleteTarget.path) closeDetail()
    } catch (e) {
      message.error(t('songs.delete_failed', { msg: e instanceof Error ? e.message : String(e) }))
    } finally {
      setDeleting(false)
    }
  }

  const reveal = async (path: string) => {
    try {
      await workspaceApi.revealInFolder(path)
    } catch (e) {
      message.error(t('library.reveal_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  const rowActions = (song: DownloadedSong) => {
    const menuItems = [
      { key: 'detail', icon: <SearchOutlined />, label: t('songs.detail') },
      { key: 'reveal', icon: <FolderOpenOutlined />, label: t('songs.reveal') },
      { key: 'delete', icon: <DeleteOutlined />, label: t('songs.delete'), danger: true },
    ]
    return (
      <div style={{ display: 'flex', alignItems: 'center', gap: 4, justifyContent: 'flex-end' }}>
        <Tooltip title={t('songs.play_original')}>
          <Button
            size="small"
            type="text"
            icon={<PlayCircleOutlined />}
            aria-label={t('songs.play_original')}
            onClick={(e) => {
              e.stopPropagation()
              playOriginal(song)
            }}
          />
        </Tooltip>
        <Button
          size="small"
          icon={<ThunderboltOutlined />}
          onClick={(e) => {
            e.stopPropagation()
            goCover(song.path, song.lrc_path)
          }}
        >
          {t('songs.cover')}
        </Button>
        <Dropdown
          trigger={['click']}
          menu={{
            items: menuItems,
            onClick: ({ key, domEvent }) => {
              domEvent.stopPropagation()
              if (key === 'detail') openDetail(song)
              if (key === 'reveal') void reveal(song.path)
              if (key === 'delete') {
                setDeleteLyric(false)
                setDeleteTarget(song)
              }
            },
          }}
        >
          <Button
            size="small"
            type="text"
            icon={<MoreOutlined />}
            aria-label={t('songs.more')}
            onClick={(e) => e.stopPropagation()}
          />
        </Dropdown>
      </div>
    )
  }

  const columns: ColumnsType<DownloadedSong> = [
    {
      title: t('songs.col_song'),
      dataIndex: 'title',
      key: 'title',
      render: (_, song) => (
        <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
          <CoverBadge title={song.title} />
          <div style={{ minWidth: 0 }}>
            <div style={{ fontWeight: 600, fontSize: 13.5, color: 'var(--color-text-primary)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {song.title}
            </div>
            <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)', display: 'flex', gap: 6, alignItems: 'center' }}>
              {song.artist || t('songs.unknown_artist')}
              {song.cover_count > 0 && (
                <Tag color="purple" style={{ marginInlineEnd: 0, fontSize: 10 }}>
                  {t('songs.cover_count_tag', { count: song.cover_count })}
                </Tag>
              )}
            </div>
          </div>
        </div>
      ),
    },
    {
      title: t('songs.col_duration'),
      dataIndex: 'duration_secs',
      key: 'duration',
      width: 90,
      render: (v?: number | null) => (
        <span style={{ fontSize: 12, color: 'var(--color-text-secondary)', fontVariantNumeric: 'tabular-nums' }}>{formatDuration(v)}</span>
      ),
    },
    {
      title: t('songs.col_lyrics'),
      dataIndex: 'lyric_status',
      key: 'lyric_status',
      width: 104,
      render: (status: string) => <LyricTag status={status} />,
    },
    {
      title: t('songs.col_size'),
      dataIndex: 'bytes',
      key: 'bytes',
      width: 96,
      render: (bytes: number) => <span style={{ fontSize: 12, color: 'var(--color-text-secondary)' }}>{formatBytes(bytes)}</span>,
    },
    {
      title: t('songs.col_actions'),
      key: 'actions',
      width: 210,
      align: 'right',
      render: (_, song) => rowActions(song),
    },
  ]

  const searchColumns: ColumnsType<SongSearchItem> = [
    {
      title: t('songs.col_song'),
      key: 'name',
      render: (_, item) => (
        <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
          <CoverBadge title={item.name} size={36} />
          <div style={{ minWidth: 0 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
              <span style={{ fontWeight: 600, fontSize: 13.5, color: 'var(--color-text-primary)' }}>{item.name}</span>
              <Tag style={{ marginInlineEnd: 0, fontSize: 10 }}>{sourceLabel(item.source, t)}</Tag>
            </div>
            <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>
              {item.artist || t('songs.unknown_artist')}
              {item.album ? ` · ${item.album}` : ''}
            </div>
          </div>
        </div>
      ),
    },
    {
      title: t('songs.result_col_duration'),
      dataIndex: 'duration_ms',
      key: 'duration',
      width: 84,
      render: (ms: number) => (
        <span style={{ fontSize: 12, color: 'var(--color-text-secondary)', fontVariantNumeric: 'tabular-nums' }}>
          {formatDuration((ms || 0) / 1000)}
        </span>
      ),
    },
    {
      title: t('songs.result_col_lyrics'),
      dataIndex: 'lyric_status',
      key: 'lyric_status',
      width: 104,
      render: (status: string, item) => (item.downloaded ? <LyricTag status={status} /> : <span style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>—</span>),
    },
    {
      title: t('songs.result_col_actions'),
      key: 'actions',
      width: 210,
      align: 'right',
      render: (_, item) => {
        const task = tasks.find(
          (x) =>
            x.song_id === item.id &&
            x.source === item.source &&
            ['queued', 'downloading', 'matching_lyrics'].includes(x.status),
        )
        if (task) {
          return (
            <Button size="small" icon={<LoadingOutlined />} disabled>
              {t('songs.downloading')}
            </Button>
          )
        }
        if (item.downloaded && item.path) {
          return (
            <div style={{ display: 'flex', gap: 6, justifyContent: 'flex-end' }}>
              <Tag color="green" style={{ marginInlineEnd: 0, alignSelf: 'center' }}>{t('songs.downloaded')}</Tag>
              <Button
                size="small"
                icon={<ThunderboltOutlined />}
                onClick={() => {
                  const stem = item.path!.replace(/\.[^./\\]+$/, '')
                  goCover(item.path!, item.lyric_status === 'missing' ? null : `${stem}.lrc`)
                }}
              >
                {t('songs.go_cover')}
              </Button>
            </div>
          )
        }
        return (
          <Button
            size="small"
            type="primary"
            icon={<CloudDownloadOutlined />}
            onClick={() => void handleDownload(item)}
          >
            {t('songs.download')}
          </Button>
        )
      },
    },
  ]

  const songListEmpty = (
    <div className="ant-card" style={{ padding: '56px 24px', textAlign: 'center' }}>
      <Empty
        image={Empty.PRESENTED_IMAGE_SIMPLE}
        description={
          tab === 'covered'
            ? t('songs.empty_covered')
            : t('songs.empty_library')
        }
      >
        <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)', marginBottom: 16 }}>
          {tab === 'covered' ? t('songs.empty_covered_hint') : t('songs.empty_library_hint')}
        </div>
        <Button icon={<ImportOutlined />} onClick={() => void handleImport()}>
          {t('songs.import_local')}
        </Button>
      </Empty>
    </div>
  )

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 18 }}>
      {/* ── 页面头 ── */}
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 12, flexWrap: 'wrap' }}>
        <div className="icon-badge icon-badge--md" style={{ borderRadius: 10 }}>
          <CloudDownloadOutlined />
        </div>
        <div style={{ flex: 1, minWidth: 240 }}>
          <h1 className="page-header__title">{t('songs.page_title')}</h1>
          <p className="page-header__subtitle">{t('songs.subtitle')}</p>
        </div>
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
          <span style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>{t('songs.stat_downloaded', { count: downloaded.length })}</span>
          <span style={{ fontSize: 12, color: 'var(--color-border-default)' }}>·</span>
          <span style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>{t('songs.stat_size', { size: formatBytes(totalBytes) })}</span>
          <span style={{ fontSize: 12, color: 'var(--color-border-default)' }}>·</span>
          <span style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>{t('songs.stat_covers', { count: coveredSongs.length })}</span>
          <Button icon={<ImportOutlined />} onClick={() => void handleImport()}>
            {t('songs.import_local')}
          </Button>
        </div>
      </div>

      {/* ── 搜索条 ── */}
      <div className="ant-card" style={{ padding: 0 }}>
        <div style={{ padding: '16px 18px', display: 'flex', flexDirection: 'column', gap: 10 }}>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            <Input
              size="large"
              allowClear
              value={keyword}
              prefix={<SearchOutlined style={{ color: 'var(--color-text-tertiary)' }} />}
              placeholder={t('songs.search_placeholder')}
              onChange={(e) => handleSearchChange(e.target.value)}
              onPressEnter={() => void runSearch()}
              style={{ flex: 1, minWidth: 260 }}
            />
            <Button
              type="primary"
              size="large"
              icon={<SearchOutlined />}
              loading={searching}
              onClick={() => void runSearch()}
            >
              {t('songs.search_download')}
            </Button>
          </div>
          <div style={{ fontSize: 11, color: 'var(--color-text-tertiary)' }}>{t('songs.storage_hint')}</div>
        </div>
      </div>

      {error && view === 'search' && <Alert type="error" showIcon message={t('songs.search_failed', { msg: error })} />}

      {playing && (
        <div className="ant-card animate-fade-in" style={{ padding: 0 }}>
          <div style={{ padding: '12px 16px', display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
            <CoverBadge title={playing.title} size={32} />
            <div style={{ minWidth: 120 }}>
              <div style={{ fontSize: 13, fontWeight: 600, color: 'var(--color-text-primary)' }}>{playing.title}</div>
              <div style={{ fontSize: 11, color: 'var(--color-text-tertiary)' }}>{t('songs.play_original')}</div>
            </div>
            <audio key={playing.path} controls autoPlay src={convertFileSrc(playing.path)} style={{ flex: 1, minWidth: 260, height: 36 }} />
            <Button size="small" type="text" onClick={() => setPlaying(null)}>{t('common.close')}</Button>
          </div>
        </div>
      )}

      {/* ── 视图切换：曲库主页 / 搜索与结果 ── */}
      {view === 'home' ? (
        <>
          <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
            <Segmented
              value={tab}
              onChange={(v) => setTab(v as TabKey)}
              options={[
                { label: t('songs.tab_downloaded', { count: downloaded.length }), value: 'downloaded' },
                { label: t('songs.tab_covered', { count: coveredSongs.length }), value: 'covered' },
                {
                  label: (
                    <span>
                      {t('songs.tab_tasks', { count: tasks.length })}
                      {activeCount > 0 && <Tag color="blue" style={{ marginInlineStart: 6, marginInlineEnd: 0 }}>{t('songs.tasks_badge', { count: activeCount })}</Tag>}
                    </span>
                  ),
                  value: 'tasks',
                },
              ]}
            />
            <div style={{ marginLeft: 'auto', display: 'flex', gap: 8 }}>
              {tab === 'tasks' && doneCount > 0 && (
                <Button
                  size="small"
                  onClick={() => {
                    useDownloadStore.getState().clearFinishedTasks()
                  }}
                >
                  {t('songs.tasks_clear_done')}
                </Button>
              )}
              <Button size="small" icon={<ReloadOutlined />} onClick={() => void refresh()}>
                {t('common.refresh')}
              </Button>
            </div>
          </div>

          {tab === 'tasks' ? (
            <>
              <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>
                {t('songs.tasks_summary', { active: activeCount, done: doneCount })}
              </div>
              <TaskList
                tasks={tasks}
                onOpenSong={(task) => {
                  if (task.path) {
                    playOriginal({ path: task.path, title: task.title })
                  }
                }}
                onCover={(task) => {
                  if (task.path) goCover(task.path, task.lyric_path || null)
                }}
                onSearchLyric={(task) => {
                  if (!task.path) return
                  setPendingLyricTask(task.task_id)
                  setLyricDialog({ audioPath: task.path, query: task.title })
                }}
                onImportLrc={(task) => {
                  if (!task.path) return
                  void handleImportLrcFor(task.path)
                }}
              />
            </>
          ) : tab === 'downloaded' ? (
            downloaded.length === 0 ? songListEmpty : (
              <div className="ant-card" style={{ padding: 0, overflow: 'hidden' }}>
                <Table<DownloadedSong>
                  rowKey="path"
                  columns={columns}
                  dataSource={downloaded}
                  pagination={false}
                  size="middle"
                  onRow={(song) => ({
                    onClick: () => openDetail(song),
                    style: { cursor: 'pointer' },
                  })}
                />
              </div>
            )
          ) : coveredSongs.length === 0 ? songListEmpty : (
            <div className="ant-card" style={{ padding: 0, overflow: 'hidden' }}>
              <Table<DownloadedSong>
                rowKey="path"
                columns={columns}
                dataSource={coveredSongs}
                pagination={false}
                size="middle"
                onRow={(song) => ({
                  onClick: () => openDetail(song),
                  style: { cursor: 'pointer' },
                })}
              />
            </div>
          )}
        </>
      ) : (
        /* ── 搜索与结果 ── */
        <>
          <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
              <Button size="small" onClick={() => { setView('home'); clearSearch(); setKeyword('') }}>
                {t('songs.detail_back')}
              </Button>
              <div>
                <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--color-text-primary)' }}>{t('songs.search_title')}</div>
                <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>
                  {t('songs.search_subtitle', { keyword: searchKeyword, count: searchResults.length })}
                </div>
              </div>
            </div>
            <Button
              size="small"
              style={{ marginLeft: 'auto' }}
              onClick={() => { setKeyword(''); clearSearch() }}
            >
              {t('songs.search_clear')}
            </Button>
          </div>

          <Alert type="info" showIcon message={t('songs.search_hint')} style={{ fontSize: 12 }} />

          {searching ? (
            <div className="ant-card" style={{ padding: 48, textAlign: 'center' }}>
              <Spin tip={t('songs.searching')}>
                <div style={{ height: 40 }} />
              </Spin>
            </div>
          ) : searchResults.length === 0 ? (
            <div className="ant-card" style={{ padding: '56px 24px', textAlign: 'center' }}>
              <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={t('songs.search_empty_title')}>
                <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)', marginBottom: 16 }}>{t('songs.search_empty_hint')}</div>
                <Button icon={<ImportOutlined />} onClick={() => void handleImport()}>
                  {t('songs.import_local')}
                </Button>
              </Empty>
            </div>
          ) : (
            <div className="ant-card" style={{ padding: 0, overflow: 'hidden' }}>
              <Table<SongSearchItem>
                rowKey={(item) => `${item.source}:${item.id}`}
                columns={searchColumns}
                dataSource={searchResults}
                pagination={false}
                size="middle"
              />
            </div>
          )}
        </>
      )}

      {/* ── 歌曲详情抽屉 ── */}
      <Modal
        open={!!detail}
        onCancel={closeDetail}
        footer={null}
        width={640}
        title={
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Button size="small" type="text" onClick={closeDetail}>{t('songs.detail_back')}</Button>
            <span>{t('songs.detail_title')}</span>
          </div>
        }
        destroyOnClose
      >
        {detail && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 14 }}>
              <CoverBadge title={detail.title} size={56} />
              <div style={{ minWidth: 0 }}>
                <div style={{ fontSize: 17, fontWeight: 700, color: 'var(--color-text-primary)' }}>{detail.title}</div>
                <div style={{ fontSize: 12.5, color: 'var(--color-text-secondary)', marginTop: 2 }}>
                  {detail.artist || t('songs.unknown_artist')}
                </div>
                <div style={{ display: 'flex', gap: 6, marginTop: 8, flexWrap: 'wrap' }}>
                  <LyricTag status={detail.lyric_status} />
                  {detail.quality && <Tag style={{ marginInlineEnd: 0 }}>{detail.quality}</Tag>}
                  {detail.song_id == null && <Tag style={{ marginInlineEnd: 0 }}>{t('songs.imported_tag')}</Tag>}
                </div>
              </div>
            </div>

            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
              <Button
                type="primary"
                icon={<ThunderboltOutlined />}
                onClick={() => {
                  closeDetail()
                  goCover(detail.path, detail.lrc_path)
                }}
              >
                {t('songs.cover')}
              </Button>
              <Button icon={<PlayCircleOutlined />} onClick={() => playOriginal(detail)}>
                {t('songs.play_original')}
              </Button>
              <Button
                icon={<SearchOutlined />}
                onClick={() => setLyricDialog({ audioPath: detail.path, query: `${detail.title} ${detail.artist}`.trim() })}
              >
                {t('songs.replace_lyrics')}
              </Button>
              <Button icon={<ImportOutlined />} onClick={() => void handleImportLrcFor(detail.path)}>
                {t('songs.import_lrc')}
              </Button>
              <Button icon={<FolderOpenOutlined />} onClick={() => void reveal(detail.path)}>
                {t('songs.reveal')}
              </Button>
              <Button
                danger
                icon={<DeleteOutlined />}
                onClick={() => {
                  setDeleteLyric(false)
                  setDeleteTarget(detail)
                }}
              >
                {t('common.delete')}
              </Button>
            </div>

            <div className="ant-card" style={{ padding: 0 }}>
              <div style={{ padding: '12px 16px', display: 'flex', flexDirection: 'column', gap: 10, fontSize: 12 }}>
                <div style={{ display: 'flex', gap: 10 }}>
                  <span style={{ width: 84, flexShrink: 0, color: 'var(--color-text-tertiary)' }}>{t('songs.detail_source')}</span>
                  <span style={{ color: 'var(--color-text-secondary)' }}>
                    {detail.song_id == null ? t('songs.detail_source_local') : sourceLabel(detail.source, t)}
                  </span>
                </div>
                <div style={{ display: 'flex', gap: 10 }}>
                  <span style={{ width: 84, flexShrink: 0, color: 'var(--color-text-tertiary)' }}>{t('songs.meta_quality')}</span>
                  <span style={{ color: 'var(--color-text-secondary)' }}>
                    {qualityText(detail.quality, t('songs.quality_unknown'))} · {formatBytes(detail.bytes)}
                    {detail.duration_secs ? ` · ${formatDuration(detail.duration_secs)}` : ''}
                  </span>
                </div>
                <div style={{ display: 'flex', gap: 10 }}>
                  <span style={{ width: 84, flexShrink: 0, color: 'var(--color-text-tertiary)' }}>{t('songs.meta_audio')}</span>
                  <Typography.Text code copyable style={{ fontSize: 11, wordBreak: 'break-all' }}>{detail.path}</Typography.Text>
                </div>
                <div style={{ display: 'flex', gap: 10 }}>
                  <span style={{ width: 84, flexShrink: 0, color: 'var(--color-text-tertiary)' }}>{t('songs.meta_lyric')}</span>
                  {detail.lrc_path ? (
                    <Typography.Text code copyable style={{ fontSize: 11, wordBreak: 'break-all' }}>{detail.lrc_path}</Typography.Text>
                  ) : (
                    <span style={{ color: 'var(--color-text-tertiary)' }}>{t('songs.meta_lyric_none')}</span>
                  )}
                </div>
                <div style={{ display: 'flex', gap: 10 }}>
                  <span style={{ width: 84, flexShrink: 0, color: 'var(--color-text-tertiary)' }}>{t('songs.meta_covers')}</span>
                  <span style={{ color: 'var(--color-text-secondary)' }}>
                    {detail.cover_count > 0 ? t('songs.meta_covers_count', { count: detail.cover_count }) : t('songs.meta_covers_none')}
                  </span>
                </div>
              </div>
            </div>

            <div className="ant-card" style={{ padding: 0 }}>
              <div style={{ padding: '12px 16px', borderBottom: '1px solid var(--color-border-subtle)', fontSize: 13, fontWeight: 600 }}>
                {t('songs.lyrics_preview')}
              </div>
              <div style={{ padding: '12px 16px', maxHeight: 220, overflowY: 'auto' }}>
                {previewLoading ? (
                  <Spin size="small" />
                ) : previewLines.length === 0 ? (
                  <div style={{ fontSize: 12, color: 'var(--color-text-tertiary)' }}>{t('songs.lyrics_preview_empty')}</div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                    {previewLines.map((line, i) => (
                      <div key={i} style={{ display: 'flex', gap: 12, fontSize: 12.5, color: 'var(--color-text-secondary)' }}>
                        <span style={{ width: 52, flexShrink: 0, color: 'var(--color-text-tertiary)', fontVariantNumeric: 'tabular-nums' }}>
                          {/* formatDuration 把 0 当作未知时长，歌词首行 00:00 要正常显示 */}
                          {line.time_secs > 0 ? formatDuration(line.time_secs) : '0:00'}
                        </span>
                        <span>{line.text}</span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>

            <Alert
              type={detail.lyric_status === 'missing' ? 'warning' : 'success'}
              showIcon
              message={detail.lyric_status === 'missing' ? t('songs.lyrics_auto_link_hint_none') : t('songs.lyrics_auto_link_hint')}
              style={{ fontSize: 12 }}
            />
          </div>
        )}
      </Modal>

      {/* ── 删除确认 ── */}
      <Modal
        open={!!deleteTarget}
        title={t('songs.delete_title')}
        onCancel={() => { if (!deleting) setDeleteTarget(null) }}
        onOk={() => void handleDeleteConfirm()}
        okText={t('songs.delete_ok')}
        okButtonProps={{ danger: true, loading: deleting }}
        cancelText={t('common.cancel')}
        destroyOnClose
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
          <div style={{ fontSize: 13, color: 'var(--color-text-secondary)' }}>
            {t('songs.delete_confirm', { title: deleteTarget?.title || '' })}
          </div>
          <Checkbox checked={deleteLyric} onChange={(e) => setDeleteLyric(e.target.checked)}>
            {t('songs.delete_lyric_check')}
          </Checkbox>
        </div>
      </Modal>

      {/* ── 歌词搜索弹窗 ── */}
      {lyricDialog && (
        <LyricsSearchDialog
          open={!!lyricDialog}
          audioPath={lyricDialog.audioPath}
          defaultQuery={lyricDialog.query}
          onClose={() => setLyricDialog(null)}
          onDone={() => {
            void loadDownloaded()
            if (pendingLyricTask) {
              // 补歌词后刷新任务表，让「已完成 · 无歌词」变成含歌词
              void loadTasks()
              setPendingLyricTask(null)
            }
          }}
        />
      )}
    </div>
  )
}
