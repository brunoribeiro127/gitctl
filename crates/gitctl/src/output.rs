//! Rendering of results and the progress line.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use gitctl_core::root::InitReport;
use gitctl_core::source::{Group, GroupAddress, Host, Source};
use gitctl_core::sync::{Outcome, Progress, RepoReport};
use serde_json::json;

/// Shows on stderr that a group is being listed, until [`ProgressLine::clear`].
pub(crate) fn show_listing(address: &GroupAddress) {
    show_listing_line(&address.host, &address.group);
}

fn show_listing_line(host: &Host, group: &Group) {
    // A line that cannot be drawn is not worth failing the run.
    let _ = write!(io::stderr(), "listing {host}/{group}...");
}

/// Writes what `init` created as text. `config` is its config file, as the user
/// would write the path.
pub(crate) fn write_init_text(
    out: &mut impl Write,
    report: &InitReport,
    config: &Path,
) -> io::Result<()> {
    let archived = match report.archived_left_out {
        0 => String::new(),
        count => format!(" ({count} archived left out)"),
    };
    let next = match report.repos_found {
        0 => "",
        1 => ", run `gitctl sync` to clone it",
        _ => ", run `gitctl sync` to clone them",
    };
    writeln!(
        out,
        "created {} for {}: {}{archived}{next}",
        config.display(),
        report.source,
        repos_text(report.repos_found)
    )
}

/// Writes what `init` created as one JSON document.
pub(crate) fn write_init_json(out: &mut impl Write, report: &InitReport) -> io::Result<()> {
    let document = json!({
        "version": 1,
        "root": report.root.path().to_string_lossy(),
        "source": {
            "provider": report.source.provider.name(),
            "host": report.source.host.as_str(),
            "group": report.source.group.as_str(),
        },
        "repos_found": report.repos_found,
        "archived_left_out": report.archived_left_out,
    });
    serde_json::to_writer_pretty(&mut *out, &document)?;
    writeln!(out)
}

/// `1 repo`, `2 repos`.
fn repos_text(count: usize) -> String {
    let noun = if count == 1 { "repo" } else { "repos" };
    format!("{count} {noun}")
}

/// Writes the results as text: one line per repo, then the summary.
pub(crate) fn write_sync_text(
    out: &mut impl Write,
    reports: &[RepoReport],
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    let shown: Vec<&RepoReport> = reports
        .iter()
        .filter(|report| !(quiet && report.outcome == Outcome::UpToDate))
        .collect();
    let repo_width = shown
        .iter()
        .map(|r| r.repo.chars().count())
        .max()
        .unwrap_or(0);
    let code_width = shown
        .iter()
        .map(|r| r.outcome.code().len())
        .max()
        .unwrap_or(0);

    for report in shown {
        let code = report.outcome.code();
        let line = if report.message.is_empty() {
            format!(
                "{:repo_width$}   {}",
                report.repo,
                colorize(code, report.outcome, color)
            )
        } else {
            let padding = " ".repeat(code_width - code.len());
            format!(
                "{:repo_width$}   {}{padding}   {}",
                report.repo,
                colorize(code, report.outcome, color),
                report.message
            )
        };
        writeln!(out, "{}", line.trim_end())?;
    }
    writeln!(out, "{}", summary_line(reports))
}

/// Writes the results as one JSON document.
pub(crate) fn write_sync_json(out: &mut impl Write, reports: &[RepoReport]) -> io::Result<()> {
    let repos: Vec<_> = reports
        .iter()
        .map(|report| {
            json!({
                "repo": report.repo,
                "outcome": report.outcome.code(),
                "message": report.message,
                "warnings": [],
            })
        })
        .collect();
    let outcomes: BTreeMap<&str, usize> = count_outcomes(reports)
        .into_iter()
        .map(|(outcome, count)| (outcome.code(), count))
        .collect();
    let document = json!({
        "version": 1,
        "repos": repos,
        "summary": { "repos": reports.len(), "outcomes": outcomes },
    });
    serde_json::to_writer_pretty(&mut *out, &document)?;
    writeln!(out)
}

/// `4 repos: 1 switched, 1 updated, 1 up-to-date, 1 skipped:diverged`.
fn summary_line(reports: &[RepoReport]) -> String {
    let repos = repos_text(reports.len());
    let parts: Vec<String> = count_outcomes(reports)
        .into_iter()
        .map(|(outcome, count)| format!("{count} {}", outcome.code()))
        .collect();
    if parts.is_empty() {
        repos
    } else {
        format!("{repos}: {}", parts.join(", "))
    }
}

/// Repos per outcome, in the order outcomes are declared.
fn count_outcomes(reports: &[RepoReport]) -> BTreeMap<Outcome, usize> {
    let mut counts = BTreeMap::new();
    for report in reports {
        *counts.entry(report.outcome).or_insert(0) += 1;
    }
    counts
}

fn colorize(code: &str, outcome: Outcome, color: bool) -> String {
    if !color {
        return code.to_owned();
    }
    let style = match outcome {
        Outcome::Cloned
        | Outcome::Switched
        | Outcome::Updated
        | Outcome::Reset
        | Outcome::Fetched => "32",
        Outcome::UpToDate => "2",
        outcome if outcome.is_error() => "31",
        _ => "33",
    };
    format!("\x1b[{style}m{code}\x1b[0m")
}

/// A single line on stderr showing how far the run is, replaced as it goes and
/// cleared at the end.
pub(crate) struct ProgressLine {
    state: Mutex<ProgressState>,
}

#[derive(Default)]
struct ProgressState {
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
            Progress::Finished(report) => {
                self.done += 1;
                self.running.retain(|repo| *repo != report.repo);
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
            "syncing {}/{}: {}",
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
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(ProgressState::default()),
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

    fn report(repo: &str, outcome: Outcome, message: &str) -> RepoReport {
        RepoReport {
            repo: repo.to_owned(),
            outcome,
            message: message.to_owned(),
        }
    }

    #[test]
    fn text_aligns_columns_and_counts_outcomes() {
        let reports = [
            report(
                "platform/api-gateway",
                Outcome::Switched,
                "switched from feature-x to main",
            ),
            report(
                "platform/ledger",
                Outcome::SkippedDiverged,
                "main has 2 commits that origin/main does not",
            ),
            report("platform/web", Outcome::UpToDate, ""),
        ];
        let mut out = Vec::new();
        write_sync_text(&mut out, &reports, false, false).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "platform/api-gateway   switched           switched from feature-x to main\n\
             platform/ledger        skipped:diverged   main has 2 commits that origin/main does not\n\
             platform/web           up-to-date\n\
             3 repos: 1 switched, 1 up-to-date, 1 skipped:diverged\n"
        );
    }

    #[test]
    fn quiet_hides_up_to_date_but_not_from_the_summary() {
        let reports = [
            report("a", Outcome::UpToDate, ""),
            report("b", Outcome::Updated, "x"),
        ];
        let mut out = Vec::new();
        write_sync_text(&mut out, &reports, true, false).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "b   updated   x\n2 repos: 1 updated, 1 up-to-date\n"
        );
    }

    #[test]
    fn progress_shows_counts_and_running_repos() {
        let mut state = ProgressState::default();
        state.apply(Progress::Found(3));
        state.apply(Progress::Started("a"));
        state.apply(Progress::Started("b"));
        state.apply(Progress::Finished(&report("a", Outcome::UpToDate, "")));
        assert_eq!(state.line(), "syncing 1/3: b");
    }

    #[test]
    fn progress_shows_the_group_until_it_is_listed() {
        let mut state = ProgressState::default();
        state.apply(Progress::Listing(&Source {
            provider: ProviderKind::GitLab,
            host: "gitlab.com".parse().unwrap(),
            group: "acme".parse().unwrap(),
        }));
        assert_eq!(state.line(), "listing gitlab.com/acme...");
        state.apply(Progress::Found(3));
        assert_eq!(state.line(), "syncing 0/3: ");
    }

    #[test]
    fn progress_line_fits_one_row() {
        let state = ProgressState {
            listing: None,
            total: 1,
            done: 0,
            running: vec!["x".repeat(200)],
        };
        assert_eq!(state.line().chars().count(), 100);
    }

    #[test]
    fn colors_follow_the_outcome_kind() {
        assert_eq!(colorize("updated", Outcome::Updated, false), "updated");
        assert_eq!(
            colorize("updated", Outcome::Updated, true),
            "\x1b[32mupdated\x1b[0m"
        );
        assert_eq!(
            colorize("up-to-date", Outcome::UpToDate, true),
            "\x1b[2mup-to-date\x1b[0m"
        );
        assert_eq!(
            colorize("skipped:dirty", Outcome::SkippedDirty, true),
            "\x1b[33mskipped:dirty\x1b[0m"
        );
        assert_eq!(
            colorize("error:git", Outcome::ErrorGit, true),
            "\x1b[31merror:git\x1b[0m"
        );
    }

    #[test]
    fn json_holds_every_field() {
        let reports = [
            report("api", Outcome::Updated, "fast-forwarded main 1 commit"),
            report("web", Outcome::UpToDate, ""),
        ];
        let mut out = Vec::new();
        write_sync_json(&mut out, &reports).unwrap();
        let expected = r#"{
  "repos": [
    {
      "message": "fast-forwarded main 1 commit",
      "outcome": "updated",
      "repo": "api",
      "warnings": []
    },
    {
      "message": "",
      "outcome": "up-to-date",
      "repo": "web",
      "warnings": []
    }
  ],
  "summary": {
    "outcomes": {
      "up-to-date": 1,
      "updated": 1
    },
    "repos": 2
  },
  "version": 1
}
"#;
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }

    #[test]
    fn no_repos_is_reported() {
        let mut out = Vec::new();
        write_sync_text(&mut out, &[], false, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "0 repos\n");
    }
}
