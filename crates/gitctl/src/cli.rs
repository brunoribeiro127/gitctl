//! Command-line arguments of gitctl.

use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum, ValueHint};
use clap_complete::Shell;

/// Work across many git repositories as if they were one.
#[derive(Debug, Parser)]
#[command(
    name = "gitctl",
    version,
    about,
    arg_required_else_help = true,
    propagate_version = true,
    subcommand_required = true
)]
pub struct Cli {
    /// Run as if gitctl was started in this folder.
    #[arg(short = 'C', value_name = "PATH", value_hint = ValueHint::DirPath, global = true)]
    pub directory: Option<PathBuf>,

    /// Output format.
    #[arg(short, long, value_enum, default_value_t = Format::Text, global = true)]
    pub output: Format,

    /// Show only repositories whose outcome is not up-to-date, plus the
    /// summary.
    #[arg(short, long, global = true)]
    pub quiet: bool,

    /// Increase log verbosity (-v, -vv, -vvv). Logs go to stderr.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// Output formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// One line per repository, then a summary.
    Text,
    /// One JSON document.
    Json,
}

/// The commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Fetch every repository below the folder and update its default branch.
    Sync(SyncArgs),
    /// Print the manual page of gitctl or of one of its commands.
    #[command(after_help = MAN_EXAMPLES)]
    Man(ManArgs),
    /// Print the shell completion script of gitctl.
    #[command(after_help = COMPLETIONS_EXAMPLES)]
    Completions(CompletionsArgs),
}

const SYNC_EXAMPLES: &str = "\
Examples:
  gitctl sync                         Sync every repository below this folder
  gitctl sync --only 'platform/*'     Sync only the repositories in platform/
  gitctl -C ~/work sync --fetch-only  Fetch every repository below ~/work
  gitctl -o json sync                 Print the results as JSON";

const MAN_EXAMPLES: &str = "\
Examples:
  gitctl man | man -l -               Read the manual page of gitctl
  gitctl man sync > gitctl-sync.1     Save the manual page of gitctl sync";

const COMPLETIONS_EXAMPLES: &str = "\
Examples:
  source <(gitctl completions bash)   Turn on completion in the current Bash
  gitctl completions zsh > _gitctl    Save the script for Zsh to load";

/// Arguments of `gitctl completions`.
#[derive(Debug, Args)]
pub struct CompletionsArgs {
    /// The shell to print the script for.
    pub shell: Shell,
}

/// Arguments of `gitctl man`.
#[derive(Debug, Args)]
pub struct ManArgs {
    /// The command to show the manual page of, e.g. `sync`. Without it, the
    /// page of gitctl itself.
    #[arg(value_name = "COMMAND")]
    pub command: Option<String>,
}

/// Arguments of `gitctl sync`.
#[derive(Debug, Args)]
#[command(
    after_help = SYNC_EXAMPLES,
    group(ArgGroup::new("strategy").args(["fetch_only", "autostash", "reset"]).multiple(false)),
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent command-line flag"
)]
pub struct SyncArgs {
    /// Only sync repositories whose path matches this glob. Can be repeated.
    #[arg(long, value_name = "GLOB")]
    pub only: Vec<String>,

    /// Skip repositories whose path matches this glob. Can be repeated, and
    /// wins over --only.
    #[arg(long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Fetch every repository and change nothing else.
    #[arg(long)]
    pub fetch_only: bool,

    /// Keep clean repositories on their current branch instead of switching
    /// to the default branch.
    #[arg(long)]
    pub no_switch: bool,

    /// Stash local edits that are in the way, fast-forward, then restore
    /// them.
    #[arg(long)]
    pub autostash: bool,

    /// Stash edits and untracked files of dirty or diverged repositories and
    /// reset their default branch to the remote.
    #[arg(long)]
    pub reset: bool,

    /// Do not ask for confirmation of --reset.
    #[arg(long, requires = "reset")]
    pub yes: bool,

    /// How many repositories to sync at the same time.
    #[arg(short, long, value_name = "N", default_value_t = 8, value_parser = clap::value_parser!(u16).range(1..))]
    pub jobs: u16,

    /// Stop a git operation that runs longer than this, e.g. 30s, 5m, 1h.
    #[arg(long, value_name = "DURATION", default_value = "5m", value_parser = parse_duration)]
    pub timeout: Duration,
}

/// Parses a duration such as `30s`, `5m` or `1h`. A bare number is seconds.
fn parse_duration(value: &str) -> Result<Duration, String> {
    let (number, unit) = match value.find(|c: char| !c.is_ascii_digit()) {
        Some(at) => value.split_at(at),
        None => (value, "s"),
    };
    let scale = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        _ => return Err(format!("unknown unit `{unit}`, use s, m or h")),
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("`{value}` is not a duration such as 30s, 5m or 1h"))?;
    match number.checked_mul(scale) {
        Some(0) => Err("the duration must be more than zero".to_owned()),
        Some(seconds) => Ok(Duration::from_secs(seconds)),
        None => Err(format!("`{value}` is too long")),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn durations_parse_with_units() {
        assert_eq!(parse_duration("30s"), Ok(Duration::from_secs(30)));
        assert_eq!(parse_duration("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("1h"), Ok(Duration::from_secs(3600)));
        assert_eq!(parse_duration("90"), Ok(Duration::from_secs(90)));
    }

    #[test]
    fn bad_durations_are_rejected() {
        for value in ["", "m", "0s", "5d", "1.5m", "-1s", "18446744073709551615h"] {
            assert!(parse_duration(value).is_err(), "{value} should be rejected");
        }
    }
}
