/** 歌词文件与音频作品的关联、逐作品偏移。 */

export interface StoredLyricLink {
  path: string
  offset: number
}

const LINKS_KEY = 'voxune-cover-lyric-links-v1'

export function readLyricLinks(): Record<string, StoredLyricLink> {
  try {
    const value = JSON.parse(localStorage.getItem(LINKS_KEY) || '{}') as Record<string, StoredLyricLink>
    return value && typeof value === 'object' ? value : {}
  } catch {
    return {}
  }
}

export function saveLyricLink(audioPath: string, lrcPath: string, offset = 0) {
  const links = readLyricLinks()
  links[audioPath] = { path: lrcPath, offset }
  try { localStorage.setItem(LINKS_KEY, JSON.stringify(links)) } catch { /* ignore */ }
}

export function saveLyricOffset(audioPath: string, lrcPath: string, offset: number) {
  saveLyricLink(audioPath, lrcPath, Math.round(offset * 10) / 10)
}

/** 定稿等操作会移动音频并改变路径，歌词关联需要随作品迁移。 */
export function moveLyricLink(oldAudioPath: string, newAudioPath: string) {
  if (oldAudioPath === newAudioPath) return
  const links = readLyricLinks()
  if (!links[oldAudioPath]) return
  links[newAudioPath] = links[oldAudioPath]
  delete links[oldAudioPath]
  try { localStorage.setItem(LINKS_KEY, JSON.stringify(links)) } catch { /* ignore */ }
}
