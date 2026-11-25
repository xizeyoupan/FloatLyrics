use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub ws_port: u16,
    pub font_size: u32,
    pub translation_font_size: u32,
    pub opacity: f32,
    pub show_translation: bool,
    #[serde(default = "default_true")]
    pub karaoke_enabled: bool,
    #[serde(default = "default_true")]
    pub show_track_info: bool,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    pub locked: bool,
    pub overlay_visible: bool,
    pub lyric_offset_ms: i64,
    pub text_color: String,
    pub accent_color: String,
    #[serde(default = "default_overlay_bg_color")]
    pub overlay_bg_color: String,
    #[serde(default)]
    pub overlay_bg_opacity: f32,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub window_width: Option<u32>,
    pub window_height: Option<u32>,
}

fn default_true() -> bool {
    true
}

fn default_theme_mode() -> String {
    "system".to_string()
}

fn default_overlay_bg_color() -> String {
    "#0F172A".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ws_port: 27149,
            font_size: 32,
            translation_font_size: 20,
            opacity: 0.95,
            show_translation: true,
            karaoke_enabled: true,
            show_track_info: true,
            theme_mode: default_theme_mode(),
            locked: false,
            overlay_visible: true,
            lyric_offset_ms: 0,
            text_color: "#FFFFFF".to_string(),
            accent_color: "#38BDF8".to_string(),
            overlay_bg_color: default_overlay_bg_color(),
            overlay_bg_opacity: 0.0,
            window_x: None,
            window_y: None,
            window_width: None,
            window_height: None,
        }
    }
}

pub fn load_settings(path: &Path) -> AppSettings {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
        Err(_) => AppSettings::default(),
    }
}

pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create settings dir failed: {e}"))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("serialize settings failed: {e}"))?;
    fs::write(path, json).map_err(|e| format!("write settings failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_save_and_load_settings() {
        let path = std::env::temp_dir().join("lyrics_hover_test_settings.json");
        let _ = fs::remove_file(&path);

        let initial = load_settings(&path);
        assert_eq!(initial.ws_port, 27149);
        assert_eq!(initial.font_size, 32);

        let updated = AppSettings {
            font_size: 40,
            opacity: 0.8,
            locked: true,
            lyric_offset_ms: -200,
            ..initial
        };
        save_settings(&path, &updated).expect("save should succeed");

        let reloaded = load_settings(&path);
        assert_eq!(reloaded.font_size, 40);
        assert!((reloaded.opacity - 0.8).abs() < 1e-5);
        assert!(reloaded.locked);
        assert_eq!(reloaded.lyric_offset_ms, -200);

        let _ = fs::remove_file(&path);
    }
}
