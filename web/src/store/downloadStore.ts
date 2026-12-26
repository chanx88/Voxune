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


/**
 * 歌曲 id 归一化成字符串做键。
 * 跨 Tauri IPC 后数字 id 可能是 number 也可能是 number-string（大整数），
 * 直接用 === 比较会出现「头部统计已更新、搜索行仍是下载 320k」的同步失败。
 */
function idKey(id: number | string | null | undefined): string {
  return id == null ? '' : String(id)
}

/**
 * 跨来源唯一标识：`source:song_id`。
 * 不同平台可能撞上同一个数字 id（网易云 id 与酷我 rid 都是数字），必须带上来源一起比较。
 */
function songKey(source: string | null | undefined, id: number | string | null | undefined): string {
  return `${source || 'netease'}:${idKey(id)}`
}

/** 新事件覆盖旧状态：只有同一任务才更新，避免乱序事件把终态拉回进行中 */
function mergeTask(prev: DownloadTaskInfo | undefined, next: DownloadTaskInfo): DownloadTaskInfo {
  if (!prev) return next
  const wasTerminal = TERMINAL.has(prev.status)
  const nowActive = !TERMINAL.has(next.status)
  if (wasTerminal && nowActive) return prev
  return { ...prev, ...next }
}

/**
 * 把本地曲库的最新状态同步回搜索结果。
 * 下载完成、删除、补歌词后，搜索结果里同一首歌要从「下载」切换成「已下载 / 去翻唱」，
 * 否则必须重新搜索才能看到变化。按（来源, song_id）或本地路径匹配（本地导入的歌没有 song_id，只能按路径）。
 */
function mergeSearchResults(
  results: SongSearchItem[],
  downloaded: DownloadedSong[],
): SongSearchItem[] {
  if (results.length === 0) return results
  const bySongId = new Map<string, DownloadedSong>()
  for (const song of downloaded) {
    if (song.song_id != null) bySongId.set(songKey(song.source, song.song_id), song)
  }
  return results.map((item) => {
    // 只认同来源同一个 song_id，或路径完全一致；同名不同歌手（如多个「晴天」）绝不能算已下载
    const song =
      bySongId.get(songKey(item.source, item.id)) ??
      (item.path ? downloaded.find((s) => s.path === item.path) : undefined)
    // 找不到就保持原样：搜索接口返回的已下载状态可能与列表刷新有先后，删除走 removeSong 显式回写
    if (!song) return item
    return {
      ...item,
      downloaded: true,
      path: song.path,
      lyric_status: song.lyric_status || 'missing',
    }
  })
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
      set((s) => ({
        downloaded: list,
        searchResults: mergeSearchResults(s.searchResults, list),
      }))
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
      source: task.source,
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
    const removed = get().downloaded.find((x) => x.path === path)
    const res = await songDownloadApi.remove(path, deleteLyric)
    set((s) => ({
      downloaded: s.downloaded.filter((x) => x.path !== path),
      // 搜索结果里同一首歌（按歌曲 id 或路径）恢复成可下载状态，而不是只按 path 匹配
      searchResults: s.searchResults.map((x) =>
        (x.path && x.path === path) ||
        (removed?.song_id != null && songKey(x.source, x.id) === songKey(removed.source, removed.song_id))
          ? { ...x, downloaded: false, path: null, lyric_status: 'unknown' }
          : x,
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
