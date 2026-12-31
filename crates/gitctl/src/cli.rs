//! Command-line arguments of gitctl.

use std::ffi::OsString;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::time::Duration;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum, ValueHint};
use clap_complete::Shell;
use gitctl_core::duration::parse_duration;
use gitctl_core::source::{Address, Host, ProviderKind};

/// Clone, update and manage all your repositories from a Git provider.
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

    /// Leave out the repositories with nothing to report: up-to-date in sync
    /// and prune, clean in status, ok in doctor, all but the missing ones in list, and those
    /// where the command printed nothing in exec.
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
    /// Make a folder the root of a group on a git host.
    Init(InitArgs),
    /// Clone what is missing in the root, and update the default branch of every
    /// repository. Outside a root, update those below the folder.
    Sync(SyncArgs),
    /// Show the branch and state of every repository, without asking the host.
    Status(StatusArgs),
    /// List the repositories on disk, or with --remote those on the host.
    #[command(visible_alias = "ls")]
    List(ListArgs),
    /// Run a command in every repository on disk.
    Exec(ExecArgs),
    /// Delete the local branches that are merged, in every repository.
    Prune(PruneArgs),
    /// Check that gitctl can work in this root, and find repositories that do not match
    /// the host.
    Doctor(DoctorArgs),
    /// Remove repositories from disk that you no longer need, and keep those with work
    /// that is nowhere else.
    Clean(CleanArgs),
    /// Log in to the git host of the root, and check that login.
    Auth(AuthArgs),
    /// Show or edit the settings of the root.
    Config(ConfigArgs),
    /// Print the manual page of gitctl or of one of its commands.
    #[command(after_help = MAN_EXAMPLES)]
    Man(ManArgs),
    /// Print the shell completion script of gitctl.
    #[command(after_help = COMPLETIONS_EXAMPLES)]
    Completions(CompletionsArgs),
}

const INIT_EXAMPLES: &str = "\
Examples:
  gitctl init gitlab.com/acme                Make this folder the root of acme
  gitctl init gitlab.com/acme/platform work  Make work/ the root of a subgroup
  gitctl init github.com/acme                Use a GitHub organization or account
  gitctl init gitlab.acme.dev                Use all groups of a company's own host
  gitctl init acme.dev/x --provider gitlab   Say what kind of host it is";

const SYNC_EXAMPLES: &str = "\
Examples:
  gitctl sync                         Sync the root, or the repositories below this folder
  gitctl sync --include 'platform/*'  Sync only the repositories in platform/
  gitctl -C ~/work sync --fetch-only  Fetch every repository below ~/work
  gitctl -o json sync                 Print the results as JSON";

const STATUS_EXAMPLES: &str = "\
Examples:
  gitctl status                         Show the state of every repository
  gitctl status -q                      Show only those that need attention
  gitctl status --include 'platform/*'  Show only the repositories in platform/
  gitctl sync --fetch-only              Fetch first, to see what is new on the host";

const LIST_EXAMPLES: &str = "\
Examples:
  gitctl list              List the repositories on disk
  gitctl list --remote     List those on the host, and say which are on disk
  gitctl list --remote -q  List what the next sync would clone";

const EXEC_EXAMPLES: &str = "\
Examples:
  gitctl exec -q -- git grep -n old_name            Search every repository
  gitctl exec --include 'platform/*' -- cargo test  Test the ones in platform/
  gitctl exec -- sh -c 'git log | wc -l'            Use a shell, e.g. for a pipe";

const PRUNE_EXAMPLES: &str = "\
Examples:
  gitctl prune --dry-run               Show which branches would be deleted
  gitctl prune                         Delete the merged branches of every repository
  gitctl prune --include 'platform/*'  Only in the repositories in platform/
  gitctl sync && gitctl prune          Fetch first, to know what was merged since";

const DOCTOR_EXAMPLES: &str = "\
Examples:
  gitctl doctor                         Check the setup and every repository
  gitctl doctor --fix                   Also repair the repositories renamed on the host
  gitctl doctor --fix --include 'api'   Repair only this one";

const CLEAN_EXAMPLES: &str = "\
Examples:
  gitctl clean platform/old-api           Remove one repository, after asking
  gitctl clean --unused --dry-run         Show the archived and deleted ones that would go
  gitctl clean --unused                   Remove those, after asking
  gitctl clean --force platform/old-api   Remove it with the local work in it";

const AUTH_EXAMPLES: &str = "\
Examples:
  gitctl auth status                                Check the login for the host of this root
  gitctl auth login                                 Log in to that host
  gitctl auth login gitlab.com                      Log in before making a root
  gitctl auth login git.acme.dev --provider gitlab  Say what kind of host it is";

const CONFIG_EXAMPLES: &str = "\
Examples:
  gitctl config show          Print every setting in effect, defaults included
  gitctl config edit          Open the config in your editor
  gitctl -o json config show  Print the settings as JSON";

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
    /// The command to show the manual page of, e.g. `sync` or `auth login`. Without it,
    /// the page of gitctl itself.
    #[arg(value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// Arguments of `gitctl init`.
#[derive(Debug, Args)]
#[command(after_help = INIT_EXAMPLES)]
pub struct InitArgs {
    /// The host and the group on it: a GitLab group or subgroup, or a GitHub
    /// organization or account, e.g. gitlab.com/acme. It is listed with `glab`
    /// or `gh`, which must be logged in to the host.
    ///
    /// On a company's own host, leave the group out for the repos of all its
    /// groups or organizations.
    #[arg(value_name = "HOST[/GROUP]")]
    pub address: Address,

    /// The folder to make the root. Created if missing. Defaults to the
    /// current folder.
    #[arg(value_hint = ValueHint::DirPath)]
    pub folder: Option<PathBuf>,

    /// The kind of host. Needed only when its name has neither `github` nor
    /// `gitlab` in it.
    #[arg(long, value_enum)]
    pub provider: Option<Provider>,
}

/// The values of `--provider`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Provider {
    /// GitHub.
    Github,
    /// GitLab.
    Gitlab,
}

impl From<Provider> for ProviderKind {
    fn from(provider: Provider) -> Self {
        match provider {
            Provider::Github => Self::GitHub,
            Provider::Gitlab => Self::GitLab,
        }
    }
}

/// The flags that select repositories, the same for every command.
#[derive(Debug, Args)]
pub struct SelectionArgs {
    /// Only the repositories whose path matches this glob. Can be repeated.
    #[arg(long, value_name = "GLOB")]
    pub include: Vec<String>,

    /// Leave out the repositories whose path matches this glob. Can be
    /// repeated, and wins over --include.
    #[arg(long, value_name = "GLOB")]
    pub exclude: Vec<String>,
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
    /// The repositories to work with.
    #[command(flatten)]
    pub selection: SelectionArgs,

    /// In a root, do not clone missing repositories. Works without a login too.
    #[arg(long)]
    pub no_clone: bool,

    /// Fetch every repository on disk and change nothing else.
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
    #[arg(short, long, requires = "reset")]
    pub yes: bool,

    /// How many repositories to sync at the same time. Defaults to the root's
    /// config, or 8.
    #[arg(short, long, value_name = "N")]
    pub jobs: Option<NonZeroU16>,

    /// Stop a git operation that runs longer than this, e.g. 30s, 5m, 1h.
    /// Defaults to the root's config, or 5m.
    #[arg(long, value_name = "DURATION", value_parser = parse_duration)]
    pub timeout: Option<Duration>,
}

/// Arguments of `gitctl status`.
#[derive(Debug, Args)]
#[command(after_help = STATUS_EXAMPLES)]
pub struct StatusArgs {
    /// The repositories to work with.
    #[command(flatten)]
    pub selection: SelectionArgs,
}

/// Arguments of `gitctl list`.
#[derive(Debug, Args)]
#[command(after_help = LIST_EXAMPLES)]
pub struct ListArgs {
    /// The repositories to work with.
    #[command(flatten)]
    pub selection: SelectionArgs,

    /// Ask the host of the root for its repositories, and say which are on
    /// disk.
    #[arg(long)]
    pub remote: bool,
}

/// Arguments of `gitctl exec`.
#[derive(Debug, Args)]
#[command(after_help = EXEC_EXAMPLES)]
pub struct ExecArgs {
    /// The repositories to work with.
    #[command(flatten)]
    pub selection: SelectionArgs,

    /// In how many repositories to run at the same time. Defaults to the root's
    /// config, or 8.
    #[arg(short, long, value_name = "N")]
    pub jobs: Option<NonZeroU16>,

    /// Stop the command in a repository where it runs longer than this, e.g.
    /// 30s, 5m, 1h. Defaults to the root's config, or 5m.
    #[arg(long, value_name = "DURATION", value_parser = parse_duration)]
    pub timeout: Option<Duration>,

    /// The program to run in the folder of each repository, and its arguments.
    /// It gets no input and has no terminal.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<OsString>,
}

/// Arguments of `gitctl prune`.
#[derive(Debug, Args)]
#[command(after_help = PRUNE_EXAMPLES)]
pub struct PruneArgs {
    /// The repositories to work with.
    #[command(flatten)]
    pub selection: SelectionArgs,

    /// Delete nothing, and show what would be deleted.
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of `gitctl doctor`.
#[derive(Debug, Args)]
#[command(after_help = DOCTOR_EXAMPLES)]
pub struct DoctorArgs {
    /// The repositories to work with.
    #[command(flatten)]
    pub selection: SelectionArgs,

    /// Move the repositories that were renamed on the host to their new path, and update
    /// their `origin`, where that is safe.
    #[arg(long)]
    pub fix: bool,
}

/// Arguments of `gitctl clean`.
#[derive(Debug, Args)]
#[command(
    after_help = CLEAN_EXAMPLES,
    group(ArgGroup::new("selected").args(["repos", "unused"]).required(true)),
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent command-line flag"
)]
pub struct CleanArgs {
    /// The repositories to remove, by their path in the root, as `gitctl list` shows it.
    #[arg(value_name = "REPO", value_hint = ValueHint::DirPath)]
    pub repos: Vec<String>,

    /// Remove the repositories that are archived or gone from the host.
    #[arg(long)]
    pub unused: bool,

    /// Also remove what has local work or could not be checked. Needs the names of the
    /// repositories.
    #[arg(short, long, conflicts_with = "unused")]
    pub force: bool,

    /// Do not ask for confirmation.
    #[arg(short, long)]
    pub yes: bool,

    /// Remove nothing, and show what would be removed.
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of `gitctl auth`.
#[derive(Debug, Args)]
#[command(after_help = AUTH_EXAMPLES, arg_required_else_help = true)]
pub struct AuthArgs {
    /// What to do.
    #[command(subcommand)]
    pub command: AuthCommand,
}

/// The commands of `gitctl auth`.
#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Log in to a host. `glab` or `gh` asks the questions in the terminal, and keeps the
    /// login.
    Login(HostArgs),
    /// Say whether the login for a host works, and who you are there.
    Status(HostArgs),
}

/// The host that a command of `gitctl auth` is for.
#[derive(Debug, Args)]
pub struct HostArgs {
    /// The host, e.g. gitlab.com. Defaults to the one of the root.
    pub host: Option<Host>,

    /// The kind of host. Needed only when its name has neither `github` nor
    /// `gitlab` in it, and it is not the host of the root.
    #[arg(long, value_enum, requires = "host")]
    pub provider: Option<Provider>,
}

/// Arguments of `gitctl config`.
#[derive(Debug, Args)]
#[command(after_help = CONFIG_EXAMPLES, arg_required_else_help = true)]
pub struct ConfigArgs {
    /// What to do.
    #[command(subcommand)]
    pub command: ConfigCommand,
}

/// The commands of `gitctl config`.
#[derive(Clone, Copy, Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print every setting in effect. Those that the config does not set are marked as
    /// defaults.
    Show,
    /// Open the config in the editor that git uses, and save it if it is valid.
    Edit,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }
}
