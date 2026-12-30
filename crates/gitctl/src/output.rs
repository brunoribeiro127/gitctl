//! Rendering of results and the progress line.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use gitctl_core::list::{ListedRepo, Presence};
use gitctl_core::root::InitReport;
use gitctl_core::source::{Group, Source};
use gitctl_core::status::{Facts, RepoStatus, State};
use gitctl_core::sync::{Outcome, Progress, RepoReport};
use serde_json::json;

/// Shows on stderr that a group or host is being listed, until
/// [`ProgressLine::clear`].
pub(crate) fn show_listing(address: &impl Display) {
    // A line that cannot be drawn is not worth failing the run.
    let _ = write!(io::stderr(), "listing {address}...");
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
            "group": report.source.group.as_ref().map(Group::as_str),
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

/// The outcome or state of a repo, in the order the summary counts them.
pub(crate) trait Code: Copy + Ord {
    /// The code itself, e.g. `skipped:dirty`.
    fn text(self) -> &'static str;
    /// Whether it makes the run fail.
    fn is_error(self) -> bool;
    /// Whether `--quiet` leaves it out.
    fn hidden_by_quiet(self) -> bool;
    /// How it looks in a terminal.
    fn style(self) -> Style;
}

/// How a code looks in a terminal, as the number of its ANSI escape sequence.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Style {
    Dim = 2,
    Red = 31,
    Green = 32,
    Yellow = 33,
}

impl Code for Outcome {
    fn text(self) -> &'static str {
        self.code()
    }

    fn is_error(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        self == Self::UpToDate
    }

    fn style(self) -> Style {
        match self {
            Self::Cloned | Self::Switched | Self::Updated | Self::Reset | Self::Fetched => {
                Style::Green
            }
            Self::UpToDate => Style::Dim,
            outcome if outcome.is_error() => Style::Red,
            _ => Style::Yellow,
        }
    }
}

impl Code for State {
    fn text(self) -> &'static str {
        self.code()
    }

    fn is_error(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        self == Self::Clean
    }

    fn style(self) -> Style {
        match self {
            Self::Clean => Style::Dim,
            Self::ErrorGit => Style::Red,
            _ => Style::Yellow,
        }
    }
}

impl Code for Presence {
    fn text(self) -> &'static str {
        self.code()
    }

    fn is_error(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        self != Self::Missing && !self.is_error()
    }

    fn style(self) -> Style {
        match self {
            Self::Missing => Style::Yellow,
            Self::Cloned => Style::Green,
            Self::Archived | Self::Excluded => Style::Dim,
            Self::ErrorUnsafeRemote => Style::Red,
        }
    }
}

/// What a command says about one repo.
pub(crate) struct Row<'a, C> {
    pub(crate) repo: &'a str,
    pub(crate) code: C,
    pub(crate) message: &'a str,
    /// More fields for JSON.
    facts: Option<&'a Facts>,
}

impl<'a> From<&'a RepoReport> for Row<'a, Outcome> {
    fn from(report: &'a RepoReport) -> Self {
        Self {
            repo: &report.repo,
            code: report.outcome,
            message: &report.message,
            facts: None,
        }
    }
}

impl<'a> From<&'a RepoStatus> for Row<'a, State> {
    fn from(status: &'a RepoStatus) -> Self {
        Self {
            repo: &status.repo,
            code: status.state,
            message: &status.message,
            facts: Some(&status.facts),
        }
    }
}

impl<'a> From<&'a ListedRepo> for Row<'a, Presence> {
    fn from(listed: &'a ListedRepo) -> Self {
        Self {
            repo: &listed.repo,
            code: listed.presence,
            message: &listed.message,
            facts: None,
        }
    }
}

/// Writes the results as text: one line per repo, then the summary.
pub(crate) fn write_text<C: Code>(
    out: &mut impl Write,
    rows: &[Row<'_, C>],
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    let shown: Vec<_> = rows
        .iter()
        .filter(|row| !(quiet && row.code.hidden_by_quiet()))
        .collect();
    let width = |of: fn(&Row<'_, C>) -> usize| shown.iter().map(|row| of(row)).max().unwrap_or(0);
    let repo_width = width(|row| row.repo.chars().count());
    let code_width = width(|row| row.code.text().len());

    for row in &shown {
        let code = colorize(row.code, color);
        write!(out, "{:repo_width$}   {code}", row.repo)?;
        if !row.message.is_empty() {
            let padding = " ".repeat(code_width - row.code.text().len());
            write!(out, "{padding}   {}", row.message)?;
        }
        writeln!(out)?;
    }
    writeln!(out, "{}", summary_line(rows))
}

/// Writes the results as one JSON document.
pub(crate) fn write_json<C: Code>(out: &mut impl Write, rows: &[Row<'_, C>]) -> io::Result<()> {
    let repos: Vec<_> = rows
        .iter()
        .map(|row| {
            let mut repo = json!({
                "repo": row.repo,
                "outcome": row.code.text(),
                "message": row.message,
                "warnings": [],
            });
            if let Some(facts) = row.facts {
                repo["branch"] = json!(facts.branch);
                repo["default_branch"] = json!(facts.default_branch);
                repo["edited"] = json!(facts.edited);
                repo["untracked"] = json!(facts.untracked);
                repo["unpushed"] = json!(facts.unpushed);
                repo["behind"] = json!(facts.behind);
            }
            repo
        })
        .collect();
    let outcomes: BTreeMap<&str, usize> = count_codes(rows)
        .into_iter()
        .map(|(code, count)| (code.text(), count))
        .collect();
    let document = json!({
        "version": 1,
        "repos": repos,
        "summary": { "repos": rows.len(), "outcomes": outcomes },
    });
    serde_json::to_writer_pretty(&mut *out, &document)?;
    writeln!(out)
}

/// `4 repos: 1 switched, 1 updated, 1 up-to-date, 1 skipped:diverged`.
fn summary_line<C: Code>(rows: &[Row<'_, C>]) -> String {
    let repos = repos_text(rows.len());
    let parts: Vec<String> = count_codes(rows)
        .into_iter()
        .map(|(code, count)| format!("{count} {}", code.text()))
        .collect();
    if parts.is_empty() {
        repos
    } else {
        format!("{repos}: {}", parts.join(", "))
    }
}

/// Repos per code, in the order codes are declared.
fn count_codes<C: Code>(rows: &[Row<'_, C>]) -> BTreeMap<C, usize> {
    let mut counts = BTreeMap::new();
    for row in rows {
        *counts.entry(row.code).or_insert(0) += 1;
    }
    counts
}

fn colorize(code: impl Code, color: bool) -> String {
    let text = code.text();
    if color {
        format!("\x1b[{}m{text}\x1b[0m", code.style() as u8)
    } else {
        text.to_owned()
    }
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

    fn text<C: Code>(rows: &[Row<'_, C>], quiet: bool) -> String {
        let mut out = Vec::new();
        write_text(&mut out, rows, quiet, false).unwrap();
        String::from_utf8(out).unwrap()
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
        assert_eq!(
            text(&reports.each_ref().map(Row::from), false),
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
        assert_eq!(
            text(&reports.each_ref().map(Row::from), true),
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
            group: Some("acme".parse().unwrap()),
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
        assert_eq!(colorize(Outcome::Updated, false), "updated");
        for (code, style) in [
            (Outcome::Updated, 32),
            (Outcome::UpToDate, 2),
            (Outcome::SkippedDirty, 33),
            (Outcome::ErrorGit, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", code.code());
            assert_eq!(colorize(code, true), expected);
        }
        for (code, style) in [(State::Clean, 2), (State::Dirty, 33), (State::ErrorGit, 31)] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", code.code());
            assert_eq!(colorize(code, true), expected);
        }
        for (code, style) in [
            (Presence::Missing, 33),
            (Presence::Cloned, 32),
            (Presence::Excluded, 2),
            (Presence::ErrorUnsafeRemote, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", code.code());
            assert_eq!(colorize(code, true), expected);
        }
    }

    #[test]
    fn json_holds_every_field() {
        let reports = [
            report("api", Outcome::Updated, "fast-forwarded main 1 commit"),
            report("web", Outcome::UpToDate, ""),
        ];
        let mut out = Vec::new();
        write_json(&mut out, &reports.each_ref().map(Row::from)).unwrap();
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
        assert_eq!(text::<Outcome>(&[], false), "0 repos\n");
    }
}
