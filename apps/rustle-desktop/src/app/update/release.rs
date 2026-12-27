use std::time::Duration;

use iced::Task;
use semver::Version;

use crate::app::{App, Message};
use crate::i18n::Key;

fn today() -> String {
    chrono::Local::now().date_naive().to_string()
}

fn check_path() -> std::path::PathBuf {
    crate::utils::cache_dir().join("last-update-check")
}

pub(crate) fn daily_check() -> Task<Message> {
    Task::perform(tokio::fs::read_to_string(check_path()), |last| {
        if last.ok().as_deref() == Some(today().as_str()) {
            Message::Noop
        } else {
            Message::CheckForUpdates { manual: false }
        }
    })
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
        "Rustle/{} ({}; {}; {kind})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

async fn fetch_release(manual: bool) -> anyhow::Result<Option<String>> {
    #[derive(serde::Deserialize)]
    struct Release {
        version: String,
    }

    let release = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()?
        .get("https://rustle.fxs.life/api/release")
        .header("User-Agent", update_user_agent(manual))
        .send()
        .await?
        .error_for_status()?
        .json::<Release>()
        .await?;
    newer_release(env!("CARGO_PKG_VERSION"), &release.version)
}

impl App {
    pub(super) fn check_for_updates(&mut self, manual: bool) -> Task<Message> {
        let feedback = if manual {
            Self::toast_info(self.core.locale.get(Key::CheckingUpdates))
        } else {
            Task::none()
        };
        if let Some(notify) = &mut self.ui.update_check_manual {
            *notify |= manual;
            return feedback;
        }
        self.ui.update_check_manual = Some(manual);
        let request = Task::perform(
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
        );
        Task::batch([feedback, request])
    }

    pub(super) fn update_checked(&mut self, result: &Result<Option<String>, ()>) -> Task<Message> {
        let manual = self.ui.update_check_manual.take().unwrap_or(false);
        let locale = self.core.locale;
        match result {
            Ok(Some(version)) => {
                Self::toast_info(format!("{} v{version}", locale.get(Key::UpdateAvailable)))
            }
            Ok(None) if manual => Self::toast_success(locale.get(Key::UpToDate)),
            Err(()) if manual => Self::toast_error(locale.get(Key::UpdateCheckFailed)),
            _ => Task::none(),
        }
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
                format!("Rustle/{version} ({platform}; {arch}; {kind})")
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
