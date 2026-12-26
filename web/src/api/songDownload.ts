import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

/** 在线歌曲来源：网易云 / 酷我 / 酷狗 */
export type SongSource = 'netease' | 'kuwo' | 'kugou'

/** 曲库在线搜索结果（只包含已确认可下载的歌曲） */
export interface SongSearchItem {
  /** 来源平台原始 id（网易云数字 id / 酷我 rid / 酷狗 FileHash）；与 source 一起唯一确定一首歌 */
  id: string
  source: SongSource | string
  name: string
  artist: string
  album: string
  /** 时长（毫秒） */
  duration_ms: number
  /** 是否已在本地曲库 */
  downloaded: boolean
  path?: string | null
  /** timed / text / missing / unknown */
  lyric_status: string
}

export interface SongDownloadRequest {
  source?: SongSource | string
  song_id: string
  title: string
  artist?: string
  album?: string
  duration_ms?: number
}

export type DownloadTaskStatus = 'queued' | 'downloading' | 'matching_lyrics' | 'done' | 'failed' | 'cancelled'

/** 下载任务（与后端 `DownloadTaskInfo` 对应） */
export interface DownloadTaskInfo {
  task_id: string
  source: string
  song_id: string
  title: string
  artist: string
  status: DownloadTaskStatus | string
  /** 0-100；总长度未知时为 -1 */
  percent: number
  downloaded_bytes: number
  total_bytes: number
  message: string
  path?: string | null
  lyric_path?: string | null
  lyric_status: string
  quality: string
}

/** 已下载到本地曲库的一首歌 */
export interface DownloadedSong {
  name: string
  title: string
  artist: string
  path: string
  lrc_path?: string | null
  /** timed / text / missing */
  lyric_status: string
  bytes: number
  duration_secs?: number | null
  quality: string
  downloaded_at: number
  song_id?: string | null
  source?: string | null
  cover_count: number
}

export interface DeleteDownloadResponse {
  freed_bytes: number
}

export interface ImportSongsResponse {
  imported: DownloadedSong[]
  skipped: number
}

export interface DownloadLyricsResponse {
  lrc_path: string
  line_count: number
  lyric_status: string
}

/** 歌词搜索接口（复用 live 的 `search_lyrics`） */
export interface LyricSearchSong {
  id: number
  name: string
  artist: string
}

export const SONG_DOWNLOAD_EVENT = 'song-download-progress'

export const songDownloadApi = {
  async search(keyword: string): Promise<SongSearchItem[]> {
    const list = await invoke<SongSearchItem[] | null>('search_songs', { keyword })
    return Array.isArray(list) ? list : []
  },

  async listDownloaded(): Promise<DownloadedSong[]> {
    const list = await invoke<DownloadedSong[] | null>('list_downloaded_songs')
    return Array.isArray(list) ? list : []
  },

  async listTasks(): Promise<DownloadTaskInfo[]> {
    const list = await invoke<DownloadTaskInfo[] | null>('list_download_tasks')
    return Array.isArray(list) ? list : []
  },

  async startDownload(request: SongDownloadRequest): Promise<DownloadTaskInfo> {
    return invoke<DownloadTaskInfo>('start_song_download', { request })
  },

  async cancelDownload(taskId: string): Promise<void> {
    await invoke('cancel_song_download', { taskId })
  },

  /** 为指定歌曲拉取歌词并写入音频同名 .lrc */
  async downloadLyrics(songId: number, audioPath: string): Promise<DownloadLyricsResponse> {
    return invoke<DownloadLyricsResponse>('download_song_lyrics', { songId, audioPath })
  },

  /** 导入本地 .lrc，复制为音频同名歌词 */
  async importLrc(audioPath: string, lrcPath: string): Promise<DownloadLyricsResponse> {
    return invoke<DownloadLyricsResponse>('import_song_lrc', { audioPath, lrcPath })
  },

  async remove(path: string, deleteLyric: boolean): Promise<DeleteDownloadResponse> {
    return invoke<DeleteDownloadResponse>('remove_downloaded_song', { path, deleteLyric })
  },

  async importFiles(paths: string[]): Promise<ImportSongsResponse> {
    return invoke<ImportSongsResponse>('import_songs_to_library', { paths })
  },

  /** 歌词搜索（网易云），复用现有命令 */
  async searchLyrics(query: string): Promise<LyricSearchSong[]> {
    const list = await invoke<LyricSearchSong[] | null>('search_lyrics', { query })
    return Array.isArray(list) ? list : []
  },

  async onProgress(cb: (task: DownloadTaskInfo) => void): Promise<UnlistenFn> {
    return listen<DownloadTaskInfo>(SONG_DOWNLOAD_EVENT, (event) => cb(event.payload))
  },
}
