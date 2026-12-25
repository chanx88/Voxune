import { create } from 'zustand'
import { convertFileSrc } from '@tauri-apps/api/core'
import type { OutputItem } from '@/api/outputs'

export type PlayMode = 'list' | 'single' | 'shuffle'

const PREFS_KEY = 'voxune-cover-player-prefs-v1'
const SESSION_KEY = 'voxune-cover-player-session-v1'

interface StoredPrefs {
  volume: number
  muted: boolean
  mode: PlayMode
}

interface StoredSession {
  path: string
  position: number
}

function readPrefs(): StoredPrefs {
  const fallback: StoredPrefs = { volume: 0.8, muted: false, mode: 'list' }
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS_KEY) || '{}') as Partial<StoredPrefs>
    const volume = typeof raw.volume === 'number' && Number.isFinite(raw.volume)
      ? Math.min(1, Math.max(0, raw.volume))
      : fallback.volume
    return {
      volume,
      muted: typeof raw.muted === 'boolean' ? raw.muted : fallback.muted,
      mode: raw.mode === 'single' || raw.mode === 'shuffle' ? raw.mode : 'list',
    }
  } catch {
    return fallback
  }
}

function readSession(): StoredSession | null {
  try {
    const raw = JSON.parse(localStorage.getItem(SESSION_KEY) || 'null') as Partial<StoredSession> | null
    if (!raw || typeof raw.path !== 'string' || !raw.path) return null
    return {
      path: raw.path,
      position: typeof raw.position === 'number' && Number.isFinite(raw.position)
        ? Math.max(0, raw.position)
        : 0,
    }
  } catch {
    return null
  }
}

const prefs = readPrefs()
const restoredSession = readSession()
const audio = new Audio()
audio.preload = 'metadata'
audio.volume = prefs.volume
audio.muted = prefs.muted

let lastSavedPosition = 0
let playRequest = 0

function mediaErrorKey() {
  return audio.error?.code === MediaError.MEDIA_ERR_DECODE ? 'player.error_decode' : 'player.error_load'
}

function persistPrefs(state: Pick<PlayerState, 'volume' | 'muted' | 'mode'>) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify({
      volume: state.volume,
      muted: state.muted,
      mode: state.mode,
    }))
  } catch {
    // 本地存储不可用不影响当前播放。
  }
}

function persistSession(path: string, position: number) {
  if (!path) return
  lastSavedPosition = position
  try {
    localStorage.setItem(SESSION_KEY, JSON.stringify({ path, position }))
  } catch {
    // 同上。
  }
}

export function savePlayerSessionNow() {
  const state = usePlayerStore.getState()
  if (state.currentPath) persistSession(state.currentPath, audio.currentTime || state.position)
}

/** 歌词动画读取真实音频时钟，避免受 timeupdate 约 4Hz 的刷新频率限制。 */
export function getAudioPosition(): number {
  return Number.isFinite(audio.currentTime) ? audio.currentTime : 0
}

interface PlayerState {
  queue: OutputItem[]
  currentPath: string | null
  currentItem: OutputItem | null
  isPlaying: boolean
  isLoading: boolean
  position: number
  duration: number
  volume: number
  muted: boolean
  mode: PlayMode
  error: string | null
  /** 恢复上次歌曲时定位到的位置；首次媒体加载后消费。 */
  pendingRestore: number
  hasRestoredSession: boolean

  playQueue: (items: OutputItem[], path?: string, autoplay?: boolean) => void
  playItem: (item: OutputItem, queue?: OutputItem[]) => void
  togglePlay: () => void
  next: (automatic?: boolean) => void
  previous: () => void
  seek: (seconds: number) => void
  setVolume: (volume: number) => void
  toggleMuted: () => void
  cycleMode: () => void
  removeItem: (path: string) => void
  addToQueue: (item: OutputItem) => void
  playNext: (item: OutputItem) => void
  moveItem: (path: string, targetPath: string) => void
  clearQueue: () => void
  replaceItem: (oldPath: string, item: OutputItem) => void
  updateItem: (item: OutputItem) => void
  syncItems: (items: OutputItem[]) => void
  clearError: () => void
}

function currentIndex(state: Pick<PlayerState, 'queue' | 'currentPath'>) {
  return state.queue.findIndex((item) => item.path === state.currentPath)
}

function chooseNextIndex(state: PlayerState, automatic: boolean): number {
  if (state.queue.length === 0) return -1
  const index = currentIndex(state)
  if (automatic && state.mode === 'single') return Math.max(0, index)
  if (state.mode === 'shuffle' && state.queue.length > 1) {
    let next = index
    while (next === index) next = Math.floor(Math.random() * state.queue.length)
    return next
  }
  if (state.queue.length === 1) return 0
  return (index + 1 + state.queue.length) % state.queue.length
}

function loadTrack(item: OutputItem, autoplay: boolean, restorePosition = 0) {
  const request = ++playRequest
  const store = usePlayerStore
  const previousPath = store.getState().currentPath
  if (previousPath) persistSession(previousPath, audio.currentTime || store.getState().position)
  audio.pause()
  store.setState({
    currentPath: item.path,
    currentItem: item,
    isPlaying: false,
    isLoading: true,
    position: restorePosition,
    duration: item.duration_secs || 0,
    error: null,
    pendingRestore: restorePosition,
  })
  audio.src = convertFileSrc(item.path)
  audio.load()

  if (autoplay) {
    void audio.play().catch((error: unknown) => {
      if (request !== playRequest) return
      // 自动播放被系统拒绝时保持暂停，用户点击播放即可；文件错误由 error 事件处理。
      const name = error instanceof DOMException ? error.name : ''
      if (name !== 'NotAllowedError') {
        store.setState({
          isPlaying: false,
          isLoading: false,
          error: audio.error ? mediaErrorKey() : error instanceof Error ? error.message : String(error),
        })
      } else {
        store.setState({ isPlaying: false, isLoading: false })
      }
    })
  }
}

export const usePlayerStore = create<PlayerState>((set, get) => ({
  queue: [],
  currentPath: null,
  currentItem: null,
  isPlaying: false,
  isLoading: false,
  position: 0,
  duration: 0,
  volume: prefs.volume,
  muted: prefs.muted,
  mode: prefs.mode,
  error: null,
  pendingRestore: restoredSession?.position || 0,
  hasRestoredSession: false,

  playQueue: (items, path, autoplay = true) => {
    const unique = items.filter((item, index, list) => list.findIndex((x) => x.path === item.path) === index)
    if (unique.length === 0) return
    const target = unique.find((item) => item.path === path) || unique[0]
    set({ queue: unique })
    loadTrack(target, autoplay, target.path === restoredSession?.path ? restoredSession.position : 0)
  },

  playItem: (item, queue) => {
    const items = queue && queue.length > 0 ? queue : [item]
    get().playQueue(items, item.path, true)
  },

  togglePlay: () => {
    const state = get()
    if (!state.currentItem) {
      if (state.queue[0]) loadTrack(state.queue[0], true)
      return
    }
    if (audio.paused) {
      void audio.play().catch((error: unknown) => {
        if (error instanceof DOMException && error.name === 'NotAllowedError') {
          set({ isPlaying: false, isLoading: false })
          return
        }
        set({
          isPlaying: false,
          isLoading: false,
          error: audio.error ? mediaErrorKey() : error instanceof Error ? error.message : String(error),
        })
      })
    } else {
      audio.pause()
    }
  },

  next: (automatic = false) => {
    const state = get()
    const index = chooseNextIndex(state, automatic)
    const target = state.queue[index]
    if (target) loadTrack(target, automatic || state.isPlaying)
  },

  previous: () => {
    const state = get()
    // 与常见播放器一致：播放超过 3 秒时，上一首先回到本曲开头。
    if (audio.currentTime > 3) {
      get().seek(0)
      return
    }
    if (state.queue.length === 0) return
    const index = currentIndex(state)
    const previous = (index - 1 + state.queue.length) % state.queue.length
    const target = state.queue[previous]
    if (target) loadTrack(target, state.isPlaying)
  },

  seek: (seconds) => {
    const duration = Number.isFinite(audio.duration) ? audio.duration : get().duration
    const next = Math.min(Math.max(0, seconds), Number.isFinite(duration) ? duration : seconds)
    if (Number.isFinite(audio.duration)) audio.currentTime = next
    set({ position: next })
    const path = get().currentPath
    if (path) persistSession(path, next)
  },

  setVolume: (volume) => {
    const next = Math.min(1, Math.max(0, volume))
    audio.volume = next
    if (next > 0 && audio.muted) audio.muted = false
    set({ volume: next, muted: next === 0 ? get().muted : false })
    persistPrefs(get())
  },

  toggleMuted: () => {
    const muted = !audio.muted
    audio.muted = muted
    set({ muted })
    persistPrefs(get())
  },

  cycleMode: () => {
    const order: PlayMode[] = ['list', 'single', 'shuffle']
    const next = order[(order.indexOf(get().mode) + 1) % order.length]
    set({ mode: next })
    persistPrefs(get())
  },

  removeItem: (path) => {
    const state = get()
    const index = state.queue.findIndex((item) => item.path === path)
    if (index < 0) return
    const queue = state.queue.filter((item) => item.path !== path)
    if (path !== state.currentPath) {
      set({ queue })
      return
    }
    if (queue.length === 0) {
      ++playRequest
      audio.pause()
      audio.removeAttribute('src')
      audio.load()
      set({ queue: [], currentPath: null, currentItem: null, isPlaying: false, isLoading: false, position: 0, duration: 0, error: null })
      try { localStorage.removeItem(SESSION_KEY) } catch { /* ignore */ }
      return
    }
    const next = queue[Math.min(index, queue.length - 1)]
    set({ queue })
    loadTrack(next, state.isPlaying)
  },

  addToQueue: (item) => {
    const queue = get().queue
    if (queue.some((x) => x.path === item.path)) return
    set({ queue: [...queue, item] })
  },

  playNext: (item) => {
    const state = get()
    const without = state.queue.filter((x) => x.path !== item.path)
    const index = currentIndex(state)
    const insertAt = index < 0 ? Math.min(1, without.length) : index + 1
    const queue = [...without.slice(0, insertAt), item, ...without.slice(insertAt)]
    if (!state.currentItem) {
      set({ queue })
      loadTrack(item, false)
      return
    }
    set({ queue })
  },

  moveItem: (path, targetPath) => {
    if (path === targetPath) return
    const queue = [...get().queue]
    const from = queue.findIndex((x) => x.path === path)
    const to = queue.findIndex((x) => x.path === targetPath)
    if (from < 0 || to < 0) return
    const [moved] = queue.splice(from, 1)
    queue.splice(to, 0, moved)
    set({ queue })
  },

  clearQueue: () => {
    const state = get()
    if (!state.currentPath) {
      set({ queue: [] })
      return
    }
    const current = state.queue.find((x) => x.path === state.currentPath) || state.currentItem
    set({ queue: current ? [current] : [] })
  },

  replaceItem: (oldPath, item) => {
    const state = get()
    const queue = state.queue.map((x) => x.path === oldPath ? item : x)
    if (state.currentPath === oldPath) {
      const wasPlaying = state.isPlaying
      const position = audio.currentTime || state.position
      set({ queue, currentPath: item.path, currentItem: item })
      loadTrack(item, false, position)
      if (wasPlaying) {
        void audio.play().catch(() => usePlayerStore.setState({ isPlaying: false }))
      }
    } else {
      set({ queue })
    }
  },

  updateItem: (item) => {
    const state = get()
    const queue = state.queue.map((x) => x.path === item.path ? item : x)
    set({
      queue,
      currentItem: state.currentPath === item.path ? item : state.currentItem,
    })
  },

  syncItems: (items) => {
    const state = get()
    const byPath = new Map(items.map((item) => [item.path, item]))
    const paths = new Set(items.map((item) => item.path))
    const queue = state.queue
      .map((queued) => byPath.get(queued.path) || queued)
      .filter((item) => paths.has(item.path))
    const currentExists = !!state.currentPath && paths.has(state.currentPath)
    const currentItem = currentExists && state.currentPath
      ? byPath.get(state.currentPath) || state.currentItem
      : null
    set({ queue, currentItem })
    if (state.currentPath && !currentExists) {
      if (queue.length === 0) {
        ++playRequest
        audio.pause()
        audio.removeAttribute('src')
        audio.load()
        set({ currentPath: null, currentItem: null, isPlaying: false, isLoading: false, position: 0, duration: 0, error: null })
        try { localStorage.removeItem(SESSION_KEY) } catch { /* ignore */ }
      } else {
        const next = queue[0]
        loadTrack(next, state.isPlaying)
      }
    }
  },

  clearError: () => set({ error: null }),
}))

audio.addEventListener('play', () => {
  usePlayerStore.setState({ isPlaying: true, isLoading: false, error: null })
})
audio.addEventListener('pause', () => {
  const wasPlaying = usePlayerStore.getState().isPlaying
  usePlayerStore.setState({ isPlaying: false })
  // 切歌时 loadTrack 已保存旧路径；若 pause 事件延迟到新路径之后，避免写错歌曲。
  if (wasPlaying) savePlayerSessionNow()
})
audio.addEventListener('waiting', () => usePlayerStore.setState({ isLoading: true }))
audio.addEventListener('canplay', () => usePlayerStore.setState({ isLoading: false }))
audio.addEventListener('loadedmetadata', () => {
  const state = usePlayerStore.getState()
  const duration = Number.isFinite(audio.duration) ? audio.duration : state.currentItem?.duration_secs || 0
  let position = state.position
  if (state.pendingRestore > 0) {
    position = Math.min(state.pendingRestore, Math.max(0, duration - 1))
    try { audio.currentTime = position } catch { /* 元数据尚未完全可 seek 时忽略 */ }
  }
  usePlayerStore.setState({
    duration,
    position,
    isLoading: false,
    pendingRestore: 0,
    hasRestoredSession: true,
  })
  if (state.currentPath) persistSession(state.currentPath, position)
})
audio.addEventListener('timeupdate', () => {
  const state = usePlayerStore.getState()
  const position = audio.currentTime
  usePlayerStore.setState({ position })
  if (state.currentPath && Math.abs(position - lastSavedPosition) >= 5) {
    persistSession(state.currentPath, position)
  }
})
audio.addEventListener('ended', () => {
  const state = usePlayerStore.getState()
  if (state.mode === 'single' && state.currentPath) {
    audio.currentTime = 0
    void audio.play().catch(() => usePlayerStore.setState({ isPlaying: false }))
  } else if (state.queue.length > 0) {
    state.next(true)
  }
})
audio.addEventListener('error', () => {
  const state = usePlayerStore.getState()
  if (!state.currentPath) return
  usePlayerStore.setState({
    isPlaying: false,
    isLoading: false,
    error: mediaErrorKey(),
  })
})

// 应用退出前尽量保留最新位置；beforeunload 在 Tauri/WebView 关闭时也会触发。
window.addEventListener('beforeunload', savePlayerSessionNow)
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'hidden') savePlayerSessionNow()
})
