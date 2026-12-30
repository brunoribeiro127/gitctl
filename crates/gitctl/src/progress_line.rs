//! The line in the terminal that shows what is going on.

use std::fmt::Display;
use std::io::{self, Write};
use std::sync::{Mutex, PoisonError};

use gitctl_core::progress::Progress;
use gitctl_core::source::Source;

/// Shows on stderr that a group or host is being listed, until
/// [`ProgressLine::clear`].
pub(crate) fn show_listing(address: &impl Display) {
    // A line that cannot be drawn is not worth failing the run.
    let _ = write!(io::stderr(), "listing {address}...");
}

/// A single line on stderr showing how far the run is, replaced as it goes and
/// cleared at the end.
pub(crate) struct ProgressLine {
    state: Mutex<ProgressState>,
}

#[derive(Default)]
struct ProgressState {
    /// What is done to the repos, e.g. `syncing`.
    action: &'static str,
    /// The group being listed, before any repo is synced.
    listing: Option<Source>,
    total: usize,
    done: usize,
    running: Vec<String>,
}

impl ProgressState {
    fn apply(&mut self, progress: Progress<'_>) {
        match progress {
            Progress::Listing(source) => self.listing = Some(source.clone()),
            Progress::Found(total) => {
                self.listing = None;
                self.total = total;
            }
            Progress::Started(repo) => self.running.push(repo.to_owned()),
            Progress::Finished(finished) => {
                self.done += 1;
                self.running.retain(|repo| repo != finished);
            }
        }
    }

    /// `syncing 3/10: platform/api, platform/web`, kept to one terminal row so
    /// `\r` can replace it.
    fn line(&self) -> String {
        if let Some(source) = &self.listing {
            return format!("listing {source}...");
        }
        format!(
            "{} {}/{}: {}",
            self.action,
            self.done,
            self.total,
            self.running.join(", ")
        )
        .chars()
        .take(100)
        .collect()
    }
}

impl ProgressLine {
    /// `action` is what is done to the repos, e.g. `syncing`.
    pub(crate) fn new(action: &'static str) -> Self {
        Self {
            state: Mutex::new(ProgressState {
                action,
                ..ProgressState::default()
            }),
        }
    }

    pub(crate) fn update(&self, progress: Progress<'_>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.apply(progress);
        let line = state.line();
        // A progress line that cannot be drawn is not worth failing the run.
        let _ = write!(io::stderr(), "\r\x1b[2K{line}");
    }

    pub(crate) fn clear() {
        let _ = write!(io::stderr(), "\r\x1b[2K");
    }
}

#[cfg(test)]
mod tests {
    use gitctl_core::source::ProviderKind;

    use super::*;

    #[test]
    fn progress_shows_counts_and_running_repos() {
        let mut state = ProgressState {
            action: "syncing",
            ..ProgressState::default()
        };
        state.apply(Progress::Found(3));
        state.apply(Progress::Started("a"));
        state.apply(Progress::Started("b"));
        state.apply(Progress::Finished("a"));
        assert_eq!(state.line(), "syncing 1/3: b");
    }

    #[test]
    fn progress_shows_the_group_until_it_is_listed() {
        let mut state = ProgressState {
            action: "syncing",
            ..ProgressState::default()
        };
        state.apply(Progress::Listing(&Source {
            provider: ProviderKind::GitLab,
            host: "gitlab.com".parse().unwrap(),
            group: Some("acme".parse().unwrap()),
        }));
        assert_eq!(state.line(), "listing gitlab.com/acme...");
        state.apply(Progress::Found(3));
        assert_eq!(state.line(), "syncing 0/3: ");
    }

    #[test]
    fn progress_line_fits_one_row() {
        let state = ProgressState {
            action: "syncing",
            listing: None,
            total: 1,
            done: 0,
            running: vec!["x".repeat(200)],
        };
        assert_eq!(state.line().chars().count(), 100);
    }
}
