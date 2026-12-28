//! Rendering of sync results and the progress line.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::{Mutex, PoisonError};

use gitctl_core::sync::{Outcome, Progress, Report};
use serde_json::json;

/// Writes the results as text: one line per repo, then the summary.
pub(crate) fn write_text(
    out: &mut impl Write,
    reports: &[Report],
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    let shown: Vec<&Report> = reports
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
pub(crate) fn write_json(out: &mut impl Write, reports: &[Report]) -> io::Result<()> {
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
    let outcomes: BTreeMap<&str, usize> = counts(reports)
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
fn summary_line(reports: &[Report]) -> String {
    let noun = if reports.len() == 1 { "repo" } else { "repos" };
    let parts: Vec<String> = counts(reports)
        .into_iter()
        .map(|(outcome, count)| format!("{count} {}", outcome.code()))
        .collect();
    if parts.is_empty() {
        format!("{} {noun}", reports.len())
    } else {
        format!("{} {noun}: {}", reports.len(), parts.join(", "))
    }
}

/// Repos per outcome, in the order outcomes are declared.
fn counts(reports: &[Report]) -> BTreeMap<Outcome, usize> {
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
        Outcome::Switched | Outcome::Updated | Outcome::Reset | Outcome::Fetched => "32",
        Outcome::UpToDate => "2",
        outcome if outcome.is_error() => "31",
        _ => "33",
    };
    format!("\x1b[{style}m{code}\x1b[0m")
}

/// A single line on stderr showing how far the run is, replaced as it goes and
/// cleared at the end.
pub(crate) struct ProgressLine {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    total: usize,
    done: usize,
    running: Vec<String>,
}

impl State {
    fn apply(&mut self, progress: Progress<'_>) {
        match progress {
            Progress::Found(total) => self.total = total,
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
            state: Mutex::new(State::default()),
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
    use super::*;

    fn report(repo: &str, outcome: Outcome, message: &str) -> Report {
        Report {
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
        write_text(&mut out, &reports, false, false).unwrap();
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
        write_text(&mut out, &reports, true, false).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "b   updated   x\n2 repos: 1 updated, 1 up-to-date\n"
        );
    }

    #[test]
    fn progress_shows_counts_and_running_repos() {
        let mut state = State::default();
        state.apply(Progress::Found(3));
        state.apply(Progress::Started("a"));
        state.apply(Progress::Started("b"));
        state.apply(Progress::Finished(&report("a", Outcome::UpToDate, "")));
        assert_eq!(state.line(), "syncing 1/3: b");
    }

    #[test]
    fn progress_line_fits_one_row() {
        let state = State {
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
        write_json(&mut out, &reports).unwrap();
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
        write_text(&mut out, &[], false, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "0 repos\n");
    }
}
