//! LRC 歌词解析器
//!
//! 支持标准 LRC 格式：
//!   [mm:ss.xx]歌词内容
//!   [mm:ss.xx][mm:ss.xx]歌词内容（多时间戳）
//!
//! 生成 Rust 结构体，供直播引擎实时推送到前端。

use serde::Serialize;

/// 词级时间戳；普通行级 LRC 的 `words` 为空，由前端按行时长估算。
#[derive(Debug, Clone, Serialize)]
pub struct LrcWord {
    pub text: String,
    pub start_secs: f64,
    pub end_secs: f64,
}

/// 单行歌词
#[derive(Debug, Clone, Serialize)]
pub struct LrcLine {
    /// 时间戳（秒）
    pub time_secs: f64,
    /// 歌词文本（已移除词级标签）
    pub text: String,
    /// 增强 LRC 的词 / 字时间戳；普通 LRC 为空。
    #[serde(default)]
    pub words: Vec<LrcWord>,
}

/// 歌词文件完整数据
#[derive(Debug, Clone, Serialize)]
pub struct LrcData {
    pub lines: Vec<LrcLine>,
}

impl LrcData {
    /// 从 LRC 文本解析
    pub fn parse(content: &str) -> Self {
        let mut lines = Vec::new();

        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }

            // 匹配 [mm:ss.xx] 或 [mm:ss.xxx] 格式
            // 支持一行多个时间戳: [00:01.00][00:05.00]歌词
            let mut timestamps = Vec::new();
            let mut remaining = line;

            loop {
                if let Some(rest) = remaining.strip_prefix('[') {
                    if let Some(close) = rest.find(']') {
                        let ts_str = &rest[..close];
                        if let Some(secs) = parse_lrc_timestamp(ts_str) {
                            timestamps.push(secs);
                        }
                        remaining = &rest[close + 1..];
                        continue;
                    }
                }
                break;
            }

            if timestamps.is_empty() {
                continue;
            }

            let (text, words) = parse_enhanced_words(remaining, timestamps[0]);
            if text.is_empty() {
                continue;
            }

            for ts in &timestamps {
                lines.push(LrcLine {
                    time_secs: *ts,
                    text: text.clone(),
                    // 多时间戳行共用同一组词间相对时间；每个实例按自己的行起点平移。
                    words: words.iter().map(|w| LrcWord {
                        text: w.text.clone(),
                        start_secs: w.start_secs - timestamps[0] + *ts,
                        end_secs: w.end_secs - timestamps[0] + *ts,
                    }).collect(),
                });
            }
        }

        // 按时间戳排序
        lines.sort_by(|a, b| a.time_secs.partial_cmp(&b.time_secs).unwrap_or(std::cmp::Ordering::Equal));

        Self { lines }
    }

    /// 获取总行数
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// 是否为空
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 获取总时长（最后一行的结束时间）
    pub fn total_duration_secs(&self) -> f64 {
        self.lines.last().map(|l| l.time_secs).unwrap_or(0.0)
    }

    /// 根据当前时间（秒）查找当前歌词行的索引
    ///
    /// 返回当前行索引和下一行索引：
    /// - current_index: 当前应该高亮的歌词行（-1 表示没有匹配）
    /// - next_index: 下一行歌词的索引（-1 表示已经到了最后一行）
    pub fn find_line_at(&self, secs: f64) -> (isize, isize) {
        if self.lines.is_empty() {
            return (-1, -1);
        }

        // 二分查找最后一个 time_secs <= secs 的行
        let mut lo = 0isize;
        let mut hi = self.lines.len() as isize - 1;
        let mut result = -1;

        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            if self.lines[mid as usize].time_secs <= secs {
                result = mid;
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }

        if result < 0 {
            (-1, 0)
        } else {
            let next = if (result as usize) < self.lines.len() - 1 {
                result + 1
            } else {
                -1
            };
            (result, next)
        }
    }

    /// 生成标准 LRC 文本
    #[allow(dead_code)]
    pub fn to_lrc_text(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            let minutes = (line.time_secs as u64) / 60;
            let seconds = (line.time_secs as u64) % 60;
            let centisecs = ((line.time_secs.fract() * 100.0).round() as u64).min(99);
            out.push_str(&format!("[{:02}:{:02}.{:02}]{}\n", minutes, seconds, centisecs, line.text));
        }
        out
    }
}

/// 解析增强 LRC 的 `<mm:ss.xx>` / `<mm:ss.xxx>` 词级标签。
///
/// 首个人声标签之前的文本作为行内前奏；最后一个词没有结束标签时，
/// 先给它一个很小的兜底时长，前端还会依据下一行时间修正整行结束时间。
fn parse_enhanced_words(remaining: &str, line_start: f64) -> (String, Vec<LrcWord>) {
    let mut clean = String::new();
    let mut words = Vec::new();
    let mut cursor = 0usize;
    // 第一个词标签之前若有文本，把它作为从行首开始的前缀。
    let mut current_start: Option<f64> = Some(line_start);
    let mut pending_text = String::new();
    let mut has_word_tag = false;

    while cursor < remaining.len() {
        let Some(open_rel) = remaining[cursor..].find('<') else {
            let tail = &remaining[cursor..];
            clean.push_str(tail);
            if current_start.is_some() {
                pending_text.push_str(tail);
            }
            break;
        };
        let open = cursor + open_rel;
        let before = &remaining[cursor..open];
        clean.push_str(before);
        if current_start.is_some() {
            pending_text.push_str(before);
        }

        let Some(close_rel) = remaining[open + 1..].find('>') else {
            let tail = &remaining[open..];
            clean.push_str(tail);
            if current_start.is_some() {
                pending_text.push_str(tail);
            }
            break;
        };
        let close = open + 1 + close_rel;
        let tag = &remaining[open + 1..close];

        if let Some(start) = parse_lrc_timestamp(tag) {
            has_word_tag = true;
            if let Some(previous_start) = current_start.take() {
                let text = pending_text.trim().to_string();
                if !text.is_empty() {
                    words.push(LrcWord {
                        text,
                        start_secs: previous_start,
                        end_secs: start.max(previous_start),
                    });
                }
            }
            current_start = Some(start);
            pending_text.clear();
        } else {
            // 非时间戳尖括号按普通歌词保留，避免误删文本。
            clean.push_str(&remaining[open..=close]);
            if current_start.is_some() {
                pending_text.push_str(&remaining[open..=close]);
            }
        }
        cursor = close + 1;
    }

    if let Some(start) = current_start {
        let text = pending_text.trim().to_string();
        if !text.is_empty() {
            words.push(LrcWord {
                text,
                start_secs: start,
                end_secs: start + 0.25,
            });
        }
    }

    let clean = clean.trim().to_string();
    if !has_word_tag {
        return (clean, Vec::new());
    }
    let has_valid_words = words.iter().any(|w| !w.text.is_empty());
    if !has_valid_words {
        return (clean, Vec::new());
    }

    // 部分增强 LRC 以 <00:00.00> 开头但没有实际词内容；过滤越界到上一行之前的标签。
    let words = words.into_iter()
        .filter(|w| w.end_secs >= line_start && w.start_secs >= 0.0)
        .map(|mut w| {
            w.start_secs = w.start_secs.max(line_start);
            w.end_secs = w.end_secs.max(w.start_secs);
            w
        })
        .collect();
    (clean, words)
}

/// 解析 LRC 时间戳 [mm:ss.xx] 或 [mm:ss.xx-N]（网易云格式）
fn parse_lrc_timestamp(ts: &str) -> Option<f64> {
    let ts = ts.trim();
    // 处理网易云后缀：去掉末尾的 -N（如 "00:00.00-1" → "00:00.00"）
    let ts = if let Some(pos) = ts.find('-') {
        &ts[..pos]
    } else {
        ts
    };
    if let Some((min_str, rest)) = ts.split_once(':') {
        let minutes: f64 = min_str.parse().ok()?;
        let seconds: f64 = rest.parse().ok()?;
        Some(minutes * 60.0 + seconds)
    } else {
        ts.parse::<f64>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic() {
        let lrc = "[00:01.50]第一行歌词\n[00:05.00]第二行歌词\n";
        let data = LrcData::parse(lrc);
        assert_eq!(data.lines.len(), 2);
        assert!((data.lines[0].time_secs - 1.5).abs() < 0.01);
        assert_eq!(data.lines[0].text, "第一行歌词");
        assert!((data.lines[1].time_secs - 5.0).abs() < 0.01);
        assert_eq!(data.lines[1].text, "第二行歌词");
    }

    #[test]
    fn test_parse_multi_timestamp() {
        let lrc = "[00:01.00][00:05.00]重复歌词\n";
        let data = LrcData::parse(lrc);
        assert_eq!(data.lines.len(), 2);
        assert_eq!(data.lines[0].text, "重复歌词");
        assert_eq!(data.lines[1].text, "重复歌词");
    }

    #[test]
    fn test_find_line() {
        let lrc = "[00:01.00]第一行\n[00:03.00]第二行\n[00:05.00]第三行\n";
        let data = LrcData::parse(lrc);
        assert_eq!(data.find_line_at(0.5), (-1, 0));
        assert_eq!(data.find_line_at(1.0), (0, 1));
        assert_eq!(data.find_line_at(2.0), (0, 1));
        assert_eq!(data.find_line_at(3.0), (1, 2));
        assert_eq!(data.find_line_at(4.0), (1, 2));
        assert_eq!(data.find_line_at(5.0), (2, -1));
        assert_eq!(data.find_line_at(10.0), (2, -1));
    }

    #[test]
    fn test_parse_enhanced_word_timestamps() {
        let lrc = "[00:01.00]<00:01.00>你<00:01.50>好<00:02.00>世界<00:03.00>\n";
        let data = LrcData::parse(lrc);
        assert_eq!(data.lines.len(), 1);
        assert_eq!(data.lines[0].text, "你好世界");
        assert_eq!(data.lines[0].words.len(), 3);
        assert_eq!(data.lines[0].words[0].text, "你");
        assert!((data.lines[0].words[0].start_secs - 1.0).abs() < 0.001);
        assert!((data.lines[0].words[0].end_secs - 1.5).abs() < 0.001);
        assert_eq!(data.lines[0].words[2].text, "世界");
    }

    #[test]
    fn test_plain_lrc_has_no_words() {
        let data = LrcData::parse("[00:01.00]普通歌词\n");
        assert!(data.lines[0].words.is_empty());
        assert_eq!(data.lines[0].text, "普通歌词");
    }

    #[test]
    fn test_roundtrip() {
        let lrc = "[00:01.50]hello world\n[00:03.00]foo bar\n";
        let data = LrcData::parse(lrc);
        let text = data.to_lrc_text();
        let data2 = LrcData::parse(&text);
        assert_eq!(data.lines.len(), data2.lines.len());
        for (a, b) in data.lines.iter().zip(data2.lines.iter()) {
            assert!((a.time_secs - b.time_secs).abs() < 0.01);
            assert_eq!(a.text, b.text);
        }
    }
}
