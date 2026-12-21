use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceApp {
    #[serde(rename = "qqmusic")]
    QqMusic,
    #[serde(rename = "netease")]
    Netease,
    #[serde(other)]
    Other,
}

impl SourceApp {
    pub fn from_package_name(package_name: &str) -> Self {
        let lower = package_name.trim().to_ascii_lowercase();
        if lower == "com.tencent.qqmusic" || lower.contains("qqmusic") {
            Self::QqMusic
        } else if lower == "com.netease.cloudmusic" || lower.contains("netease") {
            Self::Netease
        } else {
            Self::Other
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::QqMusic => "qqmusic",
            Self::Netease => "netease",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        #[serde(default = "default_protocol_version")]
        protocol_version: u32,
        #[serde(default)]
        device_name: String,
        #[serde(default)]
        app_version: String,
    },
    Playback(PlaybackSnapshot),
    Cleared,
    Ping {
        #[serde(default)]
        ts: u64,
    },
}

fn default_protocol_version() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    Seek,
    SeekAndPlay,
    SetVolume,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Pong { ts: u64 },
    Ack {
        matched_source: Option<SourceApp>,
        has_lyrics: bool,
        has_translation: bool,
    },
    Control {
        action: ControlAction,
        #[serde(skip_serializing_if = "Option::is_none")]
        position_ms: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        volume: Option<u32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    pub source: SourceApp,
    #[serde(default)]
    pub package_name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default = "default_speed")]
    pub playback_speed: f32,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub volume: Option<u32>,
    #[serde(default)]
    pub max_volume: Option<u32>,
    #[serde(default)]
    pub sent_at_ms: u64,
}

fn default_speed() -> f32 {
    1.0
}

impl PlaybackSnapshot {
    pub fn normalized_source(&self) -> SourceApp {
        if self.source != SourceApp::Other {
            self.source
        } else if !self.package_name.is_empty() {
            SourceApp::from_package_name(&self.package_name)
        } else {
            SourceApp::Other
        }
    }

    pub fn track_key(&self) -> String {
        let source = self.normalized_source().as_str();
        let title = self.title.trim().to_lowercase();
        let artist = self.artist.trim().to_lowercase();
        let duration_bucket = (self.duration_ms + 500) / 1000;
        format!("{source}|{title}|{artist}|{duration_bucket}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackStateEvent {
    pub source: SourceApp,
    pub package_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub playback_speed: f32,
    pub is_playing: bool,
    pub volume: Option<u32>,
    pub max_volume: Option<u32>,
    pub received_at_ms: u64,
}

impl From<PlaybackSnapshot> for PlaybackStateEvent {
    fn from(snap: PlaybackSnapshot) -> Self {
        let source = snap.normalized_source();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            source,
            package_name: snap.package_name,
            title: snap.title,
            artist: snap.artist,
            album: snap.album,
            duration_ms: snap.duration_ms,
            position_ms: snap.position_ms,
            playback_speed: if snap.playback_speed > 0.0 {
                snap.playback_speed
            } else {
                1.0
            },
            is_playing: snap.is_playing,
            volume: snap.volume,
            max_volume: snap.max_volume,
            received_at_ms: now_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionStatus {
    pub listening_port: u16,
    pub local_ips: Vec<String>,
    pub connected_clients: usize,
    pub last_device_name: Option<String>,
    pub ws_running: bool,
    pub mdns_running: bool,
    pub mdns_service_name: Option<String>,
    pub bt_running: bool,
    pub bt_service_uuid: String,
    pub bt_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_client_playback_message() {
        let raw = r#"{
            "type": "playback",
            "source": "qqmusic",
            "package_name": "com.tencent.qqmusic",
            "title": "晴天",
            "artist": "周杰伦",
            "album": "叶惠美",
            "duration_ms": 269000,
            "position_ms": 42150,
            "playback_speed": 1.0,
            "is_playing": true,
            "sent_at_ms": 1732534800000
        }"#;
        let msg: ClientMessage = serde_json::from_str(raw).expect("valid playback JSON");
        match msg {
            ClientMessage::Playback(p) => {
                assert_eq!(p.source, SourceApp::QqMusic);
                assert_eq!(p.title, "晴天");
                assert_eq!(p.artist, "周杰伦");
                assert_eq!(p.duration_ms, 269000);
                assert!(p.is_playing);
                assert_eq!(p.volume, None);
                assert_eq!(p.max_volume, None);
            }
            _ => panic!("expected Playback variant"),
        }

        let raw_with_volume = r#"{
            "type": "playback",
            "source": "netease",
            "title": "Lemon",
            "artist": "米津玄師",
            "duration_ms": 255000,
            "position_ms": 12000,
            "is_playing": false,
            "volume": 9,
            "max_volume": 15
        }"#;
        let msg_vol: ClientMessage =
            serde_json::from_str(raw_with_volume).expect("valid playback JSON with volume");
        match msg_vol {
            ClientMessage::Playback(p) => {
                assert_eq!(p.volume, Some(9));
                assert_eq!(p.max_volume, Some(15));
            }
            _ => panic!("expected Playback variant"),
        }
    }

    #[test]
    fn maps_package_names_to_source_app() {
        assert_eq!(
            SourceApp::from_package_name("com.tencent.qqmusic"),
            SourceApp::QqMusic
        );
        assert_eq!(
            SourceApp::from_package_name("com.netease.cloudmusic"),
            SourceApp::Netease
        );
        assert_eq!(
            SourceApp::from_package_name("com.spotify.music"),
            SourceApp::Other
        );
    }

    #[test]
    fn serializes_server_ack_and_pong() {
        let pong = serde_json::to_string(&ServerMessage::Pong { ts: 12345 }).unwrap();
        assert!(pong.contains(r#""type":"pong""#));
        let ack = serde_json::to_string(&ServerMessage::Ack {
            matched_source: Some(SourceApp::Netease),
            has_lyrics: true,
            has_translation: false,
        })
        .unwrap();
        assert!(ack.contains(r#""type":"ack""#));
        assert!(ack.contains(r#""matched_source":"netease""#));

        let seek = serde_json::to_string(&ServerMessage::Control {
            action: ControlAction::Seek,
            position_ms: Some(42_500),
            volume: None,
        })
        .unwrap();
        assert!(seek.contains(r#""type":"control""#));
        assert!(seek.contains(r#""action":"seek""#));
        assert!(seek.contains(r#""position_ms":42500"#));
        assert!(!seek.contains("volume"));

        let seek_play = serde_json::to_string(&ServerMessage::Control {
            action: ControlAction::SeekAndPlay,
            position_ms: Some(15_000),
            volume: None,
        })
        .unwrap();
        assert!(seek_play.contains(r#""action":"seek_and_play""#));
        assert!(seek_play.contains(r#""position_ms":15000"#));

        let set_vol = serde_json::to_string(&ServerMessage::Control {
            action: ControlAction::SetVolume,
            position_ms: None,
            volume: Some(10),
        })
        .unwrap();
        assert!(set_vol.contains(r#""action":"set_volume""#));
        assert!(set_vol.contains(r#""volume":10"#));
        assert!(!set_vol.contains("position_ms"));

        let next = serde_json::to_string(&ServerMessage::Control {
            action: ControlAction::Next,
            position_ms: None,
            volume: None,
        })
        .unwrap();
        assert!(next.contains(r#""action":"next""#));
        assert!(!next.contains("position_ms"));
        assert!(!next.contains("volume"));
    }
}
