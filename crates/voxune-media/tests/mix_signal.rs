//! 真实 ffmpeg 的混音信号测试：确认单声道人声上混是 unity、限幅器不引入整体延迟。
//!
//! 项目自带 ffmpeg；没有二进制时跳过，避免在裸 CI 上误报失败。

use std::path::{Path, PathBuf};
use std::process::Command;
use voxune_media::{mix, probe, Ffmpeg};

fn bundled_ffmpeg() -> Option<Ffmpeg> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.parent()?;
    let ff = Ffmpeg::locate(Some(root));
    if !ff.bin().exists() {
        return None;
    }
    let ok = Command::new(ff.bin())
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    ok.then_some(ff)
}

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("voxune-mix-signal-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(ff: &Ffmpeg, args: &[&str]) {
    let output = Command::new(ff.bin()).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn mono_vocal_is_upmixed_at_unity_and_limiter_does_not_shift_length() {
    let Some(ff) = bundled_ffmpeg() else {
        return;
    };
    let dir = temp_dir("unity");
    let vocal = dir.join("vocal.wav");
    let inst = dir.join("inst.wav");
    let out = dir.join("mixed.wav");

    // 0.6s 1kHz 单声道人声（振幅 0.25，不触发限幅）；伴奏为等长立体声静音。
    run(
        &ff,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=40000:duration=0.6",
            "-af",
            "volume=0.25",
            "-c:a",
            "pcm_s16le",
            vocal.to_str().unwrap(),
        ],
    );
    run(
        &ff,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=stereo",
            "-t",
            "0.6",
            "-c:a",
            "pcm_s16le",
            inst.to_str().unwrap(),
        ],
    );

    let report = mix::mix(&ff, &vocal, &inst, 0.0, None, &out).unwrap();
    assert!(report.raw_lufs.is_none());
    assert!(report.final_lufs.is_none());

    // 若仍使用 aformat 默认上混，输出会比输入低 3.01 dB；这里应几乎完全一致。
    let in_rms = voxune_media::measure::rms_dbfs(&ff, &vocal).unwrap();
    let out_rms = voxune_media::measure::rms_dbfs(&ff, &out).unwrap();
    assert!(
        (in_rms - out_rms).abs() < 0.1,
        "mono vocal upmix must be unity: in={in_rms:.2} dB, out={out_rms:.2} dB"
    );

    // alimiter 默认会引入 219 samples 延迟；latency=true 后输出长度应与输入一致。
    let in_dur = probe::probe(&ff, &vocal).unwrap().duration_secs.unwrap();
    let out_dur = probe::probe(&ff, &out).unwrap().duration_secs.unwrap();
    assert!(
        (in_dur - out_dur).abs() < 0.002,
        "limiter latency must be compensated: in={in_dur}s, out={out_dur}s"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn silent_audio_is_rejected_as_gain_reference() {
    let Some(ff) = bundled_ffmpeg() else {
        return;
    };
    let dir = temp_dir("silence");
    let silence = dir.join("silence.wav");
    run(
        &ff,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=stereo",
            "-t",
            "0.3",
            "-c:a",
            "pcm_s16le",
            silence.to_str().unwrap(),
        ],
    );
    // 数字静音时 astats 可能给 -inf；绝不能让 -inf 流进自动增益。
    assert!(voxune_media::measure::rms_dbfs(&ff, &silence).is_err());
    // 静音曲也不能被当成 -70 LUFS 的响度匹配目标。
    assert!(voxune_media::measure::integrated_lufs(&ff, &silence).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
