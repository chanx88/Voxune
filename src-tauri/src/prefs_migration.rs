//! 更换 Bundle Identifier / 产品名后，macOS WKWebView 可能使用新的 WebsiteData 目录。
//! 在创建窗口前继承旧界面偏好；只补缺失的新键，不删除旧值，也不覆盖新版数据。

#[cfg(target_os = "macos")]
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(target_os = "macos")]
use rusqlite::{params, Connection, OpenFlags};

#[cfg(target_os = "macos")]
pub fn migrate_legacy_webkit_data() {
    let Some(home) = dirs::home_dir() else { return };
    let webkit = home.join("Library").join("WebKit");
    let destination = webkit.join("Voxune").join("WebsiteData");
    let sources: Vec<PathBuf> = ["Voxril", "com.voxril.app"]
        .iter()
        .map(|name| webkit.join(name).join("WebsiteData"))
        .filter(|path| path.is_dir())
        .collect();

    // 全新的 Voxune 数据目录：保留完整 origin / LocalStorage 结构。
    // copy_without_overwrite 保证不会替换已存在的文件。
    if !destination.join("Default").exists() {
        if let Some(source) = sources.iter().find(|path| path.join("Default").is_dir()) {
            for entry in ["Default", "DeviceIdHashSalts", "LocalStorage", "IndexedDB"] {
                let from = source.join(entry);
                if from.exists() {
                    if let Err(error) = copy_without_overwrite(&from, &destination.join(entry)) {
                        log::warn!("[PREFS] copy legacy WebKit entry {entry} failed: {error}");
                    }
                }
            }
        }
    }

    // 已经启动过新版时，origin 目录哈希可能变化，不能整目录复制。
    // 按 origin 文件匹配同一个 http/tauri 页面来源，再合并 SQLite 偏好键。
    let mut legacy_by_origin: HashMap<Vec<u8>, Vec<(SystemTime, PathBuf)>> = HashMap::new();
    for source in &sources {
        for database in local_storage_databases(source) {
            let Some(origin) = origin_id(&database) else { continue };
            let modified = database
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            legacy_by_origin
                .entry(origin)
                .or_default()
                .push((modified, database));
        }
    }
    for candidates in legacy_by_origin.values_mut() {
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
    }

    for database in local_storage_databases(&destination) {
        let Some(origin) = origin_id(&database) else { continue };
        let Some(candidates) = legacy_by_origin.get(&origin) else { continue };
        for (_, legacy_database) in candidates {
            match merge_database(legacy_database, &database) {
                Ok(0) => {}
                Ok(count) => log::info!("[PREFS] inherited {count} Voxril preference keys"),
                Err(error) => log::warn!("[PREFS] merge legacy LocalStorage failed: {error}"),
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn local_storage_databases(root: &Path) -> Vec<PathBuf> {
    if !root.is_dir() {
        return Vec::new();
    }
    walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().is_file() && entry.file_name() == "localstorage.sqlite3"
        })
        .map(|entry| entry.into_path())
        .collect()
}

#[cfg(target_os = "macos")]
fn origin_id(database: &Path) -> Option<Vec<u8>> {
    // LocalStorage/localstorage.sqlite3 的上两级目录中保存着 origin。
    let origin = database.parent()?.parent()?.join("origin");
    fs::read(origin).ok()
}

/// 将旧库中的 voxril-* 键复制为 voxune-*；目标键已存在时保持不变。
#[cfg(target_os = "macos")]
fn merge_database(source: &Path, destination: &Path) -> rusqlite::Result<usize> {
    let source_connection = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut destination_connection = Connection::open_with_flags(
        destination,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let legacy_rows = {
        let mut statement = source_connection.prepare(
            "SELECT key, value FROM ItemTable WHERE key LIKE 'voxril-%'",
        )?;
        let rows = statement.query_map([], |row| {
            // WebKit 实际使用 BLOB；测试或旧版本也可能留下 TEXT，保留原始 SQLite 类型。
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, rusqlite::types::Value>(1)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let transaction = destination_connection.transaction()?;
    let mut copied = 0;
    for (legacy_key, value) in legacy_rows {
        let new_key = format!("voxune-{}", &legacy_key["voxril-".len()..]);
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM ItemTable WHERE key = ?1)",
            params![new_key],
            |row| row.get(0),
        )?;
        if exists {
            continue;
        }
        transaction.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            params![new_key, value],
        )?;
        copied += 1;
    }
    transaction.commit()?;
    Ok(copied)
}

#[cfg(target_os = "macos")]
fn copy_without_overwrite(source: &Path, destination: &Path) -> std::io::Result<()> {
    if source.is_file() {
        if destination.exists() {
            return Ok(());
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
        return Ok(());
    }

    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_without_overwrite(&entry.path(), &destination.join(entry.file_name()))?;
        } else if file_type.is_file() {
            copy_without_overwrite(&entry.path(), &destination.join(entry.file_name()))?;
        }
        // 不跟随符号链接，避免把缓存目录之外的内容复制进来。
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn create_storage(path: &Path) -> Connection {
        let connection = Connection::open(path).expect("create storage");
        connection
            .execute_batch(
                "CREATE TABLE ItemTable (
                    key TEXT UNIQUE ON CONFLICT REPLACE,
                    value BLOB NOT NULL ON CONFLICT FAIL
                );",
            )
            .expect("create ItemTable");
        connection
    }

    #[test]
    fn merge_preserves_new_values_and_copies_missing_keys() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "voxune-prefs-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).expect("create test directory");
        let old_path = directory.join("old.sqlite3");
        let new_path = directory.join("new.sqlite3");

        {
            let old = create_storage(&old_path);
            old.execute(
                "INSERT INTO ItemTable (key, value) VALUES ('voxril-theme-mode', 'dark')",
                [],
            )
            .unwrap();
            old.execute(
                "INSERT INTO ItemTable (key, value) VALUES ('voxril-cover-player-prefs-v1', '0.8')",
                [],
            )
            .unwrap();
            old.execute(
                "INSERT INTO ItemTable (key, value) VALUES ('unrelated', 'keep')",
                [],
            )
            .unwrap();
        }
        {
            let new = create_storage(&new_path);
            new.execute(
                "INSERT INTO ItemTable (key, value) VALUES ('voxune-theme-mode', 'light')",
                [],
            )
            .unwrap();
        }

        assert_eq!(merge_database(&old_path, &new_path).unwrap(), 1);
        let new = Connection::open(&new_path).unwrap();
        let theme: String = new
            .query_row(
                "SELECT value FROM ItemTable WHERE key = 'voxune-theme-mode'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let volume: String = new
            .query_row(
                "SELECT value FROM ItemTable WHERE key = 'voxune-cover-player-prefs-v1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(theme, "light");
        assert_eq!(volume, "0.8");
        assert_eq!(merge_database(&old_path, &new_path).unwrap(), 0);

        fs::remove_dir_all(directory).expect("remove test directory");
    }
}

#[cfg(not(target_os = "macos"))]
pub fn migrate_legacy_webkit_data() {}
