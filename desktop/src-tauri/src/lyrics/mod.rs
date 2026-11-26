pub mod karaoke;
pub mod lrc;
pub mod matcher;
pub mod netease;
pub mod qqmusic;

use crate::lyrics::matcher::pick_best_candidate;
use crate::lyrics::netease::NeteaseProvider;
use crate::lyrics::qqmusic::QqMusicProvider;
use crate::protocol::{PlaybackSnapshot, SourceApp};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LyricWord {
    pub start_ms: u64,
    pub duration_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: u64,
    #[serde(default)]
    pub end_ms: Option<u64>,
    pub text: String,
    pub translation: Option<String>,
    #[serde(default)]
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricsStatus {
    Idle,
    Loading,
    Found,
    NotFound,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsPayload {
    pub track_key: String,
    pub matched_source: Option<SourceApp>,
    pub matched_title: Option<String>,
    pub matched_artist: Option<String>,
    pub lines: Vec<LyricLine>,
    pub has_translation: bool,
    #[serde(default)]
    pub is_word_by_word: bool,
    pub status: LyricsStatus,
    pub error: Option<String>,
}

impl LyricsPayload {
    pub fn idle() -> Self {
        Self {
            track_key: String::new(),
            matched_source: None,
            matched_title: None,
            matched_artist: None,
            lines: Vec::new(),
            has_translation: false,
            is_word_by_word: false,
            status: LyricsStatus::Idle,
            error: None,
        }
    }

    pub fn loading(track_key: String) -> Self {
        Self {
            track_key,
            matched_source: None,
            matched_title: None,
            matched_artist: None,
            lines: Vec::new(),
            has_translation: false,
            is_word_by_word: false,
            status: LyricsStatus::Loading,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchCandidate {
    pub id: String,
    pub numeric_id: Option<u64>,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: u64,
    pub source: SourceApp,
}

#[derive(Debug, Clone)]
pub struct RawLyrics {
    pub lines: Vec<LyricLine>,
    pub has_translation: bool,
    pub is_word_by_word: bool,
}

pub trait LyricsProvider: Send + Sync {
    fn source(&self) -> SourceApp;
    fn search<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SearchCandidate>, String>> + Send + 'a>>;
    fn fetch_lyrics<'a>(
        &'a self,
        candidate: &'a SearchCandidate,
    ) -> Pin<Box<dyn Future<Output = Result<RawLyrics, String>> + Send + 'a>>;
}

const MAX_MEMORY_CACHE_ENTRIES: usize = 300;

#[derive(Default)]
struct MemoryLyricsCache {
    entries: HashMap<String, LyricsPayload>,
    order: VecDeque<String>,
}

impl MemoryLyricsCache {
    fn get(&self, key: &str) -> Option<LyricsPayload> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: String, payload: LyricsPayload) {
        if let Some(existing) = self.entries.get_mut(&key) {
            *existing = payload;
            return;
        }
        while self.entries.len() >= MAX_MEMORY_CACHE_ENTRIES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, payload);
    }
}

pub struct LyricsService {
    qq: Arc<QqMusicProvider>,
    netease: Arc<NeteaseProvider>,
    cache: RwLock<MemoryLyricsCache>,
}

impl Default for LyricsService {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsService {
    /// Creates an in-memory-only lyrics service with no local disk cache.
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            qq: Arc::new(QqMusicProvider::new(client.clone())),
            netease: Arc::new(NeteaseProvider::new(client)),
            cache: RwLock::new(MemoryLyricsCache::default()),
        }
    }

    pub async fn resolve_for_playback(&self, snap: &PlaybackSnapshot) -> LyricsPayload {
        let track_key = snap.track_key();
        if snap.title.trim().is_empty() {
            return LyricsPayload {
                track_key,
                matched_source: None,
                matched_title: None,
                matched_artist: None,
                lines: Vec::new(),
                has_translation: false,
                is_word_by_word: false,
                status: LyricsStatus::NotFound,
                error: Some("empty title".to_string()),
            };
        }

        if let Some(cached) = self.cache.read().await.get(&track_key) {
            info!("Lyrics memory cache hit for {track_key}");
            return cached;
        }

        let providers: Vec<Arc<dyn LyricsProvider>> = match snap.normalized_source() {
            SourceApp::Netease => vec![self.netease.clone(), self.qq.clone()],
            _ => vec![self.qq.clone(), self.netease.clone()],
        };

        let mut last_error: Option<String> = None;

        for provider in providers {
            match provider.search(&snap.title, &snap.artist).await {
                Ok(candidates) => {
                    if let Some(best) =
                        pick_best_candidate(&snap.title, &snap.artist, snap.duration_ms, &candidates)
                    {
                        match provider.fetch_lyrics(best).await {
                            Ok(raw) if !raw.lines.is_empty() => {
                                let payload = LyricsPayload {
                                    track_key: track_key.clone(),
                                    matched_source: Some(provider.source()),
                                    matched_title: Some(best.title.clone()),
                                    matched_artist: Some(best.artists.join(" / ")),
                                    lines: raw.lines,
                                    has_translation: raw.has_translation,
                                    is_word_by_word: raw.is_word_by_word,
                                    status: LyricsStatus::Found,
                                    error: None,
                                };
                                self.store_cache(track_key, payload.clone()).await;
                                return payload;
                            }
                            Ok(_) => {
                                info!(
                                    "Provider {:?} returned empty timed lyrics for '{}'",
                                    provider.source(),
                                    best.title
                                );
                            }
                            Err(err) => {
                                warn!("Provider {:?} lyric fetch error: {err}", provider.source());
                                last_error = Some(err);
                            }
                        }
                    }
                }
                Err(err) => {
                    warn!("Provider {:?} search error: {err}", provider.source());
                    last_error = Some(err);
                }
            }
        }

        LyricsPayload {
            track_key,
            matched_source: None,
            matched_title: None,
            matched_artist: None,
            lines: Vec::new(),
            has_translation: false,
            is_word_by_word: false,
            status: if last_error.is_some() {
                LyricsStatus::Error
            } else {
                LyricsStatus::NotFound
            },
            error: last_error,
        }
    }

    async fn store_cache(&self, key: String, payload: LyricsPayload) {
        self.cache.write().await.insert(key, payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_payload(track_key: &str) -> LyricsPayload {
        LyricsPayload {
            track_key: track_key.to_string(),
            matched_source: Some(SourceApp::QqMusic),
            matched_title: Some(track_key.to_string()),
            matched_artist: Some("Tester".to_string()),
            lines: Vec::new(),
            has_translation: false,
            is_word_by_word: false,
            status: LyricsStatus::Found,
            error: None,
        }
    }

    #[test]
    fn memory_cache_hits_and_updates_without_growing_order() {
        let mut cache = MemoryLyricsCache::default();
        cache.insert("k1".to_string(), sample_payload("v1"));
        cache.insert("k1".to_string(), sample_payload("v2"));

        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.order.len(), 1);
        assert_eq!(
            cache.get("k1").and_then(|p| p.matched_title).as_deref(),
            Some("v2")
        );
    }

    #[test]
    fn memory_cache_evicts_oldest_when_at_capacity() {
        let mut cache = MemoryLyricsCache::default();
        for i in 0..=MAX_MEMORY_CACHE_ENTRIES {
            let key = format!("track-{i}");
            cache.insert(key.clone(), sample_payload(&key));
        }

        assert_eq!(cache.entries.len(), MAX_MEMORY_CACHE_ENTRIES);
        assert!(cache.get("track-0").is_none());
        assert!(cache.get("track-1").is_some());
        assert!(cache
            .get(&format!("track-{MAX_MEMORY_CACHE_ENTRIES}"))
            .is_some());
    }
}
