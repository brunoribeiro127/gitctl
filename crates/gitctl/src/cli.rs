//! Command-line arguments of gitctl.

use clap::Parser;

/// Work across many git repositories as if they were one.
#[derive(Debug, Parser)]
#[command(name = "gitctl", version, about, arg_required_else_help = true)]
pub(crate) struct Cli {
    /// Increase log verbosity (-v, -vv, -vvv). Logs go to stderr.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub(crate) verbose: u8,

    /// Print the CLI reference as markdown, for the docs site.
    #[arg(long, hide = true)]
    pub(crate) markdown_help: bool,
}
