//! Rendering of results.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

use gitctl_core::auth::{LoginReport, LoginState};
use gitctl_core::clean::{self, CleanReport};
use gitctl_core::config::{LimitSettings, Settings};
use gitctl_core::doctor::{self, Check, CheckResult, CloneReport};
use gitctl_core::duration::format_duration;
use gitctl_core::exec::{self, RepoRun};
use gitctl_core::list::{ListedRepo, Presence};
use gitctl_core::prune::{self, PruneReport};
use gitctl_core::root::InitReport;
use gitctl_core::source::Group;
use gitctl_core::status::{Facts, RepoStatus, State};
use gitctl_core::sync::{Outcome, RepoReport};
use gitctl_core::warning::Warning;
use serde_json::{Value, json};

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
pub(crate) fn repos_text(count: usize) -> String {
    let noun = if count == 1 { "repo" } else { "repos" };
    format!("{count} {noun}")
}

/// The outcome or state of a repo, in the order the summary counts them.
pub(crate) trait Code: Copy + Ord {
    /// The code itself, e.g. `skipped:dirty`.
    fn text(self) -> &'static str;
    /// Whether it makes the run fail.
    fn fails_run(self) -> bool;
    /// Whether `--quiet` leaves it out, unless there is more to show.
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

    fn fails_run(self) -> bool {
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

    fn fails_run(self) -> bool {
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

    fn fails_run(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        self != Self::Missing && !self.is_error()
    }

    fn style(self) -> Style {
        match self {
            Self::Missing | Self::NotListed => Style::Yellow,
            Self::Cloned => Style::Green,
            Self::Archived | Self::Excluded => Style::Dim,
            Self::ErrorUnsafeRemote => Style::Red,
        }
    }
}

impl Code for exec::Outcome {
    fn text(self) -> &'static str {
        self.code()
    }

    fn fails_run(self) -> bool {
        self != Self::Ok
    }

    fn hidden_by_quiet(self) -> bool {
        !self.is_error()
    }

    fn style(self) -> Style {
        match self {
            Self::Ok => Style::Green,
            Self::Failed => Style::Yellow,
            Self::ErrorTimeout | Self::ErrorStart => Style::Red,
        }
    }
}

impl Code for prune::Outcome {
    fn text(self) -> &'static str {
        self.code()
    }

    fn fails_run(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        self == Self::UpToDate
    }

    fn style(self) -> Style {
        match self {
            Self::Pruned => Style::Green,
            Self::UpToDate => Style::Dim,
            Self::WouldPrune | Self::SkippedNoOrigin | Self::SkippedNoDefaultBranch => {
                Style::Yellow
            }
            Self::ErrorTimeout | Self::ErrorGit => Style::Red,
        }
    }
}

impl Code for doctor::Outcome {
    fn text(self) -> &'static str {
        self.code()
    }

    fn fails_run(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        self == Self::Ok
    }

    fn style(self) -> Style {
        match self {
            Self::Fixed => Style::Green,
            Self::Ok => Style::Dim,
            Self::Fixable | Self::NeedsAttention => Style::Yellow,
            Self::ErrorMove | Self::ErrorTimeout | Self::ErrorGit => Style::Red,
        }
    }
}

impl Code for clean::Outcome {
    fn text(self) -> &'static str {
        self.code()
    }

    fn fails_run(self) -> bool {
        self.is_error()
    }

    fn hidden_by_quiet(self) -> bool {
        false
    }

    fn style(self) -> Style {
        match self {
            Self::Removed => Style::Green,
            Self::WouldRemove
            | Self::SkippedWorktrees
            | Self::SkippedLocalWork
            | Self::SkippedNotChecked => Style::Yellow,
            Self::ErrorRemove | Self::ErrorTimeout | Self::ErrorGit => Style::Red,
        }
    }
}

impl Code for CheckResult {
    fn text(self) -> &'static str {
        self.code()
    }

    fn fails_run(self) -> bool {
        self == Self::Error
    }

    fn hidden_by_quiet(self) -> bool {
        self == Self::Ok
    }

    fn style(self) -> Style {
        match self {
            Self::Ok => Style::Green,
            Self::Skipped => Style::Yellow,
            Self::Error => Style::Red,
        }
    }
}

impl Code for LoginState {
    fn text(self) -> &'static str {
        self.code()
    }

    fn fails_run(self) -> bool {
        self != Self::LoggedIn
    }

    fn hidden_by_quiet(self) -> bool {
        false
    }

    fn style(self) -> Style {
        match self {
            Self::LoggedIn => Style::Green,
            Self::NotLoggedIn => Style::Yellow,
            Self::Error => Style::Red,
        }
    }
}

/// What a command says about one repo, `doctor` about one check or `auth` about one host.
pub(crate) struct Row<'a, C> {
    /// The path of the repo, or the name of the check or host.
    pub(crate) name: &'a str,
    pub(crate) code: C,
    pub(crate) message: &'a str,
    warnings: &'a [Warning],
    details: Details<'a>,
}

/// What only one command has to say about a repo.
enum Details<'a> {
    None,
    /// More fields for JSON.
    Status(&'a Facts),
    /// What the user's command did, with what it printed.
    Exec(&'a RepoRun),
    /// The branches, for JSON.
    Prune(&'a PruneReport),
}

impl<C: Code> Row<'_, C> {
    /// What the user's command printed: standard output, then standard error.
    fn printed(&self) -> [&[u8]; 2] {
        match self.details {
            Details::Exec(run) => [&run.stdout, &run.stderr],
            Details::None | Details::Status(_) | Details::Prune(_) => [&[], &[]],
        }
    }

    /// The message, then the warnings.
    fn text(&self) -> String {
        let warnings = self
            .warnings
            .iter()
            .map(|warning| format!("warning: {}", warning.message));
        Some(self.message.to_owned())
            .filter(|message| !message.is_empty())
            .into_iter()
            .chain(warnings)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Whether to show it with `--quiet`.
    fn is_notable(&self) -> bool {
        !self.code.hidden_by_quiet() || !self.warnings.is_empty() || self.has_printed()
    }

    fn has_printed(&self) -> bool {
        self.printed().iter().any(|text| !text.is_empty())
    }
}

impl<'a> From<&'a RepoRun> for Row<'a, exec::Outcome> {
    fn from(run: &'a RepoRun) -> Self {
        Self {
            name: &run.repo,
            code: run.outcome,
            message: &run.message,
            warnings: &[],
            details: Details::Exec(run),
        }
    }
}

impl<'a> From<&'a RepoReport> for Row<'a, Outcome> {
    fn from(report: &'a RepoReport) -> Self {
        Self {
            name: &report.repo,
            code: report.outcome,
            message: &report.message,
            warnings: &report.warnings,
            details: Details::None,
        }
    }
}

impl<'a> From<&'a RepoStatus> for Row<'a, State> {
    fn from(status: &'a RepoStatus) -> Self {
        Self {
            name: &status.repo,
            code: status.state,
            message: &status.message,
            warnings: &[],
            details: Details::Status(&status.facts),
        }
    }
}

impl<'a> From<&'a PruneReport> for Row<'a, prune::Outcome> {
    fn from(report: &'a PruneReport) -> Self {
        Self {
            name: &report.repo,
            code: report.outcome,
            message: &report.message,
            warnings: &report.warnings,
            details: Details::Prune(report),
        }
    }
}

impl<'a> From<&'a CloneReport> for Row<'a, doctor::Outcome> {
    fn from(report: &'a CloneReport) -> Self {
        Self {
            name: &report.repo,
            code: report.outcome,
            message: &report.message,
            warnings: &report.warnings,
            details: Details::None,
        }
    }
}

impl<'a> From<&'a CleanReport> for Row<'a, clean::Outcome> {
    fn from(report: &'a CleanReport) -> Self {
        Self {
            name: &report.repo,
            code: report.outcome,
            message: &report.message,
            warnings: &[],
            details: Details::None,
        }
    }
}

/// A check has the same line as a repo.
impl<'a> From<&'a Check> for Row<'a, CheckResult> {
    fn from(check: &'a Check) -> Self {
        Self {
            name: check.name.code(),
            code: check.result,
            message: &check.message,
            warnings: &[],
            details: Details::None,
        }
    }
}

impl<'a> From<&'a LoginReport> for Row<'a, LoginState> {
    fn from(report: &'a LoginReport) -> Self {
        Self {
            name: report.host.as_str(),
            code: report.state,
            message: &report.message,
            warnings: &[],
            details: Details::None,
        }
    }
}

impl<'a> From<&'a ListedRepo> for Row<'a, Presence> {
    fn from(listed: &'a ListedRepo) -> Self {
        Self {
            name: &listed.repo,
            code: listed.presence,
            message: &listed.message,
            warnings: &[],
            details: Details::None,
        }
    }
}

/// Writes the results as text: one line per repo, followed by what the user's
/// command printed there, if any, then the summary.
pub(crate) fn write_text<C: Code>(
    out: &mut impl Write,
    rows: &[Row<'_, C>],
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    write_lines(out, rows, quiet, color)?;
    writeln!(out, "{}", summary_line(rows))
}

/// Writes the checks of `doctor` as text, then the repos, if they were compared with the
/// host.
pub(crate) fn write_doctor_text(
    out: &mut impl Write,
    checks: &[Check],
    repos: Option<&[Row<'_, doctor::Outcome>]>,
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    let checks: Vec<_> = checks.iter().map(Row::from).collect();
    write_lines(out, &checks, quiet, color)?;
    let Some(repos) = repos else {
        return Ok(());
    };
    if !quiet || checks.iter().any(Row::is_notable) {
        writeln!(out)?;
    }
    write_text(out, repos, quiet, color)
}

/// Writes what is known about a login as one line of text.
pub(crate) fn write_login_text(
    out: &mut impl Write,
    report: &LoginReport,
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    write_lines(out, &[Row::from(report)], quiet, color)
}

/// Writes what is known about a login as one JSON document.
pub(crate) fn write_login_json(out: &mut impl Write, report: &LoginReport) -> io::Result<()> {
    let document = json!({
        "version": 1,
        "host": report.host.as_str(),
        "provider": report.provider.name(),
        "result": report.state.code(),
        "user": report.user,
        "message": report.message,
    });
    write_document(out, &document)
}

/// Writes `settings` as a config file, with a comment on those that are defaults.
pub(crate) fn write_settings_text(out: &mut impl Write, settings: &Settings) -> io::Result<()> {
    let Settings {
        source,
        include,
        exclude,
        sync,
        exec,
    } = settings;
    writeln!(out, "[source]")?;
    write_setting(out, "provider", source.provider.name(), false)?;
    write_setting(out, "host", source.host.as_str(), false)?;
    if let Some(group) = &source.group {
        write_setting(out, "group", group.as_str(), false)?;
    }
    write_setting(out, "include", include.value.clone(), include.is_default)?;
    write_setting(out, "exclude", exclude.value.clone(), exclude.is_default)?;
    for (section, LimitSettings { jobs, timeout }) in [("sync", sync), ("exec", exec)] {
        writeln!(out, "\n[{section}]")?;
        // It always fits: the config has room for 16 bits.
        let count = i64::try_from(jobs.value).unwrap_or(i64::MAX);
        write_setting(out, "jobs", count, jobs.is_default)?;
        let duration = format_duration(timeout.value);
        write_setting(out, "timeout", duration, timeout.is_default)?;
    }
    Ok(())
}

fn write_setting(
    out: &mut impl Write,
    key: &str,
    value: impl Into<toml::Value>,
    is_default: bool,
) -> io::Result<()> {
    let comment = if is_default { " # default" } else { "" };
    writeln!(out, "{key} = {}{comment}", value.into())
}

/// Writes `settings` as one JSON document.
pub(crate) fn write_settings_json(out: &mut impl Write, settings: &Settings) -> io::Result<()> {
    let Settings {
        source,
        include,
        exclude,
        sync,
        exec,
    } = settings;
    let limits = |limits: &LimitSettings| {
        let timeout = format_duration(limits.timeout.value);
        json!({ "jobs": limits.jobs.value, "timeout": timeout })
    };
    let defaults: Vec<_> = [
        ("source.include", include.is_default),
        ("source.exclude", exclude.is_default),
        ("sync.jobs", sync.jobs.is_default),
        ("sync.timeout", sync.timeout.is_default),
        ("exec.jobs", exec.jobs.is_default),
        ("exec.timeout", exec.timeout.is_default),
    ]
    .into_iter()
    .filter_map(|(key, is_default)| is_default.then_some(key))
    .collect();
    let document = json!({
        "version": 1,
        "source": {
            "provider": source.provider.name(),
            "host": source.host.as_str(),
            "group": source.group.as_ref().map(Group::as_str),
            "include": include.value,
            "exclude": exclude.value,
        },
        "sync": limits(sync),
        "exec": limits(exec),
        "defaults": defaults,
    });
    write_document(out, &document)
}

fn write_lines<C: Code>(
    out: &mut impl Write,
    rows: &[Row<'_, C>],
    quiet: bool,
    color: bool,
) -> io::Result<()> {
    let shown: Vec<_> = rows
        .iter()
        .filter(|row| !quiet || row.is_notable())
        .collect();
    let width = |of: fn(&Row<'_, C>) -> usize| shown.iter().map(|row| of(row)).max().unwrap_or(0);
    let name_width = width(|row| row.name.chars().count());
    let code_width = width(|row| row.code.text().len());

    for row in &shown {
        let code = colorize(row.code, color);
        write!(out, "{:name_width$}   {code}", row.name)?;
        let text = row.text();
        if !text.is_empty() {
            let padding = " ".repeat(code_width - row.code.text().len());
            write!(out, "{padding}   {text}")?;
        }
        writeln!(out)?;
        for text in row.printed() {
            out.write_all(text)?;
            if text.last().is_some_and(|last| *last != b'\n') {
                writeln!(out)?;
            }
        }
        if row.has_printed() {
            writeln!(out)?;
        }
    }
    Ok(())
}

/// Writes the results as one JSON document.
pub(crate) fn write_json<C: Code>(out: &mut impl Write, rows: &[Row<'_, C>]) -> io::Result<()> {
    write_document(out, &document(rows))
}

/// Writes the checks of `doctor` and the repos as one JSON document. It has no repos if
/// they were not compared with the host.
pub(crate) fn write_doctor_json(
    out: &mut impl Write,
    checks: &[Check],
    repos: Option<&[Row<'_, doctor::Outcome>]>,
) -> io::Result<()> {
    let mut document = document(repos.unwrap_or_default());
    document["checks"] = checks
        .iter()
        .map(|check| {
            json!({
                "check": check.name.code(),
                "result": check.result.code(),
                "message": check.message,
            })
        })
        .collect();
    write_document(out, &document)
}

fn write_document(out: &mut impl Write, document: &Value) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, document)?;
    writeln!(out)
}

fn document<C: Code>(rows: &[Row<'_, C>]) -> Value {
    let repos: Vec<_> = rows
        .iter()
        .map(|row| {
            let warnings: Vec<_> = row
                .warnings
                .iter()
                .map(|warning| json!({ "code": warning.code.code(), "message": warning.message }))
                .collect();
            let mut repo = json!({
                "repo": row.name,
                "outcome": row.code.text(),
                "message": row.message,
                "warnings": warnings,
            });
            match row.details {
                Details::None => {}
                Details::Status(facts) => {
                    repo["branch"] = json!(facts.branch);
                    repo["default_branch"] = json!(facts.default_branch);
                    repo["edited"] = json!(facts.edited);
                    repo["untracked"] = json!(facts.untracked);
                    repo["unpushed"] = json!(facts.unpushed);
                    repo["behind"] = json!(facts.behind);
                }
                Details::Exec(run) => {
                    repo["exit_code"] = json!(run.exit_code);
                    repo["stdout"] = json!(String::from_utf8_lossy(&run.stdout));
                    repo["stderr"] = json!(String::from_utf8_lossy(&run.stderr));
                }
                Details::Prune(report) => {
                    let deleted = report.deleted.iter().map(|deleted| {
                        json!({
                            "branch": deleted.branch,
                            "commit": deleted.commit,
                            "reason": deleted.reason(),
                            "merge_request": deleted.merge_request.as_ref().map(|request| &request.url),
                        })
                    });
                    repo["deleted"] = deleted.collect();
                    let kept = report
                        .kept
                        .iter()
                        .map(|kept| json!({ "branch": kept.branch, "reason": kept.reason.code() }));
                    repo["kept"] = kept.collect();
                }
            }
            repo
        })
        .collect();
    let outcomes: BTreeMap<&str, usize> = count_codes(rows)
        .into_iter()
        .map(|(code, count)| (code.text(), count))
        .collect();
    json!({
        "version": 1,
        "repos": repos,
        "summary": { "repos": rows.len(), "outcomes": outcomes },
    })
}

/// `4 repos: 1 switched, 2 up-to-date, 1 skipped:diverged (1 with warnings)`.
fn summary_line<C: Code>(rows: &[Row<'_, C>]) -> String {
    let repos = repos_text(rows.len());
    let parts: Vec<String> = count_codes(rows)
        .into_iter()
        .map(|(code, count)| format!("{count} {}", code.text()))
        .collect();
    if parts.is_empty() {
        return repos;
    }
    let warnings = match rows.iter().filter(|row| !row.warnings.is_empty()).count() {
        0 => String::new(),
        count => format!(" ({count} with warnings)"),
    };
    format!("{repos}: {}{warnings}", parts.join(", "))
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

#[cfg(test)]
mod tests {
    use gitctl_core::warning::WarningCode;

    use super::*;

    fn report(repo: &str, outcome: Outcome, message: &str) -> RepoReport {
        RepoReport {
            repo: repo.to_owned(),
            outcome,
            message: message.to_owned(),
            warnings: Vec::new(),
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
    fn warnings_follow_the_message_and_are_counted() {
        let warned = |repo, outcome, message| RepoReport {
            warnings: vec![Warning {
                code: WarningCode::Gone,
                message: "deleted".to_owned(),
            }],
            ..report(repo, outcome, message)
        };
        let reports = [
            warned("a", Outcome::UpToDate, ""),
            report("b", Outcome::UpToDate, ""),
            warned("c", Outcome::ErrorFetch, "not found"),
        ];
        let rows = reports.each_ref().map(Row::from);
        assert_eq!(
            text(&rows, true),
            "a   up-to-date    warning: deleted\n\
             c   error:fetch   not found, warning: deleted\n\
             3 repos: 2 up-to-date, 1 error:fetch (2 with warnings)\n"
        );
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
            (exec::Outcome::Ok, 32),
            (exec::Outcome::Failed, 33),
            (exec::Outcome::ErrorTimeout, 31),
        ] {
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
        for (code, style) in [
            (clean::Outcome::Removed, 32),
            (clean::Outcome::SkippedLocalWork, 33),
            (clean::Outcome::ErrorRemove, 31),
            (clean::Outcome::ErrorTimeout, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", code.code());
            assert_eq!(colorize(code, true), expected);
        }
        for (code, style) in [
            (prune::Outcome::Pruned, 32),
            (prune::Outcome::WouldPrune, 33),
            (prune::Outcome::UpToDate, 2),
            (prune::Outcome::ErrorGit, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", code.code());
            assert_eq!(colorize(code, true), expected);
        }
    }

    #[test]
    fn colors_of_doctor_follow_the_outcome_kind() {
        for (outcome, style) in [
            (doctor::Outcome::Fixed, 32),
            (doctor::Outcome::Ok, 2),
            (doctor::Outcome::Fixable, 33),
            (doctor::Outcome::ErrorMove, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", outcome.code());
            assert_eq!(colorize(outcome, true), expected);
        }
        for (result, style) in [
            (CheckResult::Ok, 32),
            (CheckResult::Skipped, 33),
            (CheckResult::Error, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", result.code());
            assert_eq!(colorize(result, true), expected);
        }
    }

    #[test]
    fn colors_of_auth_follow_the_state() {
        for (state, style) in [
            (LoginState::LoggedIn, 32),
            (LoginState::NotLoggedIn, 33),
            (LoginState::Error, 31),
        ] {
            let expected = format!("\x1b[{style}m{}\x1b[0m", state.code());
            assert_eq!(colorize(state, true), expected);
        }
    }

    fn ran(repo: &str, outcome: exec::Outcome, stdout: &[u8], stderr: &[u8]) -> RepoRun {
        RepoRun {
            repo: repo.to_owned(),
            outcome,
            message: String::new(),
            exit_code: None,
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    #[test]
    fn what_a_command_printed_is_below_the_line_of_its_repo() {
        let runs = [
            ran("a", exec::Outcome::Ok, b"no newline", b"\xff\n"),
            ran("b", exec::Outcome::Failed, b"", b""),
            ran("c", exec::Outcome::ErrorStart, b"", b""),
        ];
        let rows = runs.each_ref().map(Row::from);
        for (quiet, b) in [(false, "b   failed\n"), (true, "")] {
            let mut out = Vec::new();
            write_text(&mut out, &rows, quiet, false).unwrap();
            let mut expected = b"a   ok\nno newline\n\xff\n\n".to_vec();
            expected.extend(b.as_bytes());
            expected.extend(b"c   error:start\n3 repos: 1 ok, 1 failed, 1 error:start\n");
            assert_eq!(out, expected);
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
