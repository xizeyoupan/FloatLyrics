use crate::lyrics::lrc::{attach_translations, decode_html_entities};
use crate::lyrics::{LyricLine, LyricWord};
use regex::Regex;
use std::sync::OnceLock;

fn line_prefix_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(\d+),(\d+)\](.*)$").expect("valid karaoke line regex"))
}

fn qrc_word_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([^(\r\n]+?)\((\d+),(\d+)\)").expect("valid QRC word regex"))
}

fn yrc_word_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\((\d+),(\d+),\d+\)([^(\r\n]*)").expect("valid YRC word regex")
    })
}

fn qrc_xml_content_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)LyricContent\s*=\s*"([^"]*)""#).expect("valid QRC XML regex")
    })
}

fn is_hex_payload(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.len() >= 16
        && trimmed.len() % 2 == 0
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn decrypt_qrc_payload(hex_or_plain: &str) -> Result<String, String> {
    let trimmed = hex_or_plain.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if !is_hex_payload(trimmed) {
        return Ok(trimmed.to_string());
    }
    let decrypted = amll_lyric::eqrc::decrypt_qrc_hex(trimmed);
    if decrypted.trim().is_empty() {
        Err("QRC decryption returned empty text".to_string())
    } else {
        Ok(decrypted)
    }
}

pub fn extract_qrc_lyric_content(xml_or_text: &str) -> String {
    if let Some(caps) = qrc_xml_content_regex().captures(xml_or_text) {
        decode_html_entities(&caps[1])
    } else {
        decode_html_entities(xml_or_text)
    }
}

pub fn parse_qrc_with_translation(
    qrc_text: &str,
    translation_lrc: Option<&str>,
) -> Vec<LyricLine> {
    let content = extract_qrc_lyric_content(qrc_text);
    let line_re = line_prefix_regex();
    let word_re = qrc_word_regex();

    let mut lines = Vec::new();
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(caps) = line_re.captures(trimmed) else {
            continue;
        };
        let start_ms = caps[1].parse::<u64>().unwrap_or(0);
        let duration_ms = caps[2].parse::<u64>().unwrap_or(0);
        let body = &caps[3];

        let mut words = Vec::new();
        let mut full_text = String::new();
        for wcap in word_re.captures_iter(body) {
            let word_text = decode_html_entities(&wcap[1]);
            let w_start = wcap[2].parse::<u64>().unwrap_or(start_ms);
            let w_dur = wcap[3].parse::<u64>().unwrap_or(0);
            if word_text.is_empty() {
                continue;
            }
            full_text.push_str(&word_text);
            words.push(LyricWord {
                start_ms: w_start,
                duration_ms: w_dur,
                text: word_text,
            });
        }

        if full_text.trim().is_empty() {
            continue;
        }

        lines.push(LyricLine {
            time_ms: start_ms,
            end_ms: Some(start_ms + duration_ms),
            text: full_text,
            translation: None,
            words,
        });
    }

    lines.sort_by_key(|l| l.time_ms);
    attach_translations(&mut lines, translation_lrc);
    lines
}

pub fn parse_yrc_with_translation(
    yrc_text: &str,
    translation_lrc: Option<&str>,
) -> Vec<LyricLine> {
    let line_re = line_prefix_regex();
    let word_re = yrc_word_regex();

    let mut lines = Vec::new();
    for raw_line in yrc_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('{') {
            continue;
        }
        let Some(caps) = line_re.captures(trimmed) else {
            continue;
        };
        let start_ms = caps[1].parse::<u64>().unwrap_or(0);
        let duration_ms = caps[2].parse::<u64>().unwrap_or(0);
        let body = &caps[3];

        let mut words = Vec::new();
        let mut full_text = String::new();
        for wcap in word_re.captures_iter(body) {
            let w_start = wcap[1].parse::<u64>().unwrap_or(start_ms);
            let w_dur = wcap[2].parse::<u64>().unwrap_or(0);
            let word_text = wcap[3].to_string();
            if word_text.is_empty() {
                continue;
            }
            full_text.push_str(&word_text);
            words.push(LyricWord {
                start_ms: w_start,
                duration_ms: w_dur,
                text: word_text,
            });
        }

        if full_text.trim().is_empty() {
            continue;
        }

        lines.push(LyricLine {
            time_ms: start_ms,
            end_ms: Some(start_ms + duration_ms),
            text: full_text,
            translation: None,
            words,
        });
    }

    lines.sort_by_key(|l| l.time_ms);
    attach_translations(&mut lines, translation_lrc);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qrc_xml_with_word_timings_and_translation() {
        let qrc_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<QrcInfos>
  <LyricInfo LyricCount="1">
    <Lyric_1 LyricType="1" LyricContent="[ti:Test]&#10;[4540,4540]故(4540,1513)事(6053,1513)里(7566,1514)&#10;[10000,2000]Don&apos;t (10000,1000)go(11000,1000)"/>
  </LyricInfo>
</QrcInfos>"#;
        let trans = "[00:04.55]In the story\n[00:10.00]//";
        let lines = parse_qrc_with_translation(qrc_xml, Some(trans));

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, 4540);
        assert_eq!(lines[0].end_ms, Some(9080));
        assert_eq!(lines[0].text, "故事里");
        assert_eq!(lines[0].translation.as_deref(), Some("In the story"));
        assert_eq!(lines[0].words.len(), 3);
        assert_eq!(lines[0].words[1].text, "事");
        assert_eq!(lines[0].words[1].start_ms, 6053);
        assert_eq!(lines[0].words[1].duration_ms, 1513);

        assert_eq!(lines[1].text, "Don't go");
        assert_eq!(lines[1].translation, None);
    }

    #[test]
    fn parses_yrc_with_json_credits_and_translation() {
        let yrc = r#"{"t":0,"c":[{"tx":"作词: Test"}]}
[190871,1984](190871,361,0)For (191232,172,0)the (191404,376,0)first (191780,1075,0)time."#;
        let trans = "[03:10.87]第一次。";
        let lines = parse_yrc_with_translation(yrc, Some(trans));

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time_ms, 190_871);
        assert_eq!(lines[0].end_ms, Some(192_855));
        assert_eq!(lines[0].text, "For the first time.");
        assert_eq!(lines[0].translation.as_deref(), Some("第一次。"));
        assert_eq!(lines[0].words.len(), 4);
        assert_eq!(lines[0].words[0].text, "For ");
        assert_eq!(lines[0].words[0].duration_ms, 361);
    }
}
