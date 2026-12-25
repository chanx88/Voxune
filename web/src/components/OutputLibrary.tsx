import { useEffect, useMemo, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { Button, Modal, Popover, Spin, Tag, Tooltip, message } from 'antd'
import { AppstoreOutlined, PlayCircleOutlined, CheckCircleOutlined, DeleteOutlined, StarOutlined, StarFilled, ReloadOutlined, FolderOpenOutlined } from '@ant-design/icons'
import { outputsApi } from '@/api/outputs'
import type { OutputItem } from '@/api/outputs'
import { workspaceApi } from '@/api/workspace'
import { formatBytes, formatDuration } from '@/lib/formatBytes'
import { formatRunDate } from '@/pages/Train/components/BatchTable'
import { useI18n } from '@/i18n'
import { usePlayerStore } from '@/store/playerStore'
import { moveLyricLink } from '@/lib/lyricLinks'

function SectionHeader({ children }: { children: React.ReactNode }) {
  return <div style={{ padding: '12px 20px', borderBottom: '1px solid var(--color-border-subtle)', fontSize: 13, fontWeight: 600 }}>{children}</div>
}

type Translate = (key: string) => string

/** 把参数快照 JSON 转成「标签 + 值」列表；无法解析时返回空数组。 */
function parseParamSnapshot(json: string | null, t: Translate): { label: string; value: string }[] {
  if (!json) return []
  try {
    const p = JSON.parse(json) as Record<string, unknown>
    const f0Labels: Record<string, string> = {
      rmvpe: 'infer.f0_rmvpe',
      harvest: 'infer.f0_harvest',
      pm: 'infer.f0_pm',
    }
    const num = (v: unknown, digits?: number) => {
      if (typeof v !== 'number' || !Number.isFinite(v)) return '—'
      if (digits === undefined) return String(v)
      return v.toFixed(digits)
    }
    const rows: { label: string; value: string }[] = []
    if (typeof p.model === 'string' && p.model) rows.push({ label: t('infer.model'), value: p.model })
    if (typeof p.transpose === 'number') {
      rows.push({ label: t('infer.transpose'), value: p.transpose > 0 ? `+${p.transpose}` : String(p.transpose) })
    }
    if (typeof p.f0_method === 'string') {
      rows.push({ label: t('infer.f0_method'), value: f0Labels[p.f0_method] ? t(f0Labels[p.f0_method]) : p.f0_method })
    }
    if (typeof p.index_rate === 'number') rows.push({ label: t('infer.index_rate'), value: num(p.index_rate, 2) })
    if (typeof p.filter_radius === 'number') rows.push({ label: t('infer.filter_radius'), value: num(p.filter_radius) })
    if (typeof p.rms_mix_rate === 'number') rows.push({ label: t('infer.rms_mix'), value: num(p.rms_mix_rate, 2) })
    if (typeof p.protect === 'number') rows.push({ label: t('infer.protect'), value: num(p.protect, 2) })
    if (typeof p.resample_sr === 'number') {
      rows.push({ label: t('infer.resample_sr'), value: p.resample_sr === 0 ? t('infer.resample_follow_model') : `${p.resample_sr} Hz` })
    }
    // 新版翻唱快照：vocal_gain 已被混音层写成实际应用值，微调值另存为 vocal_gain_trim，
    // 自动匹配基线在 auto_vocal_gain；三者分开显示，避免把实际增益误标成用户微调。
    const signedGain = (v: number, digits?: number) => `${v > 0 ? '+' : ''}${num(v, digits)} dB`
    const autoGain = typeof p.auto_vocal_gain === 'number' ? p.auto_vocal_gain : null
    const trimGain = typeof p.vocal_gain_trim === 'number' ? p.vocal_gain_trim : null
    const appliedGain = typeof p.vocal_gain === 'number' ? p.vocal_gain : null
    if (trimGain != null) {
      if (autoGain != null) rows.push({ label: t('cover.param_auto_gain'), value: signedGain(autoGain, 2) })
      rows.push({ label: t('cover.param_vocal_trim'), value: signedGain(trimGain) })
      if (appliedGain != null) rows.push({ label: t('cover.param_vocal_applied'), value: signedGain(appliedGain, 2) })
      if (typeof p.target_lufs === 'number') rows.push({ label: t('cover.param_target_lufs'), value: `${num(p.target_lufs, 1)} LUFS` })
      if (typeof p.mix_lufs === 'number') rows.push({ label: t('cover.param_mix_lufs'), value: `${num(p.mix_lufs, 1)} LUFS` })
      if (typeof p.makeup_gain_db === 'number') rows.push({ label: t('cover.param_makeup_gain'), value: signedGain(p.makeup_gain_db, 2) })
    } else if (appliedGain != null) {
      // 旧快照没有 trim/auto 字段：沿用旧标签；gain_version>=1 且无 trim 的独立合成成品标为实际增益
      const legacy = !(typeof p.gain_version === 'number' && p.gain_version >= 1)
      rows.push({
        label: legacy ? t('infer.vocal_gain') : t('cover.param_vocal_applied'),
        value: signedGain(appliedGain, legacy ? undefined : 2),
      })
    }
    if (typeof p.master_path === 'string' && p.master_path) {
      rows.push({ label: t('cover.master'), value: p.master_path })
    }
    return rows
  } catch {
    return []
  }
}

interface OutputLibraryProps {
  /** 变化时重新拉取列表（如转换/合成产出了新成品） */
  refreshToken: string
  /** 卡片标题，默认「成品库」 */
  title?: string
  /** 仅展示作品（mixed），过滤掉人声轨 */
  onlyWorks?: boolean
}

/** 成品库：按批次分组展示转换/混音结果，支持播放、定稿、星标与删除。 */
export function OutputLibrary({ refreshToken, title, onlyWorks = false }: OutputLibraryProps) {
  const { t } = useI18n()
  const navigate = useNavigate()
  const [items, setItems] = useState<OutputItem[]>([])
  const [loading, setLoading] = useState(false)
  const [busyPath, setBusyPath] = useState<string | null>(null)

  const load = async () => {
    setLoading(true)
    try {
      setItems(await outputsApi.list())
    } catch (e: any) {
      message.error(t('library.load_failed', { msg: e?.message || e }))
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => {
    void load()
  }, [refreshToken])

  const visibleItems = useMemo(() => (onlyWorks ? items.filter((i) => i.kind === 'mixed') : items), [items, onlyWorks])

  const groups = useMemo(() => {
    const map = new Map<string, OutputItem[]>()
    for (const item of visibleItems) {
      const key = item.run_id || t('library.unknown_batch')
      const arr = map.get(key) ?? []
      arr.push(item)
      map.set(key, arr)
    }
    return Array.from(map.entries())
      .map(([runId, list]) => {
        const sorted = [...list].sort((a, b) => b.created_at - a.created_at)
        return { runId, list: sorted, voice: sorted.find((i) => i.voice)?.voice || '' }
      })
      .sort((a, b) => (b.list[0]?.created_at ?? 0) - (a.list[0]?.created_at ?? 0))
  }, [visibleItems, t])

  const handleFinalize = async (item: OutputItem) => {
    setBusyPath(item.path)
    try {
      const res = await outputsApi.finalize(item.id)
      moveLyricLink(item.path, res.path)
      usePlayerStore.getState().replaceItem(item.path, { ...item, path: res.path, finalized: true })
      message.success(t('library.finalized', { name: res.path.split('/').pop() || '' }))
      await load()
    } catch (e: any) {
      message.error(t('library.finalize_failed', { msg: e?.message || e }))
    } finally {
      setBusyPath(null)
    }
  }

  const handleStar = async (item: OutputItem) => {
    try {
      const updated = { ...item, starred: !item.starred }
      await outputsApi.setStarred(item.id, updated.starred)
      setItems((prev) => prev.map((i) => (i.id === item.id ? updated : i)))
      usePlayerStore.getState().updateItem(updated)
    } catch (e: any) {
      message.error(t('library.star_failed', { msg: e?.message || e }))
    }
  }

  const handleDelete = (item: OutputItem) => {
    Modal.confirm({
      title: t('library.delete_title'),
      content: t('library.delete_confirm', { name: item.song || item.path.split('/').pop() || '' }),
      okText: t('common.delete'),
      okType: 'danger',
      cancelText: t('common.cancel'),
      onOk: async () => {
        try {
          await outputsApi.remove(item.path)
          usePlayerStore.getState().removeItem(item.path)
          message.success(t('library.moved_to_trash'))
          await load()
        } catch (e: any) {
          message.error(t('library.delete_failed', { msg: e?.message || e }))
        }
      },
    })
  }

  /** 成品落盘在工作区里，用户想拿去别的软件用却找不到路径，所以每条都要能一键定位 */
  const handleReveal = async (item: OutputItem) => {
    try {
      await workspaceApi.revealInFolder(item.path)
    } catch (e: any) {
      message.error(t('library.reveal_failed', { msg: e?.message || e }))
    }
  }

  return (
    <div className="ant-card" style={{ padding: 0 }}>
      <SectionHeader>
        <span style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <AppstoreOutlined style={{ color: 'var(--color-primary-hover)' }} />
          {title ?? t('library.title')}
          <Button size="small" type="text" icon={<ReloadOutlined />} onClick={load} loading={loading} style={{ marginLeft: 'auto' }} />
        </span>
      </SectionHeader>
      <div style={{ padding: 20 }}>
        {loading && visibleItems.length === 0 ? (
          <Spin size="small" />
        ) : visibleItems.length === 0 ? (
          <div style={{ fontSize: 13, color: 'var(--color-text-tertiary)' }}>{onlyWorks ? t('library.empty_works') : t('library.empty_outputs')}</div>
        ) : (
          groups.map((group) => (
            <div key={group.runId} style={{ marginBottom: 16 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 8 }}>
                {/* 批次号是 `260304-1530` 这种内部格式，用户读不懂，展示时转成日期时间 */}
                <code style={{ fontSize: 12, color: 'var(--color-primary-hover)' }} title={group.runId}>
                  {formatRunDate(group.runId)}
                </code>
                {group.voice && <span style={{ fontSize: 12, color: 'var(--color-text-secondary)' }}>· {group.voice}</span>}
                <span style={{ fontSize: 11, color: 'var(--color-text-tertiary)' }}>{t('library.item_count', { count: group.list.length })}</span>
              </div>
              {group.list.map((item) => (
                <div
                  key={item.id}
                  data-output-path={item.path}
                  style={{
                    border: '1px solid var(--color-border-subtle)',
                    borderRadius: 'var(--radius-lg)',
                    padding: '8px 12px',
                    marginBottom: 8,
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                    <Tag color={item.kind === 'mixed' ? 'purple' : 'blue'} style={{ marginInlineEnd: 0, fontSize: 11 }}>
                      {item.kind === 'mixed' ? t('library.kind_work') : t('library.kind_vocal')}
                    </Tag>
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <Tooltip title={item.path} placement="topLeft">
                        <div style={{ fontSize: 13, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{item.song || item.path.split('/').pop()}</div>
                      </Tooltip>
                      <div style={{ fontSize: 11, color: 'var(--color-text-tertiary)' }}>
                        {formatDuration(item.duration_secs)} · key{item.transpose >= 0 ? `+${item.transpose}` : item.transpose} · {formatBytes(item.bytes)}
                        {item.finalized ? t('library.finalized_tag') : ''}
                        {item.params_json && (
                          <Popover
                            title={t('library.params_title')}
                            content={
                              <div style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12, maxWidth: 320 }}>
                                {parseParamSnapshot(item.params_json, t).map((row) => (
                                  <div key={row.label} style={{ display: 'flex', gap: 12, justifyContent: 'space-between' }}>
                                    <span style={{ color: 'var(--color-text-tertiary)' }}>{row.label}</span>
                                    <span style={{ wordBreak: 'break-all', textAlign: 'right' }} title={row.value}>{row.value}</span>
                                  </div>
                                ))}
                              </div>
                            }
                          >
                            <span style={{ marginLeft: 8, color: 'var(--color-primary-hover)', cursor: 'pointer' }}>{t('library.params')}</span>
                          </Popover>
                        )}
                      </div>
                    </div>
                    <Tooltip title={t('library.open_player')}>
                      <Button
                        size="small"
                        type="text"
                        aria-label={t('library.open_player')}
                        icon={<PlayCircleOutlined />}
                        onClick={() => navigate('/player', {
                          state: { path: item.path, queue: visibleItems, autoplay: true },
                        })}
                      />
                    </Tooltip>
                    <Button size="small" type="text" icon={item.starred ? <StarFilled style={{ color: 'var(--color-star)' }} /> : <StarOutlined />} onClick={() => handleStar(item)} />
                    {!item.finalized && (
                      <Button size="small" type="text" icon={<CheckCircleOutlined />} loading={busyPath === item.path} onClick={() => handleFinalize(item)} title={t('library.finalize_tip')} />
                    )}
                    <Button size="small" type="text" icon={<FolderOpenOutlined />} onClick={() => handleReveal(item)} title={t('library.reveal_tip')} />
                    <Button size="small" type="text" danger icon={<DeleteOutlined />} onClick={() => handleDelete(item)} />
                  </div>
                </div>
              ))}
            </div>
          ))
        )}
      </div>
    </div>
  )
}
