//! 交付件编码：从无损母带生成压缩分享文件。
//!
//! 第一版只提供 MP3 320k CBR。编码必须显式指定 codec 与码率——只改扩展名不仅
//! 不会得到 MP3，还可能在 ffmpeg 默认 128k 下静默降质。

use crate::ffmpeg::Ffmpeg;
use anyhow::{anyhow, Result};
use std::path::Path;

/// 压缩交付件的默认码率（CBR 320 kbps）。
pub const DELIVERY_MP3_BITRATE: &str = "320k";

/// 把母带（WAV）编码成 MP3 320k 交付件。
///
/// 不保留容器元数据/封面；文件名由调用方通过 `unique_output_path` 保证唯一。
pub fn encode_mp3(ffmpeg: &Ffmpeg, master_path: &Path, output_path: &Path) -> Result<()> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-i".into(),
        master_path.to_string_lossy().into_owned(),
        "-vn".into(),
        "-c:a".into(),
        "libmp3lame".into(),
        "-b:a".into(),
        DELIVERY_MP3_BITRATE.into(),
        "-ar".into(),
        "44100".into(),
        output_path.to_string_lossy().into_owned(),
    ];
    ffmpeg
        .run(&args)
        .map_err(|e| anyhow!("MP3 交付件编码失败：{e}"))?;
    if !output_path.is_file() {
        return Err(anyhow!(
            "MP3 交付件编码后文件不存在：{}",
            output_path.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp3_bitrate_is_explicit_high_quality() {
        // 防止有人把它改回 ffmpeg 默认 128k 或删掉显式编码参数。
        assert_eq!(DELIVERY_MP3_BITRATE, "320k");
    }
}
