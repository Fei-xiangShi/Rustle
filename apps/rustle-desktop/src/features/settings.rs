//! Application settings persistence
//!
//! Handles saving and loading user preferences.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use crate::domain::playback::PlayMode;

use super::KeyBindings;
use crate::i18n::{Key, Language, Locale};

/// Close behavior when clicking the X button
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehavior {
    /// Always ask what to do
    #[default]
    Ask,
    /// Close the application
    Exit,
    /// Minimize to system tray
    MinimizeToTray,
}

/// Application settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// What to do when closing the window
    pub close_behavior: CloseBehavior,
    /// Volume level (0.0 to 1.0)
    pub volume: f32,
    /// Play mode (sequential, shuffle, repeat one, repeat all)
    pub play_mode: PlayMode,
    /// Custom keybindings
    pub keybindings: KeyBindings,
    /// Playback settings
    pub playback: PlaybackSettings,
    /// Display and interface settings
    pub display: DisplaySettings,
    /// Lyrics panel settings
    pub lyrics: LyricsSettings,
    /// Storage settings
    pub storage: StorageSettings,
    /// System settings
    pub system: SystemSettings,
    /// Network settings
    #[serde(default)]
    pub network: NetworkSettings,
}

/// Playback-related settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackSettings {
    /// Enable fade in/out when playing/pausing
    pub fade_in_out: bool,
    /// Enable volume normalization
    pub volume_normalization: bool,
    /// Enable equalizer
    pub equalizer_enabled: bool,
    /// Equalizer preset
    #[serde(default)]
    pub equalizer_preset: EqualizerPreset,
    /// Equalizer preset or custom values
    pub equalizer_values: [f32; 10], // 10-band equalizer
    /// Preamp gain in dB (-12 to +12)
    #[serde(default)]
    pub equalizer_preamp: f32,
    /// Spectrum analyzer decay (0.0 = instant, 0.95 = slow)
    #[serde(default = "default_spectrum_decay")]
    pub spectrum_decay: f32,
    /// Spectrum display mode (true = bars, false = line)
    #[serde(default = "default_true")]
    pub spectrum_bars_mode: bool,
    /// Music quality setting (0=128k, 1=192k, 2=320k, 3=SQ, 4=Hi-Res)
    #[serde(default = "default_music_quality")]
    pub music_quality: MusicQuality,
    /// Enable native Automix planning and scheduling. Disabled by default.
    #[serde(default)]
    pub automix_enabled: bool,
    /// Maximum seconds of audio inspected by the offline Automix analyzer.
    #[serde(default = "default_automix_analysis_max_seconds")]
    pub automix_analysis_max_seconds: u32,
}

fn default_music_quality() -> MusicQuality {
    MusicQuality::High // 320k as default
}

fn default_spectrum_decay() -> f32 {
    0.85
}

fn default_true() -> bool {
    true
}

fn default_automix_analysis_max_seconds() -> u32 {
    crate::audio::automix::DEFAULT_ANALYSIS_MAX_SECONDS
}

/// Music quality options for streaming
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MusicQuality {
    /// Standard quality (128kbps)
    Standard,
    /// Higher quality (192kbps)
    Higher,
    /// High quality (320kbps) - default
    #[default]
    High,
    /// Lossless quality (SQ/FLAC ~999kbps)
    Lossless,
    /// Hi-Res quality (~1900kbps)
    HiRes,
    /// NCM HD enhanced sound.
    JvEffect,
    /// NCM immersive surround sound.
    Sky,
    /// Dolby Atmos.
    Dolby,
    /// NCM master quality.
    JyMaster,
}

impl MusicQuality {
    /// Get all quality options
    pub fn all() -> Vec<Self> {
        vec![
            Self::Standard,
            Self::Higher,
            Self::High,
            Self::Lossless,
            Self::HiRes,
            Self::JvEffect,
            Self::Sky,
            Self::Dolby,
            Self::JyMaster,
        ]
    }

    /// Get the API rate value for this quality
    pub fn to_api_rate(self) -> u32 {
        match self {
            Self::Standard => 0, // 128000
            Self::Higher => 1,   // 192000
            Self::High => 2,     // 320000
            Self::Lossless => 3, // 999000 (SQ)
            Self::HiRes => 4,    // 1900000 (Hi-Res)
            Self::JvEffect => 5,
            Self::Sky => 6,
            Self::Dolby => 7,
            Self::JyMaster => 8,
        }
    }

    /// Get display name for this quality
    pub fn display_name(&self, locale: Locale) -> &'static str {
        match self {
            Self::Standard => "128kbps",
            Self::Higher => "192kbps",
            Self::High => "320kbps",
            Self::Lossless => locale.get(Key::Lossless),
            Self::HiRes => "Hi-Res",
            Self::JvEffect => locale.get(Key::JvEffect),
            Self::Sky => locale.get(Key::Sky),
            Self::Dolby => locale.get(Key::Dolby),
            Self::JyMaster => locale.get(Key::JyMaster),
        }
    }

    pub fn from_display_name(value: &str) -> Option<Self> {
        match value {
            "128kbps" | "Standard" => Some(Self::Standard),
            "192kbps" | "Higher" => Some(Self::Higher),
            "320kbps" | "High" | "ExHigh" => Some(Self::High),
            "SQ (无损)" | "Lossless" => Some(Self::Lossless),
            "Hi-Res" | "HiRes" => Some(Self::HiRes),
            "高清臻音" | "JvEffect" | "JyEffect" => Some(Self::JvEffect),
            "沉浸环绕声" | "Sky" => Some(Self::Sky),
            "杜比全景声" | "Dolby" => Some(Self::Dolby),
            "超清母带" | "JyMaster" => Some(Self::JyMaster),
            _ => None,
        }
    }
}

/// Equalizer presets
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EqualizerPreset {
    /// Flat (no adjustment)
    #[default]
    Flat,
    /// Pop music
    Pop,
    /// Rock music
    Rock,
    /// Jazz music
    Jazz,
    /// Classical music
    Classical,
    /// Electronic/Dance music
    Electronic,
    /// Hip-Hop/R&B
    HipHop,
    /// Acoustic/Folk
    Acoustic,
    /// Bass boost
    BassBoost,
    /// Treble boost
    TrebleBoost,
    /// Vocal enhancement
    Vocal,
    /// Custom (user-defined)
    Custom,
}

impl EqualizerPreset {
    /// Get all presets
    pub fn all() -> &'static [EqualizerPreset] {
        &[
            EqualizerPreset::Flat,
            EqualizerPreset::Pop,
            EqualizerPreset::Rock,
            EqualizerPreset::Jazz,
            EqualizerPreset::Classical,
            EqualizerPreset::Electronic,
            EqualizerPreset::HipHop,
            EqualizerPreset::Acoustic,
            EqualizerPreset::BassBoost,
            EqualizerPreset::TrebleBoost,
            EqualizerPreset::Vocal,
            EqualizerPreset::Custom,
        ]
    }

    /// Get display name for the preset
    pub fn display_name(&self, locale: Locale) -> &'static str {
        match self {
            EqualizerPreset::Flat => locale.get(Key::Flat),
            EqualizerPreset::Pop => locale.get(Key::Pop),
            EqualizerPreset::Rock => locale.get(Key::Rock),
            EqualizerPreset::Jazz => locale.get(Key::Jazz),
            EqualizerPreset::Classical => locale.get(Key::Classical),
            EqualizerPreset::Electronic => locale.get(Key::Electronic),
            EqualizerPreset::HipHop => locale.get(Key::HipHop),
            EqualizerPreset::Acoustic => locale.get(Key::Acoustic),
            EqualizerPreset::BassBoost => locale.get(Key::BassBoost),
            EqualizerPreset::TrebleBoost => locale.get(Key::TrebleBoost),
            EqualizerPreset::Vocal => locale.get(Key::Vocal),
            EqualizerPreset::Custom => locale.get(Key::Custom),
        }
    }

    /// Get equalizer values for this preset
    /// Returns [31Hz, 62Hz, 125Hz, 250Hz, 500Hz, 1kHz, 2kHz, 4kHz, 8kHz, 16kHz]
    pub fn values(&self) -> [f32; 10] {
        match self {
            EqualizerPreset::Flat => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            EqualizerPreset::Pop => [-1.0, -1.0, 0.0, 2.0, 4.0, 4.0, 2.0, 0.0, -1.0, -1.0],
            EqualizerPreset::Rock => [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],
            EqualizerPreset::Jazz => [3.0, 2.0, 1.0, 2.0, -2.0, -2.0, 0.0, 1.0, 2.0, 3.0],
            EqualizerPreset::Classical => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -2.0, -3.0, -3.0, -4.0],
            EqualizerPreset::Electronic => [4.0, 3.0, 1.0, 0.0, -2.0, 2.0, 1.0, 2.0, 4.0, 4.0],
            EqualizerPreset::HipHop => [5.0, 4.0, 2.0, 3.0, -1.0, -1.0, 2.0, -1.0, 2.0, 3.0],
            EqualizerPreset::Acoustic => [4.0, 3.0, 2.0, 1.0, 2.0, 2.0, 3.0, 3.0, 3.0, 2.0],
            EqualizerPreset::BassBoost => [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            EqualizerPreset::TrebleBoost => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 4.0, 5.0, 6.0],
            EqualizerPreset::Vocal => [-2.0, -2.0, 0.0, 3.0, 5.0, 5.0, 4.0, 2.0, 0.0, -2.0],
            EqualizerPreset::Custom => [0.0; 10], // Custom uses stored values
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub fn is_dark(self, system: iced::theme::Mode) -> bool {
        match self {
            Self::System => system == iced::theme::Mode::Dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

fn deserialize_theme<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ThemePreference, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StoredTheme {
        Preference(ThemePreference),
        Legacy(bool),
    }

    Ok(match StoredTheme::deserialize(deserializer)? {
        StoredTheme::Preference(theme) => theme,
        StoredTheme::Legacy(true) => ThemePreference::Dark,
        StoredTheme::Legacy(false) => ThemePreference::Light,
    })
}

/// Display and interface settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplaySettings {
    #[serde(default, alias = "dark_mode", deserialize_with = "deserialize_theme")]
    pub theme: ThemePreference,
    /// Application language
    #[serde(default = "default_language")]
    pub language: String,
    /// Power saving mode - disables animations and uses simple rendering
    #[serde(default)]
    pub power_saving_mode: bool,
}

// Lyrics panel settings
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LyricsSettings {
    pub lyrics_font_family: Option<String>,
}

/// Storage settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageSettings {
    /// Maximum cache size in MB
    pub max_cache_mb: u64,
    /// Cache directory path
    pub cache_dir: Option<String>,
    /// Download directory path (None = use system Music folder)
    #[serde(default)]
    pub download_dir: Option<String>,
    /// Download audio quality
    #[serde(default = "default_download_quality")]
    pub download_quality: MusicQuality,
}

fn default_download_quality() -> MusicQuality {
    MusicQuality::High
}

/// System settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSettings {
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub seen_release: Option<String>,
    /// Selected audio output device
    pub audio_output_device: Option<String>,
    /// Audio buffer size in samples
    pub audio_buffer_size: u32,
    /// Enable Discord Rich Presence integration
    #[serde(default = "default_true")]
    pub discord_enabled: bool,
}

/// Proxy type for network settings
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyType {
    /// No proxy
    #[default]
    None,
    /// HTTP proxy
    Http,
    /// HTTPS proxy
    Https,
    /// SOCKS5 proxy
    Socks5,
    /// Use system proxy settings
    System,
}

/// Network settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSettings {
    /// Attach a session-stable domestic IP to NetEase API requests.
    #[serde(default)]
    pub overseas_compatibility: bool,
    /// Proxy type
    pub proxy_type: ProxyType,
    /// Proxy host address
    pub proxy_host: String,
    /// Proxy port
    pub proxy_port: u16,
    /// Proxy username (optional)
    pub proxy_username: Option<String>,
    /// Proxy password (optional)
    pub proxy_password: Option<String>,
}

impl NetworkSettings {
    /// Build proxy URL string from settings
    /// Returns None if proxy is disabled or invalid
    pub fn proxy_url(&self) -> Option<String> {
        match self.proxy_type {
            ProxyType::None => None,
            ProxyType::System => {
                // Try to get system proxy from environment
                std::env::var("HTTP_PROXY")
                    .or_else(|_| std::env::var("http_proxy"))
                    .or_else(|_| std::env::var("HTTPS_PROXY"))
                    .or_else(|_| std::env::var("https_proxy"))
                    .ok()
            }
            ProxyType::Http | ProxyType::Https | ProxyType::Socks5 => {
                if self.proxy_host.is_empty() || self.proxy_port == 0 {
                    return None;
                }

                let scheme = match self.proxy_type {
                    ProxyType::Http => "http",
                    ProxyType::Https => "https",
                    ProxyType::Socks5 => "socks5",
                    _ => unreachable!(),
                };

                // Build URL with optional auth
                let auth = match (&self.proxy_username, &self.proxy_password) {
                    (Some(user), Some(pass)) if !user.is_empty() => {
                        format!("{}:{}@", user, pass)
                    }
                    (Some(user), None) if !user.is_empty() => {
                        format!("{}@", user)
                    }
                    _ => String::new(),
                };

                Some(format!(
                    "{}://{}{}:{}",
                    scheme, auth, self.proxy_host, self.proxy_port
                ))
            }
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_behavior: CloseBehavior::Ask,
            volume: 1.0,
            play_mode: PlayMode::Sequential,
            keybindings: KeyBindings::default(),
            playback: PlaybackSettings::default(),
            display: DisplaySettings::default(),
            lyrics: LyricsSettings::default(),
            storage: StorageSettings::default(),
            system: SystemSettings::default(),
            network: NetworkSettings::default(),
        }
    }
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            fade_in_out: false,
            volume_normalization: false,
            equalizer_enabled: false,
            equalizer_preset: EqualizerPreset::Flat,
            equalizer_values: [0.0; 10], // Flat EQ
            equalizer_preamp: 0.0,
            spectrum_decay: 0.85,
            spectrum_bars_mode: true,
            music_quality: MusicQuality::High, // 320k default
            automix_enabled: false,
            automix_analysis_max_seconds: default_automix_analysis_max_seconds(),
        }
    }
}

fn language_for_locale(locale: Option<&str>) -> Language {
    locale.and_then(Language::from_code).unwrap_or_default()
}

fn default_language() -> String {
    language_for_locale(sys_locale::get_locale().as_deref())
        .code()
        .to_owned()
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            language: default_language(),
            power_saving_mode: false,
        }
    }
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            max_cache_mb: 1024, // 1GB default
            cache_dir: None,
            download_dir: None,
            download_quality: MusicQuality::High,
        }
    }
}

impl StorageSettings {
    /// Get the effective download directory, resolving defaults
    pub fn effective_download_dir(&self) -> PathBuf {
        if let Some(ref dir) = self.download_dir {
            return PathBuf::from(dir);
        }
        // Default: system Music folder / Rustle
        let default_dir = directories::UserDirs::new()
            .and_then(|dirs| dirs.audio_dir().map(|p| p.join("Rustle")))
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|home| PathBuf::from(home).join("Music").join("Rustle"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&default_dir);
        default_dir
    }
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            audio_output_device: None,
            audio_buffer_size: 512,
            discord_enabled: true,
            auto_check_updates: true,
            seen_release: None,
        }
    }
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            overseas_compatibility: false,
            proxy_type: ProxyType::None,
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_username: None,
            proxy_password: None,
        }
    }
}

impl Settings {
    /// Get the settings file path
    pub fn file_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("com", "rustle", "Rustle")
            .map(|dirs| dirs.config_dir().join("settings.json"))
    }

    /// Load settings from file, or return defaults if not found
    pub fn load() -> Self {
        Self::file_path()
            .and_then(|path| Self::load_from_file(&path).ok())
            .unwrap_or_default()
    }

    /// Load settings from a specific file
    pub fn load_from_file(path: &Path) -> Result<Self, SettingsError> {
        let content =
            std::fs::read_to_string(path).map_err(|e| SettingsError::Io(e.to_string()))?;
        serde_json::from_str(&content).map_err(|e| SettingsError::Parse(e.to_string()))
    }

    /// Save settings to the default file
    pub fn save(&self) -> Result<(), SettingsError> {
        if let Some(path) = Self::file_path() {
            self.save_to_file(&path)
        } else {
            Err(SettingsError::Io(
                "Could not determine config directory".to_string(),
            ))
        }
    }

    /// Save settings to a specific file
    pub fn save_to_file(&self, path: &Path) -> Result<(), SettingsError> {
        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SettingsError::Io(e.to_string()))?;
        }

        let content =
            serde_json::to_string_pretty(self).map_err(|e| SettingsError::Parse(e.to_string()))?;
        std::fs::write(path, content).map_err(|e| SettingsError::Io(e.to_string()))?;
        Ok(())
    }
}

/// Errors that can occur with settings
#[derive(Debug, Clone)]
pub enum SettingsError {
    Io(String),
    Parse(String),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingsError::Io(e) => write!(f, "IO error: {}", e),
            SettingsError::Parse(e) => write!(f, "Parse error: {}", e),
        }
    }
}

impl std::error::Error for SettingsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_follows_system_unless_overridden() {
        use iced::theme::Mode;
        let display: DisplaySettings = serde_json::from_str("{}").unwrap();
        assert_eq!(display.theme, DisplaySettings::default().theme);
        assert_eq!(display.theme, ThemePreference::System);
        for mode in [Mode::None, Mode::Light, Mode::Dark] {
            assert_eq!(display.theme.is_dark(mode), mode == Mode::Dark);
            assert!(ThemePreference::Dark.is_dark(mode));
            assert!(!ThemePreference::Light.is_dark(mode));
        }
    }

    #[test]
    fn theme_preserves_legacy_preferences_and_round_trips() {
        for (value, expected) in [
            (true, ThemePreference::Dark),
            (false, ThemePreference::Light),
        ] {
            let display: DisplaySettings =
                serde_json::from_value(serde_json::json!({"dark_mode": value})).unwrap();
            assert_eq!(display.theme, expected);
        }
        for theme in [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
        ] {
            let saved = serde_json::to_value(DisplaySettings {
                theme,
                ..Default::default()
            })
            .unwrap();
            assert!(saved.get("dark_mode").is_none());
            assert_eq!(
                serde_json::from_value::<DisplaySettings>(saved)
                    .unwrap()
                    .theme,
                theme
            );
        }
    }

    #[test]
    fn only_chinese_locales_default_to_chinese() {
        for locale in ["zh", "zh_CN.UTF-8", "zh-Hant-TW", "ZH-hk"] {
            assert_eq!(language_for_locale(Some(locale)), Language::Chinese);
        }
        for locale in [None, Some(""), Some("C"), Some("en-US"), Some("ja_JP")] {
            assert_eq!(language_for_locale(locale), Language::English);
        }
    }

    #[test]
    fn saved_language_takes_precedence_over_system_locale() {
        let mut display = serde_json::to_value(DisplaySettings::default()).unwrap();
        for language in ["en", "zh"] {
            display["language"] = language.into();
            let loaded: DisplaySettings = serde_json::from_value(display.clone()).unwrap();
            assert_eq!(loaded.language, language);
        }
        display.as_object_mut().unwrap().remove("language");
        let loaded: DisplaySettings = serde_json::from_value(display).unwrap();
        assert_eq!(loaded.language, default_language());
    }

    #[test]
    fn update_preferences_migrate_and_round_trip() {
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        let system = old["system"].as_object_mut().unwrap();
        system.remove("auto_check_updates");
        system.remove("seen_release");
        let mut restored: Settings = serde_json::from_value(old).unwrap();
        assert!(restored.system.auto_check_updates);
        assert_eq!(restored.system.seen_release, None);
        restored.system.auto_check_updates = false;
        restored.system.seen_release = Some("1.2.3".into());
        let saved = serde_json::to_string(&restored).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.system.auto_check_updates);
        assert_eq!(loaded.system.seen_release.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn overseas_compatibility_migrates_old_settings_and_round_trips() {
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        old["network"]
            .as_object_mut()
            .unwrap()
            .remove("overseas_compatibility");
        let mut restored: Settings = serde_json::from_value(old).unwrap();
        assert!(!restored.network.overseas_compatibility);
        restored.network.overseas_compatibility = true;
        let saved = serde_json::to_string(&restored).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(loaded.network.overseas_compatibility);
    }
}
