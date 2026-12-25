import { create } from 'zustand'
import { songDownloadApi } from '@/api/songDownload'
import type {
  DownloadTaskInfo,
  DownloadedSong,
  LyricSearchSong,
  SongDownloadRequest,
  SongSearchItem,
} from '@/api/songDownload'

const TERMINAL = new Set(['done', 'failed', 'cancelled'])

/** 新事件覆盖旧状态：只有同一任务才更新，避免乱序事件把终态拉回进行中 */
function mergeTask(prev: DownloadTaskInfo | undefined, next: DownloadTaskInfo): DownloadTaskInfo {
  if (!prev) return next
  const wasTerminal = TERMINAL.has(prev.status)
  const nowActive = !TERMINAL.has(next.status)
  if (wasTerminal && nowActive) return prev
  return { ...prev, ...next }
}

interface DownloadState {
  downloaded: DownloadedSong[]
  tasks: DownloadTaskInfo[]
  searchResults: SongSearchItem[]
  searchKeyword: string
  searching: boolean
  loading: boolean
  /** 最近一次搜索/加载错误，供页面展示 */
  error: string

  loadDownloaded: () => Promise<void>
  loadTasks: () => Promise<void>
  refresh: () => Promise<void>
  search: (keyword: string) => Promise<void>
  clearSearch: () => void
  startDownload: (request: SongDownloadRequest) => Promise<DownloadTaskInfo | null>
  cancelDownload: (taskId: string) => Promise<void>
  retryTask: (task: DownloadTaskInfo) => Promise<void>
  removeTask: (taskId: string) => void
  clearFinishedTasks: () => void
  removeSong: (path: string, deleteLyric: boolean) => Promise<number>
  importFiles: (paths: string[]) => Promise<{ imported: number; skipped: number }>
  fetchLyrics: (songId: number, audioPath: string) => Promise<void>
  importLrc: (audioPath: string, lrcPath: string) => Promise<void>
  searchLyrics: (query: string) => Promise<LyricSearchSong[]>
  applyTaskUpdate: (info: DownloadTaskInfo) => void
}

let syncStarted = false
let syncPromise: Promise<void> | null = null

export const useDownloadStore = create<DownloadState>((set, get) => ({
  downloaded: [],
  tasks: [],
  searchResults: [],
  searchKeyword: '',
  searching: false,
  loading: false,
  error: '',

  loadDownloaded: async () => {
    try {
      const list = await songDownloadApi.listDownloaded()
      set({ downloaded: list })
    } catch (e) {
      set({ error: String(e) })
    }
  },

  loadTasks: async () => {
    try {
      const list = await songDownloadApi.listTasks()
      set({ tasks: list })
    } catch {
      /* 任务表仅用于展示，失败时保持现状 */
    }
  },

  refresh: async () => {
    set({ loading: true })
    try {
      await Promise.all([get().loadDownloaded(), get().loadTasks()])
    } finally {
      set({ loading: false })
    }
  },

  search: async (keyword: string) => {
    const query = keyword.trim()
    if (!query) return
    set({ searching: true, searchKeyword: query, error: '' })
    try {
      const list = await songDownloadApi.search(query)
      set({ searchResults: list })
    } catch (e) {
      set({ searchResults: [], error: String(e) })
    } finally {
      set({ searching: false })
    }
  },

  clearSearch: () => set({ searchResults: [], searchKeyword: '', error: '' }),

  startDownload: async (request: SongDownloadRequest) => {
    try {
      const task = await songDownloadApi.startDownload(request)
      set((s) => {
        const existing = s.tasks.find((t) => t.task_id === task.task_id)
        const tasks = existing
          ? s.tasks.map((t) => (t.task_id === task.task_id ? mergeTask(t, task) : t))
          : [task, ...s.tasks]
        return { tasks }
      })
      return task
    } catch (e) {
      set({ error: String(e) })
      return null
    }
  },

  cancelDownload: async (taskId: string) => {
    try {
      await songDownloadApi.cancelDownload(taskId)
    } catch {
      /* 任务可能已结束 */
    }
    set((s) => ({
      tasks: s.tasks.map((t) =>
        t.task_id === taskId && !TERMINAL.has(t.status) ? { ...t, message: '已取消下载' } : t,
      ),
    }))
  },

  retryTask: async (task: DownloadTaskInfo) => {
    const started = await get().startDownload({
      song_id: task.song_id,
      title: task.title,
      artist: task.artist,
    })
    if (started) {
      // 重试成功后移除旧的失败/取消记录，避免同一首歌出现两条
      set((s) => ({ tasks: s.tasks.filter((t) => t.task_id !== task.task_id || t.task_id === started.task_id) }))
    }
  },

  removeTask: (taskId: string) => set((s) => ({ tasks: s.tasks.filter((t) => t.task_id !== taskId) })),

  clearFinishedTasks: () =>
    set((s) => ({ tasks: s.tasks.filter((t) => !TERMINAL.has(t.status) || (t.status === 'done' && !t.path)) })),

  removeSong: async (path: string, deleteLyric: boolean) => {
    const res = await songDownloadApi.remove(path, deleteLyric)
    set((s) => ({
      downloaded: s.downloaded.filter((x) => x.path !== path),
      searchResults: s.searchResults.map((x) =>
        x.path === path ? { ...x, downloaded: false, path: null, lyric_status: 'unknown' } : x,
      ),
    }))
    return res.freed_bytes
  },

  importFiles: async (paths: string[]) => {
    const res = await songDownloadApi.importFiles(paths)
    await get().loadDownloaded()
    return { imported: res.imported.length, skipped: res.skipped }
  },

  fetchLyrics: async (songId: number, audioPath: string) => {
    await songDownloadApi.downloadLyrics(songId, audioPath)
    await get().loadDownloaded()
  },

  importLrc: async (audioPath: string, lrcPath: string) => {
    await songDownloadApi.importLrc(audioPath, lrcPath)
    await get().loadDownloaded()
  },

  searchLyrics: (query: string) => songDownloadApi.searchLyrics(query),

  applyTaskUpdate: (info: DownloadTaskInfo) => {
    const prev = get().tasks.find((t) => t.task_id === info.task_id)
    const merged = mergeTask(prev, info)
    const tasks = prev
      ? get().tasks.map((t) => (t.task_id === info.task_id ? merged : t))
      : [merged, ...get().tasks]
    set({ tasks })
    if (!prev || (merged.status !== prev.status && merged.status === 'done')) {
      void get().loadDownloaded()
    }
  },
}))

/** 全局订阅曲库下载进度；页面卸载后任务仍在后台运行，进度由 store 保留 */
export function initSongDownloadSync(): Promise<void> {
  if (syncStarted && syncPromise) return syncPromise
  syncStarted = true
  syncPromise = (async () => {
    try {
      const unlisten = await songDownloadApi.onProgress((info) => {
        useDownloadStore.getState().applyTaskUpdate(info)
      })
      void unlisten
    } catch {
      syncStarted = false
    }
    try {
      await useDownloadStore.getState().loadTasks()
    } catch {
      /* 恢复任务失败不影响页面 */
    }
  })()
  return syncPromise
}
