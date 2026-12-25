//! 响度与电平测量：给自动增益、响度匹配提供可复现的读数。
//!
//! 只用伴生 ffmpeg，不引入额外依赖：LUFS 走 EBU R128（`ebur128`），
//! 人声电平走中置单声道 RMS（`astats`）。解析与执行分离，便于用固定文本测试。

use crate::ffmpeg::Ffmpeg;
use anyhow::{anyhow, Result};
use std::path::Path;

/// 读取音频的 EBU R128 综合响度（LUFS）。
///
/// 用 `ebur128=peak=true` 只为拿到末尾 Summary；失败、静音（ffmpeg 对数字静音
/// 通常给出 `-70.0 LUFS`，部分版本给 `-inf`）都返回错误，调用方应把它当作
/// “无法校准”而不是 0，避免把静音源曲当成 −70 LUFS 目标去匹配。
pub fn integrated_lufs(ffmpeg: &Ffmpeg, path: &Path) -> Result<f64> {
    let args = vec![
        "-hide_banner".to_string(),
        "-nostats".to_string(),
        "-i".to_string(),
        path.to_string_lossy().into_owned(),
        "-filter_complex".to_string(),
        "ebur128=peak=true".to_string(),
        "-f".to_string(),
        "null".to_string(),
        "-".to_string(),
    ];
    let stderr = ffmpeg.run(&args)?;
    parse_integrated_lufs(&stderr)
        .ok_or_else(|| anyhow!("无法从 ebur128 输出解析综合响度：{}", path.display()))
}

/// 从 ffmpeg `ebur128` 的 stderr 里取最后一个 Integrated loudness 的 I 值。
///
/// ffmpeg 会周期性打印逐帧读数，末尾才有 Summary；所以必须找**最后一个**
/// `Integrated loudness:` 块，不能取第一个 `I:`。
pub fn parse_integrated_lufs(stderr: &str) -> Option<f64> {
    let mut in_integrated = false;
    let mut result = None;
    for line in stderr.lines() {
        let line = line.trim();
        if line == "Integrated loudness:" {
            in_integrated = true;
            continue;
        }
        if !in_integrated {
            continue;
        }
        if let Some(rest) = line.strip_prefix("I:") {
            let value = rest.trim().trim_end_matches("LUFS").trim();
            if let Ok(v) = value.parse::<f64>() {
                // EBU R128 的绝对门限是 −70 LUFS；静音/不可测素材会落到这个值或 −inf。
                if v.is_finite() && v > -69.0 {
                    result = Some(v);
                }
            }
            in_integrated = false;
        }
    }
    result
}

/// 读取整条音轨的 RMS 电平，单位 dBFS。
///
/// `astats` 的 Overall RMS 对立体声是两声道能量的平均（等功率合并），对单声道就是
/// 单声道 RMS。RVC 输出单声道、源 vocal stem 是立体声，但上混后 RVC 会复制到
/// 左右两个声道；按整轨 RMS（而不是只看 mid）比较，才能让替换后的 vocal 保持原
/// vocal 的总能量，不破坏它与伴奏的比例。
pub fn rms_dbfs(ffmpeg: &Ffmpeg, path: &Path) -> Result<f64> {
    let args = vec![
        "-hide_banner".to_string(),
        "-nostats".to_string(),
        "-i".to_string(),
        path.to_string_lossy().into_owned(),
        "-af".to_string(),
        "astats=metadata=0:reset=0".to_string(),
        "-f".to_string(),
        "null".to_string(),
        "-".to_string(),
    ];
    let stderr = ffmpeg.run(&args)?;
    parse_rms_dbfs(&stderr)
        .ok_or_else(|| anyhow!("无法从 astats 输出解析 RMS 电平：{}", path.display()))
}

/// 从 ffmpeg `astats` 的 stderr 里取最后一个 `RMS level dB:` 值。
///
/// 多声道时 astats 先输出每声道再输出 Overall；取最后一项即整体值。
pub fn parse_rms_dbfs(stderr: &str) -> Option<f64> {
    let mut result = None;
    for line in stderr.lines() {
        if let Some(rest) = line.split("RMS level dB:").nth(1) {
            if let Ok(v) = rest.trim().parse::<f64>() {
                // 数字静音时 astats 会输出 -inf；不能让 -inf 流进自动增益做减法。
                if v.is_finite() {
                    result = Some(v);
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const EBU_SUMMARY: &str = r#"[Parsed_ebur128_0 @ 0x1] Summary:

  Integrated loudness:
    I:          -8.4 LUFS
    Threshold: -19.1 LUFS

  Loudness range:
    LRA:         9.3 LU
"#;

    const EBU_TWO_SUMMARIES: &str = r#"[Parsed_ebur128_0 @ 0x1] Integrated loudness:
    I:          -20.0 LUFS
[Parsed_ebur128_0 @ 0x2] Summary:

  Integrated loudness:
    I:          -12.0 LUFS
    Threshold: -22.6 LUFS
"#;

    const ASTATS_STEREO: &str = r#"[Parsed_astats_0 @ 0x1] RMS level dB: -18.000000
[Parsed_astats_0 @ 0x1] Overall
[Parsed_astats_0 @ 0x1] RMS level dB: -15.500000
"#;

    #[test]
    fn parses_ebu_summary() {
        assert_eq!(parse_integrated_lufs(EBU_SUMMARY), Some(-8.4));
    }

    #[test]
    fn takes_last_integrated_loudness() {
        assert_eq!(parse_integrated_lufs(EBU_TWO_SUMMARIES), Some(-12.0));
    }

    #[test]
    fn missing_or_silent_loudness_returns_none() {
        assert_eq!(
            parse_integrated_lufs("Integrated loudness:\n    I: -inf LUFS\n"),
            None
        );
        // ffmpeg 对数字静音常报到绝对门限 −70 LUFS；这不是一个可用于匹配的目标。
        assert_eq!(
            parse_integrated_lufs("Integrated loudness:\n    I: -70.0 LUFS\n"),
            None
        );
        assert_eq!(parse_integrated_lufs("nothing"), None);
    }

    #[test]
    fn takes_last_astats_rms() {
        assert_eq!(parse_rms_dbfs(ASTATS_STEREO), Some(-15.5));
    }

    #[test]
    fn missing_or_silent_rms_returns_none() {
        assert_eq!(parse_rms_dbfs("no stats"), None);
        assert_eq!(parse_rms_dbfs("RMS level dB: -inf"), None);
    }
}
