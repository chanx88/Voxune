import { create } from 'zustand'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { invoke } from '@tauri-apps/api/core'
import { coverApi } from '../api/cover'
import type { CoverProgress, CoverRequest, CoverResponse } from '../api/cover'
import { saveLyricLink } from '@/lib/lyricLinks'
import { t } from '@/i18n/runtime'

export type CoverStage = 'idle' | 'separate' | 'convert' | 'merge' | 'done'

/** 三个阶段在整体进度中的权重（合计 100）。分离通常最久，转换次之，混音最短。 */
export const COVER_STAGE_WEIGHT: Record<Exclude<CoverStage, 'idle' | 'done'>, number> = {
  separate: 60,
  convert: 35,
  merge: 5,
}

const STAGE_ORDER: Exclude<CoverStage, 'idle' | 'done'>[] = ['separate', 'convert', 'merge']

function stageOffset(stage: CoverStage): number {
  let offset = 0
  for (const key of STAGE_ORDER) {
    if (key === stage) return offset
    offset += COVER_STAGE_WEIGHT[key]
  }
  return stage === 'done' ? 100 : 0
}

/** 阶段内百分比 → 0-100 的整体百分比（阶段边界严格衔接，不回退）。 */
export function overallPercentFor(stage: CoverStage, stagePercent: number): number {
  if (stage === 'done') return 100
  if (stage === 'idle') return 0
  const pct = Math.max(0, Math.min(100, stagePercent))
  return stageOffset(stage) + (COVER_STAGE_WEIGHT[stage] * pct) / 100
}

interface CoverState {
  running: boolean
  stage: CoverStage
  /** 当前阶段内百分比 0-100 */
  percent: number
  /** 三阶段聚合后的整体百分比 0-100，同一任务内不回退 */
  overallPercent: number
  /** 最近一条进度事件里的动作说明（如“正在分离分块 3/12”） */
  detail: string
  /** 本次任务开始时间（毫秒时间戳），用于展示已用时 */
  startedAt: number
  log: string
  result: CoverResponse | null
  error: string
  _unlisten: UnlistenFn | null
  _eventId: string

  start: (request: CoverRequest) => Promise<void>
  cancel: () => Promise<void>
  reset: () => void
}

const MAX_LOG = 30_000

export const useCoverStore = create<CoverState>((set, get) => ({
  running: false,
  stage: 'idle',
  percent: 0,
  overallPercent: 0,
  detail: '',
  startedAt: 0,
  log: '',
  result: null,
  error: '',
  _unlisten: null,
  _eventId: '',

  start: async (request: CoverRequest) => {
    const prev = get()
    if (prev._unlisten) prev._unlisten()

    const eventId = `cover-${Date.now()}`
    set({
      running: true,
      stage: 'separate',
      percent: 0,
      overallPercent: 0,
      detail: t('cover.preparing'),
      startedAt: Date.now(),
      log: '',
      result: null,
      error: '',
      _eventId: eventId,
    })

    try {
      const unlisten = await listen<CoverProgress>('cover-progress', (event) => {
        const p = event.payload
        if (p.event_id !== eventId) return
        if (p.kind === 'progress') {
          const nextStage = p.stage as CoverStage
          set((s) => {
            const rawOverall = overallPercentFor(nextStage, p.percent)
            // 同一任务内阶段与整体进度都只进不退：阶段切走之后迟到的上一阶段事件
            // （或乱序事件）不能把阶段/阶段内百分比拉回去。
            const stageIdx = (stage: CoverStage) => {
              if (stage === 'done') return STAGE_ORDER.length
              if (stage === 'idle') return -1
              return STAGE_ORDER.indexOf(stage)
            }
            const prevIdx = stageIdx(s.stage)
            const nextIdx = stageIdx(nextStage)
            if (nextIdx < prevIdx) return {}
            const sameStage = nextIdx === prevIdx
            const nextPercent = sameStage ? Math.max(s.percent, p.percent) : p.percent
            return {
              stage: nextStage,
              percent: nextPercent,
              overallPercent: Math.max(s.overallPercent, Math.min(100, Math.round(rawOverall))),
              detail: p.message || s.detail,
            }
          })
        }
        if (p.message) {
          set((s) => {
            const next = s.log + p.message + '\n'
            return { log: next.length > MAX_LOG ? next.slice(next.length - MAX_LOG) : next }
          })
        }
      })
      // 注册监听期间任务可能已被取消/重置：立即解绑，不能残留到旧任务上
      if (get()._eventId !== eventId) {
        unlisten()
        return
      }
      set({ _unlisten: unlisten })

      const result = await invoke<CoverResponse>('cover_generate', { request, eventId })
      // 期间可能被用户取消/重置，旧任务的返回不再回写状态
      if (get()._eventId !== eventId) return
      if (result.ok && result.mixed_path) {
        // 翻唱成品与源歌曲不同名：把原曲歌词显式关联到成品，播放器会自动加载
        if (result.lyric_path) saveLyricLink(result.mixed_path, result.lyric_path, 0)
        set({ result, stage: 'done', percent: 100, overallPercent: 100, detail: t('cover.done_detail') })
      } else {
        set({ error: result.message || t('shell.cover_failed') })
      }
    } catch (e) {
      if (get()._eventId === eventId) set({ error: String(e) })
    } finally {
      if (get()._eventId === eventId) set({ running: false })
    }
  },

  cancel: async () => {
    try {
      await coverApi.cancel()
    } catch { /* 取消失败不影响前端状态复位 */ }
    const { _unlisten } = get()
    if (_unlisten) _unlisten()
    set({
      running: false,
      _unlisten: null,
      _eventId: '',
      stage: 'idle',
      percent: 0,
      overallPercent: 0,
      detail: '',
      startedAt: 0,
    })
  },

  reset: () => {
    const { _unlisten } = get()
    if (_unlisten) _unlisten()
    set({
      running: false,
      stage: 'idle',
      percent: 0,
      overallPercent: 0,
      detail: '',
      startedAt: 0,
      log: '',
      result: null,
      error: '',
      _unlisten: null,
      _eventId: '',
    })
  },
}))
