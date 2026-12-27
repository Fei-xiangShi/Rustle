//! Settings update handlers

use crate::app::SettingsSection;
use crate::app::message::Message;
use crate::app::state::{App, Route};
use crate::cache;
use crate::features::keybindings::{KeyBinding, KeyCode, ModifierSet, ShortcutScope};
use crate::i18n::{Key as I18nKey, Language, Locale};
use iced::Task;
use iced::advanced::widget::operation::{self as widget_op, Operation, Outcome, Scrollable};
use iced::time::Instant;
use iced::widget::Id;
use iced::{Rectangle, Size};

use crate::ui::animation::SmoothScrollTarget;

fn match_section(id: &Id) -> Option<SettingsSection> {
    let all = [
        SettingsSection::Account,
        SettingsSection::Playback,
        SettingsSection::Display,
        SettingsSection::System,
        SettingsSection::Network,
        SettingsSection::Storage,
        SettingsSection::Shortcuts,
        SettingsSection::About,
    ];
    all.into_iter().find(|s| id == &s.widget_id())
}

/// Custom operation that traverses the widget tree and measures
/// the Y position of each settings section container relative to
/// the scrollable content origin.
fn measure_section_positions() -> impl Operation<Vec<(SettingsSection, f32)>> {
    struct MeasurePositions {
        positions: Vec<(SettingsSection, f32)>,
        /// Absolute Y of the scrollable content origin (captured from scrollable callback)
        content_origin_y: Option<f32>,
    }

    impl Operation<Vec<(SettingsSection, f32)>> for MeasurePositions {
        fn traverse(
            &mut self,
            operate: &mut dyn FnMut(&mut dyn Operation<Vec<(SettingsSection, f32)>>),
        ) {
            operate(self);
        }

        fn scrollable(
            &mut self,
            id: Option<&Id>,
            _bounds: Rectangle,
            content_bounds: Rectangle,
            _translation: iced::Vector,
            _state: &mut dyn Scrollable,
        ) {
            if id == Some(&Id::new("settings_scroll")) {
                self.content_origin_y = Some(content_bounds.y);
            }
        }

        fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
            if let (Some(origin_y), Some(id)) = (self.content_origin_y, id)
                && let Some(section) = match_section(id)
            {
                // bounds.y is absolute (window-relative); subtract content
                // origin to get scrollable-content-relative position
                self.positions.push((section, bounds.y - origin_y));
            }
        }

        fn finish(&self) -> Outcome<Vec<(SettingsSection, f32)>> {
            Outcome::Some(self.positions.clone())
        }
    }

    MeasurePositions {
        positions: Vec::new(),
        content_origin_y: None,
    }
}

impl App {
    fn apply_recorded_keybinding(
        &mut self,
        action: crate::features::Action,
        scope: ShortcutScope,
        binding: KeyBinding,
    ) -> Task<Message> {
        self.finish_keybinding_recording(&binding);

        let cleared = matches!(binding.key, KeyCode::Delete | KeyCode::Backspace);
        let bindings = (!cleared).then_some(binding).into_iter().collect();

        match scope {
            ShortcutScope::Local => {
                self.core.settings.keybindings.set(action, bindings);
                Task::done(Message::SaveSettings)
            }
            ShortcutScope::Global => {
                self.update_global_keybinding(action, bindings.into_iter().next())
            }
        }
    }

    fn finish_keybinding_recording(&mut self, binding: &KeyBinding) {
        let already_seen = self.ui.global_hotkey_seen_while_recording.take();
        self.ui.editing_keybinding = None;

        let registered_id = crate::platform::global_hotkeys::hotkey_for_binding(binding)
            .map(|hotkey| hotkey.id())
            .filter(|id| {
                self.core
                    .global_hotkeys
                    .as_ref()
                    .is_some_and(|service| service.action_for_id(*id).is_some())
            });

        if let Some(id) = registered_id
            && already_seen != Some(id)
        {
            self.ui.suppressed_recording_hotkey = Some((
                id,
                iced::time::Instant::now() + std::time::Duration::from_millis(500),
            ));
        }
    }

    fn update_global_keybinding(
        &mut self,
        action: crate::features::Action,
        new_binding: Option<KeyBinding>,
    ) -> Task<Message> {
        let old_binding = self
            .core
            .settings
            .keybindings
            .global_binding(&action)
            .cloned();

        let registration_result: Result<(), crate::error::AppError> = if let Some(service) =
            &mut self.core.global_hotkeys
        {
            service
                .replace(action, new_binding.as_ref())
                .map_err(crate::error::AppError::from)
        } else if new_binding.is_none() {
            Ok(())
        } else {
            Err(crate::platform::global_hotkeys::GlobalHotkeyError::unsupported_session().into())
        };

        if let Err(error) = registration_result {
            tracing::warn!(
                code = %error.code(),
                recovery = ?error.recovery(),
                "Global shortcut update was rejected"
            );
            return Self::toast_error(format!(
                "{}: {}",
                self.core.locale.get(I18nKey::SettingsGlobalShortcutError),
                self.core.locale.error_summary(&error)
            ));
        }

        self.core
            .settings
            .keybindings
            .set_global(action, new_binding.clone().into_iter().collect());

        if let Err(error) = self.core.settings.save() {
            self.core
                .settings
                .keybindings
                .set_global(action, old_binding.clone().into_iter().collect());
            let save_error = crate::error::AppError::with_source(
                crate::error::ErrorCode::StorageQueryFailed,
                "Rustle could not save the shortcut settings",
                error,
            );
            if let Some(service) = &mut self.core.global_hotkeys
                && let Err(rollback_error) = service.replace(action, old_binding.as_ref())
            {
                let rollback_error = crate::error::AppError::from(rollback_error);
                tracing::error!(
                    code = %rollback_error.code(),
                    recovery = ?rollback_error.recovery(),
                    "Failed to restore global shortcut after settings save failure"
                );
            }

            tracing::error!(
                code = %save_error.code(),
                recovery = ?save_error.recovery(),
                "Failed to persist global shortcut settings"
            );
            return Self::toast_error(format!(
                "{}: {}",
                self.core.locale.get(I18nKey::SettingsGlobalShortcutError),
                self.core.locale.error_summary(&save_error)
            ));
        }

        Task::none()
    }

    /// Look up the scroll position of a section (from measured or seed positions)
    pub(super) fn section_scroll_position(&self, section: SettingsSection) -> f32 {
        self.ui
            .section_positions
            .iter()
            .find(|(s, _)| *s == section)
            .map(|(_, p)| *p)
            .unwrap_or(0.0)
    }

    /// Get which section corresponds to a scroll Y offset (for tab highlight)
    fn section_at_position(&self, y_offset: f32, max_offset: f32) -> SettingsSection {
        // The last section cannot always reach the activation line. Use the
        // actual scroll limit, but keep Account selected when all content fits.
        if max_offset > 0.0 && y_offset >= max_offset {
            return SettingsSection::About;
        }
        let activation_tolerance = crate::ui::responsive::ResponsiveContext::from_viewport(
            Size::new(self.core.window_width, self.core.window_height),
        )
        .tokens
        .size(20.0);
        let mut current = SettingsSection::Account;
        for (section, pos) in &self.ui.section_positions {
            if y_offset >= *pos - activation_tolerance {
                current = *section;
            } else {
                break;
            }
        }
        current
    }

    pub(super) fn sync_settings_section_route(&mut self, section: SettingsSection) {
        self.ui.active_settings_section = section;
        if matches!(self.ui.current_route, Route::Settings(_)) {
            self.ui.current_route = Route::Settings(section);
            self.ui
                .nav_history
                .replace_current(crate::app::state::NavigationEntry::Route(
                    self.ui.current_route.clone(),
                ));
        }
    }
}

impl App {
    pub(super) fn refresh_cache_stats(&self) -> Task<Message> {
        Task::perform(
            async { tokio::task::spawn_blocking(cache::calculate_cache_stats).await },
            |result| match result {
                Ok(stats) => Message::CacheStatsReady(stats),
                Err(error) => {
                    tracing::warn!(%error, "Cache statistics worker failed");
                    Message::Noop
                }
            },
        )
    }

    /// Handle settings-related messages
    pub fn handle_settings(&mut self, message: &Message) -> Option<Task<Message>> {
        match message {
            Message::CheckForUpdates { manual } => Some(self.check_for_updates(*manual)),
            Message::UpdateChecked(result) => Some(self.update_checked(result)),
            Message::UpdateCloseBehavior(behavior) => {
                self.core.settings.close_behavior = *behavior;
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateFadeInOut(enabled) => {
                self.core.settings.playback.fade_in_out = *enabled;
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateAutomixEnabled(enabled) => {
                self.core.settings.playback.automix_enabled = *enabled;
                self.sync_audio_policy();
                self.playback.natural_transition_cache = None;
                if *enabled {
                    if let Some(song) = self.playback.current_song.clone() {
                        self.schedule_automix_analysis_window(&song);
                    }
                } else {
                    self.clear_scheduled_transition_state();
                }
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateVolumeNormalization(enabled) => {
                self.core.settings.playback.volume_normalization = *enabled;
                self.sync_audio_policy();
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateMusicQuality(quality) => {
                self.core.settings.playback.music_quality = *quality;
                // Update NcmClient's quality setting
                if let Some(client) = &self.core.ncm_client {
                    client.set_quality(quality.to_api_rate());
                }
                tracing::info!("Music quality changed to: {:?}", quality);
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateEqualizerEnabled(enabled) => {
                self.core.settings.playback.equalizer_enabled = *enabled;
                self.set_audio_equalizer_enabled(*enabled);
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateEqualizerPreset(preset) => {
                use crate::features::EqualizerPreset;
                self.core.settings.playback.equalizer_preset = *preset;
                // Apply preset values (unless custom)
                if *preset != EqualizerPreset::Custom {
                    let values = preset.values();
                    self.core.settings.playback.equalizer_values = values;
                    self.set_audio_equalizer_gains(values);
                }
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateEqualizerValues(values) => {
                self.core.settings.playback.equalizer_values = *values;
                // When manually adjusting, switch to custom preset
                self.core.settings.playback.equalizer_preset =
                    crate::features::EqualizerPreset::Custom;
                self.set_audio_equalizer_gains(*values);
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateEqualizerPreamp(preamp) => {
                self.core.settings.playback.equalizer_preamp = *preamp;
                self.set_audio_preamp(*preamp);
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateSpectrumDecay(decay) => {
                self.core.settings.playback.spectrum_decay = *decay;
                self.set_audio_analysis_decay(*decay);
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateSpectrumBarsMode(bars_mode) => {
                self.core.settings.playback.spectrum_bars_mode = *bars_mode;
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::SystemThemeChanged(mode) => {
                self.core.system_theme = *mode;
                Some(Task::none())
            }
            Message::UpdateTheme(theme) => {
                self.core.settings.display.theme = *theme;
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateAppLanguage(language) => {
                let lang = Language::from_code(language).unwrap_or_default();
                self.core.settings.display.language = lang.code().to_string();
                self.core.locale = Locale::new(lang);
                self.update_tray_and_mpris_current(self.playback_is_playing());
                tracing::info!("Language changed to: {}", lang.code());
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateLyricsFontFamily(family) => {
                let changed =
                    self.core.settings.lyrics.lyrics_font_family.as_deref() != family.as_deref();
                if changed {
                    self.core.settings.lyrics.lyrics_font_family = family.clone();
                    self.refresh_lyrics_display_font();

                    // Keep parsed lines; cancel old font jobs before scheduling replacements.
                    self.ui.lyrics.cached_shaped_lines = None;
                    self.playback.lyrics_render_manager.invalidate_shaping();
                    let reshape_task = self.request_lyrics_shaping_for_current_viewport();

                    tracing::info!("Lyrics font family changed to {:?}", family);

                    return Some(Task::batch([
                        Task::perform(async { Message::SaveSettings }, |m| m),
                        reshape_task,
                    ]));
                }
                Some(Task::none())
            }
            Message::UpdatePowerSavingMode(enabled) => {
                self.core.settings.display.power_saving_mode = *enabled;
                self.ui.lyrics.last_update = None;
                self.sync_audio_analysis_state();
                tracing::info!("Power saving mode: {}", enabled);

                let smooth_scroll_task = if *enabled {
                    self.settle_smooth_scroll()
                } else {
                    Task::none()
                };

                let lyrics_viewport_task = if *enabled {
                    self.playback.lyrics_render_manager.invalidate_shaping();
                    if self.ui.lyrics.is_open {
                        self.ui.lyrics.animation.settle_at(1.0);
                    }
                    self.flush_pending_lyrics_viewport_after_animation()
                } else {
                    self.request_lyrics_shaping_for_current_viewport()
                };

                Some(Task::batch([
                    Task::perform(async { Message::SaveSettings }, |m| m),
                    lyrics_viewport_task,
                    smooth_scroll_task,
                ]))
            }
            Message::UpdateMaxCacheMb(size_mb) => {
                self.core.settings.storage.max_cache_mb = *size_mb;
                // Save settings and enforce the new cache limit
                Some(Task::batch([
                    Task::perform(async { Message::SaveSettings }, |m| m),
                    Task::done(Message::EnforceCacheLimit),
                ]))
            }
            Message::UpdateDownloadQuality(quality) => {
                self.core.settings.storage.download_quality = *quality;
                Some(Task::done(Message::SaveSettings))
            }
            Message::UpdateDownloadDir(dir) => {
                if let Some(path) = dir
                    && !std::path::Path::new(path).is_dir()
                {
                    return Some(Self::toast_error(
                        self.core.locale.get(crate::i18n::Key::StorageError),
                    ));
                }
                self.core.settings.storage.download_dir = dir.clone();
                Some(Task::done(Message::SaveSettings))
            }
            Message::UpdateDownloadDirDialog => Some(Task::perform(
                crate::app::helpers::open_folder_dialog(
                    self.core
                        .locale
                        .get(crate::i18n::Key::SettingsDownloadLocation),
                ),
                |result| {
                    result.map_or(Message::Noop, |path| {
                        Message::UpdateDownloadDir(Some(path.to_string_lossy().into_owned()))
                    })
                },
            )),
            Message::ClearCache => Some(Task::perform(
                async {
                    let result = cache::clear_all_cache();
                    Message::CacheCleared(result.files_deleted, result.bytes_freed)
                },
                |m| m,
            )),
            Message::CacheCleared(files, bytes) => {
                tracing::info!(
                    "Cache cleared: {} files, {} MB freed",
                    files,
                    bytes / (1024 * 1024)
                );
                // Disk cache removal invalidates every in-memory image handle and
                // forces the discovery page to fetch its data and images again.
                self.ui.image_state.cancel_pending_and_inflight();
                self.ui.image_state.entries.clear();
                self.ui.image_state.failures.clear();
                self.ui.image_state.resolving_sources.clear();
                self.ui.image_state.source_resolution_attempts.clear();
                self.ui.image_state.artwork_epoch =
                    self.ui.image_state.artwork_epoch.wrapping_add(1);
                for (_, request) in self.ui.image_state.inflight.drain() {
                    request.handle.abort();
                }
                self.ui.image_state.pending.clear();
                self.ui.image_state.queued.clear();
                self.ui.image_state.known_sources.clear();
                self.ui.discover.data_loaded = false;
                self.ui.discover.load_generation = self.ui.discover.load_generation.wrapping_add(1);
                self.ui.discover.recommended_playlists.clear();
                self.ui.discover.hot_playlists.clear();
                self.ui.discover.official_playlists.clear();
                self.ui.discover.daily_recommend_preview = None;
                self.ui.discover.private_radar = None;
                self.ui.discover.personal_fm_preview = None;
                let mut tasks = vec![Task::perform(async { Message::RefreshCacheStats }, |m| m)];
                if matches!(self.ui.current_route, Route::Discover(_)) {
                    tasks.push(self.load_discover_data());
                }
                if let Some(db) = &self.core.db {
                    tasks.push(Task::perform(
                        crate::app::helpers::load_songs(db.clone()),
                        std::convert::identity,
                    ));
                    tasks.push(Task::perform(
                        crate::app::helpers::load_playlists(db.clone()),
                        std::convert::identity,
                    ));
                }
                Some(Task::batch(tasks))
            }
            Message::RefreshCacheStats => Some(self.refresh_cache_stats()),
            Message::CacheStatsReady(stats) => {
                self.ui.cache_stats = Some(stats.clone());
                Some(Task::none())
            }
            Message::EnforceCacheLimit => {
                if self.ui.cache_limit_in_flight {
                    return Some(Task::none());
                }
                self.ui.cache_limit_in_flight = true;
                let max_mb = self.core.settings.storage.max_cache_mb;
                Some(Task::perform(
                    async move {
                        let result = match tokio::task::spawn_blocking(move || {
                            cache::enforce_cache_limit(max_mb)
                        })
                        .await
                        {
                            Ok(result) => result,
                            Err(error) => {
                                tracing::warn!(%error, "Cache limit worker failed; will retry on the next maintenance tick");
                                return Message::CacheLimitEnforced;
                            }
                        };
                        if result.files_deleted > 0 {
                            tracing::info!(
                                "Cache limit enforced: {} files deleted, {} MB freed",
                                result.files_deleted,
                                result.mb_freed()
                            );
                        }
                        Message::CacheLimitEnforced
                    },
                    |m| m,
                ))
            }
            Message::CacheLimitEnforced => {
                self.ui.cache_limit_in_flight = false;
                Some(self.refresh_cache_stats())
            }
            Message::UpdateAudioOutputDevice(device) => {
                if let Err(error) = self.switch_audio_output_device(device.clone()) {
                    tracing::warn!(%error, "Failed to enqueue audio output recovery");
                    let safe_summary = self
                        .core
                        .locale
                        .error_summary(&crate::error::AppError::from(error))
                        .to_owned();
                    return Some(Self::toast_error(safe_summary));
                }
                Some(Task::none())
            }
            Message::UpdateDiscordEnabled(enabled) => {
                self.core.settings.system.discord_enabled = *enabled;
                self.core.discord_presence.set_enabled(*enabled);
                if !*enabled {
                    // Clear presence immediately when disabled
                    return Some(Task::run(
                        futures_util::stream::once(async move {
                            crate::platform::discord::clear_activity_oneshot().await;
                        }),
                        |_| Message::SaveSettings,
                    ));
                }
                Some(Task::perform(async { Message::SaveSettings }, |m| m))
            }
            Message::UpdateOverseasCompatibility(enabled) => {
                self.core.settings.network.overseas_compatibility = *enabled;
                if let Some(client) = &self.core.ncm_client {
                    client.set_overseas_compatibility(*enabled);
                }
                Some(Task::done(Message::SaveSettings))
            }
            Message::UpdateProxyType(_)
            | Message::UpdateProxyHost(_)
            | Message::UpdateProxyPort(_)
            | Message::UpdateProxyUsername(_)
            | Message::UpdateProxyPassword(_) => {
                let draft = self.ui.proxy_draft.get_or_insert_with(|| {
                    crate::app::state::ProxyDraft::new(&self.core.settings.network)
                });
                match message {
                    Message::UpdateProxyType(value) => draft.network.proxy_type = *value,
                    Message::UpdateProxyHost(value) => draft.network.proxy_host = value.clone(),
                    Message::UpdateProxyPort(value) => draft.port = value.clone(),
                    Message::UpdateProxyUsername(value) => {
                        draft.network.proxy_username = (!value.is_empty()).then(|| value.clone())
                    }
                    Message::UpdateProxyPassword(value) => {
                        draft.network.proxy_password = (!value.is_empty()).then(|| value.clone())
                    }
                    _ => unreachable!(),
                }
                Some(Task::none())
            }
            Message::ApplyProxySettings => {
                use crate::features::ProxyType;
                let Some(draft) = self.ui.proxy_draft.as_ref() else {
                    return Some(Task::none());
                };
                let mut network = draft.network.clone();
                network.overseas_compatibility = self.core.settings.network.overseas_compatibility;
                if !matches!(network.proxy_type, ProxyType::None | ProxyType::System) {
                    let Some(port) = draft
                        .port
                        .trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|port| *port != 0)
                    else {
                        return Some(Self::toast_error(
                            self.core.locale.get(crate::i18n::Key::InvalidPort),
                        ));
                    };
                    network.proxy_port = port;
                    network.proxy_host = network.proxy_host.trim().to_owned();
                    if network.proxy_host.is_empty() {
                        return Some(Self::toast_error(
                            self.core.locale.get(crate::i18n::Key::SettingsProxyHost),
                        ));
                    }
                }
                if let Some(client) = &mut self.core.ncm_client {
                    if let Some(url) = network.proxy_url() {
                        if let Err(error) = client.set_proxy(url) {
                            return Some(Self::toast_error(
                                self.core.locale.error_summary(&error.into()),
                            ));
                        }
                    } else {
                        client.clear_proxy();
                    }
                }
                self.core.settings.network = network;
                self.ui.proxy_draft = None;
                Some(Task::done(Message::SaveSettings))
            }
            Message::ScrollToSection(section) => {
                // Highlight and route follow the actual viewport, including
                // intermediate sections crossed during programmatic scrolling.
                let target_y = self.section_scroll_position(*section);
                let delta = target_y - self.ui.settings_scroll_offset;
                let target = SmoothScrollTarget::Native("settings_scroll");

                if self.core.settings.display.power_saving_mode {
                    Some(self.apply_smooth_scroll_delta(target, delta))
                } else {
                    self.ui
                        .smooth_scroll
                        .request_programmatic(target, delta, Instant::now());
                    Some(Task::none())
                }
            }
            Message::SettingsScrolled { offset, max_offset } => {
                self.ui.settings_scroll_offset = *offset;
                // Only update active tab highlight — do NOT overwrite measured positions
                let section = self.section_at_position(*offset, *max_offset);
                self.sync_settings_section_route(section);
                Some(Task::none())
            }
            Message::SectionPositionsMeasured(positions) => {
                // Replace seed positions with actual measured positions
                for (section, pos) in positions {
                    self.ui.section_positions.retain(|(s, _)| *s != *section);
                    self.ui.section_positions.push((*section, *pos));
                }
                self.ui
                    .section_positions
                    .sort_by_key(|(_, p)| (*p * 100.0) as i32);
                self.ui.positions_measured = true;
                tracing::info!(
                    "Settings section positions measured: {:?}",
                    self.ui.section_positions
                );
                Some(Task::none())
            }
            Message::MeasureSectionPositions => Some(iced_runtime::task::widget(widget_op::map(
                measure_section_positions(),
                Message::SectionPositionsMeasured,
            ))),
            Message::StartEditingKeybinding(action, scope) => {
                self.ui.global_hotkey_seen_while_recording = None;
                self.ui.suppressed_recording_hotkey = None;
                self.ui.editing_keybinding = Some((*action, *scope));
                Some(Task::none())
            }
            Message::CancelEditingKeybinding => {
                self.ui.global_hotkey_seen_while_recording = None;
                self.ui.editing_keybinding = None;
                Some(Task::none())
            }
            Message::KeybindingKeyPressed(key, modifiers) => {
                if let Some((action, scope)) = self.ui.editing_keybinding {
                    // Convert iced key to our KeyCode
                    if let Some(key_code) = crate::platform::keybindings::key_to_keycode(key) {
                        let binding = KeyBinding {
                            modifiers: ModifierSet {
                                ctrl: modifiers.control(),
                                cmd: modifiers.logo(),
                                alt: modifiers.alt(),
                                shift: modifiers.shift(),
                            },
                            key: key_code,
                        };
                        return Some(self.apply_recorded_keybinding(action, scope, binding));
                    }
                }
                Some(Task::none())
            }
            Message::GlobalHotkeyPressed(id) => {
                let (action, scope) = self.ui.editing_keybinding?;

                let binding = self
                    .core
                    .global_hotkeys
                    .as_ref()
                    .and_then(|service| service.action_for_id(*id))
                    .and_then(|registered_action| {
                        self.core
                            .settings
                            .keybindings
                            .global_binding(&registered_action)
                            .cloned()
                    })
                    .filter(|binding| {
                        crate::platform::global_hotkeys::hotkey_for_binding(binding)
                            .is_some_and(|hotkey| hotkey.id() == *id)
                    });

                if let Some(binding) = binding {
                    self.ui.global_hotkey_seen_while_recording = Some(*id);
                    return Some(self.apply_recorded_keybinding(action, scope, binding));
                }

                // Never execute a native action while the recorder owns input,
                // even if an inconsistent stale event cannot be reconstructed.
                Some(Task::none())
            }
            Message::SaveSettings => {
                if let Err(e) = self.core.settings.save() {
                    tracing::error!("Failed to save settings: {}", e);
                    return Some(Self::toast_error(
                        self.core.locale.get(crate::i18n::Key::SettingsSaveFailed),
                    ));
                } else {
                    tracing::info!("Settings saved successfully");
                }
                Some(Task::none())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::Key;

    #[test]
    fn converts_character_space_to_space_keycode() {
        assert_eq!(
            crate::platform::keybindings::key_to_keycode(&Key::Character(" ".into())),
            Some(KeyCode::Space)
        );
    }
}
