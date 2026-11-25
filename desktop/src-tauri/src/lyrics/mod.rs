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
use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::path::PathBuf;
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

pub struct LyricsService {
    qq: Arc<QqMusicProvider>,
    netease: Arc<NeteaseProvider>,
    cache: RwLock<HashMap<String, LyricsPayload>>,
    cache_path: PathBuf,
}

impl LyricsService {
    pub fn new(cache_path: PathBuf) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let disk_cache: HashMap<String, LyricsPayload> = fs::read_to_string(&cache_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        Self {
            qq: Arc::new(QqMusicProvider::new(client.clone())),
            netease: Arc::new(NeteaseProvider::new(client)),
            cache: RwLock::new(disk_cache),
            cache_path,
        }
    }

    pub async fn resolve_for_playback(&self, snap: &PlaybackSnapshot) -> LyricsPayload {
        let track_key = snap.track_key();
        let cache_key = format!("v5|{track_key}");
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

        if let Some(cached) = self.cache.read().await.get(&cache_key).cloned() {
            info!("Lyrics cache hit for {track_key}");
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
                                self.store_cache(cache_key, payload.clone()).await;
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
        let snapshot = {
            let mut guard = self.cache.write().await;
            if guard.len() > 300 {
                guard.clear();
            }
            guard.insert(key, payload);
            guard.clone()
        };

        if let Some(parent) = self.cache_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&snapshot) {
            let _ = fs::write(&self.cache_path, json);
        }
    }
}
