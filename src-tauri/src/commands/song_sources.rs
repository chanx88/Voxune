//! 在线歌曲多源接入：网易云音乐 / 酷我音乐 / 酷狗音乐。
//!
//! 每个源负责三件事：
//! 1. 搜索并校验「确实能下载」——VIP、付费、版权受限、仅试听片段的歌曲在搜索阶段
//!    就直接过滤掉，界面上不会出现点了却下不了的歌；
//! 2. 解析音频直链（按源分派：网易云 320k 优先、酷我 320k 优先、酷狗 128k）；
//! 3. 拉取歌词（统一转成标准 LRC 文本）。
//!
//! 接口协议参考了 GitHub 上开源音乐下载项目（如 guohuiyuan/music-lib）的公开分析，
//! 实现为本项目自研；只使用匿名公开接口，不依赖登录 Cookie。

use crate::commands::song_download::quality_label;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;
use tokio::task::JoinSet;

pub const SOURCE_NETEASE: &str = "netease";
pub const SOURCE_KUWO: &str = "kuwo";
pub const SOURCE_KUGOU: &str = "kugou";

const NETEASE_LIMIT: usize = 40;
const KUWO_LIMIT: usize = 30;
const KUGOU_LIMIT: usize = 30;
const VERIFY_CONCURRENCY: usize = 10;
const PER_CALL_TIMEOUT: Duration = Duration::from_secs(6);
const SEARCH_DEADLINE: Duration = Duration::from_secs(15);

/// 各源音频下载时携带的 Referer。
pub fn referer_for(source: &str) -> &'static str {
    match source {
        SOURCE_KUWO => "https://www.kuwo.cn/",
        SOURCE_KUGOU => "https://www.kugou.com/",
        _ => "https://music.163.com/",
    }
}

/// 一条来自某个源、且已确认可下载的候选歌曲。
#[derive(Debug, Clone, PartialEq)]
pub struct SourceSong {
    pub source: String,
    pub id: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
}

/// 一次多源搜索的汇总结果。`errors` 记录失败的源，全部失败时由调用方转成用户提示。
pub struct SearchOutcome {
    pub songs: Vec<SourceSong>,
    pub errors: Vec<String>,
}

// ───────────────────────────── 通用小工具 ─────────────────────────────

fn str_or_num(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn num_i64(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map(|f| f as i64)
            .unwrap_or(0),
        _ => 0,
    }
}

fn field_str(v: &Value, key: &str) -> String {
    v.get(key).map(str_or_num).unwrap_or_default()
}

fn field_i64(v: &Value, key: &str) -> i64 {
    v.get(key).map(num_i64).unwrap_or(0)
}

/// 解析 JSON 或 JSONP（`cb({...})`）文本。
fn parse_json_or_jsonp(text: &str) -> Option<Value> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    let start = t.find('(')?;
    let end = t.rfind(')')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&t[start + 1..end]).ok()
}

/// 去掉搜索接口文本里的高亮标签与常见 HTML 实体。
fn clean_search_text(raw: &str) -> String {
    let stripped = match regex::Regex::new(r"<[^>]+>") {
        Ok(re) => re.replace_all(raw, "").to_string(),
        Err(_) => raw.to_string(),
    };
    stripped
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

/// 标准 Base64 解码（忽略空白，兼容 `=` 填充；歌词接口返回的 content 是 Base64 文本）。
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut buf = [0u8; 4];
    let mut n = 0usize;
    for &b in &bytes {
        if b == b'=' {
            break;
        }
        let Some(v) = val(b) else {
            return None;
        };
        buf[n] = v;
        n += 1;
        if n == 4 {
            out.push((buf[0] << 2) | (buf[1] >> 4));
            out.push((buf[1] << 4) | (buf[2] >> 2));
            out.push((buf[2] << 6) | buf[3]);
            n = 0;
        }
    }
    match n {
        0 => {}
        1 => return None,
        2 => out.push((buf[0] << 2) | (buf[1] >> 4)),
        3 => {
            out.push((buf[0] << 2) | (buf[1] >> 4));
            out.push((buf[1] << 4) | (buf[2] >> 2));
        }
        _ => {}
    }
    Some(out)
}

// ───────────────────────────── 聚合入口 ─────────────────────────────

pub async fn search_all(client: &reqwest::Client, query: &str) -> SearchOutcome {
    let (ne, kw, kg) = tokio::join!(
        with_deadline(search_netease(client, query)),
        with_deadline(search_kuwo(client, query)),
        with_deadline(search_kugou(client, query)),
    );
    let mut songs = Vec::new();
    let mut errors = Vec::new();
    for res in [ne, kw, kg] {
        match res {
            Ok(mut list) => songs.append(&mut list),
            Err(e) => {
                eprintln!("[song_sources] 源搜索失败: {}", e);
                errors.push(e);
            }
        }
    }
    SearchOutcome {
        songs: merge_and_rank(query, songs),
        errors,
    }
}

async fn with_deadline<T>(
    fut: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    match tokio::time::timeout(SEARCH_DEADLINE, fut).await {
        Ok(r) => r,
        Err(_) => Err("搜索请求超时".to_string()),
    }
}

// ───────────────────────────── 排序与去重 ─────────────────────────────

fn normalize_text(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn source_priority(source: &str) -> u8 {
    match source {
        SOURCE_NETEASE => 0,
        SOURCE_KUWO => 1,
        SOURCE_KUGOU => 2,
        _ => 3,
    }
}

/// 粗略相关性：查询词命中歌名/歌手的程度越高分越大。
fn relevance_score(query: &str, name: &str, artist: &str) -> i32 {
    let query_l = normalize_text(query);
    if query_l.is_empty() {
        return 0;
    }
    let name_l = normalize_text(name);
    let artist_l = normalize_text(artist);
    let tokens: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(normalize_text)
        .filter(|t| !t.is_empty())
        .collect();
    let mut score = 0;
    if !name_l.is_empty() {
        if name_l == query_l {
            score += 12;
        } else if query_l.contains(&name_l) && name_l.chars().count() >= 2 {
            score += 2;
        }
    }
    for tok in &tokens {
        if name_l == *tok {
            score += 6;
        } else if name_l.starts_with(tok.as_str()) {
            score += 4;
        } else if name_l.contains(tok.as_str()) {
            score += 3;
        } else if artist_l.contains(tok.as_str()) {
            score += 2;
        }
    }
    if !artist_l.is_empty() && artist_l == query_l {
        score += 3;
    }
    score
}

fn normalize_artist(artist: &str) -> String {
    let first = artist
        .split(|c| matches!(c, '/' | '&' | ',' | '，' | ';' | '；' | '、' | '|'))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or(artist);
    normalize_text(first)
}

/// 把同一首歌在不同源的重复项合并：规范化歌名 + 首位歌手相同、时长相差 ≤ 3 秒视为同一首，
/// 只保留排在前面的（源优先级高的）。同名不同版本（如 Live）歌名不同，不会被误合。
fn dedupe_same_song(songs: Vec<SourceSong>) -> Vec<SourceSong> {
    let mut seen: Vec<(String, String, i64)> = Vec::new();
    let mut out = Vec::new();
    for s in songs {
        let name = normalize_text(&s.name);
        let artist = normalize_artist(&s.artist);
        let dup = seen.iter().any(|(n, a, d)| {
            *n == name
                && *a == artist
                && (s.duration_ms == 0 || *d == 0 || (s.duration_ms - *d).abs() <= 3000)
        });
        if dup {
            continue;
        }
        seen.push((name, artist, s.duration_ms));
        out.push(s);
    }
    out
}

/// 多源结果按相关性排序（同分按源优先级：网易云 → 酷我 → 酷狗），再去重。
pub fn merge_and_rank(query: &str, songs: Vec<SourceSong>) -> Vec<SourceSong> {
    let mut songs = songs;
    songs.sort_by(|a, b| {
        relevance_score(query, &b.name, &b.artist)
            .cmp(&relevance_score(query, &a.name, &a.artist))
            .then_with(|| source_priority(&a.source).cmp(&source_priority(&b.source)))
    });
    dedupe_same_song(songs)
}

// ───────────────────────────── 网易云音乐 ─────────────────────────────

struct NeteaseHit {
    song: SourceSong,
    fee: i64,
}

/// 网易云付费标记：1 = VIP，4 = 购买专辑。其余（0/8）为免费。
fn netease_is_paid(fee: i64) -> bool {
    fee == 1 || fee == 4
}

fn parse_netease_search(json: &Value) -> Result<Vec<NeteaseHit>, String> {
    let songs = json
        .get("result")
        .and_then(|r| r.get("songs"))
        .and_then(|s| s.as_array())
        .ok_or_else(|| {
            let code = json.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
            if code == -460 {
                "触发网易云反爬机制，请稍后再试".to_string()
            } else {
                "网易云搜索无结果".to_string()
            }
        })?;
    let mut out = Vec::new();
    for song in songs {
        let id = field_str(song, "id");
        if id.is_empty() || id == "0" {
            continue;
        }
        let name = {
            let n = field_str(song, "name");
            if n.is_empty() {
                "未知歌曲".to_string()
            } else {
                n
            }
        };
        let artists: Vec<String> = song
            .get("artists")
            .or_else(|| song.get("ar"))
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()).map(str::to_string))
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
        let duration_ms = field_i64(song, "duration");
        let fee = field_i64(song, "fee");
        out.push(NeteaseHit {
            fee,
            song: SourceSong {
                source: SOURCE_NETEASE.to_string(),
                id,
                name,
                artist,
                album,
                duration_ms,
            },
        });
    }
    Ok(out)
}

/// 批量校验网易云歌曲是否真的能拿到播放地址（每批 20 首一次请求）。
/// 接口异常时保守保留该批（VIP 已在 `fee` 阶段预筛掉），避免网络抖动把结果清空。
async fn netease_downloadable_ids(client: &reqwest::Client, ids: &[String]) -> HashSet<String> {
    let mut ok = HashSet::new();
    for chunk in ids.chunks(20) {
        let ids_param = format!("[{}]", chunk.join(","));
        let resp = tokio::time::timeout(
            PER_CALL_TIMEOUT,
            client
                .get("https://music.163.com/api/song/enhance/player/url")
                .query(&[("ids", ids_param.as_str()), ("br", "320000")])
                .header("Referer", "https://music.163.com/")
                .send(),
        )
        .await;
        let parsed = match resp {
            Ok(Ok(resp)) => resp.json::<Value>().await.ok(),
            _ => None,
        };
        match parsed
            .as_ref()
            .and_then(|j| j.get("data"))
            .and_then(|d| d.as_array())
        {
            Some(items) => {
                for item in items {
                    let id = field_str(item, "id");
                    let url = item
                        .get("url")
                        .and_then(|u| u.as_str())
                        .unwrap_or("")
                        .trim();
                    let br = field_i64(item, "br");
                    if !id.is_empty() && !url.is_empty() && br > 0 {
                        ok.insert(id);
                    }
                }
            }
            None => {
                for id in chunk {
                    ok.insert(id.clone());
                }
            }
        }
    }
    ok
}

pub async fn search_netease(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<SourceSong>, String> {
    let limit = NETEASE_LIMIT.to_string();
    let mut last_err = String::new();
    let mut json: Option<Value> = None;
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        let resp = tokio::time::timeout(
            PER_CALL_TIMEOUT,
            client
                .post("https://music.163.com/api/search/get/web")
                .header("Referer", "https://music.163.com/")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .form(&[
                    ("s", query),
                    ("type", "1"),
                    ("offset", "0"),
                    ("limit", limit.as_str()),
                ])
                .send(),
        )
        .await;
        match resp {
            Ok(Ok(r)) => match r.json::<Value>().await {
                Ok(v) => {
                    json = Some(v);
                    break;
                }
                Err(e) => last_err = e.to_string(),
            },
            Ok(Err(e)) => last_err = e.to_string(),
            Err(_) => last_err = "请求超时".to_string(),
        }
    }
    let Some(json) = json else {
        return Err(format!("网易云搜索失败: {}", last_err));
    };
    let hits = parse_netease_search(&json)?;
    let free: Vec<NeteaseHit> = hits.into_iter().filter(|h| !netease_is_paid(h.fee)).collect();
    if free.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = free.iter().map(|h| h.song.id.clone()).collect();
    let ok = netease_downloadable_ids(client, &ids).await;
    Ok(free
        .into_iter()
        .filter(|h| ok.contains(&h.song.id))
        .map(|h| h.song)
        .collect())
}

/// 从网易云播放地址接口 JSON 里取 (url, br, size)。没有可用 url 时返回 None。
pub fn parse_enhance_url(json: &Value) -> Option<(String, u32, u64)> {
    let item = json.get("data").and_then(|d| d.as_array())?.first()?;
    let url = item.get("url").and_then(|u| u.as_str())?.trim();
    if url.is_empty() {
        return None;
    }
    let br = item.get("br").and_then(|b| b.as_u64()).unwrap_or(0) as u32;
    let size = item.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
    Some((url.to_string(), br, size))
}

/// 从歌词接口 JSON 中取出可用歌词：lrc → klyric（逐字）→ tlyric（翻译）。
pub fn parse_lyric_payload(json: &Value) -> Option<String> {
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

async fn resolve_netease(
    client: &reqwest::Client,
    id: &str,
) -> Result<(String, String), String> {
    let ids = format!("[{}]", id);
    let resp = tokio::time::timeout(
        PER_CALL_TIMEOUT,
        client
            .get("https://music.163.com/api/song/enhance/player/url")
            .query(&[("ids", ids.as_str()), ("br", "320000")])
            .header("Referer", "https://music.163.com/")
            .send(),
    )
    .await;
    if let Ok(Ok(resp)) = resp {
        if let Ok(json) = resp.json::<Value>().await {
            if let Some((url, br, _size)) = parse_enhance_url(&json) {
                if br > 0 {
                    return Ok((url, quality_label(br)));
                }
            }
        }
    }
    // 回退：外链会 302 到实际 CDN；不可下载时最终落到 HTML 404，由下载阶段识别。
    Ok((
        format!(
            "https://music.163.com/song/media/outer/url?id={}.mp3",
            id
        ),
        "128k MP3".to_string(),
    ))
}

async fn fetch_netease_lyrics(client: &reqwest::Client, id: &str) -> Option<String> {
    let params = [
        ("id", id),
        ("lv", "-1"),
        ("kv", "-1"),
        ("tv", "-1"),
        ("os", "pc"),
    ];
    let mut json: Option<Value> = None;
    for endpoint in [
        "https://music.163.com/api/song/lyric",
        "https://music.163.com/api/song/lyric/new",
    ] {
        let resp = tokio::time::timeout(
            PER_CALL_TIMEOUT,
            client
                .post(endpoint)
                .header("Referer", "https://music.163.com/")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .form(&params)
                .send(),
        )
        .await;
        if let Ok(Ok(resp)) = resp {
            if let Ok(body) = resp.json::<Value>().await {
                if body.get("code").and_then(|c| c.as_i64()).unwrap_or(-1) == 200 {
                    json = Some(body);
                    break;
                }
            }
        }
    }
    parse_lyric_payload(json.as_ref()?)
}

// ───────────────────────────── 酷我音乐 ─────────────────────────────

struct KuwoHit {
    song: SourceSong,
    paid: bool,
}

fn parse_kuwo_search(json: &Value) -> Vec<KuwoHit> {
    let Some(list) = json.get("abslist").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for x in list {
        let rid_raw = field_str(x, "MUSICRID");
        let rid = rid_raw.trim_start_matches("MUSIC_").to_string();
        let id = if rid.is_empty() {
            field_str(x, "DC_TARGETID")
        } else {
            rid
        };
        if id.is_empty() || id == "0" {
            continue;
        }
        let name = clean_search_text(&field_str(x, "SONGNAME"));
        if name.is_empty() {
            continue;
        }
        let artist = clean_search_text(&field_str(x, "ARTIST"));
        let album = clean_search_text(&field_str(x, "ALBUM"));
        let duration_secs = field_i64(x, "DURATION");
        let paid = field_str(x, "fpay") == "1";
        out.push(KuwoHit {
            paid,
            song: SourceSong {
                source: SOURCE_KUWO.to_string(),
                id,
                name,
                artist: if artist.is_empty() {
                    "未知歌手".to_string()
                } else {
                    artist
                },
                album,
                duration_ms: duration_secs * 1000,
            },
        });
    }
    out
}

/// 酷我播放地址接口返回的音频信息。`bitrate` 单位是 kbps，`duration` 单位是秒。
#[derive(Debug, Clone, PartialEq)]
struct KuwoStream {
    url: String,
    bitrate_kbps: i64,
    duration_secs: i64,
    format: String,
    kind: i64,
}

impl KuwoStream {
    /// 可下载的完整 MP3。
    ///
    /// VIP/付费歌在匿名接口下仍会返回 `code:200` 和一条 url，但实际是约 11 秒的试听片段
    /// （`bitrate=1`、`duration=11`、`type=1`、`rid` 被改写成试听 id），必须按这些特征排除。
    /// 另外部分歌返回 ogg/aac 而非 mp3，落盘约定是 `.mp3`，这里只接受 mp3。
    fn is_full_mp3(&self) -> bool {
        !self.url.is_empty()
            && self.kind == 0
            && self.bitrate_kbps > 1
            && self.duration_secs > 12
            && self.format == "mp3"
    }
}

fn parse_kuwo_stream(json: &Value) -> Option<KuwoStream> {
    let data = json.get("data")?;
    let url = data
        .get("url")
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        return None;
    }
    Some(KuwoStream {
        url,
        bitrate_kbps: field_i64(data, "bitrate"),
        duration_secs: field_i64(data, "duration"),
        format: field_str(data, "format").to_ascii_lowercase(),
        kind: field_i64(data, "type"),
    })
}

async fn kuwo_fetch_stream(
    client: &reqwest::Client,
    rid: &str,
    br: &str,
) -> Option<KuwoStream> {
    let resp = tokio::time::timeout(
        PER_CALL_TIMEOUT,
        client
            .get("https://mobi.kuwo.cn/mobi.s")
            .query(&[
                ("f", "web"),
                ("source", "kwplayercar_ar_6.0.0.9_B_jiakong_vh.apk"),
                ("from", "PC"),
                ("type", "convert_url_with_sign"),
                ("br", br),
                ("rid", rid),
                ("user", "C_APK_guanwang_1"),
            ])
            .header("Referer", "https://www.kuwo.cn/")
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    let json: Value = resp.json().await.ok()?;
    parse_kuwo_stream(&json)
}

async fn resolve_kuwo(client: &reqwest::Client, rid: &str) -> Result<(String, String), String> {
    for br in ["320kmp3", "128kmp3"] {
        if let Some(stream) = kuwo_fetch_stream(client, rid, br).await {
            if stream.is_full_mp3() {
                return Ok((
                    stream.url,
                    quality_label((stream.bitrate_kbps * 1000) as u32),
                ));
            }
        }
    }
    Err("该歌曲暂不可下载（可能受版权限制）".to_string())
}

/// 把酷我 `lrclist`（`[{lineLyric, time}]`，time 为秒）转成标准 LRC 文本。
pub fn parse_kuwo_lyric_payload(json: &Value) -> Option<String> {
    let list = json.get("data")?.get("lrclist")?.as_array()?;
    let mut lines: Vec<(f64, String)> = list
        .iter()
        .filter_map(|l| {
            let raw = l.get("lineLyric").and_then(|v| v.as_str())?.trim();
            if raw.is_empty() {
                return None;
            }
            // 酷我偶有一行里塞多句歌词（\n 分隔），压成空格避免写进 LRC 后变成无时间戳行被丢弃
            let text = raw.replace(['\r', '\n'], " ");
            let t = l
                .get("time")
                .and_then(|v| match v {
                    Value::String(s) => s.trim().parse::<f64>().ok(),
                    Value::Number(n) => n.as_f64(),
                    _ => None,
                })?;
            Some((t, text))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = String::new();
    for (t, text) in lines {
        let total_cs = (t.max(0.0) * 100.0).round() as i64;
        let m = total_cs / 6000;
        let s = (total_cs % 6000) / 100;
        let cs = total_cs % 100;
        out.push_str(&format!("[{:02}:{:02}.{:02}]{}\n", m, s, cs, text));
    }
    let trimmed = out.trim_end().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

async fn fetch_kuwo_lyrics(client: &reqwest::Client, rid: &str) -> Option<String> {
    // 该接口在匿名请求下偶尔返回 301「音乐查询失败」或 TLS 握手超时，重试几次即可
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        let resp = tokio::time::timeout(
            PER_CALL_TIMEOUT,
            client
                .get("https://m.kuwo.cn/newh5/singles/songinfoandlrc")
                .query(&[("musicId", rid), ("httpsStatus", "1")])
                .header("Referer", "https://m.kuwo.cn/")
                .send(),
        )
        .await;
        let Ok(Ok(resp)) = resp else { continue };
        let Ok(json) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(lrc) = parse_kuwo_lyric_payload(&json) {
            return Some(lrc);
        }
    }
    None
}

pub async fn search_kuwo(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<SourceSong>, String> {
    let rn = KUWO_LIMIT.to_string();
    let mut last_err = String::new();
    let mut json: Option<Value> = None;
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let resp = tokio::time::timeout(
            PER_CALL_TIMEOUT,
            client
                .get("https://www.kuwo.cn/search/searchMusicBykeyWord")
                .query(&[
                    ("vipver", "1"),
                    ("client", "kt"),
                    ("ft", "music"),
                    ("cluster", "0"),
                    ("strategy", "2012"),
                    ("encoding", "utf8"),
                    ("rformat", "json"),
                    ("mobi", "1"),
                    ("issubtitle", "1"),
                    ("show_copyright_off", "1"),
                    ("pn", "0"),
                    ("rn", rn.as_str()),
                    ("all", query),
                ])
                .header("Referer", "https://www.kuwo.cn/")
                .send(),
        )
        .await;
        match resp {
            Ok(Ok(r)) => match r.json::<Value>().await {
                Ok(v) => {
                    json = Some(v);
                    break;
                }
                Err(e) => last_err = e.to_string(),
            },
            Ok(Err(e)) => last_err = e.to_string(),
            Err(_) => last_err = "请求超时".to_string(),
        }
    }
    let Some(json) = json else {
        return Err(format!("酷我搜索失败: {}", last_err));
    };
    let candidates: Vec<KuwoHit> = parse_kuwo_search(&json)
        .into_iter()
        .filter(|h| !h.paid)
        .collect();
    // 逐首校验可下载性（fpay 标记不可靠，部分标记免费的歌实际也只给试听）
    let mut results: Vec<Option<SourceSong>> = vec![None; candidates.len()];
    let mut set: JoinSet<(usize, Option<SourceSong>)> = JoinSet::new();
    let mut queue = candidates.into_iter().enumerate();
    loop {
        while set.len() < VERIFY_CONCURRENCY {
            match queue.next() {
                Some((i, hit)) => {
                    let client = client.clone();
                    set.spawn(async move {
                        let rid = hit.song.id.clone();
                        let ok = matches!(
                            kuwo_fetch_stream(&client, &rid, "320kmp3").await,
                            Some(s) if s.is_full_mp3()
                        );
                        (i, ok.then_some(hit.song))
                    });
                }
                None => break,
            }
        }
        match set.join_next().await {
            Some(Ok((i, song))) => results[i] = song,
            Some(Err(_)) => continue,
            None => break,
        }
    }
    Ok(results.into_iter().flatten().collect())
}

// ───────────────────────────── 酷狗音乐 ─────────────────────────────

struct KugouHit {
    song: SourceSong,
    paid: bool,
}

fn parse_kugou_search(json: &Value) -> Vec<KugouHit> {
    let Some(list) = json
        .get("data")
        .and_then(|d| d.get("lists"))
        .and_then(|l| l.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for x in list {
        let hash = field_str(x, "FileHash").to_ascii_uppercase();
        if hash.is_empty() {
            continue;
        }
        let name = clean_search_text(&field_str(x, "SongName"));
        if name.is_empty() {
            continue;
        }
        let artist = clean_search_text(&field_str(x, "SingerName"));
        let album = clean_search_text(&field_str(x, "AlbumName"));
        // 酷狗搜索结果的 Duration 单位是秒（与 getSongInfo 的 timeLength 一致）
        let duration_secs = field_i64(x, "Duration");
        let paid = field_str(x, "Privilege") != "0";
        out.push(KugouHit {
            paid,
            song: SourceSong {
                source: SOURCE_KUGOU.to_string(),
                id: hash,
                name,
                artist: if artist.is_empty() {
                    "未知歌手".to_string()
                } else {
                    artist
                },
                album,
                duration_ms: duration_secs * 1000,
            },
        });
    }
    out
}

/// 取酷狗 128k 直链并判定可下载性：付费歌返回 `url:""`、`bitRate:0`、`privilege:10`。
fn parse_kugou_audio(json: &Value) -> Option<(String, String)> {
    let url = json
        .get("url")
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let bit_rate_kbps = field_i64(json, "bitRate");
    let errcode = field_i64(json, "errcode");
    if url.is_empty() || bit_rate_kbps <= 0 || errcode != 0 {
        return None;
    }
    let quality = quality_label((bit_rate_kbps * 1000) as u32);
    Some((url, quality))
}

async fn kugou_get_audio(
    client: &reqwest::Client,
    hash: &str,
) -> Option<(String, String)> {
    let resp = tokio::time::timeout(
        PER_CALL_TIMEOUT,
        client
            .get("https://m.kugou.com/app/i/getSongInfo.php")
            .query(&[("cmd", "playInfo"), ("hash", hash)])
            .header("Referer", "https://www.kugou.com/")
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    let json: Value = resp.json().await.ok()?;
    parse_kugou_audio(&json)
}

async fn resolve_kugou(
    client: &reqwest::Client,
    hash: &str,
) -> Result<(String, String), String> {
    kugou_get_audio(client, hash)
        .await
        .ok_or_else(|| "该歌曲暂不可下载（可能受版权限制）".to_string())
}

/// 酷狗歌词 base64 内容解码为 UTF-8 文本并去掉 BOM。
pub fn decode_kugou_lyric_content(content: &str) -> Option<String> {
    let bytes = decode_base64(content)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}').trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

async fn fetch_kugou_lyrics(
    client: &reqwest::Client,
    hash: &str,
    title: &str,
    duration_ms: i64,
) -> Option<String> {
    let dur = duration_ms.max(0).to_string();
    let keyword = if title.trim().is_empty() { hash } else { title };
    let resp = tokio::time::timeout(
        PER_CALL_TIMEOUT,
        client
            .get("https://krcs.kugou.com/search")
            .query(&[
                ("ver", "1"),
                ("man", "yes"),
                ("client", "mobi"),
                ("keyword", keyword),
                ("duration", dur.as_str()),
                ("hash", hash),
            ])
            .header("Referer", "https://www.kugou.com/")
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    let json: Value = resp.json().await.ok()?;
    let cand = json
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())?;
    let id = field_str(cand, "id");
    let accesskey = field_str(cand, "accesskey");
    if id.is_empty() || accesskey.is_empty() {
        return None;
    }
    let resp = tokio::time::timeout(
        PER_CALL_TIMEOUT,
        client
            .get("https://lyrics.kugou.com/download")
            .query(&[
                ("ver", "1"),
                ("client", "pc"),
                ("id", id.as_str()),
                ("accesskey", accesskey.as_str()),
                ("fmt", "lrc"),
                ("charset", "utf8"),
            ])
            .header("Referer", "https://www.kugou.com/")
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    let json: Value = resp.json().await.ok()?;
    if field_i64(&json, "status") != 200 {
        return None;
    }
    let content = json.get("content").and_then(|c| c.as_str())?;
    decode_kugou_lyric_content(content)
}

pub async fn search_kugou(
    client: &reqwest::Client,
    query: &str,
) -> Result<Vec<SourceSong>, String> {
    let pagesize = KUGOU_LIMIT.to_string();
    let mut last_err = String::new();
    let mut json: Option<Value> = None;
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let resp = tokio::time::timeout(
            PER_CALL_TIMEOUT,
            client
                .get("https://songsearch.kugou.com/song_search_v2")
                .query(&[
                    ("keyword", query),
                    ("page", "1"),
                    ("pagesize", pagesize.as_str()),
                    ("userid", "-1"),
                    ("clientver", ""),
                    ("platform", "WebFilter"),
                    ("filter", "2"),
                    ("iscorrection", "1"),
                    ("privilege_filter", "0"),
                ])
                .header("Referer", "https://www.kugou.com/")
                .send(),
        )
        .await;
        match resp {
            Ok(Ok(r)) => match r.text().await {
                Ok(text) => match parse_json_or_jsonp(&text) {
                    Some(v) => {
                        json = Some(v);
                        break;
                    }
                    None => last_err = "响应不是 JSON".to_string(),
                },
                Err(e) => last_err = e.to_string(),
            },
            Ok(Err(e)) => last_err = e.to_string(),
            Err(_) => last_err = "请求超时".to_string(),
        }
    }
    let Some(json) = json else {
        return Err(format!("酷狗搜索失败: {}", last_err));
    };
    let candidates: Vec<KugouHit> = parse_kugou_search(&json)
        .into_iter()
        .filter(|h| !h.paid)
        .collect();
    // 逐首用取链接口确认匿名真的能拿到音频（付费歌即使 Privilege 标记为 0 也可能拿不到）
    let mut results: Vec<Option<SourceSong>> = vec![None; candidates.len()];
    let mut set: JoinSet<(usize, Option<SourceSong>)> = JoinSet::new();
    let mut queue = candidates.into_iter().enumerate();
    loop {
        while set.len() < VERIFY_CONCURRENCY {
            match queue.next() {
                Some((i, hit)) => {
                    let client = client.clone();
                    set.spawn(async move {
                        let ok = kugou_get_audio(&client, &hit.song.id).await.is_some();
                        (i, ok.then_some(hit.song))
                    });
                }
                None => break,
            }
        }
        match set.join_next().await {
            Some(Ok((i, song))) => results[i] = song,
            Some(Err(_)) => continue,
            None => break,
        }
    }
    Ok(results.into_iter().flatten().collect())
}

// ───────────────────────────── 统一入口 ─────────────────────────────

/// 按来源分派解析音频直链，返回 (url, 音质标签)。
pub async fn resolve_audio(
    client: &reqwest::Client,
    source: &str,
    id: &str,
) -> Result<(String, String), String> {
    match source {
        SOURCE_KUWO => resolve_kuwo(client, id).await,
        SOURCE_KUGOU => resolve_kugou(client, id).await,
        _ => resolve_netease(client, id).await,
    }
}

/// 按来源分派获取歌词文本（标准 LRC）。
pub async fn fetch_lyrics(
    client: &reqwest::Client,
    source: &str,
    id: &str,
    title: &str,
    duration_ms: i64,
) -> Option<String> {
    match source {
        SOURCE_KUWO => fetch_kuwo_lyrics(client, id).await,
        SOURCE_KUGOU => fetch_kugou_lyrics(client, id, title, duration_ms).await,
        _ => fetch_netease_lyrics(client, id).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(source: &str, id: &str, name: &str, artist: &str, dur_ms: i64) -> SourceSong {
        SourceSong {
            source: source.to_string(),
            id: id.to_string(),
            name: name.to_string(),
            artist: artist.to_string(),
            album: String::new(),
            duration_ms: dur_ms,
        }
    }

    #[test]
    fn netease_search_parses_fields_and_fee() {
        let json = serde_json::json!({
            "code": 200,
            "result": {"songs": [
                {"id": 11, "name": "雨停在你的名字里", "artists": [{"name": "Adeline Yeo"}], "album": {"name": "同名专辑"}, "duration": 232000, "fee": 1},
                {"id": 22, "name": "晴天", "artists": [{"name": "A"}, {"name": "B"}], "album": {"name": ""}, "duration": 269000, "fee": 8}
            ]}
        });
        let hits = parse_netease_search(&json).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].song.id, "11");
        assert_eq!(hits[0].song.source, SOURCE_NETEASE);
        assert!(netease_is_paid(hits[0].fee));
        assert_eq!(hits[0].song.album, "同名专辑");
        assert_eq!(hits[1].song.artist, "A / B");
        assert!(!netease_is_paid(hits[1].fee));
        assert!(parse_netease_search(&serde_json::json!({"code": -460})).is_err());
    }

    #[test]
    fn netease_enhance_payload_reads_url_and_bitrate() {
        let json = serde_json::json!({
            "data": [{"id": 1, "url": "http://cdn/x.mp3", "br": 320000, "size": 8920365}]
        });
        assert_eq!(
            parse_enhance_url(&json),
            Some(("http://cdn/x.mp3".to_string(), 320000, 8920365))
        );
        let empty = serde_json::json!({"data": [{"url": null, "br": 0}]});
        assert!(parse_enhance_url(&empty).is_none());
        assert!(parse_enhance_url(&serde_json::json!({"code": -460})).is_none());
    }

    #[test]
    fn netease_lyric_payload_prefers_lrc_then_falls_back() {
        let both = serde_json::json!({
            "lrc": {"lyric": "[00:01.00]主歌词"},
            "klyric": {"lyric": "[00:01.00]逐字"},
            "tlyric": {"lyric": "[00:01.00]translation"}
        });
        assert_eq!(
            parse_lyric_payload(&both).as_deref(),
            Some("[00:01.00]主歌词")
        );
        let no_lrc = serde_json::json!({
            "lrc": {"lyric": ""},
            "klyric": {"lyric": "[00:01.00]逐字"}
        });
        assert_eq!(
            parse_lyric_payload(&no_lrc).as_deref(),
            Some("[00:01.00]逐字")
        );
        assert!(parse_lyric_payload(&serde_json::json!({"lrc": {"lyric": "  "}})).is_none());
    }

    #[test]
    fn kuwo_search_parses_rid_duration_and_paid_flag() {
        let json = serde_json::json!({
            "abslist": [
                {"SONGNAME": "晴天", "ARTIST": "周杰伦", "ALBUM": "叶惠美", "DURATION": "269", "MUSICRID": "MUSIC_228908", "fpay": "1"},
                {"SONGNAME": "晴天", "ARTIST": "周杰伦", "ALBUM": "", "DURATION": "255", "MUSICRID": "MUSIC_192580353", "fpay": "0"}
            ]
        });
        let hits = parse_kuwo_search(&json);
        assert_eq!(hits.len(), 2);
        assert!(hits[0].paid);
        assert_eq!(hits[0].song.id, "228908");
        assert_eq!(hits[0].song.duration_ms, 269_000);
        assert!(!hits[1].paid);
        assert_eq!(hits[1].song.id, "192580353");
        assert_eq!(hits[1].song.album, "");
    }

    #[test]
    fn kuwo_stream_rejects_preview_and_non_mp3() {
        let full = serde_json::json!({
            "code": 200,
            "data": {"bitrate": 320, "duration": 255, "format": "mp3", "rid": 192580353, "type": 0, "url": "http://cdn/a.mp3"}
        });
        assert!(parse_kuwo_stream(&full).unwrap().is_full_mp3());

        // VIP 试听片段：code 仍是 200、url 非空，但 bitrate=1 / duration=11 / type=1
        let preview = serde_json::json!({
            "code": 200,
            "data": {"bitrate": 1, "duration": 11, "format": "mp3", "rid": 260839262, "type": 1, "url": "http://cdn/preview.mp3"}
        });
        let s = parse_kuwo_stream(&preview).unwrap();
        assert!(!s.is_full_mp3());

        // 返回 ogg 的也不收（落盘约定 .mp3）
        let ogg = serde_json::json!({
            "code": 200,
            "data": {"bitrate": 100, "duration": 462, "format": "ogg", "type": 0, "url": "http://cdn/a.ogg"}
        });
        assert!(!parse_kuwo_stream(&ogg).unwrap().is_full_mp3());

        let empty = serde_json::json!({"code": 200, "data": {"url": "", "bitrate": 0, "duration": 0, "type": 0}});
        assert!(parse_kuwo_stream(&empty).is_none());
    }

    #[test]
    fn kuwo_lyric_lrclist_converts_to_standard_lrc() {
        let json = serde_json::json!({
            "data": {"lrclist": [
                {"lineLyric": "第二句", "time": "65.5"},
                {"lineLyric": "第一句", "time": "1.7"},
                {"lineLyric": "  ", "time": "2.0"}
            ]}
        });
        let lrc = parse_kuwo_lyric_payload(&json).unwrap();
        assert_eq!(lrc, "[00:01.70]第一句\n[01:05.50]第二句");
        assert!(parse_kuwo_lyric_payload(&serde_json::json!({"data": null})).is_none());
        assert!(parse_kuwo_lyric_payload(&serde_json::json!({"data": {"lrclist": []}})).is_none());
    }

    #[test]
    fn kugou_search_parses_hash_and_privilege() {
        let json = serde_json::json!({
            "status": 1,
            "data": {"lists": [
                {"SongName": "<em>晴天</em>", "SingerName": "周杰伦", "AlbumName": "叶惠美", "Duration": 269, "FileHash": "b3a52a7a958bf0aed0ebfba2e9a818b7", "Privilege": 10},
                {"SongName": "晴天 (Live)", "SingerName": "周杰伦", "AlbumName": "", "Duration": 134, "FileHash": "a925b6f4818f1f73ffd6b7e146010046", "Privilege": 0}
            ]}
        });
        let hits = parse_kugou_search(&json);
        assert_eq!(hits.len(), 2);
        assert!(hits[0].paid);
        assert_eq!(hits[0].song.name, "晴天");
        assert_eq!(hits[0].song.id, "B3A52A7A958BF0AED0EBFBA2E9A818B7");
        assert!(!hits[1].paid);
        assert_eq!(hits[1].song.duration_ms, 134_000);
        assert_eq!(hits[1].song.id, "A925B6F4818F1F73FFD6B7E146010046");
    }

    #[test]
    fn kugou_audio_requires_url_and_bitrate() {
        let ok = serde_json::json!({"url": "https://sharefs.kugou.com/x.mp3", "bitRate": 128, "errcode": 0});
        assert_eq!(
            parse_kugou_audio(&ok),
            Some((
                "https://sharefs.kugou.com/x.mp3".to_string(),
                "128k MP3".to_string()
            ))
        );
        let paid = serde_json::json!({"url": "", "bitRate": 0, "errcode": 0, "privilege": 10});
        assert!(parse_kugou_audio(&paid).is_none());
    }

    #[test]
    fn kugou_lyric_content_base64_decodes_with_bom() {
        // "77u/" 是 UTF-8 BOM 的 base64 前缀；完整内容含标准 LRC 头
        let raw = "\u{feff}[ti:晴天]\r\n[00:01.70]第一句";
        let content = {
            // 手工编码（标准 base64）
            const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let bytes = raw.as_bytes();
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
                out.push(TABLE[(b[0] >> 2) as usize] as char);
                out.push(TABLE[(((b[0] & 0b11) << 4) | (b[1] >> 4)) as usize] as char);
                out.push(if chunk.len() > 1 {
                    TABLE[(((b[1] & 0b1111) << 2) | (b[2] >> 6)) as usize] as char
                } else {
                    '='
                });
                out.push(if chunk.len() > 2 {
                    TABLE[(b[2] & 0b111111) as usize] as char
                } else {
                    '='
                });
            }
            out
        };
        assert!(content.starts_with("77u/"));
        let text = decode_kugou_lyric_content(&content).unwrap();
        assert!(!text.starts_with('\u{feff}'));
        assert!(text.contains("[00:01.70]第一句"));
        assert!(decode_kugou_lyric_content("").is_none());
    }

    #[test]
    fn base64_decoder_handles_padding_and_whitespace() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVs\nbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_base64("5Lit5paH").unwrap(), "中文".as_bytes());
        assert!(decode_base64("!!!!").is_none());
    }

    #[test]
    fn merge_ranks_more_relevant_first_and_dedupes_same_song() {
        let songs = vec![
            song(SOURCE_KUGOU, "K1", "稻香", "周杰伦", 223_000),
            song(SOURCE_KUWO, "W1", "晴天", "周杰伦", 269_000),
            song(SOURCE_NETEASE, "N1", "晴天", "周杰伦", 269_000),
            song(SOURCE_NETEASE, "N2", "晴天 (Live)", "周杰伦", 249_000),
            song(SOURCE_KUGOU, "K2", "晴天", "某翻唱", 200_000),
        ];
        let ranked = merge_and_rank("晴天 周杰伦", songs);
        let names: Vec<&str> = ranked.iter().map(|s| s.name.as_str()).collect();
        // 同歌名同歌手同时长的跨源重复只保留一个，且优先网易云
        assert_eq!(ranked.iter().filter(|s| s.name == "晴天" && s.artist == "周杰伦").count(), 1);
        assert!(ranked.iter().any(|s| s.id == "N1" && s.source == SOURCE_NETEASE));
        assert!(!ranked.iter().any(|s| s.id == "W1"));
        // 相关度高的（歌名命中查询词）排在「稻香」前面
        let pos_sunny = names.iter().position(|n| n.starts_with("晴天")).unwrap();
        let pos_rice = names.iter().position(|n| *n == "稻香").unwrap();
        assert!(pos_sunny < pos_rice);
        // 同名不同歌手的「晴天」不会被去重掉
        assert!(ranked.iter().any(|s| s.id == "K2"));
        // 同名不同版本的 Live 不被去重掉
        assert!(ranked.iter().any(|s| s.id == "N2"));
    }

    #[test]
    fn jsonp_body_is_parsed() {
        let v = parse_json_or_jsonp("j({\"a\":1})").unwrap();
        assert_eq!(v["a"], 1);
        let plain = parse_json_or_jsonp("{\"a\":2}").unwrap();
        assert_eq!(plain["a"], 2);
        assert!(parse_json_or_jsonp("<html>").is_none());
    }
}
