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
    query_duration_ms: u64,
    candidate: &SearchCandidate,
) -> i64 {
    let q_title_exact = normalize_text(query_title);
    let q_title_clean = strip_noise(query_title);
    let c_title_exact = normalize_text(&candidate.title);
    let c_title_clean = strip_noise(&candidate.title);

    if q_title_exact.is_empty() || c_title_exact.is_empty() {
        return i64::MIN / 2;
    }

    let mut score: i64 = 0;

    // Title similarity
    if c_title_exact == q_title_exact {
        score += 120;
    } else if !q_title_clean.is_empty() && c_title_clean == q_title_clean {
        score += 95;
    } else if c_title_clean.contains(&q_title_clean) || q_title_clean.contains(&c_title_clean) {
        score += 65;
    } else {
        score -= 40;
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
        } else {
            score -= 35;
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

pub fn pick_best_candidate<'a>(
    query_title: &str,
    query_artist: &str,
    query_duration_ms: u64,
    candidates: &'a [SearchCandidate],
) -> Option<&'a SearchCandidate> {
    candidates
        .iter()
        .map(|c| {
            (
                score_candidate(query_title, query_artist, query_duration_ms, c),
                c,
            )
        })
        .filter(|(score, _)| *score >= 40)
        .max_by_key(|(score, _)| *score)
        .map(|(_, cand)| cand)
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
}
