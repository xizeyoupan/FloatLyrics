use crate::lyrics::LyricLine;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLrcLine {
    pub time_ms: u64,
    pub text: String,
}

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]").expect("valid LRC regex")
    })
}

fn offset_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\[\s*offset\s*:\s*([+-]?\d+)\s*\]").expect("valid offset regex")
    })
}

pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut s = input
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&#10;", "\n")
        .replace("&#13;", "\r")
        .replace("&amp;", "&");

    // Decode numeric decimal entities like &#12345;
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    let re = NUM_RE.get_or_init(|| Regex::new(r"&#(\d+);").expect("valid numeric entity regex"));
    s = re
        .replace_all(&s, |caps: &regex::Captures<'_>| {
            caps[1]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned();
    s
}

pub fn parse_lrc(raw: &str) -> Vec<ParsedLrcLine> {
    let mut offset_ms: i64 = 0;
    for line in raw.lines() {
        if let Some(caps) = offset_regex().captures(line) {
            if let Ok(val) = caps[1].parse::<i64>() {
                offset_ms = val;
            }
        }
    }

    let mut parsed = Vec::new();
    let re = tag_regex();

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut timestamps = Vec::new();
        let mut last_match_end = 0;

        for mat in re.find_iter(trimmed) {
            // Only collect contiguous/leading timestamp tags or all timestamp tags in line
            if let Some(caps) = re.captures(mat.as_str()) {
                let mins = caps[1].parse::<i64>().unwrap_or(0);
                let secs = caps[2].parse::<i64>().unwrap_or(0);
                let frac_ms = match caps.get(3).map(|m| m.as_str()) {
                    Some(frac) if frac.len() == 1 => frac.parse::<i64>().unwrap_or(0) * 100,
                    Some(frac) if frac.len() == 2 => frac.parse::<i64>().unwrap_or(0) * 10,
                    Some(frac) => frac[..frac.len().min(3)].parse::<i64>().unwrap_or(0),
                    None => 0,
                };
                let total_ms = mins * 60_000 + secs * 1_000 + frac_ms - offset_ms;
                timestamps.push(total_ms.max(0) as u64);
                last_match_end = mat.end();
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        // Remove any remaining timestamp tags inside text and trim
        let text_raw = if last_match_end <= trimmed.len() {
            re.replace_all(&trimmed[last_match_end..], "").into_owned()
        } else {
            String::new()
        };
        let text = text_raw.trim().to_string();

        for ts in timestamps {
            parsed.push(ParsedLrcLine {
                time_ms: ts,
                text: text.clone(),
            });
        }
    }

    parsed.sort_by_key(|l| l.time_ms);

    // Deduplicate identical timestamps by keeping the non-empty line or merging
    let mut deduped: Vec<ParsedLrcLine> = Vec::with_capacity(parsed.len());
    for item in parsed {
        if let Some(prev) = deduped.last_mut() {
            if prev.time_ms == item.time_ms {
                if prev.text.is_empty() && !item.text.is_empty() {
                    prev.text = item.text;
                }
                continue;
            }
        }
        deduped.push(item);
    }

    // Drop trailing/completely empty lines unless surrounded? Keep instrumental breaks empty only if needed,
    // but remove leading empty metadata noise.
    deduped
        .into_iter()
        .filter(|l| !l.text.is_empty())
        .collect()
}

fn is_placeholder_translation(text: &str) -> bool {
    let t = text.trim();
    t.is_empty() || t == "//" || t == "／" || t == "-"
}

pub fn attach_translations(lines: &mut [LyricLine], translation_raw: Option<&str>) {
    let translations: Vec<ParsedLrcLine> = translation_raw
        .map(parse_lrc)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| !is_placeholder_translation(&t.text))
        .collect();

    if translations.is_empty() || lines.is_empty() {
        return;
    }

    const TOLERANCE_MS: u64 = 250;
    let mut t_idx = 0usize;

    for line in lines.iter_mut() {
        while t_idx + 1 < translations.len()
            && translations[t_idx].time_ms + TOLERANCE_MS < line.time_ms
        {
            t_idx += 1;
        }

        let mut best_match: Option<&str> = None;
        let mut best_diff = u64::MAX;

        for offset in 0..=2 {
            if let Some(cand) = translations.get(t_idx + offset) {
                let diff = cand.time_ms.abs_diff(line.time_ms);
                if diff <= TOLERANCE_MS && diff < best_diff {
                    best_diff = diff;
                    best_match = Some(cand.text.as_str());
                }
            }
        }

        line.translation = best_match.map(|s| s.to_string());
    }
}

pub fn merge_lrc_with_translation(
    original_raw: &str,
    translation_raw: Option<&str>,
) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = parse_lrc(original_raw)
        .into_iter()
        .map(|o| LyricLine {
            time_ms: o.time_ms,
            end_ms: None,
            text: o.text,
            translation: None,
            words: Vec::new(),
        })
        .collect();
    attach_translations(&mut lines, translation_raw);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_various_timestamp_formats_and_multi_tags() {
        let lrc = "\
[ti:Test Song]
[offset:100]
[00:01.50]Line one
[00:05.250][00:15.1]Repeated chorus
[00:10:20]Colon millis
";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].time_ms, 1400);
        assert_eq!(lines[0].text, "Line one");
        assert_eq!(lines[1].time_ms, 5150);
        assert_eq!(lines[1].text, "Repeated chorus");
        assert_eq!(lines[2].time_ms, 10100);
        assert_eq!(lines[2].text, "Colon millis");
        assert_eq!(lines[3].time_ms, 15000);
        assert_eq!(lines[3].text, "Repeated chorus");
    }

    #[test]
    fn merges_translation_and_filters_qq_placeholders() {
        let orig = "[00:01.00]Hello\n[00:04.00]World\n[00:08.00]Instrumental";
        let trans = "[00:01.12]你好\n[00:04.00]//\n[00:08.05]   ";
        let merged = merge_lrc_with_translation(orig, Some(trans));
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].translation.as_deref(), Some("你好"));
        assert_eq!(merged[1].translation, None);
        assert_eq!(merged[2].translation, None);
    }

    #[test]
    fn decodes_html_entities() {
        assert_eq!(
            decode_html_entities("Don&apos;t &amp; &quot;Go&quot; &#39;Now&#39;"),
            "Don't & \"Go\" 'Now'"
        );
    }
}
