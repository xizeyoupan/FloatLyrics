use crate::lyrics::karaoke::parse_yrc_with_translation;
use crate::lyrics::lrc::merge_lrc_with_translation;
use crate::lyrics::{LyricsProvider, RawLyrics, SearchCandidate};
use crate::protocol::SourceApp;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use tracing::{debug, info};

pub struct NeteaseProvider {
    client: reqwest::Client,
}

impl NeteaseProvider {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    fn parse_song_candidate(song: &Value) -> Option<SearchCandidate> {
        let id_num = song.get("id").and_then(|v| v.as_u64())?;
        let song_title = song
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();

        let artists = song
            .get("ar")
            .or_else(|| song.get("artists"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()).map(|x| x.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let album = song
            .pointer("/al/name")
            .or_else(|| song.pointer("/album/name"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();

        let duration_ms = song
            .get("dt")
            .or_else(|| song.get("duration"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        Some(SearchCandidate {
            id: id_num.to_string(),
            numeric_id: Some(id_num),
            title: song_title,
            artists,
            album,
            duration_ms,
            source: SourceApp::Netease,
        })
    }

    async fn search_by_album_impl(&self, album: &str) -> Result<Vec<SearchCandidate>, String> {
        let query = album.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }

        let resp: Value = self
            .client
            .post("https://music.163.com/api/cloudsearch/pc")
            .header("Referer", "https://music.163.com/")
            .header("Origin", "https://music.163.com")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .form(&[
                ("s", query),
                ("type", "10"),
                ("limit", "3"),
                ("offset", "0"),
            ])
            .send()
            .await
            .map_err(|e| format!("NetEase album search failed: {e}"))?
            .json()
            .await
            .map_err(|e| format!("NetEase album search parse failed: {e}"))?;

        let albums = resp
            .pointer("/result/albums")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut candidates = Vec::new();
        for al in albums.into_iter().take(2) {
            let Some(album_id) = al.get("id").and_then(|v| v.as_u64()) else {
                continue;
            };
            let album_url = format!("https://music.163.com/api/v1/album/{album_id}");
            let Ok(res) = self
                .client
                .get(&album_url)
                .header("Referer", "https://music.163.com/")
                .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
                .send()
                .await
            else {
                continue;
            };
            let Ok(album_resp) = res.json::<Value>().await else {
                continue;
            };
            let album_name = album_resp
                .pointer("/album/name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let songs = album_resp
                .get("songs")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for song in songs {
                if let Some(mut cand) = Self::parse_song_candidate(&song) {
                    if cand.album.is_empty() {
                        cand.album = album_name.clone();
                    }
                    candidates.push(cand);
                }
            }
        }

        debug!(
            "NetEase album fallback found {} candidates for '{query}'",
            candidates.len()
        );
        Ok(candidates)
    }

    async fn search_impl(
        &self,
        title: &str,
        artist: &str,
    ) -> Result<Vec<SearchCandidate>, String> {
        let query = if artist.trim().is_empty() {
            title.trim().to_string()
        } else {
            format!("{} {}", title.trim(), artist.trim())
        };

        let cloudsearch_res = self
            .client
            .post("https://music.163.com/api/cloudsearch/pc")
            .header("Referer", "https://music.163.com/")
            .header("Origin", "https://music.163.com")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .form(&[
                ("s", query.as_str()),
                ("type", "1"),
                ("limit", "10"),
                ("offset", "0"),
                ("total", "true"),
            ])
            .send()
            .await;

        let resp: Value = match cloudsearch_res {
            Ok(r) if r.status().is_success() => r
                .json()
                .await
                .map_err(|e| format!("NetEase cloudsearch parse failed: {e}"))?,
            _ => self
                .client
                .get("https://music.163.com/api/search/get/web")
                .query(&[
                    ("s", query.as_str()),
                    ("type", "1"),
                    ("limit", "10"),
                    ("offset", "0"),
                ])
                .header("Referer", "https://music.163.com/")
                .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
                .send()
                .await
                .map_err(|e| format!("NetEase search fallback request failed: {e}"))?
                .json()
                .await
                .map_err(|e| format!("NetEase search fallback parse failed: {e}"))?,
        };

        let songs = resp
            .pointer("/result/songs")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let candidates: Vec<SearchCandidate> = songs
            .iter()
            .filter_map(Self::parse_song_candidate)
            .collect();

        debug!("NetEase search found {} candidates for '{query}'", candidates.len());
        Ok(candidates)
    }

    async fn fetch_lyrics_impl(&self, candidate: &SearchCandidate) -> Result<RawLyrics, String> {
        let song_id = candidate.id.as_str();
        let v1_res = self
            .client
            .post("https://interface.music.163.com/api/song/lyric/v1")
            .header("Referer", "https://music.163.com/")
            .header("Origin", "https://music.163.com")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .form(&[
                ("id", song_id),
                ("cp", "false"),
                ("tv", "0"),
                ("lv", "0"),
                ("rv", "0"),
                ("kv", "0"),
                ("yv", "0"),
                ("ytv", "0"),
                ("yrv", "0"),
            ])
            .send()
            .await;

        let resp: Value = match v1_res {
            Ok(r) if r.status().is_success() => r
                .json()
                .await
                .map_err(|e| format!("NetEase v1 lyric parse failed: {e}"))?,
            _ => self
                .client
                .get("https://music.163.com/api/song/lyric")
                .query(&[
                    ("id", song_id),
                    ("lv", "-1"),
                    ("tv", "-1"),
                    ("kv", "-1"),
                    ("yv", "-1"),
                    ("ytv", "-1"),
                    ("os", "pc"),
                ])
                .header("Referer", "https://music.163.com/")
                .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
                .send()
                .await
                .map_err(|e| format!("NetEase lyric request failed: {e}"))?
                .json()
                .await
                .map_err(|e| format!("NetEase lyric parse failed: {e}"))?,
        };

        let tlyric_raw = resp
            .pointer("/ytlrc/lyric")
            .or_else(|| resp.pointer("/tlyric/lyric"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());

        if let Some(yrc_raw) = resp
            .pointer("/yrc/lyric")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            let yrc_lines = parse_yrc_with_translation(yrc_raw, tlyric_raw);
            if yrc_lines.iter().any(|l| !l.words.is_empty()) {
                let has_translation = yrc_lines.iter().any(|l| l.translation.is_some());
                info!(
                    "Fetched NetEase YRC word-by-word lyrics for '{}' ({} lines)",
                    candidate.title,
                    yrc_lines.len()
                );
                return Ok(RawLyrics {
                    lines: yrc_lines,
                    has_translation,
                    is_word_by_word: true,
                });
            }
        }

        let lrc_raw = resp
            .pointer("/lrc/lyric")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let fallback_tlyric = resp
            .pointer("/tlyric/lyric")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());

        let lines = merge_lrc_with_translation(lrc_raw, fallback_tlyric);
        let has_translation = lines.iter().any(|l| l.translation.is_some());

        Ok(RawLyrics {
            lines,
            has_translation,
            is_word_by_word: false,
        })
    }
}

impl LyricsProvider for NeteaseProvider {
    fn source(&self) -> SourceApp {
        SourceApp::Netease
    }

    fn search<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SearchCandidate>, String>> + Send + 'a>> {
        Box::pin(self.search_impl(title, artist))
    }

    fn search_by_album<'a>(
        &'a self,
        album: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SearchCandidate>, String>> + Send + 'a>> {
        Box::pin(self.search_by_album_impl(album))
    }

    fn fetch_lyrics<'a>(
        &'a self,
        candidate: &'a SearchCandidate,
    ) -> Pin<Box<dyn Future<Output = Result<RawLyrics, String>> + Send + 'a>> {
        Box::pin(self.fetch_lyrics_impl(candidate))
    }
}
