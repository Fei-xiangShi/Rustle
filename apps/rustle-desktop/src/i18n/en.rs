//! English translations

use super::Key;

pub(super) const fn translate(key: Key) -> &'static str {
    match key {
        // App
        Key::AppName => "Rustle",

        // Navigation
        Key::NavHome => "Home",
        Key::NavDiscover => "Discover",
        Key::NavRadio => "Radio",
        Key::NavSettings => "Settings",
        Key::NavAudioEngine => "Audio Engine",
        Key::NavigationMenu => "Navigation menu",

        // Library - Local
        Key::LibraryTitle => "Library",
        Key::LibraryRecentlyPlayed => "Recently Played",
        Key::ImportLocalPlaylist => "Import Local Playlist",
        // Library - Cloud
        Key::CloudPlaylistsTitle => "My Playlists",
        Key::CollectedPlaylistsTitle => "Collected Playlists",
        Key::CloudPlaylistsNotLoggedIn => "Log in to view cloud playlists",

        // User
        Key::GuestUser => "Guest",
        Key::NotLoggedIn => "Not logged in",
        Key::ClickToLogin => "Click to log in",
        Key::FreeAccount => "Free Account",
        Key::ProfileStatsFallback => "Following 0 · Followers 0",
        Key::ProfileNoBio => "No biography available",
        Key::ProfileNoPlaylists => "No playlists available",

        // Search
        Key::SearchPlaceholder => "Search songs, artists, albums...",
        Key::SearchRelated => "related searches",
        Key::SearchTabSongs => "Songs",
        Key::SearchTabArtists => "Artists",
        Key::SearchTabAlbums => "Albums",
        Key::SearchTabPlaylists => "Playlists",
        Key::SearchTabVideos => "Videos",
        Key::SearchTabRadios => "Podcasts",

        // Hero Banner
        Key::HeroTitle => "Global Hits 2024",
        Key::HeroSubtitle => "The biggest songs from around the world",
        Key::PlayButton => "Play",

        // Trending
        Key::TrendingSongs => "Trending Songs",
        Key::SeeAll => "See All",

        // Recently Played
        Key::RecentlyPlayed => "Recently Played",
        Key::RecentlyPlayedDescription => "Last 200 songs played",
        Key::RecentlyPlayedList => "Recently Played",

        // Window Controls
        Key::Minimize => "Minimize",
        Key::Maximize => "Maximize",
        Key::Restore => "Restore Down",
        Key::Close => "Close",
        Key::Settings => "Settings",

        // Navigation Controls
        Key::Back => "Back",
        Key::Forward => "Forward",

        // Settings Page - Tabs
        Key::SettingsTitle => "Settings",
        Key::SettingsTabAccount => "Account",
        Key::SettingsTabPlayback => "Playback",
        Key::SettingsTabDisplay => "Display",
        Key::SettingsTabSystem => "System",
        Key::SettingsTabStorage => "Storage",
        Key::SettingsTabShortcuts => "Shortcuts",
        Key::SettingsTabAbout => "About",

        // Settings - Playback Section
        Key::SettingsPlaybackTitle => "Playback Settings",
        Key::SettingsMusicQuality => "Music Quality",
        Key::SettingsMusicQualityDesc => "Select audio quality for online streaming",
        Key::SettingsFadeInOut => "Fade In/Out",
        Key::SettingsFadeInOutDesc => {
            "Fade on play, pause and manual skips, not between consecutive tracks"
        }
        Key::SettingsAutomix => "Automix",
        Key::SettingsAutomixDesc => {
            "Mix adjacent tracks automatically, falling back to a crossfade. Off plays tracks without overlap."
        }
        Key::SettingsVolumeNormalization => "Volume Normalization",
        Key::SettingsVolumeNormalizationDesc => "Auto-adjust volume for consistent playback",
        Key::SettingsEqualizer => "Equalizer",
        Key::SettingsEqualizerDesc => "Enable audio equalizer",

        // Audio Engine Page
        Key::CheckForUpdates => "Check for updates",
        Key::AutoCheckUpdates => "Automatically check for updates",
        Key::DownloadAndUpdate => "Download and update",
        Key::ApplyingUpdate => "Verifying and updating…",
        Key::UpdateNextLaunch => "Takes effect on next launch",
        Key::UpdateFailed => "Update incomplete",
        Key::ViewRelease => "View release",
        Key::PreparingUpdate => "Preparing download…",
        Key::CheckingUpdates => "Checking for updates…",
        Key::UpdateAvailable => "New version available:",
        Key::UpToDate => "You’re up to date",
        Key::UpdateCheckFailed => "Update check failed. Try again later.",
        Key::AudioEngineTitle => "Rustle Audio Engine",
        Key::AudioEngineDesc => "Advanced audio processing and visualization",
        Key::AudioEngineEqualizer => "Equalizer",
        Key::AudioEngineEqualizerDesc => "10-band parametric equalizer",
        Key::AudioEngineVolumeVisualization => "Volume Visualization",
        Key::AudioEngineVolumeVisualizationDesc => "Real-time volume level display",
        Key::AudioEngineWaveform => "Waveform Display",
        Key::AudioEngineWaveformDesc => "Real-time audio waveform visualization",

        // Settings - Account Section
        Key::SettingsAccountTitle => "Account Settings",
        Key::SettingsAccountNotLoggedIn => "Not logged in",
        Key::SettingsAccountLoggedInAs => "Logged in as",
        Key::SettingsAccountVipStatus => "VIP Status",
        Key::SettingsAccountLogout => "Log Out",

        // Settings - Display Section
        Key::SettingsDisplayTitle => "Display & Interface",
        Key::SettingsTheme => "Theme",
        Key::ThemeSystem => "Follow system",
        Key::ThemeLight => "Light",
        Key::ThemeDark => "Dark",
        Key::SettingsLanguage => "Language",
        Key::SettingsPowerSavingMode => "Power Saving Mode",
        Key::SettingsPowerSavingModeDesc => "Disable animations and effects to reduce CPU usage",
        Key::SettingsCloseBehavior => "Close Button Behavior",
        Key::SettingsCloseBehaviorAsk => "Ask",
        Key::SettingsCloseBehaviorExit => "Exit",
        Key::SettingsCloseBehaviorMinimize => "Minimize to Tray",
        Key::SettingsLyricsFontFamily => "Lyrics Font",
        Key::SettingsLyricsFontFamilyAuto => "System Default (Auto Detect)",

        // Settings - System Section
        Key::SettingsSystemTitle => "System Settings",
        Key::SettingsAudioDevice => "Audio Output Device",
        Key::SettingsAudioBuffer => "Audio Buffer",
        Key::SettingsAudioBufferDesc => "Larger buffer reduces audio stuttering",
        Key::SettingsDefaultDevice => "Default Device",

        // Settings - Network Section
        Key::SettingsNetworkTitle => "Network Settings",
        Key::SettingsTabNetwork => "Network",
        Key::SettingsOverseasCompatibility => "Overseas access compatibility",
        Key::SettingsOverseasCompatibilityDesc => {
            "Try to resolve regional restrictions on NetEase Cloud Music. Applies to subsequent requests."
        }
        Key::SettingsProxyType => "Proxy Type",
        Key::SettingsProxyHost => "Proxy Host",
        Key::SettingsProxyPort => "Proxy Port",
        Key::SettingsProxyUsername => "Username",
        Key::SettingsProxyPassword => "Password",
        Key::SettingsProxyNone => "No Proxy",
        Key::SettingsProxySystem => "System Proxy",

        // Settings - Storage Section
        Key::SettingsStorageTitle => "Storage Settings",
        Key::SettingsCacheLocation => "Cache Location",
        Key::SettingsCacheSize => "Current Cache Size",
        Key::SettingsMaxCache => "Max Cache Size",
        Key::SettingsClearCache => "Clear Cache",
        Key::SettingsClearCacheDesc => "Delete all cached audio files",
        Key::SettingsClearButton => "Clear",
        Key::SettingsDiscordRichPresence => "Discord Rich Presence",
        Key::SettingsDiscordRichPresenceDesc => "Show playback status on Discord",

        // Settings - Shortcuts Section
        Key::SettingsShortcutsTitle => "Keyboard Shortcuts",
        Key::SettingsShortcutsPlayback => "Playback Controls",
        Key::SettingsShortcutsNavigation => "Navigation",
        Key::SettingsShortcutsUI => "Interface",
        Key::SettingsShortcutsGeneral => "General",
        Key::SettingsShortcutFunction => "Function",
        Key::SettingsShortcutLocal => "Shortcut",
        Key::SettingsShortcutGlobal => "Global Shortcut",
        Key::SettingsShortcutRecording => "Press key...",
        Key::SettingsGlobalShortcutError => "Unable to update global shortcut",

        // Settings - About Section
        Key::SettingsAboutTitle => "About",
        Key::SettingsAppName => "App Name",
        Key::SettingsVersion => "Version",
        Key::SettingsDeveloper => "Developer",
        Key::SettingsDescription => "A modern music player built with Rust & Iced",

        // Shortcut Actions
        Key::ActionPlayPause => "Play/Pause",
        Key::ActionNextTrack => "Next Track",
        Key::ActionPrevTrack => "Previous Track",
        Key::ActionVolumeUp => "Volume Up",
        Key::ActionVolumeDown => "Volume Down",
        Key::ActionVolumeMute => "Mute",
        Key::ActionSeekForward => "Seek Forward",
        Key::ActionSeekBackward => "Seek Backward",
        Key::ActionGoHome => "Go Home",
        Key::ActionGoSearch => "Search",
        Key::ActionGoQueue => "Playlist",
        Key::ActionGoSettings => "Settings",
        Key::ActionToggleQueue => "Toggle Playlist",
        Key::ActionToggleSidebar => "Toggle Sidebar",
        Key::ActionToggleFullscreen => "Fullscreen",
        Key::ActionEscape => "Cancel/Close",
        Key::ActionDelete => "Delete",
        Key::ActionSelectAll => "Select All",

        // Playlist Page
        Key::PlaylistTypeLabel => "Playlist",
        Key::AlbumTypeLabel => "Album",
        Key::UserTypeLabel => "User",
        Key::ArtistTypeLabel => "Artist",
        Key::PlaylistPlayAll => "Play All",
        Key::PlaylistSubscribe => "Collect",
        Key::PlaylistUnsubscribe => "Uncollect",
        Key::PlaylistDownload => "Download",
        Key::PlaylistHeaderNumber => "#",
        Key::PlaylistHeaderTitle => "Title",
        Key::PlaylistHeaderAlbum => "Album",
        Key::PlaylistHeaderAddedDate => "Added Date",

        // Discover Page
        Key::DiscoverRecommended => "Recommended Playlists",
        Key::DiscoverHot => "Hot Playlists",
        Key::DiscoverOfficialPicks => "Official Picks",
        Key::DiscoverSeeAll => "See All",
        Key::DiscoverDailyRecommend => "Daily Recommend",
        Key::DiscoverDailyRecommendDesc => "Personalized for you, updated daily at 6:00",
        Key::DiscoverDailyRecommendCreator => "NetEase Music",
        Key::DiscoverPrivateRadar => "Private Radar",
        Key::DiscoverPrivateRadarDesc => "A playlist tuned to your recent taste",
        Key::DiscoverPersonalFm => "Personal FM",
        Key::DiscoverPersonalFmDesc => "Start a stream selected just for you",
        Key::DiscoverLoadFailed => "Failed to load daily recommend",
        Key::DiscoverPlaylistLoadFailed => "Failed to load playlist",

        // Common UI
        Key::Loading => "Loading...",
        Key::Cancel => "Cancel",
        Key::Save => "Save",
        Key::Delete => "Delete",
        Key::Refresh => "Refresh",

        // Lyrics Page
        Key::LyricsNoLyrics => "No lyrics available",
        Key::LyricsPureMusic => "Instrumental",

        // Artist/User detail pages
        Key::ArtistPopularWorks => "Popular works",
        Key::ArtistTopSongs => "Top Songs",
        Key::ArtistAlbums => "Albums",
        Key::ArtistNoAlbums => "No albums available",

        // Audio Engine
        Key::AudioEngineEqualizerDisabled => "Equalizer disabled",
        Key::AudioEngineSpectrum => "Spectrum",

        // Queue Panel
        Key::QueueTitle => "Playlist",
        Key::QueueEmpty => "Playlist is empty",

        // Playlist View
        Key::PlaylistNoSongs => "No songs",
        Key::ExpandDescription => "More ▼",
        Key::CollapseDescription => "Less ▲",

        // Login Popup
        Key::LoginScanQr => "Scan QR Code to Log In",
        Key::LoginGeneratingQr => "Generating QR code...",
        Key::LoginRefreshQr => "Refresh QR Code",
        Key::LoginLoggedIn => "Logged In",
        Key::LoginLogout => "Log Out",

        // Delete Playlist Dialog
        Key::DeletePlaylistTitle => "Delete Playlist",
        Key::DeletePlaylistConfirm => "Are you sure you want to delete this playlist?",

        // Edit Playlist Dialog
        Key::EditPlaylistTitle => "Edit Playlist",
        Key::EditPlaylistChangeCover => "Change Cover",
        Key::EditPlaylistName => "Playlist Name",
        Key::EditPlaylistNamePlaceholder => "Enter playlist name...",
        Key::EditPlaylistDesc => "Description",
        Key::EditPlaylistDescPlaceholder => "Enter description (optional)...",
        Key::EditPlaylistWatchLibrary => "Auto-sync this library",
        Key::EditPlaylistWatchLibraryDesc => {
            "Keep this local library playlist updated when files change in the folder below."
        }

        // Exit Dialog
        Key::ExitDialogTitle => "Exit Application",
        Key::ExitDialogMessage => "Do you want to exit or minimize to system tray?",
        Key::ExitDialogExit => "Exit",
        Key::ExitDialogMinimize => "Minimize to Tray",

        // System tray
        Key::TrayPlay => "Play",
        Key::TrayPause => "Pause",
        Key::TrayPrevious => "Previous Track",
        Key::TrayNext => "Next Track",
        Key::TrayFavorite => "Add to Favorites",
        Key::TrayUnfavorite => "Remove from Favorites",
        Key::TrayPlayMode => "Playback Mode",
        Key::TraySequential => "Sequential",
        Key::TrayLoopAll => "Repeat All",
        Key::TrayLoopOne => "Repeat One",
        Key::TrayShuffle => "Shuffle",
        Key::TrayToggleWindow => "Show/Hide Rustle",
        Key::TrayQuit => "Quit Rustle",
        Key::TrayNotPlaying => "Not Playing",
        Key::TrayUnavailable => {
            "The system tray is unavailable. Rustle will keep this window visible."
        }

        Key::TrayRecovering => {
            "The system tray is recovering. Please try again shortly. Rustle will keep this window visible."
        }

        // Context Menu
        Key::ContextMenuEditTags => "Edit Tags",

        // Song Info Dialog
        Key::SongInfoTitle => "Song Info",
        Key::SongInfoBasicSection => "Basic Info",
        Key::SongInfoDetailSection => "Details",
        Key::SongInfoFileSection => "File Info",
        Key::SongInfoStatsSection => "Statistics",
        Key::SongInfoTrackNumber => "Track No.",
        Key::SongInfoYear => "Year",
        Key::SongInfoGenre => "Genre",
        Key::SongInfoDuration => "Duration",
        Key::SongInfoFormat => "Format",
        Key::SongInfoFilePath => "File Path",
        Key::SongInfoFileSize => "File Size",
        Key::SongInfoPlayCount => "Plays",
        Key::SongInfoLastPlayed => "Last Played",
        Key::SongInfoEditButton => "Edit Tags",
        Key::SongInfoCloseButton => "Close",

        // Song Edit Dialog
        Key::SongEditTitle => "Edit Song Tags",
        Key::SongEditLabelTitle => "Title",
        Key::SongEditLabelArtist => "Artist",
        Key::SongEditLabelAlbum => "Album",
        Key::SongEditCoverReplace => "Replace Cover",
        Key::SongEditCancel => "Cancel",
        Key::SongEditSave => "Save",
        Key::SongEditSaved => "Tags saved",
        Key::SongEditFailed => "Save failed",
        Key::SongAddedToPlaylist => "Song added to playlist",

        // Context Menu Items
        Key::ContextMenuPlayNow => "Play Now",
        Key::ContextMenuPlayNext => "Play Next",
        Key::ContextMenuAddFavorites => "Add to Favorites",
        Key::ContextMenuRemoveFavorites => "Remove from Favorites",
        Key::ContextMenuAddPlaylist => "Add to Playlist...",
        Key::ContextMenuViewArtist => "View Artist",
        Key::ContextMenuViewAlbum => "View Album",
        Key::ContextMenuShowInFolder => "Show in Folder",
        Key::ContextMenuRemoveFromList => "Remove from List",
        Key::ContextMenuDownload => "Download",

        // Playlist Picker
        Key::PlaylistPickerTitle => "Select Playlist",
        Key::PlaylistPickerConfirm => "Confirm",
        Key::PlaylistPickerCancel => "Cancel",

        // Navigation
        Key::NavDownloads => "Downloads",

        // Download
        Key::DownloadPanelTitle => "Download Manager",
        Key::DownloadActive => "Active",
        Key::DownloadCompleted => "Completed",
        Key::DownloadPending => "Pending",
        Key::DownloadNoActive => "No active downloads",
        Key::DownloadNoCompleted => "No completed downloads",
        Key::DownloadNoFailed => "No failed downloads",
        Key::DownloadSpeed => "Speed",
        Key::DownloadCancel => "Cancel",
        Key::DownloadRetry => "Retry",
        Key::DownloadQueued => "Added to download queue",
        Key::DownloadFailed => "Download failed",

        // Download Playlist Dialog
        Key::DownloadPlaylistTitle => "Download Playlist",
        Key::DownloadPlaylistConfirmBtn => "Download",

        // Settings - Download
        Key::SettingsDownloadLocation => "Download Location",
        Key::SettingsDownloadQuality => "Download Quality",
        Key::SettingsDownloadLocationDesc => "Downloaded songs will be saved here",
        Key::SettingsDownloadChange => "Change",

        Key::DownloadSubtitle => "Manage your offline music library",
        Key::PreviousPage => "Previous",
        Key::PageNumber => "Page",
        Key::JumpToPage => "Go",
        Key::NextPage => "Next",
        Key::Searching => "Searching…",
        Key::SearchPrompt => "Enter a keyword to search",
        Key::SearchSuggestions => "Suggestions",
        Key::FindingSuggestions => "Searching…",
        Key::NoSuggestions => "No suggestions. Press Enter to search.",
        Key::LoginInstructions => "Scan with the NetEase Cloud Music app",
        Key::RememberChoice => "Remember my choice",
        Key::UnknownTitle => "Unknown title",
        Key::UnknownAlbum => "Unknown album",
        Key::UnknownPlaylist => "Unknown playlist",
        Key::UnknownArtist => "Unknown artist",
        Key::Local => "Local",
        Key::Cached => "Cached",
        Key::Online => "Online",
        Key::FmModeLocked => "Playback mode cannot be changed in Personal FM.",
        Key::Podcast => "Podcast",
        Key::Decay => "Decay",
        Key::Preamp => "PREAMP",
        Key::Enabled => "ON",
        Key::Disabled => "OFF",
        Key::NoSong => "No song playing",
        Key::SelectSong => "Select a song to play",
        Key::ChooseMusicFolder => "Choose a music folder",
        Key::JustNow => "Just now",
        Key::DownloadRemoved => "Download history entry removed",
        Key::LoginRequired => "Sign in to NetEase Cloud Music first.",
        Key::NoDownloads => "No songs available to download",
        Key::ImportComplete => "Import complete",
        Key::WaitForImport => "Wait for the current import to finish.",
        Key::LibraryStarting => "The library is starting up. Please try again later.",
        Key::ImportedPlaylist => "Imported playlist",
        Key::WatcherFailed => "Could not start watching the local library.",
        Key::Scanning => "Scanning…",
        Key::NoAudio => "Import failed: No audio files found.",
        Key::ImportCancelled => "Import cancelled",
        Key::Cancelling => "Cancelling…",
        Key::SongsNotReady => "Songs on this page are not ready yet. Please try again later.",
        Key::LoadingPodcast => "Loading podcast…",
        Key::LoadingEpisodes => "Loading episodes…",
        Key::PodcastLogin => "Sign in to view podcasts.",
        Key::PodcastFailed => "Could not load podcast details. Reopen the podcast to try again.",
        Key::PodcastMismatch => "Podcast details do not match. Reopen the podcast to try again.",
        Key::DuplicateEpisodes => "Received duplicate episodes. Reopen the podcast to try again.",
        Key::IncompleteEpisodes => "Incomplete episode list. Reopen the podcast to try again.",
        Key::PlaylistDeleted => "Playlist deleted",
        Key::UnknownSong => "Could not identify the song. Refresh the page and try again.",
        Key::SeekUnsupported => "This format does not support seeking.",
        Key::UnsupportedAudio => "Unsupported audio format",
        Key::RangeUnsupported => "The audio source does not support range requests.",
        Key::NetworkReadError => "Network read error",
        Key::MissingFile => "File not found",
        Key::FileReadError => "File read error",
        Key::Reloading => "Preloaded audio expired. Reloading…",
        Key::AlbumFailed => "Could not load album",
        Key::ArtistFailed => "Could not load artist",
        Key::CloudUser => "NetEase Cloud Music user",
        Key::UserFailed => "Could not load user",
        Key::QrFailed => "Could not generate QR code",
        Key::QrWaiting => "Waiting for scan…",
        Key::QrScanned => "Scanned. Confirm sign-in in the app.",
        Key::QrRefresh => "QR code expired. Refresh to try again.",
        Key::LoginSuccess => "Signed in",
        Key::LoggedOut => "Signed out",
        Key::LogoutSaveFailed => "Signed out, but could not save the local session state.",
        Key::OperationFailed => "Operation failed",
        Key::NoPlayableSongs => "No playable songs",
        Key::ArtistNotFound => "No matching artist found",
        Key::Musician => "NetEase musician",
        Key::Subscribed => "Playlist saved",
        Key::Unsubscribed => "Removed from favorites",
        Key::RemovedFromPlaylist => "Removed from playlist",
        Key::AddedNext => "Added to play next",
        Key::OnlineFavoritesOnly => "Only online songs can be added to favorites.",
        Key::MissingArtist => "Artist information not found",
        Key::MissingAlbum => "Album information not found",
        Key::RemovedFromList => "Removed from list",
        Key::NotInQueue => "Song is not in the queue",
        Key::FileMoved => "File not found. It may have been moved or deleted.",
        Key::CannotReveal => "Could not locate the file in the file manager.",
        Key::CannotOpenFolder => "Could not open file location",
        Key::SongNotFound => "Song not found",
        Key::ReadSongFailed => "Could not read song information",
        Key::SaveSongFailed => "Could not save song information",
        Key::SpectrumBars => "Bars",
        Key::SpectrumLine => "Line",
        Key::Lossless => "SQ (Lossless)",
        Key::JvEffect => "HD Audio",
        Key::Sky => "Immersive Surround",
        Key::Dolby => "Dolby Atmos",
        Key::JyMaster => "Studio Master",
        Key::Flat => "Flat",
        Key::Pop => "Pop",
        Key::Rock => "Rock",
        Key::Jazz => "Jazz",
        Key::Classical => "Classical",
        Key::Electronic => "Electronic",
        Key::HipHop => "Hip-Hop",
        Key::Acoustic => "Acoustic",
        Key::BassBoost => "Bass Boost",
        Key::TrebleBoost => "Treble Boost",
        Key::Vocal => "Vocal",
        Key::Custom => "Custom",
        Key::Corrupted => "Unreadable or damaged file",
        Key::NotAudioFile => "Unsupported audio file",
        Key::EmptyFile => "Empty file",
        Key::QualityHd => "HD",
        Key::QualitySurround => "Surround",
        Key::QualityMaster => "Master",
        Key::Free => "Free",
        Key::Purchase => "Purchase",
        Key::HighQualityVip => "VIP HD",
        Key::Unavailable => "No audio source available",
        Key::LoginFailed => "Sign-in failed",
        Key::RateLimited => "Too many requests. Please try again later.",
        Key::NoPlaybackUrl => "No playable audio URL is available.",
        Key::OperationCancelled => "Operation cancelled",
        Key::RequestFailed => "Network request failed",
        Key::TimedOut => "Request timed out",
        Key::InvalidResponse => "Invalid service response",
        Key::Rejected => "The service rejected the request",
        Key::AlreadyAdded => "Already in this playlist",
        Key::InvalidSongNumbers => {
            "Enter a positive track number and a year from 1 to 9999, or leave them blank."
        }
        Key::InvalidPort => "Enter a port from 1 to 65535",
        Key::SettingsSaveFailed => {
            "Changes apply to this session only. Check write access to the settings folder."
        }
        Key::AlreadyQueued => "Already queued or downloaded",
        Key::LyricsFailed => "Could not load lyrics",
        Key::PauseAll => "Pause all",
        Key::ResumeAll => "Resume all",
        Key::RetryAll => "Retry failed",
        Key::Skipped => "Skipped",
        Key::RemoveHistory => "Remove record only",
        Key::RemainingTime => "ETA",
        Key::LocatePlaying => "Locate playing track",
        Key::OfflineNotice => "Playlists are temporarily unavailable",
        Key::LocalListeningHint => "Import a music folder to listen without a connection.",
        Key::NetworkListening => "Enjoy your music offline",
        Key::Reconnect => "Reconnect",
        Key::OpenLocal => "Open local playlist",
        Key::HistoryIncomplete => "Some download history was not saved",
        Key::ViewDownloads => "View downloads",
        Key::InvalidHost => "Enter a proxy host",
        Key::InvalidMusicLink => "Use a Rustle link to a song, playlist, artist, or album.",
        Key::ScanFailed => "Check folder access and try importing again.",
        Key::WatchInterrupted => "Folder updates paused. Reopen the folder to sync changes.",
        Key::FolderDenied => "Allow access to this folder and try again.",
        Key::Undo => "Undo",
        Key::BufferingAudio => "Buffering…",
        Key::PlaybackPaused => "Paused",
        Key::StorageError => "Storage operation failed",
        Key::MediaError => "Media operation failed",
        Key::AudioError => "Audio operation failed",
        Key::PlatformError => "System operation failed",
        Key::DeviceUnavailable => "Audio device unavailable",
        Key::PermissionDenied => "Permission denied",
        Key::InsufficientSpace => "Not enough disk space",
        Key::DownloadTimeout => "The download timed out",
        Key::DownloadRequestFailed => "The download request failed",
        Key::DownloadWriteDenied => "Rustle cannot write to the download folder",
        Key::DownloadSaveFailed => "Rustle could not save the downloaded file",
        Key::DownloadInvalid => "The downloaded audio file is invalid",
        Key::ControlUnavailable => "Playback controls are unavailable",
        Key::DecodeFailed => "Could not decode the audio",
        Key::SourceUnavailable => "Audio source unavailable",
    }
}
