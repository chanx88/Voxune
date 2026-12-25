//! 曲库：在线搜索歌曲、下载音频与同名歌词、列出本地已下载歌曲、删除与导入。
//!
//! 下载的歌曲与同名 `.lrc` 一并落在 `workspace/inputs/raw/下载/`，翻唱时由前端把
//! `.lrc` 路径随请求传给 `cover_generate`，成品参数快照里记录 `lyric_path` 并在前端
//! 建立成品 ↔ 歌词关联，播放时即可自动显示歌词。
//!
//! 下载任务放在模块级表里，由 `song-download-progress` 事件推送进度；最多同时下载 2 首。

use crate::cleanup;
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

// ───────────────────────────── 数据结构 ─────────────────────────────

/// 在线搜索结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongSearchItem {
    pub id: i64,
    pub name: String,
    pub artist: String,
    pub album: String,
    /// 时长（毫秒）
    pub duration_ms: i64,
    /// 网易云付费标记：1 = VIP 专享
    pub vip: bool,
    /// 是否已下载到本地曲库
    pub downloaded: bool,
    /// 已下载时的本地路径
    pub path: Option<String>,
    /// 歌词状态：timed / text / missing / unknown
    pub lyric_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongDownloadRequest {
    pub song_id: i64,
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
    pub song_id: i64,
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
    pub song_id: Option<i64>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexEntry {
    file: String,
    title: String,
    artist: String,
    song_id: Option<i64>,
    quality: String,
    duration_secs: Option<f64>,
    downloaded_at: i64,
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

/// 从歌词接口 JSON 中取出可用歌词：lrc → klyric（逐字）→ tlyric（翻译）。
pub fn parse_lyric_payload(json: &serde_json::Value) -> Option<String> {
    let pick = |key: &str| {
        json.get(key)
            .and_then(|v| v.get("lyric"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    pick("lrc")
        .or_else(|| pick("klyric"))
        .or_else(|| pick("tlyric"))
        .map(str::to_string)
}

/// 从歌曲播放地址接口 JSON 里取 (url, br, size)。没有可用 url 时返回 None。
pub fn parse_enhance_url(json: &serde_json::Value) -> Option<(String, u32, u64)> {
    let item = json.get("data").and_then(|d| d.as_array())?.first()?;
    let url = item.get("url").and_then(|u| u.as_str())?.trim();
    if url.is_empty() {
        return None;
    }
    let br = item.get("br").and_then(|b| b.as_u64()).unwrap_or(0) as u32;
    let size = item.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
    Some((url.to_string(), br, size))
}

/// 解析网易云搜索接口 JSON 为结果列表（字段名 `album` / `al` 两种都兼容）。
pub fn parse_search_payload(json: &serde_json::Value) -> Result<Vec<SongSearchItem>, String> {
    let songs = json
        .get("result")
        .and_then(|r| r.get("songs"))
        .and_then(|s| s.as_array())
        .ok_or_else(|| {
            let code = json.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
            if code == -460 {
                "触发网易云反爬机制，请稍后再试".to_string()
            } else {
                "没有找到相关歌曲".to_string()
            }
        })?;
    let mut out = Vec::new();
    for song in songs {
        let id = song.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        if id == 0 {
            continue;
        }
        let name = song
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("未知歌曲")
            .to_string();
        let artists: Vec<&str> = song
            .get("artists")
            .or_else(|| song.get("ar"))
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let artist = if artists.is_empty() {
            "未知歌手".to_string()
        } else {
            artists.join(" / ")
        };
        let album = song
            .get("album")
            .or_else(|| song.get("al"))
            .and_then(|a| a.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string();
        let duration_ms = song.get("duration").and_then(|d| d.as_i64()).unwrap_or(0);
        let fee = song.get("fee").and_then(|f| f.as_i64()).unwrap_or(0);
        out.push(SongSearchItem {
            id,
            name,
            artist,
            album,
            duration_ms,
            vip: fee == 1,
            downloaded: false,
            path: None,
            lyric_status: "unknown".to_string(),
        });
    }
    if out.is_empty() {
        return Err("没有找到相关歌曲".to_string());
    }
    Ok(out)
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

// ───────────────────────────── HTTP ─────────────────────────────

fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .cookie_store(true)
        .connect_timeout(std::time::Duration::from_secs(15))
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

/// 解析可直接下载的音频直链：优先 320k 码率接口，拿不到时回退到外链。
async fn resolve_audio_source(
    client: &reqwest::Client,
    song_id: i64,
) -> Result<(String, String), String> {
    let ids = format!("[{}]", song_id);
    let resp = client
        .get("https://music.163.com/api/song/enhance/player/url")
        .query(&[("ids", ids.as_str()), ("br", "320000")])
        .header("Referer", "https://music.163.com/")
        .send()
        .await;
    if let Ok(resp) = resp {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some((url, br, _size)) = parse_enhance_url(&json) {
                if br > 0 {
                    return Ok((url, quality_label(br)));
                }
            }
        }
    }
    // 回退：外链会 302 到实际 CDN；不可下载时最终落到 HTML 404，由下载阶段识别。
    Ok((
        format!("https://music.163.com/song/media/outer/url?id={}.mp3", song_id),
        "128k MP3".to_string(),
    ))
}

async fn fetch_lyrics_text(client: &reqwest::Client, song_id: i64) -> Option<String> {
    let id = song_id.to_string();
    let params = [("id", id.as_str()), ("lv", "-1"), ("kv", "-1"), ("tv", "-1"), ("os", "pc")];
    let mut json: Option<serde_json::Value> = None;
    for endpoint in [
        "https://music.163.com/api/song/lyric",
        "https://music.163.com/api/song/lyric/new",
    ] {
        if let Ok(resp) = client
            .post(endpoint)
            .header("Referer", "https://music.163.com/")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .form(&params)
            .send()
            .await
        {
            if let Ok(body) = resp.json::<serde_json::Value>().await {
                if body.get("code").and_then(|c| c.as_i64()).unwrap_or(-1) == 200 {
                    json = Some(body);
                    break;
                }
            }
        }
    }
    parse_lyric_payload(json.as_ref()?)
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

    let resp = client
        .post("https://music.163.com/api/search/get/web")
        .header("Referer", "https://music.163.com/")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&[("s", query.as_str()), ("type", "1"), ("offset", "0"), ("limit", "20")])
        .send()
        .await
        .map_err(|e| format!("搜索请求失败: {}", e))?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析搜索结果失败: {}", e))?;

    let mut items = parse_search_payload(&json).map_err(|e| {
        if e.contains("反爬") {
            e
        } else {
            format!("未找到与「{}」相关的歌曲", query)
        }
    })?;

    let downloads_dir = {
        let ws = state.workspace_root.read().await;
        WorkspaceLayout::new(&*ws).downloads_dir()
    };
    for item in &mut items {
        let candidate = downloads_dir.join(format!("{}.mp3", safe_song_file_stem(&item.name)));
        if candidate.is_file() && lyric_status_for(&candidate) != "missing" {
            // 同名 .lrc 存在（无论是随下载写入还是用户后补的）
            item.downloaded = true;
            item.path = Some(candidate.to_string_lossy().to_string());
            item.lyric_status = lyric_status_for(&candidate).to_string();
        } else if candidate.is_file() {
            item.downloaded = true;
            item.path = Some(candidate.to_string_lossy().to_string());
            item.lyric_status = "missing".to_string();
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
        (WorkspaceLayout::new(&*ws).downloads_dir(), state.project_root.clone())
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
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let meta = index.entries.iter().find(|e| e.file == file);
        let lyric_status = lyric_status_for(&path);
        let lrc = lrc_path_for(&path);
        let title = meta
            .map(|m| m.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| stem.clone());
        let artist = meta.map(|m| m.artist.clone()).unwrap_or_default();
        let cover_count = outputs
            .iter()
            .filter(|o| o.song == title || o.song.contains(&title) || o.path.contains(&stem))
            .count();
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
            song_id: meta.and_then(|m| m.song_id),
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
    song_id: i64,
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
            song_id: info.song_id,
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
    if request.song_id <= 0 || title.is_empty() {
        return Err("歌曲信息不完整".to_string());
    }
    let (downloads_dir, project_root) = {
        let ws = state.workspace_root.read().await;
        (WorkspaceLayout::new(&*ws).downloads_dir(), state.project_root.clone())
    };
    std::fs::create_dir_all(&downloads_dir).map_err(|e| format!("创建下载目录失败: {}", e))?;

    // 同一首歌已有进行中的任务时直接复用，避免重复下载
    {
        let mut table = task_table().lock().await;
        if let Some(existing) = table.values().find(|t| {
            t.info.song_id == request.song_id
                && matches!(t.info.status.as_str(), "queued" | "downloading" | "matching_lyrics")
        }) {
            return Ok(existing.info.clone());
        }
    }

    let task_id = format!("song-{}-{}", request.song_id, uuid::Uuid::new_v4().simple());
    let cancel = Arc::new(AtomicBool::new(false));
    let info = DownloadTaskInfo {
        task_id: task_id.clone(),
        song_id: request.song_id,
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

    let result = download_and_match(task_id, request, downloads_dir, project_root, cancel, app).await;
    drop(permit);
    result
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
    warm_cookie(&client).await;

    update_task(task_id, app, |t| {
        t.status = "downloading".to_string();
        t.message = "正在解析音频地址...".to_string();
    })
    .await;

    let (url, quality) = resolve_audio_source(&client, request.song_id).await?;

    let resp = client
        .get(&url)
        .header("Referer", "https://music.163.com/")
        .send()
        .await
        .map_err(|e| format!("下载请求失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("下载失败：HTTP {}", resp.status().as_u16()));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    if content_type.contains("text/html") || content_type.contains("application/json") {
        return Err("该歌曲暂不可下载（可能受版权限制）".to_string());
    }
    let total = resp.content_length().unwrap_or(0);

    let file_name = format!("{}.mp3", safe_song_file_stem(&request.title));
    let final_path = downloads_dir.join(&file_name);
    let part_path = downloads_dir.join(format!("{}.part", file_name));
    let mut file = tokio::fs::File::create(&part_path)
        .await
        .map_err(|e| format!("创建下载文件失败: {}", e))?;

    let mut resp = resp;
    let mut downloaded: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    let mut last_percent = -2i32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err("已取消下载".to_string());
        }
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(format!("下载中断: {}", e));
            }
        };
        if chunk.is_empty() {
            continue;
        }
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(format!("写入下载文件失败: {}", e));
        }
        downloaded += chunk.len() as u64;
        let percent = if total > 0 {
            ((downloaded.min(total) as f64 / total as f64) * 100.0).round() as i32
        } else {
            -1
        };
        if percent != last_percent || last_emit.elapsed() >= std::time::Duration::from_millis(200) {
            last_emit = std::time::Instant::now();
            last_percent = percent;
            update_task(task_id, app, |t| {
                t.percent = percent;
                t.downloaded_bytes = downloaded;
                t.total_bytes = total;
                t.quality = quality.clone();
                t.message = "正在下载音频...".to_string();
            })
            .await;
        }
    }
    file.flush().await.ok();
    drop(file);

    if downloaded == 0 {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err("下载内容为空".to_string());
    }
    if total > 0 && downloaded != total {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(format!("下载不完整：{}/{} 字节", downloaded, total));
    }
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
    let lyric_text = fetch_lyrics_text(&client, request.song_id).await;
    let lyric_status = match lyric_text {
        Some(text) => {
            match tokio::fs::write(&lrc_path, text.trim()).await {
                Ok(()) => lyric_status_for(&final_path).to_string(),
                Err(_) => "missing".to_string(),
            }
        }
        None => "missing".to_string(),
    };
    let lyric_path = (lyric_status != "missing").then(|| lrc_path.to_string_lossy().to_string());

    let duration_secs = {
        let ffmpeg = voxune_media::Ffmpeg::locate(Some(project_root));
        voxune_media::probe::probe(&ffmpeg, &final_path)
            .ok()
            .and_then(|info| info.duration_secs)
    };

    let bytes = std::fs::metadata(&final_path).map(|m| m.len()).unwrap_or(downloaded);
    upsert_index(
        downloads_dir,
        IndexEntry {
            file: file_name,
            title: request.title.trim().to_string(),
            artist: request.artist.trim().to_string(),
            song_id: Some(request.song_id),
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
    let text = fetch_lyrics_text(&client, song_id)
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
    if src.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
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
        let file = dst.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let stem = dst.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let entry = IndexEntry {
            file: file.clone(),
            title: stem.clone(),
            artist: String::new(),
            song_id: None,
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
            lrc_path: dst_lrc.is_file().then(|| dst_lrc.to_string_lossy().to_string()),
            lyric_status: lyric_status_for(&dst).to_string(),
            bytes: std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0),
            duration_secs: None,
            quality: String::new(),
            downloaded_at: now_secs(),
            song_id: None,
            cover_count: 0,
        });
    }
    Ok(ImportSongsResponse { imported, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(classify_lrc("[00:12.34]雨停在你的名字里\n[00:15.00]下一句"), "timed");
        assert_eq!(classify_lrc("[01:02]没有小数"), "timed");
        assert_eq!(classify_lrc("只有一行纯文本歌词"), "text");
        assert_eq!(classify_lrc("   \n  "), "missing");
    }

    #[test]
    fn lyric_payload_prefers_lrc_then_falls_back() {
        let both = serde_json::json!({
            "lrc": {"lyric": "[00:01.00]主歌词"},
            "klyric": {"lyric": "[00:01.00]逐字"},
            "tlyric": {"lyric": "[00:01.00]translation"}
        });
        assert_eq!(parse_lyric_payload(&both).as_deref(), Some("[00:01.00]主歌词"));

        let no_lrc = serde_json::json!({
            "lrc": {"lyric": ""},
            "klyric": {"lyric": "[00:01.00]逐字"}
        });
        assert_eq!(parse_lyric_payload(&no_lrc).as_deref(), Some("[00:01.00]逐字"));

        let none = serde_json::json!({"lrc": {"lyric": "  "}});
        assert!(parse_lyric_payload(&none).is_none());
    }

    #[test]
    fn enhance_payload_reads_url_and_bitrate() {
        let json = serde_json::json!({
            "data": [{"id": 1, "url": "http://cdn/x.mp3", "br": 320000, "size": 8920365}]
        });
        assert_eq!(
            parse_enhance_url(&json),
            Some(("http://cdn/x.mp3".to_string(), 320000, 8920365))
        );
        let empty = serde_json::json!({"data": [{"url": null, "br": 0}]});
        assert!(parse_enhance_url(&empty).is_none());
        let no_data = serde_json::json!({"code": -460});
        assert!(parse_enhance_url(&no_data).is_none());
    }

    #[test]
    fn search_payload_reads_songs_and_marks_vip() {
        let json = serde_json::json!({
            "code": 200,
            "result": {"songs": [
                {"id": 11, "name": "雨停在你的名字里", "artists": [{"name": "Adeline Yeo"}], "album": {"name": "同名专辑"}, "duration": 232000, "fee": 1},
                {"id": 22, "name": "晴天", "artists": [{"name": "A"}, {"name": "B"}], "album": {"name": ""}, "duration": 269000, "fee": 8}
            ]}
        });
        let list = parse_search_payload(&json).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, 11);
        assert!(list[0].vip);
        assert_eq!(list[0].album, "同名专辑");
        assert_eq!(list[1].artist, "A / B");
        assert!(!list[1].vip);
    }

    #[test]
    fn search_payload_reports_antispider_when_code_460() {
        let err = parse_search_payload(&serde_json::json!({"code": -460})).unwrap_err();
        assert!(err.contains("反爬"));
        let err2 = parse_search_payload(&serde_json::json!({"code": 200, "result": {}})).unwrap_err();
        assert!(err2.contains("没有找到"));
    }

    #[test]
    fn index_roundtrip_and_remove() {
        let dir = std::env::temp_dir().join(format!(
            "voxune-song-index-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        upsert_index(
            &dir,
            IndexEntry {
                file: "a.mp3".into(),
                title: "A".into(),
                artist: "X".into(),
                song_id: Some(1),
                quality: "320k MP3".into(),
                duration_secs: Some(3.0),
                downloaded_at: 10,
            },
        );
        upsert_index(
            &dir,
            IndexEntry {
                file: "b.mp3".into(),
                title: "B".into(),
                artist: "Y".into(),
                song_id: Some(2),
                quality: "128k MP3".into(),
                duration_secs: None,
                downloaded_at: 20,
            },
        );
        let index = read_index(&dir);
        assert_eq!(index.entries.len(), 2);
        remove_index(&dir, "a.mp3");
        let after = read_index(&dir);
        assert_eq!(after.entries.len(), 1);
        assert_eq!(after.entries[0].file, "b.mp3");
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
}
