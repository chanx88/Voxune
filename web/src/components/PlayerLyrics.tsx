import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Button, Input, List, Modal, Spin, Tooltip, message } from 'antd'
import {
  CloseOutlined,
  DownloadOutlined,
  FileAddOutlined,
  MinusOutlined,
  PlusOutlined,
  SearchOutlined,
  UndoOutlined,
} from '@ant-design/icons'
import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import type { OutputItem } from '@/api/outputs'
import type { SeparatedSong } from '@/api/infer'
import { useI18n } from '@/i18n'
import { getAudioPosition } from '@/store/playerStore'
import { readLyricLinks, saveLyricLink, saveLyricOffset } from '@/lib/lyricLinks'

interface LyricWordPayload {
  text: string
  start_secs: number
  end_secs: number
}

interface LyricLinePayload {
  time_secs: number
  text: string
  words?: LyricWordPayload[]
}

interface LyricWord {
  text: string
  start: number
  end: number
}

interface LyricLine {
  time: number
  text: string
  words: LyricWord[]
}

const AUTO_CANDIDATE_SUFFIXES = ['.lrc']

function baseName(path: string) {
  return path.split(/[\\/]/).pop() || path
}

function stripExtension(path: string) {
  return baseName(path).replace(/\.[^.]+$/, '')
}

function withExtension(path: string, extension: string) {
  return path.replace(/\.[^.]+$/, '') + extension
}

function normalizeLines(payload: LyricLinePayload[], duration: number): LyricLine[] {
  const sorted = [...payload]
    .filter((line) => line && typeof line.time_secs === 'number' && line.text)
    .sort((a, b) => a.time_secs - b.time_secs)
  return sorted.map((line, index) => {
    const nextTime = sorted[index + 1]?.time_secs
    const end = Number.isFinite(nextTime) && nextTime > line.time_secs
      ? nextTime
      : Math.max(line.time_secs + 4, duration || line.time_secs + 4)
    const words = (line.words || [])
      .filter((word) => word.text && Number.isFinite(word.start_secs))
      .map((word) => ({
        text: word.text,
        start: word.start_secs,
        end: Math.max(word.start_secs, word.end_secs || word.start_secs + 0.2),
      }))
    if (words.length > 0) {
      const last = words[words.length - 1]
      if (last && last.end <= last.start + 0.26) last.end = end
    }
    return { time: line.time_secs, text: line.text, words }
  })
}

/**
 * 普通 LRC 没有词级时间戳。按非空白字符分配时长；英文单词保持为整体，
 * 中文等无空格文本按字拆分。这里只估算视觉进度，不声称精确逐字对齐。
 */
function estimatedWords(line: LyricLine, end: number): LyricWord[] {
  if (line.words.length > 0) return line.words
  const tokens = line.text.match(/[A-Za-z0-9]+(?:['’-][A-Za-z0-9]+)*|\s+|./gu) || []
  const visible = tokens.filter((token) => token.trim().length > 0)
  const weights = visible.map((token) => /^[A-Za-z0-9]/.test(token) ? Math.max(token.length * 0.55, 1) : 1)
  const totalWeight = weights.reduce((sum, weight) => sum + weight, 0) || 1
  const start = line.time
  const span = Math.max(0.8, end - start)
  let cursor = start
  let visibleIndex = 0
  return tokens.flatMap((token) => {
    if (!token.trim()) return [{ text: token, start: cursor, end: cursor }]
    const weight = weights[visibleIndex++] || 1
    const wordStart = cursor
    cursor += span * weight / totalWeight
    return [{ text: token, start: wordStart, end: cursor }]
  })
}

interface SearchSong {
  id: number
  name: string
  artist: string
}

interface Props {
  item: OutputItem | null
  duration?: number
  onSeek: (seconds: number) => void
}

interface PlayerLyricsProps extends Props {
  variant?: 'panel' | 'immersive'
  settingsOpen?: boolean
  onSettingsClose?: () => void
}

export default function PlayerLyrics({ item, duration = 0, onSeek, variant = 'panel', settingsOpen = false, onSettingsClose }: PlayerLyricsProps) {
  const { t } = useI18n()
  const [lines, setLines] = useState<LyricLine[]>([])
  const [lrcPath, setLrcPath] = useState('')
  const [offset, setOffset] = useState(0)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')
  const [searchOpen, setSearchOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [results, setResults] = useState<SearchSong[]>([])
  const [searching, setSearching] = useState(false)
  const [downloadingId, setDownloadingId] = useState<number | null>(null)
  const [tick, setTick] = useState(0)
  const [autoScroll, setAutoScroll] = useState(true)
  const scrollRef = useRef<HTMLDivElement>(null)
  const activeRef = useRef<HTMLDivElement>(null)
  const requestId = useRef(0)

  const applyLyrics = useCallback(async (path: string, audioPath: string, duration: number, requestedOffset?: number) => {
    const id = ++requestId.current
    setLoading(true)
    setError('')
    try {
      const payload = await invoke<LyricLinePayload[]>('read_lrc_file', { lrcPath: path })
      if (id !== requestId.current) return
      setLines(normalizeLines(payload, duration))
      setLrcPath(path)
      setOffset(requestedOffset ?? readLyricLinks()[audioPath]?.offset ?? 0)
    } catch (e) {
      if (id !== requestId.current) return
      setLines([])
      setLrcPath('')
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      if (id === requestId.current) setLoading(false)
    }
  }, [])

  const discoverAndLoad = useCallback(async (current: OutputItem) => {
    const id = ++requestId.current
    setLines([])
    setLrcPath('')
    setError('')
    const existing = readLyricLinks()[current.path]
    if (existing?.path) {
      await applyLyrics(existing.path, current.path, current.duration_secs || 0, existing.offset)
      return
    }

    const stem = stripExtension(current.path)
    const directory = current.path.split(/[\\/]/).slice(0, -1).join('/')
    const downloadedName = `${directory ? `${directory}/` : ''}vocal_${baseName(stem)}.lrc`
    const candidates = [
      stem + AUTO_CANDIDATE_SUFFIXES[0],
      current.path + AUTO_CANDIDATE_SUFFIXES[0],
      withExtension(current.path, '.lrc'),
      downloadedName,
    ]

    try {
      const separated = await invoke<SeparatedSong[]>('list_separated_songs')
      if (id !== requestId.current) return
      const songName = current.song || stem.replace(/^(?:mixed|cover|output)[_-]?/i, '')
      const normalized = songName.toLocaleLowerCase()
      const fuzzy = separated.find((song) => {
        const name = song.name.toLocaleLowerCase()
        return name === normalized || normalized.includes(name) || name.includes(normalized)
      })
      if (fuzzy?.lrc_path) candidates.push(fuzzy.lrc_path)
    } catch {
      // 自动发现失败时仍可使用同目录歌词、搜索和手动导入。
    }

    for (const candidate of Array.from(new Set(candidates))) {
      try {
        const payload = await invoke<LyricLinePayload[]>('read_lrc_file', { lrcPath: candidate })
        if (id !== requestId.current) return
        if (payload.length > 0) {
          setLines(normalizeLines(payload, current.duration_secs || 0))
          setLrcPath(candidate)
          setOffset(0)
          return
        }
      } catch {
        // 文件不存在或不可读时尝试下一个候选，不把每个猜测路径都显示成错误。
      }
    }
    if (id === requestId.current) setLoading(false)
  }, [applyLyrics])

  useEffect(() => {
    setAutoScroll(true)
    if (!item) {
      ++requestId.current
      setLines([])
      setLrcPath('')
      setError('')
      setOffset(0)
      return
    }
    void discoverAndLoad(item)
    return () => { requestId.current += 1 }
  }, [item?.path]) // 切歌才重新发现；时长元数据晚到时无需重读文件。

  // 高频歌词时钟只驱动当前行 / 当前字，不更新整个播放器页面。
  useEffect(() => {
    let frame = 0
    let last = 0
    const loop = (now: number) => {
      if (now - last > 40) {
        last = now
        setTick((value) => value + 1)
      }
      frame = requestAnimationFrame(loop)
    }
    frame = requestAnimationFrame(loop)
    return () => cancelAnimationFrame(frame)
  }, [])

  // 正偏移表示歌词整体延后：音频走到 offset 秒时才显示第 0 秒的歌词。
  const adjustedPosition = getAudioPosition() - offset
  const activeIndex = useMemo(() => {
    let index = -1
    for (let i = 0; i < lines.length; i += 1) {
      if (lines[i].time <= adjustedPosition + 0.035) index = i
      else break
    }
    return index
  }, [lines, adjustedPosition, tick])

  const displayLines = useMemo(() => {
    return lines.map((line, index) => {
      const end = lines[index + 1]?.time || Math.max(line.time + 4, duration || item?.duration_secs || 0)
      return { ...line, displayWords: estimatedWords(line, end) }
    })
  }, [lines, duration, item?.duration_secs])

  const hasEnhancedWords = lines.some((line) => line.words.length > 0)

  useEffect(() => {
    if (!autoScroll || activeIndex < 0 || !activeRef.current || !scrollRef.current) return
    const container = scrollRef.current
    const active = activeRef.current
    const containerRect = container.getBoundingClientRect()
    const activeRect = active.getBoundingClientRect()
    const target = container.scrollTop
      + activeRect.top - containerRect.top
      - (container.clientHeight - activeRect.height) / 2
    const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    container.scrollTo({ top: Math.max(0, target), behavior: reduceMotion ? 'auto' : 'smooth' })
  }, [activeIndex, autoScroll])

  const handleOffset = (delta: number) => {
    if (!item || !lrcPath) return
    const next = Math.round((offset + delta) * 10) / 10
    setOffset(next)
    saveLyricOffset(item.path, lrcPath, next)
  }

  const handleImport = async () => {
    if (!item) {
      message.info(t('player.lyrics_no_audio'))
      return
    }
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        title: t('player.lyrics_import'),
        filters: [{ name: 'LRC', extensions: ['lrc'] }],
      })
      if (!selected || typeof selected !== 'string') return
      // 显式导入只读取用户选择的文件，并将这个路径与当前作品关联；不复制、不移动用户文件。
      saveLyricLink(item.path, selected, offset)
      await applyLyrics(selected, item.path, item.duration_secs || 0, offset)
      message.success(t('player.lyrics_imported'))
    } catch (e) {
      message.error(t('player.lyrics_import_failed', { msg: e instanceof Error ? e.message : String(e) }))
    }
  }

  const handleSearch = async () => {
    if (!query.trim()) return
    setSearching(true)
    try {
      const result = await invoke<SearchSong[]>('search_lyrics', { query: query.trim() })
      setResults(result)
    } catch (e) {
      message.error(`${t('lyrics_search.search_failed')}: ${e instanceof Error ? e.message : String(e)}`)
    } finally {
      setSearching(false)
    }
  }

  const handleDownload = async (song: SearchSong) => {
    if (!item) return
    setDownloadingId(song.id)
    try {
      const result = await invoke<{ lrc_path: string; line_count: number }>('download_lyrics', {
        songId: song.id,
        audioPath: item.path,
      })
      saveLyricLink(item.path, result.lrc_path, 0)
      await applyLyrics(result.lrc_path, item.path, item.duration_secs || 0, 0)
      setSearchOpen(false)
      message.success(`${t('lyrics_search.downloaded')} ${song.name} - ${song.artist}`)
    } catch (e) {
      message.error(`${t('lyrics_search.download_failed')}: ${e instanceof Error ? e.message : String(e)}`)
    } finally {
      setDownloadingId(null)
    }
  }

  const openSearch = () => {
    setQuery(item?.song || '')
    setResults([])
    setSearchOpen(true)
  }

  return (
    <section className={`player-lyrics player-lyrics--${variant}`} style={{ minWidth: 0 }} data-lyric-position={adjustedPosition}>
      {variant === 'immersive' && settingsOpen && (
        <section className="v2-lyric-popover" aria-label={t('player.lyrics_settings')}>
          <div className="v2-lyric-popover__head">
            <div><b>{t('player.lyrics_settings')}</b><span className="v2-lyric-mode"><i />{t('player.lyrics_word_mode')}</span></div>
            <button type="button" className="v2-icon-button" aria-label={t('common.close')} onClick={onSettingsClose}><CloseOutlined /></button>
          </div>
          <div className="v2-lyric-source" title={lrcPath}>
            <FileAddOutlined />
            <span>{lines.length > 0 ? (hasEnhancedWords ? t('player.lyrics_enhanced') : t('player.lyrics_estimated')) : t('player.lyrics_empty')}</span>
          </div>
          <div className="v2-lyric-popover__actions">
            <button type="button" onClick={openSearch} disabled={!item}><SearchOutlined />{t('player.lyrics_search')}</button>
            <button type="button" onClick={() => void handleImport()} disabled={!item}><FileAddOutlined />{t('player.lyrics_import')}</button>
          </div>
          <div className="v2-lyric-offset">
            <span>{t('player.lyrics_offset')}</span>
            <div>
              <Tooltip title={t('player.lyrics_offset_down')}><button type="button" aria-label={t('player.lyrics_offset_down')} onClick={() => handleOffset(-0.5)} disabled={!lrcPath}><MinusOutlined /></button></Tooltip>
              <b>{offset > 0 ? '+' : ''}{offset.toFixed(1)}s</b>
              <Tooltip title={t('player.lyrics_offset_up')}><button type="button" aria-label={t('player.lyrics_offset_up')} onClick={() => handleOffset(0.5)} disabled={!lrcPath}><PlusOutlined /></button></Tooltip>
              <Tooltip title={t('player.lyrics_offset_reset')}><button type="button" className="v2-icon-button" aria-label={t('player.lyrics_offset_reset')} onClick={() => handleOffset(-offset)} disabled={!lrcPath || offset === 0}><UndoOutlined /></button></Tooltip>
            </div>
          </div>
          <div className="v2-lyric-popover__footer">
            <button type="button" onClick={() => setAutoScroll(true)} disabled={autoScroll || lines.length === 0}>{t('player.lyrics_follow')}</button>
            <span>{t('player.lyrics_follow_hint')}</span>
          </div>
        </section>
      )}

      {variant !== 'immersive' && (
        <div className="player-lyrics__toolbar" style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
          <strong style={{ fontSize: 14, marginRight: 'auto' }}>{t('player.lyrics')}</strong>
          <Tooltip title={t('player.lyrics_search')}><Button size="small" type="text" aria-label={t('player.lyrics_search')} icon={<SearchOutlined />} onClick={openSearch} disabled={!item} /></Tooltip>
          <Tooltip title={t('player.lyrics_import')}><Button size="small" type="text" aria-label={t('player.lyrics_import')} icon={<FileAddOutlined />} onClick={() => void handleImport()} disabled={!item} /></Tooltip>
          <Tooltip title={t('player.lyrics_offset_down')}><Button size="small" type="text" aria-label={t('player.lyrics_offset_down')} icon={<MinusOutlined />} onClick={() => handleOffset(-0.5)} disabled={!lrcPath} /></Tooltip>
          <span style={{ fontSize: 11, color: 'var(--color-text-tertiary)', minWidth: 42, textAlign: 'center', fontVariantNumeric: 'tabular-nums' }}>{offset > 0 ? '+' : ''}{offset.toFixed(1)}s</span>
          <Tooltip title={t('player.lyrics_offset_up')}><Button size="small" type="text" aria-label={t('player.lyrics_offset_up')} icon={<PlusOutlined />} onClick={() => handleOffset(0.5)} disabled={!lrcPath} /></Tooltip>
          <Tooltip title={t('player.lyrics_offset_reset')}><Button size="small" type="text" aria-label={t('player.lyrics_offset_reset')} icon={<UndoOutlined />} onClick={() => handleOffset(-offset)} disabled={!lrcPath || offset === 0} /></Tooltip>
        </div>
      )}

      <div
        ref={scrollRef}
        data-testid="lyrics-scroll"
        onWheel={() => setAutoScroll(false)}
        className="player-lyrics__scroll"
      >
        {loading ? (
          <div style={{ height: '100%', display: 'grid', placeItems: 'center', color: 'var(--color-text-tertiary)' }}>
            <Spin description={t('player.lyrics_loading')} />
          </div>
        ) : lines.length === 0 ? (
          <div style={{ height: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', textAlign: 'center', gap: 12, color: 'var(--color-text-tertiary)' }}>
            <div style={{ fontSize: 15, color: 'var(--color-text-secondary)' }}>{error ? t('player.lyrics_load_failed', { msg: error }) : t('player.lyrics_empty')}</div>
            <div style={{ fontSize: 12, maxWidth: 300, lineHeight: 1.7 }}>{t('player.lyrics_empty_hint')}</div>
            <div className="v2-empty-lyrics__actions">
              <Button size="small" icon={<SearchOutlined />} onClick={openSearch} disabled={!item}>{t('player.lyrics_search')}</Button>
              <Button size="small" icon={<FileAddOutlined />} onClick={() => void handleImport()} disabled={!item}>{t('player.lyrics_import')}</Button>
            </div>
          </div>
        ) : (
          displayLines.map((line, index) => {
            const active = index === activeIndex
            return (
              <div
                key={`${line.time}-${index}`}
                ref={active ? activeRef : undefined}
                role="button"
                aria-label={`跳转到歌词：${line.text}`}
                data-lyric-index={index}
                tabIndex={0}
                onClick={() => onSeek(Math.max(0, line.time + offset))}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') onSeek(Math.max(0, line.time + offset))
                }}
                title={t('player.lyrics_click_seek')}
                data-active={active ? 'true' : 'false'}
                data-next={index === activeIndex + 1 ? 'true' : 'false'}
                className={`player-lyric-line ${active ? 'is-active' : ''}`}
              >
                {line.displayWords.map((word, wordIndex) => {
                  const wordProgress = active
                    ? Math.min(1, Math.max(0, (adjustedPosition - word.start) / Math.max(0.05, word.end - word.start)))
                    : 0
                  return (
                    <span
                      key={`${word.start}-${wordIndex}`}
                      style={{
                        color: active
                          ? wordProgress >= 1
                            ? 'var(--color-primary-hover)'
                            : 'var(--color-text-primary)'
                          : undefined,
                        backgroundImage: active && wordProgress > 0 && wordProgress < 1
                          ? `linear-gradient(90deg, var(--color-primary-hover) ${wordProgress * 100}%, var(--color-text-primary) ${wordProgress * 100}%)`
                          : undefined,
                        WebkitBackgroundClip: active && wordProgress > 0 && wordProgress < 1 ? 'text' : undefined,
                        backgroundClip: active && wordProgress > 0 && wordProgress < 1 ? 'text' : undefined,
                        WebkitTextFillColor: active && wordProgress > 0 && wordProgress < 1 ? 'transparent' : undefined,
                      }}
                    >
                      {word.text}
                    </span>
                  )
                })}
              </div>
            )
          })
        )}
      </div>

      {variant !== 'immersive' && lines.length > 0 && (
        <div className="player-lyrics__footer" style={{ display: 'flex', gap: 8, alignItems: 'center', color: 'var(--color-text-tertiary)', fontSize: 11 }}>
          <span style={{ flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={lrcPath}>
            {hasEnhancedWords ? t('player.lyrics_enhanced') : t('player.lyrics_estimated')}
          </span>
          <Button type="link" size="small" onClick={() => setAutoScroll(true)} disabled={autoScroll}>{t('player.lyrics_follow')}</Button>
        </div>
      )}

      <Modal
        open={searchOpen}
        title={t('player.lyrics_search')}
        onCancel={() => setSearchOpen(false)}
        footer={null}
        width={540}
        destroyOnHidden
      >
        <div style={{ display: 'flex', gap: 8, marginBottom: 16 }}>
          <Input value={query} onChange={(e) => setQuery(e.target.value)} onPressEnter={() => void handleSearch()} placeholder={t('lyrics_search.placeholder')} />
          <Button type="primary" icon={<SearchOutlined />} loading={searching} onClick={() => void handleSearch()}>{t('lyrics_search.search')}</Button>
        </div>
        {searching ? (
          <div style={{ textAlign: 'center', padding: 36 }}><Spin /></div>
        ) : results.length > 0 ? (
          <List
            dataSource={results}
            renderItem={(song) => (
              <List.Item
                actions={[
                  <Button
                    key="download"
                    type="link"
                    size="small"
                    aria-label={`${t('lyrics_search.download')} ${song.name} - ${song.artist}`}
                    icon={downloadingId === song.id ? <DownloadOutlined spin /> : <DownloadOutlined />}
                    loading={downloadingId === song.id}
                    onClick={() => void handleDownload(song)}
                  >
                    {t('lyrics_search.download')}
                  </Button>,
                ]}
              >
                <List.Item.Meta title={song.name} description={song.artist} />
              </List.Item>
            )}
          />
        ) : (
          <div style={{ textAlign: 'center', color: 'var(--color-text-tertiary)', padding: 20 }}>{t('lyrics_search.initial')}</div>
        )}
      </Modal>
    </section>
  )
}
