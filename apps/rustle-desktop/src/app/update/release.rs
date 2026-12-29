use std::time::Duration;

use iced::Task;
use semver::Version;

use crate::app::{App, Message, Route, SettingsSection};

#[derive(Default)]
pub(crate) struct Updater {
    pub status: UpdateStatus,
    pub version: Option<String>,
    generation: u64,
    download: Option<iced::task::Handle>,
    pub(super) exit_pending: bool,
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(crate) enum UpdateStatus {
    #[default]
    Idle,
    Checking(bool),
    Current,
    CheckFailed,
    Available,
    Manual,
    Downloading(u64, u64),
    Applying,
    Updated,
    Failed,
}

fn today() -> String {
    chrono::Local::now().date_naive().to_string()
}

fn check_path() -> std::path::PathBuf {
    crate::utils::cache_dir().join("last-update-check")
}

pub(crate) fn daily_check() -> Task<Message> {
    Task::perform(
        async {
            tokio::time::sleep(Duration::from_secs(20)).await;
            tokio::fs::read_to_string(check_path()).await
        },
        |last| {
            if last.ok().as_deref() == Some(today().as_str()) {
                Message::Noop
            } else {
                Message::CheckForUpdates { manual: false }
            }
        },
    )
}

fn newer_release(current: &str, latest: &str) -> anyhow::Result<Option<String>> {
    let current = Version::parse(current)?;
    let latest = Version::parse(latest.trim().trim_start_matches(['v', 'V']))?;
    Ok(latest
        .cmp_precedence(&current)
        .is_gt()
        .then(|| latest.to_string()))
}

fn update_user_agent(manual: bool) -> String {
    let kind = if manual { "manual" } else { "daily" };
    format!(
        "Rustle/{} ({}; {}; {kind}; {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        rustle_updater::package_kind(),
    )
}

async fn fetch_release(manual: bool) -> anyhow::Result<Option<String>> {
    #[derive(serde::Deserialize)]
    struct Release {
        version: String,
    }

    let mut response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()?
        .get("https://rustle.fxs.life/api/release")
        .header("User-Agent", update_user_agent(manual))
        .send()
        .await?
        .error_for_status()?;
    anyhow::ensure!(
        response
            .headers()
            .get("X-Rustle-Cache")
            .is_none_or(|value| value != "stale")
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(bytes.len() + chunk.len() <= 65536);
        bytes.extend_from_slice(&chunk);
    }
    let release = serde_json::from_slice::<Release>(&bytes)?;
    let parsed = Version::parse(&release.version)?;
    anyhow::ensure!(parsed.pre.is_empty() && parsed.build.is_empty());
    newer_release(env!("CARGO_PKG_VERSION"), &release.version)
}

impl App {
    fn check_for_updates(&mut self, manual: bool) -> Task<Message> {
        let state = &mut self.ui.updater;
        if let UpdateStatus::Checking(notify) = &mut state.status {
            *notify |= manual;
            return Task::none();
        }
        if (!manual
            && (!self.core.settings.system.auto_check_updates
                || state.status != UpdateStatus::Idle))
            || !matches!(
                state.status,
                UpdateStatus::Idle | UpdateStatus::CheckFailed | UpdateStatus::Current
            )
        {
            return Task::none();
        }
        state.status = UpdateStatus::Checking(manual);
        Task::perform(
            async move {
                if !manual {
                    let _ = tokio::fs::create_dir_all(crate::utils::cache_dir()).await;
                    if let Err(error) = tokio::fs::write(check_path(), today()).await {
                        tracing::warn!(%error, "Cannot save update check date");
                    }
                }
                fetch_release(manual).await.map_err(|error| {
                    tracing::warn!(%error, "Release check failed");
                })
            },
            Message::UpdateChecked,
        )
    }

    pub(super) fn mark_update_seen(&mut self) -> Task<Message> {
        let seen = &mut self.core.settings.system.seen_release;
        let version = &self.ui.updater.version;
        if version.is_some() && seen != version {
            seen.clone_from(version);
            return Task::done(Message::SaveSettings);
        }
        Task::none()
    }

    pub(super) fn handle_updates(&mut self, message: &Message) -> Option<Task<Message>> {
        use UpdateStatus::*;
        let state = &mut self.ui.updater;
        match message {
            Message::AutoCheckUpdates(enabled) => {
                self.core.settings.system.auto_check_updates = *enabled;
                return Some(Task::batch([
                    Task::done(Message::SaveSettings),
                    if *enabled {
                        daily_check()
                    } else {
                        Task::none()
                    },
                ]));
            }
            Message::CheckForUpdates { manual } => return Some(self.check_for_updates(*manual)),
            Message::UpdateChecked(result) => {
                let Checking(manual) = state.status else {
                    return Some(Task::none());
                };
                state.status = match result {
                    _ if !manual && !self.core.settings.system.auto_check_updates => Idle,
                    Ok(Some(version)) => {
                        state.version = Some(version.clone());
                        if rustle_updater::supported() {
                            Available
                        } else {
                            Manual
                        }
                    }
                    Ok(None) if manual => Current,
                    Err(()) if manual => CheckFailed,
                    _ => Idle,
                };
                if matches!(
                    self.ui.current_route,
                    Route::Settings(SettingsSection::About)
                ) {
                    return Some(self.mark_update_seen());
                }
            }
            Message::ViewRelease => {
                if let Some(version) = &state.version
                    && let Err(error) = rustle_updater::open_release(version)
                {
                    tracing::warn!(%error, "Cannot open release page");
                }
            }
            Message::DownloadUpdate if matches!(state.status, Available | Failed) => {
                let version = state.version.clone()?;
                state.generation += 1;
                let generation = state.generation;
                state.status = Downloading(0, 0);
                let (task, handle) = Task::run(async_stream::stream! {
                    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
                    let transfer = rustle_updater::download(&version, |done, total| {
                        let _ = sender.try_send((done, total));
                    });
                    tokio::pin!(transfer);
                    let result = loop {
                        tokio::select! {
                            result = &mut transfer => break result,
                            Some((done, total)) = receiver.recv() => yield Message::UpdateProgress(generation, done, total),
                        }
                    };
                    match result {
                        Ok(download) => yield Message::UpdateDownloaded(generation, std::sync::Arc::new(parking_lot::Mutex::new(Some(download)))),
                        Err(error) => {
                            tracing::warn!(%error, "Update download failed");
                            yield Message::UpdateFinished(generation, false);
                        }
                    }
                }, std::convert::identity).abortable();
                state.download = Some(handle);
                return Some(task);
            }
            Message::CancelUpdate if let Some(handle) = state.download.take() => {
                handle.abort();
                state.generation += 1;
                state.status = Available;
            }
            Message::UpdateProgress(id, done, total)
                if *id == state.generation && state.download.is_some() =>
            {
                state.status = Downloading(*done, *total);
            }
            Message::UpdateDownloaded(id, package)
                if *id == state.generation && state.download.is_some() =>
            {
                let download = package.lock().take()?;
                state.download = None;
                state.status = Applying;
                let generation = *id;
                return Some(Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || download.apply())
                            .await
                            .map_err(anyhow::Error::from)
                            .and_then(std::convert::identity)
                    },
                    move |result| {
                        if let Err(error) = &result {
                            tracing::warn!(%error, "Update installation failed");
                        }
                        Message::UpdateFinished(generation, result.is_ok())
                    },
                ));
            }
            Message::UpdateFinished(id, success) if *id == state.generation => {
                state.download = None;
                state.status = if *success { Updated } else { Failed };
                if std::mem::take(&mut state.exit_pending) {
                    return Some(self.exit_after_save());
                }
            }
            _ => return None,
        }
        Some(Task::none())
    }
}

#[cfg(test)]
mod tests {
    use super::{newer_release, update_user_agent};

    #[test]
    fn identifies_update_checks_by_build_and_trigger() {
        let version = env!("CARGO_PKG_VERSION");
        let platform = std::env::consts::OS;
        let arch = std::env::consts::ARCH;
        for (manual, kind) in [(false, "daily"), (true, "manual")] {
            assert_eq!(
                update_user_agent(manual),
                format!(
                    "Rustle/{version} ({platform}; {arch}; {kind}; {})",
                    rustle_updater::package_kind()
                )
            );
        }
    }

    #[test]
    fn compares_release_precedence() {
        assert_eq!(
            newer_release("0.9.9", "v0.10.0").unwrap().as_deref(),
            Some("0.10.0")
        );
        assert!(newer_release("1.0.0-rc.1", "1.0.0").unwrap().is_some());
        assert!(newer_release("1.0.0", "1.0.0+build").unwrap().is_none());
        assert!(newer_release("1.0.1", "1.0.0").unwrap().is_none());
        assert!(newer_release("1.0.0", "invalid").is_err());
    }
}
