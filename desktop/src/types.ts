export type SourceApp = "qqmusic" | "netease" | "other";

export type ControlAction =
  | "play_pause"
  | "play"
  | "pause"
  | "next"
  | "previous"
  | "seek"
  | "seek_and_play"
  | "set_volume";

export interface PlaybackStateEvent {
  source: SourceApp;
  package_name: string;
  title: string;
  artist: string;
  album: string;
  duration_ms: number;
  position_ms: number;
  playback_speed: number;
  is_playing: boolean;
  volume?: number | null;
  max_volume?: number | null;
  received_at_ms: number;
}

export interface LyricWord {
  start_ms: number;
  duration_ms: number;
  text: string;
}

export interface LyricLine {
  time_ms: number;
  end_ms?: number | null;
  text: string;
  translation?: string | null;
  words: LyricWord[];
}

export type LyricsStatus = "idle" | "loading" | "found" | "not_found" | "error";

export interface LyricsPayload {
  track_key: string;
  matched_source: SourceApp | null;
  matched_title: string | null;
  matched_artist: string | null;
  lines: LyricLine[];
  has_translation: boolean;
  is_word_by_word: boolean;
  status: LyricsStatus;
  error?: string | null;
}

export type ThemeMode = "system" | "light" | "dark";

export interface AppSettings {
  ws_port: number;
  font_size: number;
  translation_font_size: number;
  opacity: number;
  show_translation: boolean;
  karaoke_enabled: boolean;
  show_track_info: boolean;
  theme_mode: ThemeMode;
  locked: boolean;
  overlay_visible: boolean;
  lyric_offset_ms: number;
  text_color: string;
  accent_color: string;
  overlay_bg_color: string;
  overlay_bg_opacity: number;
  persist_to_registry: boolean;
  window_x: number | null;
  window_y: number | null;
  window_width: number | null;
  window_height: number | null;
}

export interface ConnectionStatus {
  listening_port: number;
  local_ips: string[];
  connected_clients: number;
  last_device_name: string | null;
  ws_running: boolean;
  mdns_running: boolean;
  mdns_service_name: string | null;
  bt_running: boolean;
  bt_service_uuid: string;
  bt_error: string | null;
}

export interface QrConnectInfo {
  host: string;
  port: number;
  payload: string;
  svg: string;
}

export interface InitialStatePayload {
  settings: AppSettings;
  playback: PlaybackStateEvent | null;
  lyrics: LyricsPayload;
  connection: ConnectionStatus;
}
