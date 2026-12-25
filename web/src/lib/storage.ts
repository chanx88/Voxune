/**
 * Voxune 沿用 Voxril 的 WebView 数据时，把旧偏好键一次性复制到新命名空间。
 * 只复制、不删除旧值；新键已存在时绝不覆盖，避免升级后旧会话覆盖新进度。
 */
function migrateLegacyLocalStorage(): void {
  try {
    const keys: string[] = []
    for (let index = 0; index < localStorage.length; index += 1) {
      const key = localStorage.key(index)
      if (key?.startsWith('voxril-')) keys.push(key)
    }
    for (const oldKey of keys) {
      const newKey = `voxune-${oldKey.slice('voxril-'.length)}`
      if (localStorage.getItem(newKey) !== null) continue
      const value = localStorage.getItem(oldKey)
      if (value !== null) localStorage.setItem(newKey, value)
    }
  } catch {
    // 隐私模式或存储不可用时，应用仍可按默认偏好运行。
  }
}

migrateLegacyLocalStorage()
