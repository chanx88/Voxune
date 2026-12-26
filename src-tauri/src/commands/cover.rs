//! 一键翻唱：人声分离 → 声音转换 → 混音的串行编排。
//!
//! 三个阶段直接复用 uvr / infer 的执行体，通过同一个 `cover-progress` 事件通道
//! 推送进度，靠 `stage` 字段区分阶段。全局重任务令牌只由本命令占用一次（`cover`），
//! 避免阶段之间出现锁交接的竞态。

use crate::commands::infer::{self, ConvertRequest};
use crate::commands::uvr::{self, SeparateRequest};
use crate::state::AppState;
use crate::task_scheduler::TaskKind;
use crate::workspace_layout::WorkspaceLayout;
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::{Emitter, State};

/// 一键流程默认使用的人声分离模型（与分离页默认值一致）。
const DEFAULT_SEPARATOR_MODEL: &str = "model_bs_roformer_ep_317_sdr_12.9755.ckpt";
const COVER_EVENT: &str = "cover-progress";

/// 生成配置。未传时使用默认值，即“不配置直接一键生成”。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverParams {
    /// 变调（半音）。
    pub transpose: i32,
    /// 音高提取算法。
    pub f0_method: String,
    /// 检索特征比例。
    pub index_rate: f64,
    /// 中值滤波半径：仅 Harvest 生效，>2 时启用音高平滑。
    #[serde(default = "default_filter_radius")]
    pub filter_radius: i32,
    /// 输出重采样率；0 表示跟随模型。
    #[serde(default)]
    pub resample_sr: i32,
    /// 音量包络混合比例；1.0 表示不处理。
    #[serde(default = "default_rms_mix_rate")]
    pub rms_mix_rate: f64,
    /// 辅音/静音保护；>=0.5 等同于关闭保护。
    #[serde(default = "default_protect")]
    pub protect: f64,
    /// 自动匹配原唱后的微调（dB）。0 = 使用自动匹配电平；正值更大、负值更小。
    pub vocal_gain: f32,
    /// 增益语义版本：0/缺省 = 旧版“绝对增益”，读取时迁移为自动匹配 + 微调。
    #[serde(default)]
    pub gain_version: u32,
}

fn default_filter_radius() -> i32 {
    3
}

fn default_rms_mix_rate() -> f64 {
    1.0
}

fn default_protect() -> f64 {
    0.33
}

impl Default for CoverParams {
    fn default() -> Self {
        Self {
            transpose: 0,
            f0_method: "rmvpe".to_string(),
            index_rate: 0.75,
            filter_radius: default_filter_radius(),
            resample_sr: 0,
            rms_mix_rate: default_rms_mix_rate(),
            protect: default_protect(),
            // 0 dB = 自动匹配原唱人声电平后的微调零点；实际增益由混音前的自动校准给出。
            vocal_gain: 0.0,
            gain_version: 1,
        }
    }
}

/// 旧版保存的 `vocal_gain` 是绝对增益（且从未真正按原曲校准）。读取时迁移成
/// “自动匹配 + 微调”语义：把旧值归零，并打上版本号，避免旧 +6 被叠加到自动增益上。
fn migrate_cover_params(mut params: CoverParams) -> CoverParams {
    if params.gain_version < 1 {
        params.vocal_gain = 0.0;
        params.gain_version = 1;
    }
    params
}

#[derive(Debug, Deserialize)]
pub struct CoverRequest {
    /// 具体声音权重，来自 `list_cover_voices` 的 `model_name`。
    pub model_name: String,
    /// 原唱歌曲路径。
    pub song_path: String,
    /// 生成配置；缺省即使用默认配置。
    #[serde(default)]
    pub params: Option<CoverParams>,
    /// 随歌曲一起选中的歌词文件；成品生成后由前端建立成品 ↔ 歌词关联。
    #[serde(default)]
    pub lyric_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CoverResponse {
    pub ok: bool,
    pub message: String,
    /// 主交付件（人声 + 伴奏），默认是 MP3 320k。
    pub mixed_path: String,
    /// 无损 WAV 母带；默认交付件为 MP3 时存在。
    pub master_path: Option<String>,
    /// 主交付件字节数。
    pub mixed_bytes: u64,
    /// WAV 母带字节数；不存在时为 None。
    pub master_bytes: Option<u64>,
    /// 随翻唱一起关联的歌词文件；调用方未提供时为 None。
    pub lyric_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CoverParamsResponse {
    pub params: CoverParams,
}

#[derive(Debug, Serialize)]
pub struct CoverVoice {
    pub voice: String,
    /// 该声音下最适合推理的权重标识。
    pub model_name: String,
    pub updated_at: i64,
}

#[derive(Debug, Serialize, Clone)]
struct CoverStagePayload {
    event_id: String,
    stage: String,
    kind: String,
    percent: i32,
    message: String,
}

fn emit_stage(
    app: &tauri::AppHandle,
    event_id: &str,
    stage: &str,
    percent: i32,
    message: impl Into<String>,
) {
    let _ = app.emit(
        COVER_EVENT,
        CoverStagePayload {
            event_id: event_id.to_string(),
            stage: stage.to_string(),
            kind: "progress".to_string(),
            percent,
            message: message.into(),
        },
    );
}

#[tauri::command]
pub async fn cover_generate(
    request: CoverRequest,
    event_id: String,
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<CoverResponse, String> {
    // 一键翻唱独占加速器槽位：内部三个阶段共用同一个守卫，
    // 避免逐阶段抢锁时出现「交接竞态」（前一步释放、后一步被别的任务插进来）。
    let slot = state.tasks.acquire(TaskKind::Cover).await?;

    let result = run_cover(&request, &event_id, &state, &app).await;

    // 无论成功失败：清掉本阶段可能残留的进程，然后归还槽位
    {
        let mut pids = Vec::new();
        if let Some(pid) = state.uvr_pid.lock().await.take() {
            pids.push(pid);
        }
        if let Some(pid) = state.infer_pid.lock().await.take() {
            pids.push(pid);
        }
        for pid in pids {
            crate::process_killer::kill_pid(pid);
        }
    }
    slot.release().await;

    result
}

#[tauri::command]
pub async fn cancel_cover(state: State<'_, AppState>) -> Result<(), String> {
    let mut pids = Vec::new();
    if let Some(pid) = state.uvr_pid.lock().await.take() {
        pids.push(pid);
    }
    if let Some(pid) = state.infer_pid.lock().await.take() {
        pids.push(pid);
    }
    for pid in pids {
        crate::process_killer::kill_pid(pid);
    }
    state.tasks.release_kind(TaskKind::Cover).await;
    Ok(())
}

async fn run_cover(
    request: &CoverRequest,
    event_id: &str,
    state: &State<'_, AppState>,
    app: &tauri::AppHandle,
) -> Result<CoverResponse, String> {
    let params = migrate_cover_params(request.params.clone().unwrap_or_default());
    // 先广播 0%：调用方（前端）等待 acquire 槽位期间也能立即显示「已开始」，
    // 避免在排队/启动前一直停留在初始空状态。
    emit_stage(app, event_id, "separate", 0, "正在准备分离人声与伴奏...");
    let song_path = request.song_path.trim().to_string();
    if song_path.is_empty() {
        return Err("请选择原唱歌曲".to_string());
    }
    if request.model_name.trim().is_empty() {
        return Err("请选择声音模型".to_string());
    }

    // 每次任务独立目录，避免同名歌曲的人声/伴奏互相覆盖。
    let job_dir = {
        let workspace = state.workspace_root.read().await;
        WorkspaceLayout::new(&*workspace).cover_job_dir(&job_id_for(&song_path))
    };
    std::fs::create_dir_all(&job_dir).map_err(|e| format!("创建翻唱任务目录失败: {}", e))?;

    // 1/3 人声分离
    emit_stage(app, event_id, "separate", 0, "正在分离人声与伴奏...");
    let separated = uvr::do_separate_vocals_streaming(
        SeparateRequest {
            model_name: DEFAULT_SEPARATOR_MODEL.to_string(),
            input_path: song_path.clone(),
            output_dir: Some(job_dir.to_string_lossy().to_string()),
            format: "wav".to_string(),
        },
        event_id.to_string(),
        COVER_EVENT,
        "separate",
        state,
        app.clone(),
    )
    .await?;

    let vocal_path = separated.vocal_files.first().cloned().unwrap_or_default();
    let instrumental_path = separated
        .instrumental_files
        .first()
        .cloned()
        .unwrap_or_default();
    if !separated.ok || vocal_path.is_empty() || instrumental_path.is_empty() {
        return Err(format!(
            "人声分离失败：{}",
            if separated.message.is_empty() {
                "未得到人声或伴奏".to_string()
            } else {
                separated.message
            }
        ));
    }
    emit_stage(app, event_id, "separate", 100, "人声与伴奏已分离");

    // 2/3 声音转换
    emit_stage(app, event_id, "convert", 0, "正在转换成目标音色...");
    let converted = infer::do_convert_voice_streaming(
        ConvertRequest {
            model_name: request.model_name.trim().to_string(),
            source_path: vocal_path.clone(),
            transpose: params.transpose,
            f0_method: params.f0_method.clone(),
            index_rate: params.index_rate,
            filter_radius: params.filter_radius,
            resample_sr: params.resample_sr,
            rms_mix_rate: params.rms_mix_rate,
            protect: params.protect,
        },
        event_id.to_string(),
        COVER_EVENT,
        "convert",
        state,
        app.clone(),
    )
    .await?;
    if !converted.ok || converted.output_path.is_empty() {
        return Err(format!("声音转换失败：{}", converted.message));
    }
    emit_stage(app, event_id, "convert", 100, "音色转换完成");

    // 3/3 混音：先自动校准人声电平，再混音，最后对齐源曲响度。
    emit_stage(app, event_id, "merge", 0, "正在校准电平并合成翻唱作品...");
    let ffmpeg = voxune_media::Ffmpeg::locate(Some(&state.project_root));

    // 自动增益：让 RVC 人声的整轨 RMS 对齐原 vocal stem 的整轨 RMS（上混后 RVC
    // 会被复制到左右声道）。旧版默认 0 dB 因 mono→stereo 上混实际是 −3 dB，这里
    // 不再用固定值。按整轨 RMS 而不是只看 mid，才能保持原 vocal/伴奏总能量比例。
    let auto_vocal_gain = match (
        voxune_media::measure::rms_dbfs(&ffmpeg, std::path::Path::new(&vocal_path)),
        voxune_media::measure::rms_dbfs(&ffmpeg, std::path::Path::new(&converted.output_path)),
    ) {
        (Ok(source_rms), Ok(rvc_rms)) => {
            let raw = source_rms - rvc_rms;
            if raw.is_finite() {
                raw.clamp(-18.0, 18.0)
            } else {
                0.0
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("[cover] 人声自动增益测量失败，沿用 0 dB 校准：{e}");
            0.0
        }
    };
    // 自动增益是基线，界面上的 vocal_gain 是相对基线的微调；两者先合并成实际增益。
    let raw_effective = auto_vocal_gain + params.vocal_gain as f64;
    let effective_vocal_gain = if raw_effective.is_finite() {
        raw_effective.clamp(-24.0, 24.0) as f32
    } else {
        0.0
    };

    // 响度匹配目标：源曲综合响度；读不到就跳过，不让整首歌失败。
    emit_stage(app, event_id, "merge", 15, "正在测量源曲响度...");
    let source_lufs = voxune_media::measure::integrated_lufs(&ffmpeg, std::path::Path::new(&song_path)).ok();
    if source_lufs.is_none() {
        eprintln!("[cover] 无法测量源曲响度，跳过响度匹配");
    }
    emit_stage(
        app,
        event_id,
        "merge",
        25,
        format!(
            "电平校准：自动 {:+.2} dB，微调 {:+.2} dB，实际 {:+.2} dB；源曲响度 {}",
            auto_vocal_gain,
            params.vocal_gain,
            effective_vocal_gain,
            source_lufs
                .map(|v| format!("{v:.1} LUFS"))
                .unwrap_or_else(|| "未知".to_string())
        ),
    );

    // 混音成品是用户最终拿到的那一份，参数快照随它一起入库
    let lyric_path = request
        .lyric_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    let mut snapshot = serde_json::json!({
        // 原曲路径：曲库统计「这首歌被翻唱过几次」时按它精确归属，避免同名歌互相串计数
        "source_song": song_path,
        "model": request.model_name.trim(),
        "transpose": params.transpose,
        "f0_method": params.f0_method,
        "index_rate": params.index_rate,
        "filter_radius": params.filter_radius,
        "resample_sr": params.resample_sr,
        "rms_mix_rate": params.rms_mix_rate,
        "protect": params.protect,
        "vocal_gain": params.vocal_gain,
        "vocal_gain_trim": params.vocal_gain,
        "auto_vocal_gain": auto_vocal_gain,
        "gain_version": params.gain_version,
        "target_lufs": source_lufs,
    });
    if let Some(lp) = &lyric_path {
        snapshot["lyric_path"] = serde_json::Value::String(lp.clone());
    }
    let params_snapshot = snapshot.to_string();
    emit_stage(app, event_id, "merge", 45, "正在混合人声与伴奏...");
    let merged = infer::do_merge_audio(
        converted.output_path,
        instrumental_path,
        effective_vocal_gain,
        source_lufs,
        infer::DeliveryFormat::Mp3,
        Some(params_snapshot),
        state,
    )
    .await?;
    emit_stage(app, event_id, "merge", 90, "正在导出交付文件...");
    if !merged.ok || merged.output_path.is_empty() {
        return Err(format!("合成失败：{}", merged.message));
    }
    emit_stage(app, event_id, "merge", 100, "翻唱作品已生成");

    let mixed_bytes = std::fs::metadata(&merged.output_path).map(|m| m.len()).unwrap_or(0);
    let master_bytes = merged
        .master_path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len());

    Ok(CoverResponse {
        ok: true,
        message: "翻唱生成完成".to_string(),
        mixed_path: merged.output_path,
        master_path: merged.master_path,
        mixed_bytes,
        master_bytes,
        lyric_path,
    })
}

/// 列出可用于翻唱的声音：按声音聚合，只保留最适合推理的一份权重。
#[tauri::command]
pub async fn list_cover_voices(state: State<'_, AppState>) -> Result<Vec<CoverVoice>, String> {
    let entries = infer::collect_models(&state).await?;
    let assets_root = {
        let workspace = state.workspace_root.read().await;
        WorkspaceLayout::new(&*workspace).assets_root()
    };

    // voice -> (model_name, tier, epoch, updated_at)
    let mut best: HashMap<String, (String, u8, i64, i64)> = HashMap::new();
    for entry in entries {
        let voice = entry.split('/').next().unwrap_or(&entry).to_string();
        let file = if entry.ends_with(".pth") {
            assets_root.join(&entry)
        } else {
            assets_root.join(&entry).join("model.pth")
        };
        let updated_at = std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (tier, epoch) = model_preference(&entry);

        let candidate = (entry, tier, epoch, updated_at);
        let is_better = match best.get(&voice) {
            Some(current) => (tier, epoch, updated_at) > (current.1, current.2, current.3),
            None => true,
        };
        if is_better {
            best.insert(voice, candidate);
        }
    }

    let mut voices: Vec<CoverVoice> = best
        .into_iter()
        .map(|(voice, (model_name, _, _, updated_at))| CoverVoice {
            voice,
            model_name,
            updated_at,
        })
        .collect();
    voices.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.voice.cmp(&b.voice)));
    Ok(voices)
}

/// 读取某声音的默认生成配置；未保存过则返回默认值。
#[tauri::command]
pub async fn get_cover_params(
    voice: String,
    state: State<'_, AppState>,
) -> Result<CoverParamsResponse, String> {
    match state.db.get_setting(&cover_params_key(&voice)).await {
        Ok(Some(raw)) => Ok(CoverParamsResponse {
            params: migrate_cover_params(serde_json::from_str(&raw).unwrap_or_default()),
        }),
        Ok(None) => Ok(CoverParamsResponse {
            params: CoverParams::default(),
        }),
        Err(e) => Err(format!("读取生成配置失败: {}", e)),
    }
}

#[tauri::command]
pub async fn save_cover_params(
    voice: String,
    params: CoverParams,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let raw = serde_json::to_string(&params).map_err(|e| e.to_string())?;
    state
        .db
        .set_setting(cover_params_key(&voice), raw)
        .await
        .map_err(|e| format!("保存生成配置失败: {}", e))
}

fn cover_params_key(voice: &str) -> String {
    format!("cover_params:{}", voice)
}

/// 权重优先级：归档权重 > 训练检查点 > 未归档 model.pth；同层再比 epoch 与修改时间。
fn model_preference(entry: &str) -> (u8, i64) {
    let tier = if entry.contains("/weights/") {
        3
    } else if entry.contains("/checkpoints/") {
        2
    } else {
        1
    };
    (tier, checkpoint_epoch(entry))
}

/// 从文件名中取最大的 `_e<数字>` / `-e<数字>`，解析不到返回 0。
///
/// 两种分隔符都要识别：导入音色的检查点形如 `harrison/2_40k/checkpoints/x_e12_s2400.pth`，
/// 而本项目的训练产物命名是 `{voice}-{run_id}-e{epoch}.pth`（如 `harrison-261122-0156-e150.pth`）。
fn checkpoint_epoch(name: &str) -> i64 {
    let bytes = name.as_bytes();
    let mut best = 0i64;
    let mut i = 0;
    while i + 1 < bytes.len() {
        if (bytes[i] == b'_' || bytes[i] == b'-') && bytes[i + 1] == b'e' {
            let mut j = i + 2;
            let mut value = 0i64;
            let mut has_digit = false;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                value = value * 10 + (bytes[j] - b'0') as i64;
                j += 1;
                has_digit = true;
            }
            if has_digit {
                best = best.max(value);
                i = j;
                continue;
            }
        }
        i += 1;
    }
    best
}

/// 任务目录名：时间戳 + 歌名，便于在磁盘上辨认。分隔符与控制字符会被替换。
fn job_id_for(song_path: &str) -> String {
    let stem = std::path::Path::new(song_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("song");
    let safe: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .take(40)
        .collect();
    let safe = safe.trim();
    format!(
        "{}-{}",
        Local::now().format("%y%m%d-%H%M%S"),
        if safe.is_empty() { "song" } else { safe }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_gain_semantics_are_migrated_to_auto_trim() {
        // 缺 gain_version 的旧配置：旧 vocal_gain 是绝对增益，必须归零，不能叠加到自动校准上。
        let old: CoverParams = serde_json::from_str(r#"{"transpose":12,"f0_method":"rmvpe","index_rate":0.75,"filter_radius":3,"resample_sr":0,"rms_mix_rate":1.0,"protect":0.33,"vocal_gain":6.0}"#).unwrap();
        assert_eq!(old.gain_version, 0);
        let migrated = migrate_cover_params(old);
        assert_eq!(migrated.vocal_gain, 0.0);
        assert_eq!(migrated.gain_version, 1);
        assert_eq!(migrated.transpose, 12);
        // 新配置保留微调值。
        let new: CoverParams = serde_json::from_str(r#"{"transpose":0,"f0_method":"rmvpe","index_rate":0.75,"filter_radius":3,"resample_sr":0,"rms_mix_rate":1.0,"protect":0.33,"vocal_gain":2.0,"gain_version":1}"#).unwrap();
        assert_eq!(migrate_cover_params(new).vocal_gain, 2.0);
    }

    #[test]
    fn checkpoint_epoch_takes_max_number() {
        assert_eq!(checkpoint_epoch("voices/harrison/x_e12_s2400.pth"), 12);
        assert_eq!(checkpoint_epoch("harrison-261122-0156-e150.pth"), 150);
        assert_eq!(checkpoint_epoch("model.pth"), 0);
    }

    #[test]
    fn model_preference_ranks_archive_weights_first() {
        assert!(model_preference("v/weights/a.pth") > model_preference("v/v2_40k/checkpoints/a_e100.pth"));
        assert!(model_preference("v/v2_40k/checkpoints/a_e100.pth") > model_preference("v/v2_40k"));
    }

    #[test]
    fn job_id_is_single_path_component() {
        let id = job_id_for("/tmp/枪火/原唱 01.mp3");
        assert!(!id.contains('/'));
        assert!(id.ends_with("原唱 01"));
    }
}
