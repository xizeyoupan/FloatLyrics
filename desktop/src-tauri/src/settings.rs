use serde::{Deserialize, Serialize};
#[cfg(windows)]
use winreg::enums::HKEY_CURRENT_USER;
#[cfg(windows)]
use winreg::RegKey;

#[cfg(windows)]
const SETTINGS_REG_SUBKEY: &str = "Software\\FloatLyrics";
#[cfg(windows)]
const SETTINGS_REG_VALUE: &str = "settings";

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
    #[serde(default)]
    pub persist_to_registry: bool,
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
            persist_to_registry: false,
            window_x: None,
            window_y: None,
            window_width: None,
            window_height: None,
        }
    }
}

impl AppSettings {
    /// Clamps numeric fields and normalizes enum strings for in-memory use.
    pub fn sanitized(mut self) -> Self {
        self.font_size = self.font_size.clamp(16, 64);
        self.translation_font_size = self.translation_font_size.clamp(12, 40);
        self.opacity = self.opacity.clamp(0.2, 1.0);
        self.overlay_bg_opacity = self.overlay_bg_opacity.clamp(0.0, 0.95);
        self.lyric_offset_ms = self.lyric_offset_ms.clamp(-10_000, 10_000);
        self.theme_mode = match self.theme_mode.as_str() {
            "light" => "light".to_string(),
            "dark" => "dark".to_string(),
            _ => "system".to_string(),
        };
        self
    }
}

trait SettingsBackend {
    fn read_raw(&self) -> Option<String>;
    fn write_raw(&self, raw: &str) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

fn load_settings_with<B: SettingsBackend>(backend: &B) -> AppSettings {
    let Some(raw) = backend.read_raw() else {
        return AppSettings::default();
    };
    serde_json::from_str::<AppSettings>(&raw)
        .unwrap_or_default()
        .sanitized()
}

fn save_settings_with<B: SettingsBackend>(
    backend: &B,
    settings: &AppSettings,
) -> Result<(), String> {
    let json = serde_json::to_string(settings)
        .map_err(|e| format!("serialize settings failed: {e}"))?;
    backend.write_raw(&json)
}

#[cfg(windows)]
struct RegistrySettingsBackend {
    subkey: &'static str,
}

#[cfg(windows)]
impl SettingsBackend for RegistrySettingsBackend {
    fn read_raw(&self) -> Option<String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = hkcu.open_subkey(self.subkey).ok()?;
        key.get_value::<String, _>(SETTINGS_REG_VALUE).ok()
    }

    fn write_raw(&self, raw: &str) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(self.subkey)
            .map_err(|e| format!("open/create registry key failed: {e}"))?;
        key.set_value(SETTINGS_REG_VALUE, &raw)
            .map_err(|e| format!("write registry value failed: {e}"))
    }

    fn clear(&self) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        match hkcu.delete_subkey_all(self.subkey) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("delete registry key failed: {err}")),
        }
    }
}

#[cfg(not(windows))]
struct NoopSettingsBackend;

#[cfg(not(windows))]
impl SettingsBackend for NoopSettingsBackend {
    fn read_raw(&self) -> Option<String> {
        None
    }

    fn write_raw(&self, _raw: &str) -> Result<(), String> {
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Loads settings from `HKCU\Software\FloatLyrics` without touching the filesystem.
pub fn load_settings() -> AppSettings {
    #[cfg(windows)]
    {
        load_settings_with(&RegistrySettingsBackend {
            subkey: SETTINGS_REG_SUBKEY,
        })
    }
    #[cfg(not(windows))]
    {
        load_settings_with(&NoopSettingsBackend)
    }
}

/// Saves settings to `HKCU\Software\FloatLyrics` without touching the filesystem.
pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    #[cfg(windows)]
    {
        save_settings_with(
            &RegistrySettingsBackend {
                subkey: SETTINGS_REG_SUBKEY,
            },
            settings,
        )
    }
    #[cfg(not(windows))]
    {
        save_settings_with(&NoopSettingsBackend, settings)
    }
}

/// Removes persisted settings from `HKCU\Software\FloatLyrics` when registry persistence is disabled.
pub fn clear_settings() -> Result<(), String> {
    #[cfg(windows)]
    {
        RegistrySettingsBackend {
            subkey: SETTINGS_REG_SUBKEY,
        }
        .clear()
    }
    #[cfg(not(windows))]
    {
        NoopSettingsBackend.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct MockSettingsBackend {
        stored: RefCell<Option<String>>,
    }

    impl SettingsBackend for MockSettingsBackend {
        fn read_raw(&self) -> Option<String> {
            self.stored.borrow().clone()
        }

        fn write_raw(&self, raw: &str) -> Result<(), String> {
            *self.stored.borrow_mut() = Some(raw.to_string());
            Ok(())
        }

        fn clear(&self) -> Result<(), String> {
            *self.stored.borrow_mut() = None;
            Ok(())
        }
    }

    #[test]
    fn sanitizes_out_of_range_settings_in_memory() {
        let raw = AppSettings {
            font_size: 4,
            translation_font_size: 99,
            opacity: 0.01,
            overlay_bg_opacity: 2.0,
            lyric_offset_ms: -99_999,
            theme_mode: "invalid".to_string(),
            ..AppSettings::default()
        };

        let sanitized = raw.sanitized();
        assert_eq!(sanitized.font_size, 16);
        assert_eq!(sanitized.translation_font_size, 40);
        assert!((sanitized.opacity - 0.2).abs() < 1e-5);
        assert!((sanitized.overlay_bg_opacity - 0.95).abs() < 1e-5);
        assert_eq!(sanitized.lyric_offset_ms, -10_000);
        assert_eq!(sanitized.theme_mode, "system");
    }

    #[test]
    fn roundtrip_save_and_load_settings_with_backend() {
        let backend = MockSettingsBackend::default();

        let initial = load_settings_with(&backend);
        assert_eq!(initial.ws_port, 27149);
        assert_eq!(initial.font_size, 32);
        assert!(!initial.persist_to_registry);

        let updated = AppSettings {
            font_size: 42,
            opacity: 0.85,
            overlay_bg_color: "#112233".to_string(),
            overlay_bg_opacity: 0.4,
            persist_to_registry: true,
            locked: true,
            lyric_offset_ms: -200,
            ..initial
        };
        save_settings_with(&backend, &updated).expect("save should succeed");

        let reloaded = load_settings_with(&backend);
        assert_eq!(reloaded.font_size, 42);
        assert!((reloaded.opacity - 0.85).abs() < 1e-5);
        assert_eq!(reloaded.overlay_bg_color, "#112233");
        assert!((reloaded.overlay_bg_opacity - 0.4).abs() < 1e-5);
        assert!(reloaded.persist_to_registry);
        assert!(reloaded.locked);
        assert_eq!(reloaded.lyric_offset_ms, -200);

        backend.clear().expect("clear should succeed");
        let after_clear = load_settings_with(&backend);
        assert!(!after_clear.persist_to_registry);
        assert_eq!(after_clear.font_size, 32);

        *backend.stored.borrow_mut() = Some("{corrupted json".to_string());
        let fallback = load_settings_with(&backend);
        assert_eq!(fallback.ws_port, 27149);
        assert_eq!(fallback.font_size, 32);
        assert!(!fallback.persist_to_registry);
    }
}
