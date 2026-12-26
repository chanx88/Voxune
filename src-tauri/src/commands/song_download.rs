//! 曲库：在线搜索歌曲（网易云 / 酷我 / 酷狗多源）、下载音频与同名歌词、
//! 列出本地已下载歌曲、删除与导入。
//!
//! 搜索结果只展示「确实能下载」的歌曲：VIP / 付费 / 版权受限 / 仅试听片段的条目
//! 在 `song_sources` 里就被过滤掉，不会出现在列表里。
//!
//! 下载的歌曲与同名 `.lrc` 一并落在 `workspace/inputs/raw/下载/`，翻唱时由前端把
//! `.lrc` 路径随请求传给 `cover_generate`，成品参数快照里记录 `lyric_path` 并在前端
//! 建立成品 ↔ 歌词关联，播放时即可自动显示歌词。
//!
//! 下载任务放在模块级表里，由 `song-download-progress` 事件推送进度；最多同时下载 2 首。

use crate::cleanup;
use crate::commands::song_sources::{self, SOURCE_NETEASE};
use crate::database::OutputRecord;
use crate::state::AppState;
use crate::workspace_layout::WorkspaceLayout;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use tauri::{Emitter, State};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, Semaphore};

const DOWNLOAD_EVENT: &str = "song-download-progress";
const INDEX_DIR: &str = ".voxune";
const INDEX_FILE: &str = "index.json";
const MAX_CONCURRENT_DOWNLOADS: usize = 2;
const AUDIO_EXTS: [&str; 6] = ["mp3", "wav", "flac", "m4a", "ogg", "aac"];
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

fn default_source() -> String {
    SOURCE_NETEASE.to_string()
}

// ───────────────────────────── 数据结构 ─────────────────────────────

/// 在线搜索结果。`id` 是来源平台的原始 id（网易云数字 id / 酷我 rid / 酷狗 FileHash），
/// 配合 `source` 才能唯一确定一首歌。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongSearchItem {
    pub id: String,
    pub source: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    /// 时长（毫秒）
    pub duration_ms: i64,
    /// 是否已下载到本地曲库
    pub downloaded: bool,
    /// 已下载时的本地路径
    pub path: Option<String>,
    /// 歌词状态：timed / text / missing / unknown
    pub lyric_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongDownloadRequest {
    /// 来源：netease / kuwo / kugou；缺省按网易云处理（兼容旧请求）
    #[serde(default = "default_source")]
    pub source: String,
    pub song_id: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_ms: i64,
}

/// 下载任务状态：queued / downloading / matching_lyrics / done / failed / cancelled
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadTaskInfo {
    pub task_id: String,
    pub source: String,
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub status: String,
    /// 0-100；总长度未知时为 -1
    pub percent: i32,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub message: String,
    pub path: Option<String>,
    pub lyric_path: Option<String>,
    pub lyric_status: String,
    pub quality: String,
}

/// 本地曲库里的一首歌。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadedSong {
    pub name: String,
    pub title: String,
    pub artist: String,
    pub path: String,
    pub lrc_path: Option<String>,
    /// timed / text / missing
    pub lyric_status: String,
    pub bytes: u64,
    pub duration_secs: Option<f64>,
    pub quality: String,
    pub downloaded_at: i64,
    /// 在线来源平台的歌曲 id；本地导入为 None
    pub song_id: Option<String>,
    /// 在线来源：netease / kuwo / kugou；本地导入为 None
    pub source: Option<String>,
    /// 已用这首歌翻唱过的次数
    pub cover_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteDownloadResponse {
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportSongsResponse {
    pub imported: Vec<DownloadedSong>,
    pub skipped: usize,
}

// ───────────────────────────── 索引与任务表 ─────────────────────────────

/// 旧版索引只有数字 `song_id`（且都是网易云），没有 `source`；反序列化时把数字宽松地
/// 转成字符串，来源缺省按网易云补上，老用户已有的曲库索引无需迁移即可继续用。
fn de_opt_string_or_num<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        S(String),
        I(i64),
        U(u64),
    }
    let raw = Option::<Raw>::deserialize(deserializer)?;
    Ok(raw.map(|r| match r {
        Raw::S(s) => s,
        Raw::I(i) => i.to_string(),
        Raw::U(u) => u.to_string(),
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexEntry {
    file: String,
    title: String,
    artist: String,
    #[serde(default, deserialize_with = "de_opt_string_or_num")]
    song_id: Option<String>,
    #[serde(default)]
    source: Option<String>,
    quality: String,
    duration_secs: Option<f64>,
    downloaded_at: i64,
}

/// 索引条目的来源：显式记录优先，旧索引只有 song_id 时按网易云处理。
fn entry_source(entry: &IndexEntry) -> Option<&str> {
    match entry.source.as_deref() {
        Some(s) if !s.is_empty() => Some(s),
        _ => entry.song_id.as_ref().map(|_| SOURCE_NETEASE),
    }
}

fn entry_matches_song(entry: &IndexEntry, source: &str, song_id: &str) -> bool {
    entry.song_id.as_deref() == Some(song_id) && entry_source(entry) == Some(source)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LibraryIndex {
    entries: Vec<IndexEntry>,
}

struct TaskEntry {
    info: DownloadTaskInfo,
    cancel: Arc<AtomicBool>,
}

fn task_table() -> &'static Mutex<HashMap<String, TaskEntry>> {
    static TASKS: OnceLock<Mutex<HashMap<String, TaskEntry>>> = OnceLock::new();
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn download_semaphore() -> &'static Semaphore {
    static SEM: OnceLock<Semaphore> = OnceLock::new();
    SEM.get_or_init(|| Semaphore::new(MAX_CONCURRENT_DOWNLOADS))
}

// ───────────────────────────── 纯函数（可单测） ─────────────────────────────

/// 把歌名变成安全的文件名：去掉路径分隔符、控制字符与 Windows 保留字符，限制长度。
pub fn safe_song_file_stem(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    let truncated: String = cleaned.chars().take(80).collect();
    let truncated = truncated.trim().to_string();
    if truncated.is_empty() {
        "song".to_string()
    } else {
        truncated
    }
}

/// 码率 → 展示用音质标签。
pub fn quality_label(br: u32) -> String {
    if br == 0 {
        "MP3".to_string()
    } else {
        format!("{}k MP3", (br + 500) / 1000)
    }
}

/// 歌词文本状态：带 `[mm:ss` 时间戳 → timed；有文字但无时间戳 → text；空 → missing。
pub fn classify_lrc(text: &str) -> &'static str {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "missing";
    }
    let re = regex::Regex::new(r"\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\]").expect("lrc timestamp regex");
    if re.is_match(trimmed) {
        "timed"
    } else {
        "text"
    }
}

fn read_index(downloads_dir: &Path) -> LibraryIndex {
    let path = downloads_dir.join(INDEX_DIR).join(INDEX_FILE);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<LibraryIndex>(&raw).ok())
        .unwrap_or_default()
}

fn write_index(downloads_dir: &Path, index: &LibraryIndex) {
    let dir = downloads_dir.join(INDEX_DIR);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(raw) = serde_json::to_string_pretty(index) {
        let _ = std::fs::write(dir.join(INDEX_FILE), raw);
    }
}

fn upsert_index(downloads_dir: &Path, entry: IndexEntry) {
    let mut index = read_index(downloads_dir);
    index.entries.retain(|e| e.file != entry.file);
    index.entries.push(entry);
    write_index(downloads_dir, &index);
}

fn remove_index(downloads_dir: &Path, file: &str) {
    let mut index = read_index(downloads_dir);
    let before = index.entries.len();
    index.entries.retain(|e| e.file != file);
    if index.entries.len() != before {
        write_index(downloads_dir, &index);
    }
}

fn lrc_path_for(audio: &Path) -> PathBuf {
    audio.with_extension("lrc")
}

/// 在本地曲库中查找某首在线歌曲的已下载文件。
///
/// 只按（来源, 歌曲 id）认歌：不同歌手常有同名歌（如多个「晴天」），按文件名匹配会把
/// 别人的歌错标成已下载。仅当同名文件完全没有索引记录（手工放进目录的旧文件）时，
/// 才退回按文件名匹配；本地导入的音频（索引里 `song_id: None`）不视为某首在线歌曲。
fn find_downloaded_for_song(
    downloads_dir: &Path,
    source: &str,
    song_id: &str,
    name: &str,
) -> Option<PathBuf> {
    let index = read_index(downloads_dir);
    if let Some(entry) = index.entries.iter().find(|e| {
        entry_matches_song(e, source, song_id) && downloads_dir.join(&e.file).is_file()
    }) {
        return Some(downloads_dir.join(&entry.file));
    }
    let candidate_name = format!("{}.mp3", safe_song_file_stem(name));
    let candidate = downloads_dir.join(&candidate_name);
    if !candidate.is_file() {
        return None;
    }
    match index.entries.iter().find(|e| e.file == candidate_name) {
        // 有索引记录（在线下载归别的歌，或本地导入无 song_id）都不算这首在线歌
        Some(_) => None,
        None => Some(candidate),
    }
}

/// 决定下载落盘用哪个文件名：同一首歌沿用已有文件（覆盖），
/// 同名但不同歌曲的歌则追加 `-2`、`-3` 避免互相覆盖。
fn download_target_name(
    downloads_dir: &Path,
    source: &str,
    song_id: &str,
    title: &str,
) -> String {
    let index = read_index(downloads_dir);
    if let Some(entry) = index
        .entries
        .iter()
        .find(|e| entry_matches_song(e, source, song_id) && !e.file.is_empty())
    {
        return entry.file.clone();
    }
    let base = format!("{}.mp3", safe_song_file_stem(title));
    let occupied = |name: &str| -> bool {
        downloads_dir.join(name).is_file()
            || index.entries.iter().any(|e| {
                e.file == name && e.song_id.is_some() && !entry_matches_song(e, source, song_id)
            })
    };
    if !occupied(&base) {
        return base;
    }
    let stem = safe_song_file_stem(title);
    for n in 2..1000 {
        let next = format!("{}-{}.mp3", stem, n);
        if !downloads_dir.join(&next).exists() && !index.entries.iter().any(|e| e.file == next) {
            return next;
        }
    }
    format!("{}-{}.mp3", stem, now_secs())
}

fn lyric_status_for(audio: &Path) -> &'static str {
    let lrc = lrc_path_for(audio);
    match std::fs::read_to_string(&lrc) {
        Ok(text) => classify_lrc(&text),
        Err(_) => "missing",
    }
}

fn now_secs() -> i64 {
    chrono::Local::now().timestamp()
}

// ───────────────────────────── 翻唱次数统计 ─────────────────────────────

/// 从成品参数快照里取「翻唱所用的原曲路径」。
fn snapshot_source_song(params_json: Option<&str>) -> Option<String> {
    let raw = params_json?;
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let s = v.get("source_song")?.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn same_song_path(a: &str, b: &Path) -> bool {
    let pa = Path::new(a);
    if pa == b {
        return true;
    }
    match (std::fs::canonicalize(pa), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// 这条翻唱成品是否是用 `audio` 这首歌做的。
///
/// 优先按参数快照里的 `source_song` 精确匹配原曲路径；旧记录没有该字段时，
/// 退化为成品文件名前缀 `merged_<stem>_`（混音命名规则），避免同名歌互相串计数。
fn output_uses_song(output: &OutputRecord, audio: &Path, stem: &str) -> bool {
    if let Some(src) = snapshot_source_song(output.params_json.as_deref()) {
        return same_song_path(&src, audio);
    }
    let file_stem = Path::new(&output.path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if file_stem == format!("merged_{}", stem) {
        return true;
    }
    file_stem.starts_with(&format!("merged_{}_", stem))
}

fn count_covers(outputs: &[OutputRecord], audio: &Path, stem: &str) -> usize {
    outputs
        .iter()
        .filter(|o| output_uses_song(o, audio, stem))
        .count()
}

// ───────────────────────────── HTTP ─────────────────────────────

fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .cookie_store(true)
        .connect_timeout(std::time::Duration::from_secs(15))
        // 强制 HTTP/1.1：实测 h2 长连接偶发 `error decoding response body`（CDN 中途断开），
        // 音频流走 HTTP/1.1 更稳定；搜索/歌词等小 JSON 请求不受影响。
        .http1_only()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))
}

async fn warm_cookie(client: &reqwest::Client) {
    let _ = client
        .get("https://music.163.com/")
        .header("Referer", "https://music.163.com/")
        .send()
        .await;
}

// ───────────────────────────── 命令 ─────────────────────────────

#[tauri::command]
pub async fn search_songs(
    keyword: String,
    state: State<'_, AppState>,
) -> Result<Vec<SongSearchItem>, String> {
    let query = keyword.trim().to_string();
    if query.is_empty() {
        return Err("请输入歌名或歌手".to_string());
    }
    let client = build_client()?;
    warm_cookie(&client).await;

    // 三个源并发搜索，各自在源内完成「可下载性校验」，只返回能真正下载的歌
    let outcome = song_sources::search_all(&client, &query).await;
    let mut items: Vec<SongSearchItem> = outcome
        .songs
        .into_iter()
        .map(|s| SongSearchItem {
            id: s.id,
            source: s.source,
            name: s.name,
            artist: s.artist,
            album: s.album,
            duration_ms: s.duration_ms,
            downloaded: false,
            path: None,
            lyric_status: "unknown".to_string(),
        })
        .collect();
    if items.is_empty() {
        return Err(if outcome.errors.len() >= 3 {
            "所有音乐源均不可用，请检查网络后重试".to_string()
        } else {
            format!("未找到与「{}」相关的可下载歌曲", query)
        });
    }

    let downloads_dir = {
        let ws = state.workspace_root.read().await;
        WorkspaceLayout::new(&*ws).downloads_dir()
    };
    for item in &mut items {
        if let Some(candidate) =
            find_downloaded_for_song(&downloads_dir, &item.source, &item.id, &item.name)
        {
            item.downloaded = true;
            item.path = Some(candidate.to_string_lossy().to_string());
            item.lyric_status = lyric_status_for(&candidate).to_string();
        }
    }
    Ok(items)
}

/// 列出本地曲库（`inputs/raw/下载/` 下的音频）及其歌词状态与翻唱次数。
#[tauri::command]
pub async fn list_downloaded_songs(
    state: State<'_, AppState>,
) -> Result<Vec<DownloadedSong>, String> {
    let (downloads_dir, project_root) = {
        let ws = state.workspace_root.read().await;
        (
            WorkspaceLayout::new(&*ws).downloads_dir(),
            state.project_root.clone(),
        )
    };
    if !downloads_dir.is_dir() {
        return Ok(Vec::new());
    }
    let index = read_index(&downloads_dir);
    let outputs = state
        .db
        .list_outputs(Some("mixed".to_string()))
        .await
        .unwrap_or_default();

    let mut songs = Vec::new();
    let entries = match std::fs::read_dir(&downloads_dir) {
        Ok(e) => e,
        Err(_) => return Ok(Vec::new()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext_ok = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| AUDIO_EXTS.iter().any(|a| e.eq_ignore_ascii_case(a)))
            .unwrap_or(false);
        if !ext_ok {
            continue;
        }
        let file = entry.file_name().to_string_lossy().to_string();
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let meta = index.entries.iter().find(|e| e.file == file);
        let lyric_status = lyric_status_for(&path);
        let lrc = lrc_path_for(&path);
        let title = meta
            .map(|m| m.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| stem.clone());
        let artist = meta.map(|m| m.artist.clone()).unwrap_or_default();
        let (song_id, source) = match meta {
            Some(m) => (m.song_id.clone(), entry_source(m).map(str::to_string)),
            None => (None, None),
        };
        let cover_count = count_covers(&outputs, &path, &stem);
        songs.push(DownloadedSong {
            name: stem,
            title,
            artist,
            path: path.to_string_lossy().to_string(),
            lrc_path: lrc.is_file().then(|| lrc.to_string_lossy().to_string()),
            lyric_status: lyric_status.to_string(),
            bytes: entry.metadata().map(|m| m.len()).unwrap_or(0),
            duration_secs: meta.and_then(|m| m.duration_secs),
            quality: meta.map(|m| m.quality.clone()).unwrap_or_default(),
            downloaded_at: meta.map(|m| m.downloaded_at).unwrap_or_else(|| {
                entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0)
            }),
            song_id,
            source,
            cover_count,
        });
    }
    let _ = (&project_root, &downloads_dir);
    songs.sort_by(|a, b| b.downloaded_at.cmp(&a.downloaded_at));
    Ok(songs)
}

#[tauri::command]
pub async fn list_download_tasks() -> Result<Vec<DownloadTaskInfo>, String> {
    let table = task_table().lock().await;
    let mut list: Vec<DownloadTaskInfo> = table.values().map(|t| t.info.clone()).collect();
    // 进行中的排前面，其余按最近活动
    list.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "downloading" | "queued" | "matching_lyrics" => 0,
            "failed" => 1,
            "cancelled" => 2,
            _ => 3,
        };
        rank(&a.status).cmp(&rank(&b.status))
    });
    Ok(list)
}

#[derive(Debug, Clone, Serialize)]
struct ProgressPayload {
    task_id: String,
    source: String,
    song_id: String,
    title: String,
    artist: String,
    status: String,
    percent: i32,
    downloaded_bytes: u64,
    total_bytes: u64,
    message: String,
    path: Option<String>,
    lyric_path: Option<String>,
    lyric_status: String,
    quality: String,
}

impl From<&DownloadTaskInfo> for ProgressPayload {
    fn from(info: &DownloadTaskInfo) -> Self {
        Self {
            task_id: info.task_id.clone(),
            source: info.source.clone(),
            song_id: info.song_id.clone(),
            title: info.title.clone(),
            artist: info.artist.clone(),
            status: info.status.clone(),
            percent: info.percent,
            downloaded_bytes: info.downloaded_bytes,
            total_bytes: info.total_bytes,
            message: info.message.clone(),
            path: info.path.clone(),
            lyric_path: info.lyric_path.clone(),
            lyric_status: info.lyric_status.clone(),
            quality: info.quality.clone(),
        }
    }
}

async fn emit_task(app: &tauri::AppHandle, info: &DownloadTaskInfo) {
    let _ = app.emit(DOWNLOAD_EVENT, ProgressPayload::from(info));
}

#[tauri::command]
pub async fn start_song_download(
    request: SongDownloadRequest,
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<DownloadTaskInfo, String> {
    let title = request.title.trim().to_string();
    let source = request.source.trim().to_string();
    let song_id = request.song_id.trim().to_string();
    if song_id.is_empty() || title.is_empty() {
        return Err("歌曲信息不完整".to_string());
    }
    if !matches!(
        source.as_str(),
        song_sources::SOURCE_NETEASE | song_sources::SOURCE_KUWO | song_sources::SOURCE_KUGOU
    ) {
        return Err(format!("不支持的歌曲来源：{}", source));
    }
    let request = SongDownloadRequest {
        source,
        song_id,
        title: title.clone(),
        artist: request.artist.trim().to_string(),
        album: request.album.trim().to_string(),
        duration_ms: request.duration_ms,
    };
    let (downloads_dir, project_root) = {
        let ws = state.workspace_root.read().await;
        (
            WorkspaceLayout::new(&*ws).downloads_dir(),
            state.project_root.clone(),
        )
    };
    std::fs::create_dir_all(&downloads_dir).map_err(|e| format!("创建下载目录失败: {}", e))?;

    // 同一首歌（同来源同 id）已有进行中的任务时直接复用，避免重复下载
    {
        let mut table = task_table().lock().await;
        if let Some(existing) = table.values().find(|t| {
            t.info.song_id == request.song_id
                && t.info.source == request.source
                && matches!(
                    t.info.status.as_str(),
                    "queued" | "downloading" | "matching_lyrics"
                )
        }) {
            return Ok(existing.info.clone());
        }
    }

    let task_id = format!(
        "song-{}-{}-{}",
        request.source,
        request.song_id,
        uuid::Uuid::new_v4().simple()
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let info = DownloadTaskInfo {
        task_id: task_id.clone(),
        source: request.source.clone(),
        song_id: request.song_id.clone(),
        title: title.clone(),
        artist: request.artist.clone(),
        status: "queued".to_string(),
        percent: 0,
        downloaded_bytes: 0,
        total_bytes: 0,
        message: "等待下载...".to_string(),
        path: None,
        lyric_path: None,
        lyric_status: "unknown".to_string(),
        quality: String::new(),
    };
    task_table().lock().await.insert(
        task_id.clone(),
        TaskEntry {
            info: info.clone(),
            cancel: cancel.clone(),
        },
    );

    let app_for_task = app.clone();
    let request_for_task = request.clone();
    tauri::async_runtime::spawn(async move {
        let result = run_download_job(
            &task_id,
            &request_for_task,
            &downloads_dir,
            &project_root,
            &cancel,
            &app_for_task,
        )
        .await;
        let mut table = task_table().lock().await;
        if let Some(entry) = table.get_mut(&task_id) {
            match result {
                Ok(done) => {
                    entry.info.status = "done".to_string();
                    entry.info.percent = 100;
                    entry.info.path = Some(done.path);
                    entry.info.lyric_path = done.lyric_path;
                    entry.info.lyric_status = done.lyric_status;
                    entry.info.quality = done.quality;
                    entry.info.message = done.message;
                    entry.info.downloaded_bytes = done.bytes;
                    if entry.info.total_bytes == 0 {
                        entry.info.total_bytes = done.bytes;
                    }
                }
                Err(err) => {
                    if cancel.load(Ordering::Relaxed) {
                        entry.info.status = "cancelled".to_string();
                        entry.info.message = "已取消下载".to_string();
                    } else {
                        entry.info.status = "failed".to_string();
                        entry.info.message = err;
                    }
                }
            }
            let snapshot = entry.info.clone();
            drop(table);
            emit_task(&app_for_task, &snapshot).await;
        }
    });

    Ok(info)
}

async fn update_task<F>(task_id: &str, app: &tauri::AppHandle, mutate: F)
where
    F: FnOnce(&mut DownloadTaskInfo),
{
    let mut table = task_table().lock().await;
    if let Some(entry) = table.get_mut(task_id) {
        mutate(&mut entry.info);
        let snapshot = entry.info.clone();
        drop(table);
        emit_task(app, &snapshot).await;
    }
}

struct JobDone {
    path: String,
    lyric_path: Option<String>,
    lyric_status: String,
    quality: String,
    bytes: u64,
    message: String,
}

async fn run_download_job(
    task_id: &str,
    request: &SongDownloadRequest,
    downloads_dir: &Path,
    project_root: &Path,
    cancel: &Arc<AtomicBool>,
    app: &tauri::AppHandle,
) -> Result<JobDone, String> {
    // 并发上限 2：排队期间取消也能立即结束
    let permit = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消下载".to_string());
        }
        match tokio::time::timeout(
            std::time::Duration::from_millis(300),
            download_semaphore().acquire(),
        )
        .await
        {
            Ok(Ok(permit)) => break permit,
            Ok(Err(_)) => return Err("下载队列不可用".to_string()),
            Err(_) => continue,
        }
    };

    let result =
        download_and_match(task_id, request, downloads_dir, project_root, cancel, app).await;
    drop(permit);
    result
}

/// 把音频流写进 `.part` 文件。
///
/// 真实测试发现大文件直连偶发 `error decoding response body`（CDN 中途断开或压缩流截断），
/// 一次失败就让整首下载前功尽弃体验太差，因此失败时保留已写入的字节并带 `Range` 续传重试。
/// 若服务端不支持 Range（返回 200），则清空重下；两端长度都确认一致才接受结果。
async fn download_audio_stream(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    task_id: &str,
    quality: &str,
    referer: &str,
    cancel: &Arc<AtomicBool>,
    app: &tauri::AppHandle,
) -> Result<(u64, u64), String> {
    const MAX_ATTEMPTS: usize = 3;
    let mut downloaded: u64 = 0;
    let mut total: u64 = 0;
    let mut last_err = String::new();

    for attempt in 0..MAX_ATTEMPTS {
        if cancel.load(Ordering::Relaxed) {
            let _ = tokio::fs::remove_file(part_path).await;
            return Err("已取消下载".to_string());
        }
        if attempt > 0 {
            // 第一次失败多半是网络抖动，短暂等一下再续传
            tokio::time::sleep(std::time::Duration::from_millis(400 * attempt as u64)).await;
        }
        let mut req = client.get(url).header("Referer", referer);
        if downloaded > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={}-", downloaded));
        }
        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            last_err = format!("HTTP {}", status.as_u16());
            if status.as_u16() == 416 {
                // 区间越界：已有内容其实已经完整（或服务端不认可），清理后下一轮从头来
                downloaded = 0;
                let _ = tokio::fs::remove_file(part_path).await;
            }
            continue;
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        if content_type.contains("text/html") || content_type.contains("application/json") {
            let _ = tokio::fs::remove_file(part_path).await;
            return Err("该歌曲暂不可下载（可能受版权限制）".to_string());
        }

        // 续传被接受（206）就追加写；返回 200 说明整段重发，从头覆盖
        let resumed = downloaded > 0 && status.as_u16() == 206;
        if !resumed && downloaded > 0 {
            downloaded = 0;
        }
        if total == 0 {
            total = resp.content_length().unwrap_or(0);
            if resumed {
                total += downloaded;
            }
        }
        let mut file = match tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(part_path)
            .await
        {
            Ok(file) => file,
            Err(e) => return Err(format!("创建下载文件失败: {}", e)),
        };

        let mut resp = resp;
        let mut last_emit = std::time::Instant::now();
        let mut last_percent = -2i32;
        let mut attempt_bytes = if resumed { downloaded } else { 0 };
        let mut failed: Option<String> = None;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = tokio::fs::remove_file(part_path).await;
                return Err("已取消下载".to_string());
            }
            let chunk = match resp.chunk().await {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(e) => {
                    failed = Some(e.to_string());
                    break;
                }
            };
            if chunk.is_empty() {
                continue;
            }
            if let Err(e) = file.write_all(&chunk).await {
                drop(file);
                let _ = tokio::fs::remove_file(part_path).await;
                return Err(format!("写入下载文件失败: {}", e));
            }
            attempt_bytes += chunk.len() as u64;
            downloaded = attempt_bytes;
            let percent = if total > 0 {
                ((downloaded.min(total) as f64 / total as f64) * 100.0).round() as i32
            } else {
                -1
            };
            if percent != last_percent
                || last_emit.elapsed() >= std::time::Duration::from_millis(200)
            {
                last_emit = std::time::Instant::now();
                last_percent = percent;
                update_task(task_id, app, |t| {
                    t.percent = percent;
                    t.downloaded_bytes = downloaded;
                    t.total_bytes = total;
                    t.quality = quality.to_string();
                    t.message = if attempt == 0 {
                        "正在下载音频...".to_string()
                    } else {
                        format!("网络波动，正在续传（第 {} 次）...", attempt + 1)
                    };
                })
                .await;
            }
        }
        file.flush().await.ok();
        drop(file);

        if let Some(e) = failed {
            last_err = e;
            // 保留 .part，下一轮带 Range 续传
            continue;
        }
        if downloaded == 0 {
            let _ = tokio::fs::remove_file(part_path).await;
            last_err = "下载内容为空".to_string();
            continue;
        }
        // 服务端给了 Content-Length 但不一致：说明连接提前结束（或长度未知），继续尝试续传
        if total > 0 && downloaded != total {
            last_err = format!("下载不完整：{}/{} 字节", downloaded, total);
            continue;
        }
        return Ok((downloaded, total));
    }

    // 全部尝试失败：清理半截文件，只给用户可读提示，详细技术原因留在日志里
    let _ = tokio::fs::remove_file(part_path).await;
    eprintln!(
        "[song_download] 音频下载失败（已重试 {} 次）: {}",
        MAX_ATTEMPTS, last_err
    );
    Err("下载中断，请重试".to_string())
}

async fn download_and_match(
    task_id: &str,
    request: &SongDownloadRequest,
    downloads_dir: &Path,
    project_root: &Path,
    cancel: &Arc<AtomicBool>,
    app: &tauri::AppHandle,
) -> Result<JobDone, String> {
    let client = build_client()?;
    if request.source == SOURCE_NETEASE {
        warm_cookie(&client).await;
    }

    update_task(task_id, app, |t| {
        t.status = "downloading".to_string();
        t.message = "正在解析音频地址...".to_string();
    })
    .await;

    let (url, quality) =
        song_sources::resolve_audio(&client, &request.source, &request.song_id).await?;
    let referer = song_sources::referer_for(&request.source);

    let file_name =
        download_target_name(downloads_dir, &request.source, &request.song_id, &request.title);
    let final_path = downloads_dir.join(&file_name);
    let part_path = downloads_dir.join(format!("{}.part", file_name));

    let (downloaded, total) = download_audio_stream(
        &client,
        &url,
        &part_path,
        task_id,
        &quality,
        referer,
        cancel,
        app,
    )
    .await?;

    tokio::fs::rename(&part_path, &final_path)
        .await
        .map_err(|e| format!("保存音频失败: {}", e))?;

    // 歌词：失败不阻塞下载，只把状态标成 missing
    update_task(task_id, app, |t| {
        t.status = "matching_lyrics".to_string();
        t.percent = 100;
        t.downloaded_bytes = downloaded;
        t.total_bytes = if total > 0 { total } else { downloaded };
        t.message = "音频已下载，正在匹配歌词...".to_string();
        t.quality = quality.clone();
    })
    .await;

    let lrc_path = lrc_path_for(&final_path);
    let lyric_text = song_sources::fetch_lyrics(
        &client,
        &request.source,
        &request.song_id,
        &request.title,
        request.duration_ms,
    )
    .await;
    let lyric_status = match lyric_text {
        Some(text) => match tokio::fs::write(&lrc_path, text.trim()).await {
            Ok(()) => lyric_status_for(&final_path).to_string(),
            Err(_) => "missing".to_string(),
        },
        None => "missing".to_string(),
    };
    let lyric_path = (lyric_status != "missing").then(|| lrc_path.to_string_lossy().to_string());

    let duration_secs = {
        let ffmpeg = voxune_media::Ffmpeg::locate(Some(project_root));
        voxune_media::probe::probe(&ffmpeg, &final_path)
            .ok()
            .and_then(|info| info.duration_secs)
    };

    let bytes = std::fs::metadata(&final_path)
        .map(|m| m.len())
        .unwrap_or(downloaded);
    upsert_index(
        downloads_dir,
        IndexEntry {
            file: file_name,
            title: request.title.trim().to_string(),
            artist: request.artist.trim().to_string(),
            song_id: Some(request.song_id.clone()),
            source: Some(request.source.clone()),
            quality: quality.clone(),
            duration_secs,
            downloaded_at: now_secs(),
        },
    );

    let message = match lyric_status.as_str() {
        "timed" => "下载完成，已匹配歌词".to_string(),
        "text" => "下载完成，歌词无时间轴".to_string(),
        _ => "下载完成，未匹配到歌词".to_string(),
    };
    Ok(JobDone {
        path: final_path.to_string_lossy().to_string(),
        lyric_path,
        lyric_status,
        quality,
        bytes,
        message,
    })
}

#[tauri::command]
pub async fn cancel_song_download(task_id: String) -> Result<(), String> {
    let table = task_table().lock().await;
    if let Some(entry) = table.get(&task_id) {
        entry.cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// 为某首歌单独搜索并保存歌词（曲库详情里补歌词用）。已存在的同名 `.lrc` 会被覆盖。
/// 歌词搜索走网易云，所以这里的 `song_id` 是网易云的数字 id。
#[tauri::command]
pub async fn download_song_lyrics(
    song_id: i64,
    audio_path: String,
) -> Result<serde_json::Value, String> {
    let audio = PathBuf::from(&audio_path);
    if !audio.is_file() {
        return Err(format!("音频文件不存在：{}", audio_path));
    }
    let client = build_client()?;
    warm_cookie(&client).await;
    let id = song_id.to_string();
    let text = song_sources::fetch_lyrics(&client, SOURCE_NETEASE, &id, "", 0)
        .await
        .ok_or_else(|| "这首歌没有可用歌词（纯音乐或未收录）".to_string())?;
    let lrc_path = lrc_path_for(&audio);
    tokio::fs::write(&lrc_path, text.trim())
        .await
        .map_err(|e| format!("写入歌词失败: {}", e))?;
    let line_count = crate::audio_engine::lrc::LrcData::parse(text.trim()).len();
    Ok(serde_json::json!({
        "lrc_path": lrc_path.to_string_lossy().to_string(),
        "line_count": line_count,
        "lyric_status": classify_lrc(&text),
    }))
}

/// 把用户选择的本地 `.lrc` 复制为音频同名歌词（覆盖已有同名 `.lrc`）。
#[tauri::command]
pub async fn import_song_lrc(
    audio_path: String,
    lrc_path: String,
) -> Result<serde_json::Value, String> {
    let audio = PathBuf::from(&audio_path);
    if !audio.is_file() {
        return Err(format!("音频文件不存在：{}", audio_path));
    }
    if !lrc_path.to_ascii_lowercase().ends_with(".lrc") {
        return Err("请选择 .lrc 歌词文件".to_string());
    }
    let src = PathBuf::from(&lrc_path);
    if !src.is_file() {
        return Err(format!("歌词文件不存在：{}", lrc_path));
    }
    let text = std::fs::read_to_string(&src)
        .map_err(|e| format!("读取歌词失败（请确认是 UTF-8 编码）: {}", e))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("歌词文件是空的".to_string());
    }
    let dst = lrc_path_for(&audio);
    std::fs::write(&dst, trimmed).map_err(|e| format!("写入歌词失败: {}", e))?;
    let line_count = crate::audio_engine::lrc::LrcData::parse(trimmed).len();
    Ok(serde_json::json!({
        "lrc_path": dst.to_string_lossy().to_string(),
        "line_count": line_count,
        "lyric_status": classify_lrc(trimmed),
    }))
}

/// 删除本地歌曲（移入工作区回收站），可选连同同名 `.lrc` 一起删除。
#[tauri::command]
pub async fn remove_downloaded_song(
    path: String,
    delete_lyric: bool,
    state: State<'_, AppState>,
) -> Result<DeleteDownloadResponse, String> {
    let src = PathBuf::from(&path);
    if src
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("歌曲路径不合法：{}", path));
    }
    if !src.is_file() {
        return Err(format!("歌曲不存在：{}", path));
    }
    let layout = {
        let ws = state.workspace_root.read().await;
        WorkspaceLayout::new(&*ws)
    };
    let downloads_dir = layout.downloads_dir();
    if !src.starts_with(&downloads_dir) {
        return Err(format!("只能删除曲库下载目录下的歌曲：{}", path));
    }
    let mut freed = cleanup::move_to_trash(&layout, "downloads", &src);
    if delete_lyric {
        let lrc = lrc_path_for(&src);
        if lrc.is_file() {
            freed += cleanup::move_to_trash(&layout, "downloads", &lrc);
        }
    }
    if let Some(file) = src.file_name().and_then(|n| n.to_str()) {
        remove_index(&downloads_dir, file);
    }
    Ok(DeleteDownloadResponse { freed_bytes: freed })
}

fn unique_target_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("song");
    let ext = Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("mp3");
    for n in 2..1000 {
        let next = dir.join(format!("{}-{}.{}", stem, n, ext));
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{}-{}.{}", stem, now_secs(), ext))
}

/// 把用户选择的本地音频收进曲库下载目录（同盘硬链接，跨盘复制），不移动用户原文件。
#[tauri::command]
pub async fn import_songs_to_library(
    paths: Vec<String>,
    state: State<'_, AppState>,
) -> Result<ImportSongsResponse, String> {
    if paths.is_empty() {
        return Err("没有选择任何文件".to_string());
    }
    let downloads_dir = {
        let ws = state.workspace_root.read().await;
        WorkspaceLayout::new(&*ws).downloads_dir()
    };
    std::fs::create_dir_all(&downloads_dir).map_err(|e| format!("创建曲库目录失败: {}", e))?;

    let mut imported = Vec::new();
    let mut skipped = 0usize;
    for raw in paths {
        let src = PathBuf::from(&raw);
        if !src.is_file() {
            skipped += 1;
            continue;
        }
        let supported = src
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| AUDIO_EXTS.iter().any(|a| e.eq_ignore_ascii_case(a)))
            .unwrap_or(false);
        if !supported {
            skipped += 1;
            continue;
        }
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            skipped += 1;
            continue;
        };
        let dst = unique_target_path(&downloads_dir, name);
        if voxune_core::workspace_layout::hardlink_or_copy(&src, &dst).is_err() {
            skipped += 1;
            continue;
        }
        // 同目录若有同名 .lrc，一并带进曲库
        let src_lrc = lrc_path_for(&src);
        let dst_lrc = lrc_path_for(&dst);
        if src_lrc.is_file() && !dst_lrc.exists() {
            let _ = std::fs::copy(&src_lrc, &dst_lrc);
        }
        let file = dst
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let stem = dst
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let entry = IndexEntry {
            file: file.clone(),
            title: stem.clone(),
            artist: String::new(),
            song_id: None,
            source: None,
            quality: String::new(),
            duration_secs: None,
            downloaded_at: now_secs(),
        };
        upsert_index(&downloads_dir, entry);
        imported.push(DownloadedSong {
            name: stem.clone(),
            title: stem,
            artist: String::new(),
            path: dst.to_string_lossy().to_string(),
            lrc_path: dst_lrc
                .is_file()
                .then(|| dst_lrc.to_string_lossy().to_string()),
            lyric_status: lyric_status_for(&dst).to_string(),
            bytes: std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0),
            duration_secs: None,
            quality: String::new(),
            downloaded_at: now_secs(),
            song_id: None,
            source: None,
            cover_count: 0,
        });
    }
    Ok(ImportSongsResponse { imported, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file: &str, song_id: Option<&str>, source: Option<&str>) -> IndexEntry {
        IndexEntry {
            file: file.to_string(),
            title: file.trim_end_matches(".mp3").to_string(),
            artist: String::new(),
            song_id: song_id.map(str::to_string),
            source: source.map(str::to_string),
            quality: "320k MP3".into(),
            duration_secs: None,
            downloaded_at: 1,
        }
    }

    fn output(id: i64, path: &str, params_json: Option<serde_json::Value>) -> OutputRecord {
        OutputRecord {
            id,
            kind: "mixed".into(),
            path: path.to_string(),
            song: "某歌".into(),
            voice: "v".into(),
            run_id: None,
            transpose: 0,
            created_at: 1,
            bytes: 1,
            starred: false,
            finalized: false,
            params_json: params_json.map(|v| v.to_string()),
        }
    }

    #[test]
    fn song_file_stem_strips_path_and_reserved_chars() {
        assert_eq!(safe_song_file_stem("雨停在你的名字里"), "雨停在你的名字里");
        assert_eq!(safe_song_file_stem("A/B:C*D?"), "A_B_C_D_");
        assert_eq!(safe_song_file_stem("  ..  "), "song");
        assert_eq!(safe_song_file_stem(""), "song");
        assert_eq!(safe_song_file_stem(&"长".repeat(120)).chars().count(), 80);
    }

    #[test]
    fn quality_label_maps_bitrate() {
        assert_eq!(quality_label(320000), "320k MP3");
        assert_eq!(quality_label(128000), "128k MP3");
        assert_eq!(quality_label(192000), "192k MP3");
        assert_eq!(quality_label(0), "MP3");
    }

    #[test]
    fn classify_lrc_distinguishes_timed_text_and_missing() {
        assert_eq!(
            classify_lrc("[00:12.34]雨停在你的名字里\n[00:15.00]下一句"),
            "timed"
        );
        assert_eq!(classify_lrc("[01:02]没有小数"), "timed");
        assert_eq!(classify_lrc("只有一行纯文本歌词"), "text");
        assert_eq!(classify_lrc("   \n  "), "missing");
    }

    #[test]
    fn index_roundtrip_and_remove() {
        let dir = std::env::temp_dir().join(format!(
            "voxune-song-index-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        upsert_index(&dir, entry("a.mp3", Some("1"), Some(SOURCE_NETEASE)));
        upsert_index(&dir, entry("b.mp3", Some("HASH"), Some("kugou")));
        let index = read_index(&dir);
        assert_eq!(index.entries.len(), 2);
        remove_index(&dir, "a.mp3");
        let after = read_index(&dir);
        assert_eq!(after.entries.len(), 1);
        assert_eq!(after.entries[0].file, "b.mp3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_index_with_numeric_song_id_is_read_as_netease() {
        // 旧版 index.json：song_id 是数字、没有 source 字段
        let dir = std::env::temp_dir().join(format!(
            "voxune-song-legacy-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let idx_dir = dir.join(INDEX_DIR);
        std::fs::create_dir_all(&idx_dir).unwrap();
        std::fs::write(
            idx_dir.join(INDEX_FILE),
            r#"{"entries":[{"file":"旧歌.mp3","title":"旧歌","artist":"某歌手","song_id":186016,"quality":"320k MP3","duration_secs":232.0,"downloaded_at":10}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("旧歌.mp3"), b"x").unwrap();
        let index = read_index(&dir);
        assert_eq!(index.entries.len(), 1);
        let e = &index.entries[0];
        assert_eq!(e.song_id.as_deref(), Some("186016"));
        assert_eq!(entry_source(e), Some(SOURCE_NETEASE));
        assert_eq!(
            find_downloaded_for_song(&dir, SOURCE_NETEASE, "186016", "旧歌").as_deref(),
            Some(dir.join("旧歌.mp3").as_path())
        );
        // 同一数字 id 放到别的源不算同一首（同名文件已有索引记录，也不会按文件名兜底）
        assert!(find_downloaded_for_song(&dir, "kugou", "186016", "旧歌").is_none());
        assert!(find_downloaded_for_song(&dir, SOURCE_NETEASE, "186016", "旧歌").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lrc_sidecar_uses_same_stem_and_detects_status() {
        let dir = std::env::temp_dir().join(format!(
            "voxune-song-lrc-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mp3 = dir.join("歌.mp3");
        std::fs::write(&mp3, b"x").unwrap();
        assert_eq!(lyric_status_for(&mp3), "missing");
        std::fs::write(lrc_path_for(&mp3), "[00:01.00]第一句").unwrap();
        assert_eq!(lyric_status_for(&mp3), "timed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_title_different_song_does_not_collide_or_mislabel() {
        // 两首不同歌手的《晴天》：只认（来源, 歌曲 id），不按同名文件误判/覆盖
        let dir = std::env::temp_dir().join(format!(
            "voxune-song-dup-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let a = download_target_name(&dir, SOURCE_NETEASE, "1", "晴天");
        assert_eq!(a, "晴天.mp3");
        std::fs::write(dir.join(&a), b"a").unwrap();
        upsert_index(
            &dir,
            IndexEntry {
                title: "晴天".into(),
                artist: "A".into(),
                song_id: Some("1".into()),
                source: Some(SOURCE_NETEASE.into()),
                ..entry(&a, Some("1"), Some(SOURCE_NETEASE))
            },
        );

        // 同一首歌再次下载：沿用同名文件覆盖
        assert_eq!(
            download_target_name(&dir, SOURCE_NETEASE, "1", "晴天"),
            "晴天.mp3"
        );
        // 同源不同 id 的同名歌：另起文件名，不覆盖第一首
        let b = download_target_name(&dir, SOURCE_NETEASE, "2", "晴天");
        assert_eq!(b, "晴天-2.mp3");
        assert!(dir.join(&a).is_file());
        // 别的来源的同名歌同样另起文件名
        let c = download_target_name(&dir, "kugou", "HASH1", "晴天");
        assert_eq!(c, "晴天-2.mp3");

        // 搜索结果只把 netease:1 的歌标为已下载，别人的同名歌不算
        assert_eq!(
            find_downloaded_for_song(&dir, SOURCE_NETEASE, "1", "晴天").as_deref(),
            Some(dir.join(&a).as_path())
        );
        assert!(find_downloaded_for_song(&dir, SOURCE_NETEASE, "2", "晴天").is_none());
        assert!(find_downloaded_for_song(&dir, "kugou", "HASH1", "晴天").is_none());

        // 未入索引的旧文件按文件名兜底
        std::fs::write(dir.join("旧歌.mp3"), b"x").unwrap();
        assert_eq!(
            find_downloaded_for_song(&dir, SOURCE_NETEASE, "99", "旧歌").as_deref(),
            Some(dir.join("旧歌.mp3").as_path())
        );

        // 本地导入（song_id: None）不应被当成某首在线歌曲
        std::fs::write(dir.join("导入.mp3"), b"x").unwrap();
        upsert_index(&dir, entry("导入.mp3", None, None));
        assert!(find_downloaded_for_song(&dir, SOURCE_NETEASE, "5", "导入").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cover_count_matches_source_song_path_not_same_title() {
        let dir = std::env::temp_dir().join(format!(
            "voxune-cover-count-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sunny2 = dir.join("晴天-2.mp3");
        let sunny3 = dir.join("晴天-3.mp3");
        let sunny1 = dir.join("晴天.mp3");
        for p in [&sunny2, &sunny3, &sunny1] {
            std::fs::write(p, b"x").unwrap();
        }
        let outputs = vec![
            // 新记录：快照里带了原曲路径
            output(
                1,
                "/tmp/out/merged_晴天-2_my_voice_261224-1009_key12_0026.mp3",
                Some(serde_json::json!({"source_song": sunny2.to_string_lossy()})),
            ),
            // 新记录：虽同名但来源是 晴天-3
            output(
                2,
                "/tmp/out/merged_晴天-3_x_260101-0000_key0_0100.mp3",
                Some(serde_json::json!({"source_song": sunny3.to_string_lossy()})),
            ),
            // 旧记录：没有 source_song，只能按成品文件名前缀 merged_<stem>_ 兜底
            output(
                3,
                "/tmp/out/merged_晴天-2_voice_260101-0100_key0_0101.mp3",
                None,
            ),
            output(4, "/tmp/out/merged_晴天_voice_260101-0200_key0_0102.mp3", None),
            // 其它歌
            output(5, "/tmp/out/merged_稻香_voice_260101-0300_key0_0103.mp3", None),
        ];
        assert_eq!(count_covers(&outputs, &sunny2, "晴天-2"), 2);
        assert_eq!(count_covers(&outputs, &sunny3, "晴天-3"), 1);
        assert_eq!(count_covers(&outputs, &sunny1, "晴天"), 1);
        let rice = dir.join("稻香.mp3");
        std::fs::write(&rice, b"x").unwrap();
        assert_eq!(count_covers(&outputs, &rice, "稻香"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
