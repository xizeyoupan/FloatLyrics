use crate::lyrics::karaoke::{decrypt_qrc_payload, parse_qrc_with_translation};
use crate::lyrics::lrc::{decode_html_entities, merge_lrc_with_translation};
use crate::lyrics::{LyricsProvider, RawLyrics, SearchCandidate};
use crate::protocol::SourceApp;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use tracing::{debug, info};

pub struct QqMusicProvider {
    client: reqwest::Client,
}

impl QqMusicProvider {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    fn primary_artist(artist: &str) -> &str {
        artist
            .split(&['/', ',', '、', '&', ';', '，'][..])
            .map(|s| s.trim())
            .find(|s| !s.is_empty())
            .unwrap_or("")
    }

    async fn search_smartbox(&self, query: &str) -> Result<Vec<SearchCandidate>, String> {
        let resp: Value = self
            .client
            .get("https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg")
            .query(&[("key", query), ("format", "json")])
            .header("Referer", "https://y.qq.com/")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .send()
            .await
            .map_err(|e| format!("QQ smartbox request failed: {e}"))?
            .json()
            .await
            .map_err(|e| format!("QQ smartbox parse failed: {e}"))?;

        let list = resp
            .pointer("/data/song/itemlist")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut candidates = Vec::with_capacity(list.len());
        for item in list {
            let mid = item
                .get("mid")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            if mid.is_empty() {
                continue;
            }
            let numeric_id = item.get("id").and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            });
            let song_title = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let artists = item
                .get("singer")
                .and_then(|v| v.as_str())
                .map(|raw| {
                    raw.split(&['/', ',', '、'][..])
                        .map(|s| decode_html_entities(s.trim()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();

            candidates.push(SearchCandidate {
                id: mid,
                numeric_id,
                title: decode_html_entities(&song_title),
                artists,
                album: String::new(),
                duration_ms: 0,
                source: SourceApp::QqMusic,
            });
        }

        debug!("QQ Music smartbox found {} candidates for '{query}'", candidates.len());
        Ok(candidates)
    }

    async fn search_musicu(&self, query: &str) -> Result<Vec<SearchCandidate>, String> {
        let payload = json!({
            "comm": {
                "ct": "19",
                "cv": "1859",
                "uin": "0"
            },
            "req": {
                "method": "DoSearchForQQMusicDesktop",
                "module": "music.search.SearchCgiService",
                "param": {
                    "grp": 1,
                    "num_per_page": 10,
                    "page_num": 1,
                    "query": query,
                    "search_type": 0
                }
            }
        });

        let resp: Value = self
            .client
            .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
            .header("Referer", "https://y.qq.com/")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("QQ search request failed: {e}"))?
            .json()
            .await
            .map_err(|e| format!("QQ search parse failed: {e}"))?;

        let list = resp
            .pointer("/req/data/body/song/list")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut candidates = Vec::with_capacity(list.len());
        for item in list {
            let mid = item
                .get("mid")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            if mid.is_empty() {
                continue;
            }
            let numeric_id = item.get("id").and_then(|v| v.as_u64());
            let song_title = item
                .get("name")
                .or_else(|| item.get("title"))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let artists = item
                .get("singer")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| s.get("name").and_then(|n| n.as_str()).map(|x| x.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let album = item
                .pointer("/album/name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let interval_sec = item.get("interval").and_then(|v| v.as_u64()).unwrap_or(0);

            candidates.push(SearchCandidate {
                id: mid,
                numeric_id,
                title: decode_html_entities(&song_title),
                artists,
                album: decode_html_entities(&album),
                duration_ms: interval_sec * 1000,
                source: SourceApp::QqMusic,
            });
        }

        debug!("QQ Music musicu found {} candidates for '{query}'", candidates.len());
        Ok(candidates)
    }

    async fn search_impl(
        &self,
        title: &str,
        artist: &str,
    ) -> Result<Vec<SearchCandidate>, String> {
        let trimmed_title = title.trim();
        let primary_artist = Self::primary_artist(artist);
        let query = if primary_artist.is_empty() {
            trimmed_title.to_string()
        } else {
            format!("{trimmed_title} {primary_artist}")
        };

        let mut candidates = self.search_musicu(&query).await?;
        if candidates.is_empty() && !primary_artist.is_empty() {
            candidates = self.search_musicu(trimmed_title).await.unwrap_or_default();
        }
        if candidates.is_empty() {
            candidates = self.search_smartbox(&query).await.unwrap_or_default();
            if candidates.is_empty() && !primary_artist.is_empty() {
                candidates = self.search_smartbox(trimmed_title).await.unwrap_or_default();
            }
        }

        debug!("QQ Music search found {} candidates for '{query}'", candidates.len());
        Ok(candidates)
    }

    async fn fetch_qrc_lyrics(&self, candidate: &SearchCandidate) -> Result<RawLyrics, String> {
        let mut param = serde_json::Map::new();
        if let Some(song_id) = candidate.numeric_id {
            param.insert("songID".to_string(), json!(song_id));
        }
        param.insert("songMID".to_string(), json!(candidate.id));
        param.insert("crypt".to_string(), json!(1));
        param.insert("qrc".to_string(), json!(1));
        param.insert("roma".to_string(), json!(0));
        param.insert("trans".to_string(), json!(1));
        param.insert("lrc_t".to_string(), json!(0));
        if candidate.duration_ms > 0 {
            param.insert("interval".to_string(), json!(candidate.duration_ms / 1000));
        }

        let payload = json!({
            "comm": {
                "cv": 4747474,
                "ct": 24,
                "format": "json",
                "inCharset": "utf-8",
                "outCharset": "utf-8",
                "notice": 0,
                "platform": "yqq.json",
                "needNewCode": 1,
                "uin": ""
            },
            "req_1": {
                "module": "music.musichallSong.PlayLyricInfo",
                "method": "GetPlayLyricInfo",
                "param": Value::Object(param)
            }
        });

        let resp: Value = self
            .client
            .post("https://u.y.qq.com/cgi-bin/musicu.fcg")
            .header("Referer", "https://y.qq.com/")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("QQ QRC request failed: {e}"))?
            .json()
            .await
            .map_err(|e| format!("QQ QRC parse failed: {e}"))?;

        let lyric_field = resp
            .pointer("/req_1/data/lyric")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if lyric_field.trim().is_empty() {
            return Err("QQ QRC response contained no lyric".to_string());
        }

        let trans_field = resp
            .pointer("/req_1/data/trans")
            .and_then(|v| v.as_str())
            .unwrap_or_default();

        let decrypted_lyric = decrypt_qrc_payload(lyric_field)?;
        let decrypted_trans = if trans_field.trim().is_empty() {
            None
        } else {
            decrypt_qrc_payload(trans_field).ok()
        };

        let qrc_lines = parse_qrc_with_translation(&decrypted_lyric, decrypted_trans.as_deref());
        if qrc_lines.iter().any(|l| !l.words.is_empty()) {
            let has_translation = qrc_lines.iter().any(|l| l.translation.is_some());
            info!(
                "Fetched QQ QRC word-by-word lyrics for '{}' ({} lines)",
                candidate.title,
                qrc_lines.len()
            );
            return Ok(RawLyrics {
                lines: qrc_lines,
                has_translation,
                is_word_by_word: true,
            });
        }

        // If PlayLyricInfo returned LRC instead of QRC, parse it as LRC
        let lrc_lines = merge_lrc_with_translation(&decrypted_lyric, decrypted_trans.as_deref());
        let has_translation = lrc_lines.iter().any(|l| l.translation.is_some());
        Ok(RawLyrics {
            lines: lrc_lines,
            has_translation,
            is_word_by_word: false,
        })
    }

    async fn fetch_lrc_lyrics(&self, song_mid: &str) -> Result<RawLyrics, String> {
        let resp: Value = self
            .client
            .get("https://i.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg")
            .query(&[
                ("songmid", song_mid),
                ("format", "json"),
                ("nobase64", "0"),
                ("g_tk", "5381"),
            ])
            .header("Referer", "https://y.qq.com/")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .send()
            .await
            .map_err(|e| format!("QQ lyric request failed: {e}"))?
            .json()
            .await
            .map_err(|e| format!("QQ lyric parse failed: {e}"))?;

        let lyric_b64 = resp
            .get("lyric")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let trans_b64 = resp
            .get("trans")
            .and_then(|v| v.as_str())
            .unwrap_or_default();

        let lyric_raw = decode_b64_utf8(lyric_b64)?;
        let trans_raw = if trans_b64.is_empty() {
            None
        } else {
            decode_b64_utf8(trans_b64).ok()
        };

        let lines = merge_lrc_with_translation(&lyric_raw, trans_raw.as_deref());
        let has_translation = lines.iter().any(|l| l.translation.is_some());

        Ok(RawLyrics {
            lines,
            has_translation,
            is_word_by_word: false,
        })
    }

    async fn fetch_lyrics_impl(&self, candidate: &SearchCandidate) -> Result<RawLyrics, String> {
        if let Ok(qrc) = self.fetch_qrc_lyrics(candidate).await {
            if !qrc.lines.is_empty() {
                return Ok(qrc);
            }
        }
        self.fetch_lrc_lyrics(&candidate.id).await
    }
}

fn decode_b64_utf8(encoded: &str) -> Result<String, String> {
    if encoded.trim().is_empty() {
        return Ok(String::new());
    }
    let bytes = STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("base64 decode failed: {e}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(decode_html_entities(&text))
}

impl LyricsProvider for QqMusicProvider {
    fn source(&self) -> SourceApp {
        SourceApp::QqMusic
    }

    fn search<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SearchCandidate>, String>> + Send + 'a>> {
        Box::pin(self.search_impl(title, artist))
    }

    fn fetch_lyrics<'a>(
        &'a self,
        candidate: &'a SearchCandidate,
    ) -> Pin<Box<dyn Future<Output = Result<RawLyrics, String>> + Send + 'a>> {
        Box::pin(self.fetch_lyrics_impl(candidate))
    }
}
