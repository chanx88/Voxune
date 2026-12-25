//! 混音：人声 + 伴奏。本模块是混音参数与 ffmpeg 调用的唯一真源，
//! 壳层不得再自行拼装 filter。
//!
//! 几个实测出来的关键约束（素材：RVC 转换人声 + BS-RoFormer 分离伴奏）：
//!
//! - **单声道人声必须做 unity 上混**。RVC 输出 40000Hz 单声道，伴奏是 44100Hz
//!   立体声。旧实现靠 `aformat=channel_layouts=stereo` 升声道，但 ffmpeg 默认
//!   mono→stereo 上混每个声道乘 0.7071（−3.01 dB），令界面上的 0 dB 实际变成
//!   −3 dB。这里改为显式 `pan=stereo|c0=c0|c1=c0`：复制到左右，电平不变。
//! - **两路都显式对齐 44.1k 立体声**：保持立体声声场，不再用 `-ac 1` 下混。
//! - **`volume` + `amix normalize=0`**：不衰减求和，人声增益就是这个 filter 的
//!   输入增益；上混不再偷偷改电平。
//! - **`alimiter` 留在链尾**：防止叠加后削顶。必须写 `level=false`（默认 true 会
//!   把信号重新抬回满幅，限幅形同虚设）；同时写 `latency=true` 补偿 5ms 前瞻，
//!   否则成品整体延后 219 samples，尾部还会被截掉约 5ms。
//! - **响度匹配**：可选的 `target_lufs` 先测原始混音综合响度，算出一个静态
//!   makeup gain，再进限幅器；写完后复测，必要时迭代一次修正。母带/交付件
//!   尺寸不因此改变，但整首歌的电平能与源曲对齐。

use crate::ffmpeg::Ffmpeg;
use crate::measure;
use crate::probe;
use anyhow::{anyhow, Result};
use std::path::Path;

/// 最终混音采样率。分离模型、RVC 输出和现有成品库都以 44.1k 为基准。
pub const MIX_SAMPLE_RATE: u32 = 44100;

/// 限幅上限 ≈ −1 dBFS。
const LIMITER_LIMIT: f64 = 0.891;

/// 响度匹配允许的最大静态补偿。避免源曲测量异常时把混音推爆。
const MAX_MAKEUP_DB: f64 = 12.0;

/// 复测后允许的响度误差；小于它就认为对齐完成。
const LOUDNESS_TOLERANCE_DB: f64 = 0.2;

/// 混音结果里的可观测数据，调用方写日志/参数快照用。
#[derive(Debug, Clone, Default)]
pub struct MixReport {
    /// 原始混音（未补偿、未限幅）的综合响度；未要求响度匹配时为 None。
    pub raw_lufs: Option<f64>,
    /// 最终成品的综合响度；测量失败时为 None。
    pub final_lufs: Option<f64>,
    /// 实际施加在链尾的静态补偿（dB）。
    pub makeup_db: f64,
    /// 人声输入增益（dB），即上混之后的实际增益，不含 makeup。
    pub vocal_gain_db: f32,
}

/// 单路音频升到 44.1k 立体声的 filter。
///
/// 1 声道显式复制到左右（unity，不是 ffmpeg 默认的 −3 dB 上混）；
/// 2 声道直通；更多声道才回退到标准立体声下混。
fn stereo_input_filter(channels: u32) -> &'static str {
    match channels {
        1 => "pan=stereo|c0=c0|c1=c0",
        2 => "pan=stereo|c0=c0|c1=c1",
        _ => "aformat=channel_layouts=stereo",
    }
}

fn channel_count(ffmpeg: &Ffmpeg, path: &Path, role: &str) -> Result<u32> {
    let info = probe::probe(ffmpeg, path)?;
    info.audio
        .map(|a| a.channels)
        .ok_or_else(|| anyhow!("{}没有音轨：{}", role, path.display()))
}

/// 构造混音 filter_complex 的公共前半段（不含限幅/测量尾巴）。
fn mix_head(vocal_gain_db: f32, inst_channels: u32, vocal_channels: u32) -> String {
    format!(
        "[0:a]aresample={MIX_SAMPLE_RATE},{inst_up}[inst];\
         [1:a]aresample={MIX_SAMPLE_RATE},{voc_up},volume={vocal_gain_db}dB[vocal];\
         [inst][vocal]amix=inputs=2:normalize=0",
        inst_up = stereo_input_filter(inst_channels),
        voc_up = stereo_input_filter(vocal_channels),
    )
}

/// 构造最终混音的 filter_complex（含 makeup 与限幅）。
///
/// `inst_channels`/`vocal_channels` 取自输入文件探测结果：单声道输入走显式
/// unity 上混；立体声输入原样通过。旧实现没有这个维度，所有输入都被
/// `aformat` 强制改写成默认矩阵，才产生人声 −3 dB 的问题。
pub fn mix_filter(
    vocal_gain_db: f32,
    makeup_db: f64,
    inst_channels: u32,
    vocal_channels: u32,
) -> String {
    format!(
        "{},volume={makeup_db}dB,alimiter=limit={LIMITER_LIMIT}:level=false:latency=true",
        mix_head(vocal_gain_db, inst_channels, vocal_channels)
    )
}

/// 只包含 amix 的 filter，用于在不写文件的情况下测原始混音响度。
fn preview_filter(vocal_gain_db: f32, inst_channels: u32, vocal_channels: u32) -> String {
    format!(
        "{},ebur128=peak=true",
        mix_head(vocal_gain_db, inst_channels, vocal_channels)
    )
}

/// 把转换后的人声与伴奏合成为一条音轨（WAV），可选按源曲响度做静态匹配。
///
/// 返回的 `MixReport` 让调用方能把增益、原始/最终 LUFS 写进日志与参数快照。
pub fn mix(
    ffmpeg: &Ffmpeg,
    vocal_path: &Path,
    instrumental_path: &Path,
    vocal_gain_db: f32,
    target_lufs: Option<f64>,
    output_path: &Path,
) -> Result<MixReport> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !vocal_gain_db.is_finite() {
        return Err(anyhow!("人声增益无效（不是有限数值）"));
    }
    let inst_channels = channel_count(ffmpeg, instrumental_path, "伴奏")?;
    let vocal_channels = channel_count(ffmpeg, vocal_path, "人声")?;

    let mut report = MixReport {
        vocal_gain_db,
        ..Default::default()
    };
    let mut makeup_db = 0.0_f64;

    if let Some(target) = target_lufs.filter(|v| v.is_finite()) {
        let filter = preview_filter(vocal_gain_db, inst_channels, vocal_channels);
        let args = vec![
            "-hide_banner".to_string(),
            "-nostats".to_string(),
            "-i".to_string(),
            instrumental_path.to_string_lossy().into_owned(),
            "-i".to_string(),
            vocal_path.to_string_lossy().into_owned(),
            "-filter_complex".to_string(),
            filter,
            "-f".to_string(),
            "null".to_string(),
            "-".to_string(),
        ];
        let stderr = ffmpeg.run(&args)?;
        let raw = measure::parse_integrated_lufs(&stderr)
            .ok_or_else(|| anyhow!("无法测量原始混音响度，不能做响度匹配"))?;
        report.raw_lufs = Some(raw);
        makeup_db = (target - raw).clamp(-MAX_MAKEUP_DB, MAX_MAKEUP_DB);
    }

    write_mix(
        ffmpeg,
        vocal_path,
        instrumental_path,
        vocal_gain_db,
        makeup_db,
        inst_channels,
        vocal_channels,
        output_path,
    )?;

    if target_lufs.is_some() {
        // 写完后复测；限幅器会吃掉一点响度，通常 1 次修正后就能进入容差。
        for _ in 0..4 {
            let target = match target_lufs {
                Some(v) if v.is_finite() => v,
                _ => break,
            };
            let Ok(current) = measure::integrated_lufs(ffmpeg, output_path) else {
                break;
            };
            report.final_lufs = Some(current);
            let error = target - current;
            if error.abs() <= LOUDNESS_TOLERANCE_DB {
                break;
            }
            makeup_db = (makeup_db + error).clamp(-MAX_MAKEUP_DB, MAX_MAKEUP_DB);
            write_mix(
                ffmpeg,
                vocal_path,
                instrumental_path,
                vocal_gain_db,
                makeup_db,
                inst_channels,
                vocal_channels,
                output_path,
            )?;
        }
        // 最后一轮可能刚写完就达到迭代上限；无论是否收敛，都复测当前文件，
        // 避免把上一版中间文件的响度留在报告里。
        if let Ok(current) = measure::integrated_lufs(ffmpeg, output_path) {
            report.final_lufs = Some(current);
        }
    }
    report.makeup_db = makeup_db;
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn write_mix(
    ffmpeg: &Ffmpeg,
    vocal_path: &Path,
    instrumental_path: &Path,
    vocal_gain_db: f32,
    makeup_db: f64,
    inst_channels: u32,
    vocal_channels: u32,
    output_path: &Path,
) -> Result<()> {
    let filter = mix_filter(vocal_gain_db, makeup_db, inst_channels, vocal_channels);
    let args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-i".into(),
        instrumental_path.to_string_lossy().into_owned(),
        "-i".into(),
        vocal_path.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        filter,
        output_path.to_string_lossy().into_owned(),
    ];
    ffmpeg.run(&args)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_vocal_is_upmixed_at_unity_not_attenuated() {
        let f = mix_filter(0.0, 0.0, 2, 1);
        assert!(f.contains("[1:a]aresample=44100,pan=stereo|c0=c0|c1=c0,volume=0dB[vocal]"));
        // 旧的 aformat 上混会按默认矩阵给每个声道乘 0.7071，禁止再出现。
        assert!(!f.contains("channel_layouts=stereo"));
    }

    #[test]
    fn stereo_inputs_pass_through_without_extra_mixdown() {
        let f = mix_filter(0.0, 0.0, 2, 2);
        assert!(f.contains("[0:a]aresample=44100,pan=stereo|c0=c0|c1=c1[inst]"));
        assert!(f.contains("[1:a]aresample=44100,pan=stereo|c0=c0|c1=c1,volume=0dB[vocal]"));
    }

    #[test]
    fn mono_instrumental_is_also_upmixed_at_unity() {
        let f = mix_filter(0.0, 0.0, 1, 1);
        assert!(f.contains("[0:a]aresample=44100,pan=stereo|c0=c0|c1=c0[inst]"));
    }

    #[test]
    fn limiter_keeps_level_off_and_compensates_latency() {
        let f = mix_filter(0.0, 0.0, 2, 1);
        assert!(f.contains("alimiter=limit=0.891:level=false:latency=true"));
        assert!(f.contains("amix=inputs=2:normalize=0"));
    }

    #[test]
    fn rejects_non_finite_vocal_gain() {
        let ff = Ffmpeg::from_path("ffmpeg-is-not-invoked");
        let out = std::env::temp_dir().join("voxune-mix-nan-test.wav");
        let err = mix(
            &ff,
            Path::new("vocal.wav"),
            Path::new("inst.wav"),
            f32::NAN,
            None,
            &out,
        )
        .unwrap_err();
        assert!(err.to_string().contains("人声增益"));
    }

    #[test]
    fn gain_and_makeup_are_written_as_db() {
        let f = mix_filter(3.0, 2.5, 2, 1);
        assert!(f.contains("[1:a]aresample=44100,pan=stereo|c0=c0|c1=c0,volume=3dB[vocal]"));
        assert!(f.contains("normalize=0,volume=2.5dB,alimiter="));
    }
}
