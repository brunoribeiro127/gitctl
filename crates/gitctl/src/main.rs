//! Entry point of the `gitctl` binary.

mod output;

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use clap_complete::Shell;
use gitctl::cli::{Cli, Command, Format, SyncArgs};
use gitctl_core::glob::Glob;
use gitctl_core::sync::{self, Options, WhenBlocked};
use output::ProgressLine;
use tracing_subscriber::filter::LevelFilter;

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            // clap exits 2 on bad usage; gitctl has only success and failure.
            // --help and --version also arrive here, printed to stdout.
            let _ = error.print();
            return if error.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    init_logging(cli.verbose);

    let directory = cli.directory.clone().unwrap_or_else(|| PathBuf::from("."));
    match &cli.command {
        Command::Sync(args) => run_sync(&cli, &directory, args),
        Command::Man(args) => print_man_page(args.command.as_deref()),
        Command::Completions(args) => print_completions(args.shell),
    }
}

fn run_sync(cli: &Cli, directory: &Path, args: &SyncArgs) -> ExitCode {
    if !directory.is_dir() {
        eprintln!("error: {} is not a folder", directory.display());
        return ExitCode::FAILURE;
    }
    if args.reset && !args.yes && !confirm_reset(directory) {
        return ExitCode::FAILURE;
    }

    let options = Options {
        only: args.only.iter().map(|glob| Glob::new(glob)).collect(),
        exclude: args.exclude.iter().map(|glob| Glob::new(glob)).collect(),
        fetch_only: args.fetch_only,
        no_switch: args.no_switch,
        when_blocked: if args.autostash {
            WhenBlocked::Autostash
        } else if args.reset {
            WhenBlocked::Reset
        } else {
            WhenBlocked::Skip
        },
        jobs: usize::from(args.jobs),
        timeout: args.timeout,
    };

    let stdout_is_terminal = io::stdout().is_terminal();
    let show_progress =
        cli.output == Format::Text && stdout_is_terminal && io::stderr().is_terminal();
    let result = if show_progress {
        let line = ProgressLine::new();
        let result = sync::sync(directory, &options, &|progress| line.update(progress));
        ProgressLine::clear();
        result
    } else {
        sync::sync(directory, &options, &|_| {})
    };
    let reports = match result {
        Ok(reports) => reports,
        Err(error) => {
            eprintln!("error: cannot read {}: {error}", directory.display());
            return ExitCode::FAILURE;
        }
    };

    let mut stdout = io::stdout().lock();
    let written = match cli.output {
        Format::Text => {
            let color = stdout_is_terminal
                && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
            output::write_text(&mut stdout, &reports, cli.quiet, color)
        }
        Format::Json => output::write_json(&mut stdout, &reports),
    };
    if let Err(error) = written.and_then(|()| stdout.flush()) {
        if error.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("error: cannot write the results: {error}");
        }
        return ExitCode::FAILURE;
    }

    if reports.iter().any(|report| report.outcome.is_error()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Prints the manual page of gitctl, or of its command `name`, as roff.
fn print_man_page(name: Option<&str>) -> ExitCode {
    let mut root = Cli::command();
    // Building names subcommands the way their pages expect: `gitctl-sync`.
    root.build();
    let page = match name {
        None => root,
        Some(name) => {
            let Some(command) = root.find_subcommand(name) else {
                eprintln!("error: gitctl has no command named `{name}`");
                return ExitCode::FAILURE;
            };
            command.clone()
        }
    };
    let mut roff = Vec::new();
    match clap_mangen::Man::new(page).render(&mut roff) {
        Ok(()) => print_bytes(&roff),
        Err(error) => {
            eprintln!("error: cannot render the manual page: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Prints the completion script of gitctl for `shell`.
fn print_completions(shell: Shell) -> ExitCode {
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "gitctl", &mut script);
    print_bytes(&script)
}

/// Writes `bytes` to standard output. A reader that stops early, such as
/// `head`, is a failure but not worth an error message.
fn print_bytes(bytes: &[u8]) -> ExitCode {
    let mut stdout = io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: cannot write to standard output: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Asks in the terminal whether to go ahead with `--reset`. Without a
/// terminal, the answer is no.
fn confirm_reset(directory: &Path) -> bool {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        eprintln!("error: --reset needs --yes when not run in a terminal");
        return false;
    }
    eprint!(
        "Dirty and diverged repos below {} will have their edits stashed and their default branch reset to the remote. Continue? [y/N] ",
        directory.display()
    );
    let _ = io::stderr().flush();
    let mut answer = String::new();
    if io::stdin().lock().read_line(&mut answer).is_err() {
        return false;
    }
    is_yes(&answer)
}

/// Whether a typed answer means yes.
fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Sends logs to stderr at a level chosen by the number of `-v` flags.
fn init_logging(verbosity: u8) {
    let level = match verbosity {
        0 => LevelFilter::WARN,
        1 => LevelFilter::INFO,
        2 => LevelFilter::DEBUG,
        _ => LevelFilter::TRACE,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(io::stderr)
        .init();
}

#[cfg(test)]
mod tests {
    use super::is_yes;

    #[test]
    fn only_y_or_yes_confirms() {
        for answer in ["y\n", "Y", " yes ", "YES\r\n"] {
            assert!(is_yes(answer), "{answer:?}");
        }
        for answer in ["", "\n", "n", "no", "yep", "sure"] {
            assert!(!is_yes(answer), "{answer:?}");
        }
    }
}
