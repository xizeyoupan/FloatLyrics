use crate::lyrics::SearchCandidate;
use regex::Regex;
use std::sync::OnceLock;

fn paren_noise_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)[\(\[（【]\s*(feat\.?|ft\.?|live|ver\.?|version|remix|instrumental|伴奏|纯音乐)[^)\]）】]*[\)\]）】]")
            .expect("valid paren regex")
    })
}

fn instrumental_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(instrumental|off\s*vocal|karaoke|伴奏|纯音乐|オルゴール|inst\.?\b|カラオケ)")
            .expect("valid instrumental regex")
    })
}

fn cover_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(\bcover\b|翻唱|翻自)")
            .expect("valid cover regex")
    })
}

pub fn normalize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '’' | '‘' => '\'',
            '“' | '”' => '"',
            '·' | '•' => ' ',
            _ => ch,
        };
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn strip_noise(input: &str) -> String {
    let normalized = normalize_text(input);
    let stripped = paren_noise_regex().replace_all(&normalized, " ");
    stripped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn matching_close_bracket(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '（' => Some('）'),
        '【' => Some('】'),
        '《' => Some('》'),
        '「' => Some('」'),
        '『' => Some('』'),
        _ => None,
    }
}

/// Strips matched bracketed subtitles (including nested pairs such as
/// `(ゲーム「School Days」EDテーマ)` or `(《日在校园》游戏片尾曲)`)
/// while keeping original casing/characters intact for search queries.
pub fn strip_search_title(input: &str) -> String {
    let trimmed = input.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();

    for (idx, &ch) in chars.iter().enumerate() {
        if let Some(expected_close) = matching_close_bracket(ch) {
            stack.push((expected_close, idx));
        } else if let Some(pos) = stack.iter().rposition(|&(close, _)| close == ch) {
            let (_, start) = stack[pos];
            stack.truncate(pos);
            if stack.is_empty() {
                spans.push((start, idx));
            }
        }
    }

    if spans.is_empty() {
        return trimmed.to_string();
    }

    let mut out = String::with_capacity(trimmed.len());
    let mut span_idx = 0usize;
    for (idx, &ch) in chars.iter().enumerate() {
        while span_idx < spans.len() && idx > spans[span_idx].1 {
            span_idx += 1;
        }
        if span_idx < spans.len() && idx >= spans[span_idx].0 && idx <= spans[span_idx].1 {
            if idx == spans[span_idx].0 {
                out.push(' ');
            }
            continue;
        }
        out.push(ch);
    }

    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        trimmed.to_string()
    } else {
        collapsed
    }
}

pub fn strip_all_brackets(input: &str) -> String {
    let stripped = strip_search_title(input);
    let normalized = normalize_text(&stripped);
    if normalized.is_empty() {
        normalize_text(input)
    } else {
        normalized
    }
}

fn split_artists(input: &str) -> Vec<String> {
    normalize_text(input)
        .split(&['/', ',', '&', '、', ';'][..])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn score_candidate(
    query_title: &str,
    query_artist: &str,
    query_album: &str,
    query_duration_ms: u64,
    candidate: &SearchCandidate,
) -> i64 {
    let q_title_exact = normalize_text(query_title);
    let q_title_clean = strip_noise(query_title);
    let q_title_base = strip_all_brackets(query_title);
    let c_title_exact = normalize_text(&candidate.title);
    let c_title_clean = strip_noise(&candidate.title);
    let c_title_base = strip_all_brackets(&candidate.title);

    if q_title_exact.is_empty() || c_title_exact.is_empty() {
        return i64::MIN / 2;
    }

    let mut score: i64 = 0;

    // Title similarity
    if c_title_exact == q_title_exact {
        score += 120;
    } else if !q_title_clean.is_empty() && c_title_clean == q_title_clean {
        score += 95;
    } else if !q_title_base.is_empty() && c_title_base == q_title_base {
        score += 85;
    } else if c_title_clean.contains(&q_title_clean)
        || q_title_clean.contains(&c_title_clean)
        || (!q_title_base.is_empty()
            && !c_title_base.is_empty()
            && (c_title_base.contains(&q_title_base) || q_title_base.contains(&c_title_base)))
    {
        score += 65;
    } else {
        score -= 40;
    }

    // Penalize instrumental / music-box / cover versions unless requested in query
    if !instrumental_regex().is_match(&q_title_exact)
        && instrumental_regex().is_match(&c_title_exact)
    {
        score -= 70;
    }
    if !cover_regex().is_match(&q_title_exact) && cover_regex().is_match(&c_title_exact) {
        score -= 45;
    }

    // Album match bonus (helps disambiguate localized artist names and album editions)
    let q_album = strip_all_brackets(query_album);
    let c_album = strip_all_brackets(&candidate.album);
    let album_matched = !q_album.is_empty()
        && !c_album.is_empty()
        && (c_album == q_album || c_album.contains(&q_album) || q_album.contains(&c_album));
    if album_matched {
        score += 40;
    }

    // Artist overlap
    let q_artists = split_artists(query_artist);
    let c_artists: Vec<String> = candidate
        .artists
        .iter()
        .flat_map(|a| split_artists(a))
        .collect();

    if !q_artists.is_empty() && !c_artists.is_empty() {
        let mut matched_count = 0;
        for qa in &q_artists {
            if c_artists
                .iter()
                .any(|ca| ca == qa || ca.contains(qa) || qa.contains(ca))
            {
                matched_count += 1;
            }
        }
        if matched_count > 0 {
            score += 50 + (matched_count as i64 - 1) * 10;
        } else if album_matched {
            // Allow localized artist spelling (e.g. 伊藤加奈子 vs いとうかなこ) when album matches
            score -= 25;
        } else {
            // Strongly reject wrong-artist songs so fallback providers can find the real track
            score -= 100;
        }
    }

    // Duration tolerance (filters out Live / DJ / Remix mismatches)
    if query_duration_ms > 0 && candidate.duration_ms > 0 {
        let diff = query_duration_ms.abs_diff(candidate.duration_ms);
        if diff <= 1500 {
            score += 60;
        } else if diff <= 3000 {
            score += 45;
        } else if diff <= 6000 {
            score += 15;
        } else if diff <= 12000 {
            score -= 25;
        } else {
            score -= 90;
        }
    }

    score
}

pub fn rank_candidates<'a>(
    query_title: &str,
    query_artist: &str,
    query_album: &str,
    query_duration_ms: u64,
    candidates: &'a [SearchCandidate],
) -> Vec<&'a SearchCandidate> {
    let mut scored: Vec<(i64, usize, &'a SearchCandidate)> = candidates
        .iter()
        .enumerate()
        .map(|(idx, c)| {
            (
                score_candidate(query_title, query_artist, query_album, query_duration_ms, c),
                idx,
                c,
            )
        })
        .filter(|(score, _, _)| *score >= 40)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, cand)| cand).collect()
}

pub fn pick_best_candidate<'a>(
    query_title: &str,
    query_artist: &str,
    query_duration_ms: u64,
    candidates: &'a [SearchCandidate],
) -> Option<&'a SearchCandidate> {
    rank_candidates(query_title, query_artist, "", query_duration_ms, candidates)
        .into_iter()
        .next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SourceApp;

    fn cand(id: &str, title: &str, artists: &[&str], duration_ms: u64) -> SearchCandidate {
        SearchCandidate {
            id: id.to_string(),
            numeric_id: None,
            title: title.to_string(),
            artists: artists.iter().map(|s| s.to_string()).collect(),
            album: String::new(),
            duration_ms,
            source: SourceApp::QqMusic,
        }
    }

    #[test]
    fn prefers_studio_version_matching_duration_over_live_version() {
        let live = cand("1", "晴天 (Live)", &["周杰伦"], 315_000);
        let studio = cand("2", "晴天", &["周杰伦"], 269_000);
        let candidates = [live, studio];
        let picked = pick_best_candidate("晴天", "周杰伦", 269_000, &candidates)
            .expect("should pick studio");
        assert_eq!(picked.id, "2");
    }

    #[test]
    fn matches_multi_artist_and_full_width_title() {
        let c1 = cand("1", "Lemon", &["米津玄師"], 255_800);
        let c2 = cand("2", "Lemon (Cover)", &["Someone"], 255_000);
        let candidates = [c2, c1];
        let picked = pick_best_candidate("Ｌｅｍｏｎ", "米津玄師", 256_000, &candidates)
            .expect("should match exact artist");
        assert_eq!(picked.id, "1");
    }

    #[test]
    fn rejects_unrelated_candidates() {
        let wrong = cand("1", "Completely Different Song", &["Other"], 180_000);
        assert!(pick_best_candidate("晴天", "周杰伦", 269_000, &[wrong]).is_none());
    }

    #[test]
    fn strips_japanese_game_subtitle_and_matches_original_over_music_box() {
        let query = "二人のクリスマス (ゲーム「School Days」EDテーマ)";
        assert_eq!(strip_search_title(query), "二人のクリスマス");

        let vocal = cand("002zRKYe0gjh5l", "二人のクリスマス", &["rino"], 325_000);
        let localized = cand(
            "localized",
            "二人のクリスマス (《日在校园》游戏片尾曲)",
            &["rino"],
            325_000,
        );
        let orgel = cand(
            "orgel",
            "二人のクリスマス (オルゴール Ver.)",
            &["rino"],
            322_000,
        );
        let other_artist = cand("other", "二人のクリスマス", &["momoko"], 192_000);

        let candidates = [other_artist, orgel, vocal];
        let picked = pick_best_candidate(query, "rino", 325_000, &candidates)
            .expect("should match vocal version");
        assert_eq!(picked.id, "002zRKYe0gjh5l");

        let localized_candidates = [localized];
        let picked_localized = pick_best_candidate(query, "rino", 0, &localized_candidates)
            .expect("should match localized bracket subtitle");
        assert_eq!(picked_localized.id, "localized");

        // Wrong-artist songs (even with matching duration or base title) must be rejected
        // so fallback providers can find the true artist's track.
        let wrong_niho = cand("3463334436", "君と二人のクリスマス", &["Niho"], 324_840);
        let wrong_momoko = cand("2131972076", "二人のクリスマス", &["momoko"], 192_160);
        let wrong_candidates = [wrong_niho, wrong_momoko];
        assert!(pick_best_candidate(query, "rino", 325_000, &wrong_candidates).is_none());
        assert!(pick_best_candidate(query, "rino", 0, &wrong_candidates).is_none());
    }
}
