//! Internationalization (i18n) support for Rustle
//! Supports multiple languages with easy extensibility
//!
//! Structure:
//! - i18n.rs: Core types (Language, Key, Locale) and translation lookup
//! - en.rs: English translations
//! - zh.rs: Chinese translations

mod en;
mod messages;
mod zh;

/// Supported languages
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Language {
    #[default]
    English,
    Chinese,
}

impl Language {
    /// Get language display name
    pub fn display_name(&self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Chinese => "简体中文",
        }
    }

    /// Get language code
    pub fn code(&self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Chinese => "zh",
        }
    }

    /// Get a language by code
    pub fn from_code(code: &str) -> Option<Self> {
        let language_code = code.trim().split(['-', '_']).next()?;
        Self::all()
            .iter()
            .copied()
            .find(|language| language.code().eq_ignore_ascii_case(language_code))
    }

    /// All available languages
    pub fn all() -> &'static [Language] {
        &[Language::English, Language::Chinese]
    }
}

macro_rules! translation_keys {
    ($($key:ident,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Key { $($key,)* }

        #[cfg(test)]
        const ALL_KEYS:&[Key]=&[$(Key::$key,)*];

        const _: () = {
            $(assert!(!en::translate(Key::$key).is_empty());
              assert!(!zh::translate(Key::$key).is_empty());)*
        };
    };
}

translation_keys! {
    // App
    AppName,

    // Navigation
    NavHome,
    NavDiscover,
    NavRadio,
    NavDownloads,
    NavSettings,
    NavAudioEngine,
    NavigationMenu,

    // Library - Local
    LibraryTitle,
    LibraryRecentlyPlayed,
    ImportLocalPlaylist,
    // Library - Cloud
    CloudPlaylistsTitle,
    CollectedPlaylistsTitle,
    CloudPlaylistsNotLoggedIn,

    // User
    GuestUser,
    NotLoggedIn,
    ClickToLogin,
    FreeAccount,
    ProfileStatsFallback,
    ProfileNoBio,
    ProfileNoPlaylists,

    // Search
    SearchPlaceholder,
    SearchRelated,
    SearchTabSongs,
    SearchTabArtists,
    SearchTabAlbums,
    SearchTabPlaylists,
    SearchTabVideos,
    SearchTabRadios,

    // Hero Banner
    HeroTitle,
    HeroSubtitle,
    PlayButton,

    // Trending
    TrendingSongs,
    SeeAll,

    // Recently Played
    RecentlyPlayed,
    RecentlyPlayedDescription,
    RecentlyPlayedList,

    // Window Controls
    Minimize,
    Maximize,
    Restore,
    Close,
    Settings,

    // Navigation Controls
    Back,
    Forward,

    // Settings Page - Tabs
    SettingsTitle,
    SettingsTabPlayback,
    SettingsTabDisplay,
    SettingsTabSystem,
    SettingsTabStorage,
    SettingsTabShortcuts,
    SettingsTabAbout,
    SettingsTabAccount,

    // Settings - Playback Section
    SettingsPlaybackTitle,
    SettingsMusicQuality,
    SettingsMusicQualityDesc,
    SettingsFadeInOut,
    SettingsFadeInOutDesc,
    SettingsAutomix,
    SettingsAutomixDesc,
    SettingsVolumeNormalization,
    SettingsVolumeNormalizationDesc,
    SettingsEqualizer,
    SettingsEqualizerDesc,

    // Audio Engine Page
    AudioEngineTitle,
    CheckForUpdates,
    AutoCheckUpdates,
    DownloadAndUpdate,
    ApplyingUpdate,
    UpdateNextLaunch,
    UpdateFailed,
    ViewRelease,
    PreparingUpdate,
    CheckingUpdates,
    UpdateAvailable,
    UpToDate,
    UpdateCheckFailed,

    AudioEngineDesc,
    AudioEngineEqualizer,
    AudioEngineEqualizerDesc,
    AudioEngineVolumeVisualization,
    AudioEngineVolumeVisualizationDesc,
    AudioEngineWaveform,
    AudioEngineWaveformDesc,

    // Settings - Account Section
    SettingsAccountTitle,
    SettingsAccountNotLoggedIn,
    SettingsAccountLoggedInAs,
    SettingsAccountVipStatus,
    SettingsAccountLogout,

    // Settings - Display Section
    SettingsDisplayTitle,
    SettingsTheme,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    SettingsLanguage,
    SettingsPowerSavingMode,
    SettingsPowerSavingModeDesc,
    SettingsCloseBehavior,
    SettingsCloseBehaviorAsk,
    SettingsCloseBehaviorExit,
    SettingsCloseBehaviorMinimize,
    SettingsLyricsFontFamily,
    SettingsLyricsFontFamilyAuto,

    // Settings - System Section
    SettingsSystemTitle,
    SettingsAudioDevice,
    SettingsAudioBuffer,
    SettingsAudioBufferDesc,
    SettingsDefaultDevice,

    // Settings - Network Section
    SettingsNetworkTitle,
    SettingsTabNetwork,
    SettingsOverseasCompatibility,
    SettingsOverseasCompatibilityDesc,
    SettingsProxyType,
    SettingsProxyHost,
    SettingsProxyPort,
    SettingsProxyUsername,
    SettingsProxyPassword,
    SettingsProxyNone,
    SettingsProxySystem,

    // Settings - Storage Section
    SettingsStorageTitle,
    SettingsCacheLocation,
    SettingsCacheSize,
    SettingsMaxCache,
    SettingsClearCache,
    SettingsClearCacheDesc,
    SettingsClearButton,
    SettingsDiscordRichPresence,
    SettingsDiscordRichPresenceDesc,

    // Settings - Shortcuts Section
    SettingsShortcutsTitle,
    SettingsShortcutsPlayback,
    SettingsShortcutsNavigation,
    SettingsShortcutsUI,
    SettingsShortcutsGeneral,
    SettingsShortcutFunction,
    SettingsShortcutLocal,
    SettingsShortcutGlobal,
    SettingsShortcutRecording,
    SettingsGlobalShortcutError,

    // Settings - About Section
    SettingsAboutTitle,
    SettingsAppName,
    SettingsVersion,
    SettingsDeveloper,
    SettingsDescription,

    // Shortcut Actions
    ActionPlayPause,
    ActionNextTrack,
    ActionPrevTrack,
    ActionVolumeUp,
    ActionVolumeDown,
    ActionVolumeMute,
    ActionSeekForward,
    ActionSeekBackward,
    ActionGoHome,
    ActionGoSearch,
    ActionGoQueue,
    ActionGoSettings,
    ActionToggleQueue,
    ActionToggleSidebar,
    ActionToggleFullscreen,
    ActionEscape,
    ActionDelete,
    ActionSelectAll,

    // Playlist Page
    PlaylistTypeLabel,
    AlbumTypeLabel,
    UserTypeLabel,
    ArtistTypeLabel,
    PlaylistPlayAll,
    PlaylistSubscribe,
    PlaylistUnsubscribe,
    PlaylistDownload,
    PlaylistHeaderNumber,
    PlaylistHeaderTitle,
    PlaylistHeaderAlbum,
    PlaylistHeaderAddedDate,

    // Discover Page
    DiscoverRecommended,
    DiscoverHot,
    DiscoverOfficialPicks,
    DiscoverSeeAll,
    DiscoverDailyRecommend,
    DiscoverDailyRecommendDesc,
    DiscoverDailyRecommendCreator,
    DiscoverPrivateRadar,
    DiscoverPrivateRadarDesc,
    DiscoverPersonalFm,
    DiscoverPersonalFmDesc,
    DiscoverLoadFailed,
    DiscoverPlaylistLoadFailed,

    // Common UI
    Loading,
    Cancel,
    Save,
    Delete,
    Refresh,

    // Lyrics Page
    LyricsNoLyrics,
    LyricsPureMusic,

    // Artist/User detail pages
    ArtistPopularWorks,
    ArtistTopSongs,
    ArtistAlbums,
    ArtistNoAlbums,

    // Audio Engine
    AudioEngineEqualizerDisabled,
    AudioEngineSpectrum,

    // Queue Panel
    QueueTitle,
    QueueEmpty,

    // Playlist View
    PlaylistNoSongs,
    ExpandDescription,
    CollapseDescription,

    // Login Popup
    LoginScanQr,
    LoginGeneratingQr,
    LoginRefreshQr,
    LoginLoggedIn,
    LoginLogout,

    // Delete Playlist Dialog
    DeletePlaylistTitle,
    DeletePlaylistConfirm,

    // Download Playlist Dialog
    DownloadPlaylistTitle,
    DownloadPlaylistConfirmBtn,

    // Edit Playlist Dialog
    EditPlaylistTitle,
    EditPlaylistChangeCover,
    EditPlaylistName,
    EditPlaylistNamePlaceholder,
    EditPlaylistDesc,
    EditPlaylistDescPlaceholder,
    EditPlaylistWatchLibrary,
    EditPlaylistWatchLibraryDesc,

    // Exit Dialog
    ExitDialogTitle,
    ExitDialogMessage,
    ExitDialogExit,
    ExitDialogMinimize,

    // System tray
    TrayPlay,
    TrayPause,
    TrayPrevious,
    TrayNext,
    TrayFavorite,
    TrayUnfavorite,
    TrayPlayMode,
    TraySequential,
    TrayLoopAll,
    TrayLoopOne,
    TrayShuffle,
    TrayToggleWindow,
    TrayQuit,
    TrayNotPlaying,
    TrayUnavailable,
    TrayRecovering,

    // Context Menu
    ContextMenuEditTags,

    // Song Info Dialog
    SongInfoTitle,
    SongInfoBasicSection,
    SongInfoDetailSection,
    SongInfoFileSection,
    SongInfoStatsSection,
    SongInfoTrackNumber,
    SongInfoYear,
    SongInfoGenre,
    SongInfoDuration,
    SongInfoFormat,
    SongInfoFilePath,
    SongInfoFileSize,
    SongInfoPlayCount,
    SongInfoLastPlayed,
    SongInfoEditButton,
    SongInfoCloseButton,

    // Song Edit Dialog
    SongEditTitle,
    SongEditLabelTitle,
    SongEditLabelArtist,
    SongEditLabelAlbum,
    SongEditCoverReplace,
    SongEditCancel,
    SongEditSave,
    SongEditSaved,
    SongEditFailed,
    SongAddedToPlaylist,

    // Context Menu Items
    ContextMenuPlayNow,
    ContextMenuPlayNext,
    ContextMenuAddFavorites,
    ContextMenuRemoveFavorites,
    ContextMenuAddPlaylist,
    ContextMenuViewArtist,
    ContextMenuViewAlbum,
    ContextMenuShowInFolder,
    ContextMenuRemoveFromList,
    ContextMenuDownload,

    // Playlist Picker
    PlaylistPickerTitle,
    PlaylistPickerConfirm,
    PlaylistPickerCancel,

    // Download
    DownloadPanelTitle,
    DownloadActive,
    DownloadCompleted,
    DownloadPending,
    DownloadNoActive,
    DownloadNoCompleted,
    DownloadNoFailed,
    DownloadSpeed,
    DownloadCancel,
    DownloadRetry,
    DownloadQueued,
    DownloadFailed,

    // Settings - Download
    SettingsDownloadLocation,
    SettingsDownloadQuality,
    SettingsDownloadLocationDesc,
    SettingsDownloadChange,

    DownloadSubtitle,
    PreviousPage,
    PageNumber,
    JumpToPage,
    NextPage,
    Searching,
    SearchPrompt,
    SearchSuggestions,
    FindingSuggestions,
    NoSuggestions,
    LoginInstructions,
    RememberChoice,
    UnknownArtist,
    UnknownTitle,
    UnknownAlbum,
    UnknownPlaylist,
    Local,
    Cached,
    Online,
    FmModeLocked,
    Podcast,
    Decay,
    Preamp,
    Enabled,
    Disabled,
    NoSong,
    SelectSong,
    ChooseMusicFolder,
    JustNow,
    DownloadRemoved,
    LoginRequired,
    NoDownloads,
    ImportComplete,
    WaitForImport,
    LibraryStarting,
    ImportedPlaylist,
    WatcherFailed,
    Scanning,
    NoAudio,
    ImportCancelled,
    Cancelling,
    SongsNotReady,
    LoadingPodcast,
    LoadingEpisodes,
    PodcastLogin,
    PodcastFailed,
    PodcastMismatch,
    DuplicateEpisodes,
    IncompleteEpisodes,
    PlaylistDeleted,
    UnknownSong,
    SeekUnsupported,
    UnsupportedAudio,
    RangeUnsupported,
    NetworkReadError,
    MissingFile,
    FileReadError,
    Reloading,
    AlbumFailed,
    ArtistFailed,
    CloudUser,
    UserFailed,
    QrFailed,
    QrWaiting,
    QrScanned,
    QrRefresh,
    LoginSuccess,
    LoggedOut,
    LogoutSaveFailed,
    OperationFailed,
    NoPlayableSongs,
    ArtistNotFound,
    Musician,
    Subscribed,
    Unsubscribed,
    RemovedFromPlaylist,
    AddedNext,
    OnlineFavoritesOnly,
    MissingArtist,
    MissingAlbum,
    RemovedFromList,
    NotInQueue,
    FileMoved,
    CannotReveal,
    CannotOpenFolder,
    SongNotFound,
    ReadSongFailed,
    SaveSongFailed,
    SpectrumBars,
    SpectrumLine,
    Lossless,
    JvEffect,
    Sky,
    Dolby,
    JyMaster,
    Flat,
    Pop,
    Rock,
    Jazz,
    Classical,
    Electronic,
    HipHop,
    Acoustic,
    BassBoost,
    TrebleBoost,
    Vocal,
    Custom,
    Corrupted,
    NotAudioFile,
    EmptyFile,
    QualityHd,
    QualitySurround,
    QualityMaster,
    Free,
    Purchase,
    HighQualityVip,
    Unavailable,
    LoginFailed,
    RateLimited,
    NoPlaybackUrl,
    OperationCancelled,
    RequestFailed,
    TimedOut,
    InvalidResponse,
    Rejected,
    AlreadyAdded,
    InvalidSongNumbers,
    InvalidPort,
    SettingsSaveFailed,
    AlreadyQueued,
    LyricsFailed,
    PauseAll,
    ResumeAll,
    RetryAll,
    Skipped,
    RemoveHistory,
    RemainingTime,
    LocatePlaying,
    OfflineNotice,
    LocalListeningHint,
    NetworkListening,
    Reconnect,
    OpenLocal,
    HistoryIncomplete,
    ViewDownloads,
    InvalidHost,
    InvalidMusicLink,
    ScanFailed,
    WatchInterrupted,
    FolderDenied,
    Undo,
    BufferingAudio,
    PlaybackPaused,
    StorageError,
    MediaError,
    AudioError,
    PlatformError,
    DeviceUnavailable,
    PermissionDenied,
    InsufficientSpace,
    DownloadTimeout,
    DownloadRequestFailed,
    DownloadWriteDenied,
    DownloadSaveFailed,
    DownloadInvalid,
    ControlUnavailable,
    DecodeFailed,
    SourceUnavailable,
}

/// Get translation for a key in the specified language
pub fn t(lang: Language, key: Key) -> &'static str {
    match lang {
        Language::English => en::translate(key),
        Language::Chinese => zh::translate(key),
    }
}

/// Localization context that can be passed around
#[derive(Debug, Clone, Copy, Default)]
pub struct Locale {
    pub language: Language,
}

impl Locale {
    pub fn instrumental_marker(self, line: &str) -> Option<&'static str> {
        match line.trim() {
            "此歌曲为没有填词的纯音乐，请您欣赏" | "纯音乐，请欣赏" | "纯音乐，请欣赏。" => {
                Some(self.get(Key::LyricsPureMusic))
            }
            _ => None,
        }
    }

    pub fn playlist_label(self, playlist: &crate::api::PlaylistSummary) -> String {
        if playlist.is_liked_songs && !playlist.creator.nickname.is_empty() {
            self.liked_music(&playlist.creator.nickname)
        } else {
            playlist.name.clone()
        }
    }

    pub fn new(language: Language) -> Self {
        Self { language }
    }

    pub fn download_error(self, error: &crate::error::AppError) -> &'static str {
        use crate::error::ErrorCode;
        self.get(match error.code() {
            ErrorCode::NetworkTimeout => Key::DownloadTimeout,
            ErrorCode::NetworkRequestFailed => Key::DownloadRequestFailed,
            ErrorCode::StoragePermissionDenied => Key::DownloadWriteDenied,
            ErrorCode::StorageQueryFailed => Key::DownloadSaveFailed,
            ErrorCode::MediaReadFailed
            | ErrorCode::MediaUnsupportedFormat
            | ErrorCode::MediaIntegrityFailed => Key::DownloadInvalid,
            ErrorCode::AudioSourceUnavailable => Key::NoDownloads,
            _ => return self.error_summary(error),
        })
    }

    pub fn error_summary(self, error: &crate::error::AppError) -> &'static str {
        use crate::api::NcmError;
        use crate::error::{ErrorCategory, ErrorCode};
        use std::error::Error;

        if let Some(source) = error
            .source()
            .and_then(|source| source.downcast_ref::<NcmError>())
        {
            if source.is_rate_limited() {
                return self.get(Key::RateLimited);
            }
            if matches!(source, NcmError::PlaybackUnavailable { .. }) {
                return self.get(Key::NoPlaybackUrl);
            }
        }
        self.get(match error.code() {
            ErrorCode::NetworkTimeout => Key::TimedOut,
            ErrorCode::StoragePermissionDenied => Key::PermissionDenied,
            ErrorCode::StorageInsufficientSpace => Key::InsufficientSpace,
            ErrorCode::AudioDeviceUnavailable => Key::DeviceUnavailable,
            ErrorCode::AudioControlUnavailable => Key::ControlUnavailable,
            ErrorCode::AudioDecodeFailed => Key::DecodeFailed,
            ErrorCode::AudioSourceUnavailable => Key::SourceUnavailable,
            ErrorCode::MediaUnsupportedFormat => Key::UnsupportedAudio,
            _ => match error.category() {
                ErrorCategory::Cancelled => Key::OperationCancelled,
                ErrorCategory::Network => Key::RequestFailed,
                ErrorCategory::Authentication => Key::LoginRequired,
                ErrorCategory::Protocol => Key::InvalidResponse,
                ErrorCategory::Business => Key::Rejected,
                ErrorCategory::Storage => Key::StorageError,
                ErrorCategory::Media => Key::MediaError,
                ErrorCategory::Audio => Key::AudioError,
                ErrorCategory::Platform => Key::PlatformError,
                ErrorCategory::Invariant => Key::OperationFailed,
            },
        })
    }

    pub fn track_title(self, title: &str) -> &str {
        match title {
            "" | "Unknown Title" => self.get(Key::UnknownTitle),
            value => value,
        }
    }

    pub fn track_artist(self, artist: &str) -> &str {
        match artist {
            "" | "Unknown Artist" => self.get(Key::UnknownArtist),
            value => value,
        }
    }

    pub fn track_album(self, album: &str) -> &str {
        match album {
            "" | "Unknown Album" => self.get(Key::UnknownAlbum),
            value => value,
        }
    }

    pub fn quality_badge(self, quality: crate::api::NcmQualityLevel) -> &'static str {
        use crate::api::NcmQualityLevel;
        match quality {
            NcmQualityLevel::JvEffect => self.get(Key::QualityHd),
            NcmQualityLevel::Sky => self.get(Key::QualitySurround),
            NcmQualityLevel::JyMaster => self.get(Key::QualityMaster),
            other => other.short_name(),
        }
    }

    pub fn availability(
        self,
        availability: &crate::api::TrackAvailability,
    ) -> Option<&'static str> {
        use crate::api::TrackAvailability;
        Some(match availability {
            TrackAvailability::Free => self.get(Key::Free),
            TrackAvailability::VipOnly => "VIP",
            TrackAvailability::Payment => self.get(Key::Purchase),
            TrackAvailability::VipOnlyHighRate => self.get(Key::HighQualityVip),
            TrackAvailability::Unavailable => self.get(Key::Unavailable),
            TrackAvailability::Unknown => return None,
        })
    }

    /// Get translation for a key
    pub fn get(&self, key: Key) -> &'static str {
        t(self.language, key)
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, Language, Locale, t};

    #[test]
    fn english_catalog_has_no_untranslated_chinese_labels() {
        for &key in super::ALL_KEYS {
            assert!(
                !t(Language::English, key)
                    .chars()
                    .any(|character| ('\u{3400}'..='\u{9fff}').contains(&character)),
                "{key:?}"
            );
        }
    }

    #[test]
    fn language_codes_accept_regional_variants_and_round_trip() {
        for language in Language::all() {
            assert_eq!(Language::from_code(language.code()), Some(*language));
        }
        assert_eq!(Language::from_code("en-US"), Some(Language::English));
        assert_eq!(Language::from_code("ZH_Hans"), Some(Language::Chinese));
        assert_eq!(Language::from_code("unknown"), None);
    }

    #[test]
    fn playlist_labels_follow_locale_without_modifying_remote_names() {
        let mut playlist = crate::api::PlaylistSummary {
            name: "original".into(),
            ..Default::default()
        };
        playlist.creator.nickname = "Alice".into();
        let english = Locale::new(Language::English);
        let chinese = Locale::new(Language::Chinese);
        assert_eq!(english.playlist_label(&playlist), "original");
        playlist.is_liked_songs = true;
        assert_ne!(
            english.playlist_label(&playlist),
            chinese.playlist_label(&playlist)
        );
        assert_eq!(playlist.name, "original");
    }

    #[test]
    fn only_known_provider_markers_are_translated() {
        let locale = Locale::new(Language::English);
        assert_eq!(
            locale.instrumental_marker("此歌曲为没有填词的纯音乐，请您欣赏"),
            Some("Instrumental")
        );
        assert_eq!(locale.instrumental_marker(""), None);
        assert_eq!(locale.instrumental_marker("这首纯音乐"), None);
    }

    #[test]
    fn issue_32_labels_follow_the_selected_language() {
        for (key, english, chinese) in [
            (
                Key::DownloadSubtitle,
                "Manage your offline music library",
                "管理你的本地离线音乐库",
            ),
            (Key::LyricsPureMusic, "Instrumental", "纯音乐，请欣赏"),
            (Key::NotLoggedIn, "Not logged in", "未登录"),
        ] {
            assert_eq!(t(Language::English, key), english);
            assert_eq!(t(Language::Chinese, key), chinese);
        }
    }

    #[test]
    fn song_counts_and_names_are_formatted_without_replacing_user_input() {
        let en = Locale::new(Language::English);
        assert_eq!(en.song_count(0), "0 songs");
        assert_eq!(en.queue_count(1), "1 song");
        assert_eq!(en.song_count(2), "2 songs");
        assert_eq!(
            en.download_confirm("{count} 音乐", 1),
            "Download 1 song from “{count} 音乐”?"
        );
        assert_eq!(
            Locale::new(Language::Chinese).download_confirm("{name}", 2),
            "确定要下载歌单「{name}」中的 2 首歌曲吗？"
        );
    }

    #[test]
    fn localized_service_errors_do_not_expose_diagnostics() {
        let error =
            crate::error::AppError::from(crate::api::NcmError::PlaybackUnavailable { song_id: 42 });
        assert_eq!(
            Locale::new(Language::English).error_summary(&error),
            "No playable audio URL is available."
        );
        assert_eq!(
            Locale::new(Language::Chinese).error_summary(&error),
            "未获取到可用的音频播放地址"
        );
    }

    #[test]
    fn metadata_fallbacks_and_badges_follow_locale_without_translating_content() {
        let zh = Locale::new(Language::Chinese);
        let en = Locale::new(Language::English);
        assert_eq!(zh.track_artist("Unknown Artist"), "未知艺术家");
        assert_eq!(zh.track_title("A Song"), "A Song");
        assert_eq!(en.track_title("一首歌"), "一首歌");
        let free = crate::api::TrackAvailability::Free;
        assert_eq!(zh.availability(&free), Some("免费"));
        assert_eq!(en.availability(&free), Some("Free"));
    }

    #[test]
    fn chinese_queue_song_count_separates_number_and_unit() {
        assert_eq!(Locale::new(Language::Chinese).queue_count(1), "1 首");
    }
}
