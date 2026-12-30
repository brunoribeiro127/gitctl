//! Entry point of the `gitctl` binary.

mod output;

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use clap_complete::Shell;
use gitctl::cli::{Cli, Command, Format, InitArgs, SyncArgs};
use gitctl_core::config::SyncDefaults;
use gitctl_core::glob::Selection;
use gitctl_core::process;
use gitctl_core::root::{self, Root};
use gitctl_core::source::Source;
use gitctl_core::sync::{self, Options, Progress, WhenBlocked};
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
        Command::Init(args) => run_init(&cli, &directory, args),
        Command::Sync(args) => run_sync(&cli, &directory, args),
        Command::Man(args) => print_man_page(args.command.as_deref()),
        Command::Completions(args) => print_completions(args.shell),
    }
}

fn run_init(cli: &Cli, directory: &Path, args: &InitArgs) -> ExitCode {
    if !check_folder(directory) {
        return ExitCode::FAILURE;
    }
    // The folder as the user would write it, without a leading `./`.
    let folder = match (&cli.directory, &args.folder) {
        (Some(directory), Some(folder)) => directory.join(folder),
        (Some(directory), None) => directory.clone(),
        (None, Some(folder)) => folder.clone(),
        (None, None) => PathBuf::new(),
    };
    stop_on_interrupt();
    let show_progress = shows_progress(cli);
    if show_progress {
        output::show_listing(&args.address);
    }
    let result = root::init(args.address.clone(), args.provider.map(Into::into), &folder);
    if show_progress {
        ProgressLine::clear();
    }
    let report = match result {
        Ok(report) => report,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut out = Vec::new();
    let rendered = match cli.output {
        Format::Text => output::write_init_text(&mut out, &report, &root::config_path(&folder)),
        Format::Json => output::write_init_json(&mut out, &report),
    };
    match rendered {
        Ok(()) => print_bytes(&out),
        Err(error) => {
            eprintln!("error: cannot write the results: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Whether to show progress: only to someone who reads the results as text in a
/// terminal.
fn shows_progress(cli: &Cli) -> bool {
    cli.output == Format::Text && io::stdout().is_terminal() && io::stderr().is_terminal()
}

/// Checks that `directory`, the folder to run in, is one, and says so if not.
fn check_folder(directory: &Path) -> bool {
    let is_folder = directory.is_dir();
    if !is_folder {
        eprintln!("error: {} is not a folder", directory.display());
    }
    is_folder
}

/// What to sync.
struct Scope {
    /// The root that the folder is in, with its group.
    root: Option<(Root, Source)>,
    /// The root, or the folder itself when it is in none.
    folder: PathBuf,
    defaults: SyncDefaults,
}

fn sync_scope(directory: &Path) -> Result<Scope, String> {
    match Root::find(directory) {
        Ok(Some(root)) => match root.config() {
            Ok(config) => Ok(Scope {
                folder: root.path().to_path_buf(),
                root: Some((root, config.source)),
                defaults: config.sync,
            }),
            Err(error) => Err(error.to_string()),
        },
        Ok(None) => Ok(Scope {
            root: None,
            folder: directory.to_path_buf(),
            defaults: SyncDefaults::default(),
        }),
        Err(error) => Err(format!("cannot read {}: {error}", directory.display())),
    }
}

/// Makes Ctrl-C and requests to terminate stop the programs gitctl runs, which
/// do not get them themselves, and then gitctl.
fn stop_on_interrupt() {
    let result = ctrlc::set_handler(|| {
        process::stop_all();
        if io::stderr().is_terminal() {
            ProgressLine::clear();
        }
        eprintln!("error: interrupted");
        std::process::exit(1);
    });
    if let Err(error) = result {
        eprintln!("warning: Ctrl-C will not stop git: {error}");
    }
}

fn run_sync(cli: &Cli, directory: &Path, args: &SyncArgs) -> ExitCode {
    if !check_folder(directory) {
        return ExitCode::FAILURE;
    }
    let Scope {
        root,
        folder,
        defaults,
    } = match sync_scope(directory) {
        Ok(scope) => scope,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    if args.reset && !args.yes && !confirm_reset(&folder) {
        return ExitCode::FAILURE;
    }

    let fallback = Options::default();
    let options = Options {
        in_root: defaults.selection,
        in_run: Selection::new(&args.include, &args.exclude),
        no_clone: args.no_clone,
        fetch_only: args.fetch_only,
        no_switch: args.no_switch,
        when_blocked: if args.autostash {
            WhenBlocked::Autostash
        } else if args.reset {
            WhenBlocked::Reset
        } else {
            WhenBlocked::Skip
        },
        jobs: args
            .jobs
            .or(defaults.jobs)
            .map_or(fallback.jobs, |jobs| usize::from(jobs.get())),
        timeout: args
            .timeout
            .or(defaults.timeout)
            .unwrap_or(fallback.timeout),
    };

    let stdout_is_terminal = io::stdout().is_terminal();
    stop_on_interrupt();
    let line = shows_progress(cli).then(ProgressLine::new);
    let on_progress = |progress: Progress<'_>| {
        if let Some(line) = &line {
            line.update(progress);
        }
    };
    let result = match &root {
        Some((root, source)) => sync::sync_root(root, source, &options, &on_progress),
        None => sync::sync(&folder, &options, &on_progress),
    };
    if line.is_some() {
        ProgressLine::clear();
    }
    let reports = match result {
        Ok(reports) => reports,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };

    let mut stdout = io::stdout().lock();
    let written = match cli.output {
        Format::Text => {
            let color = stdout_is_terminal
                && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
            output::write_sync_text(&mut stdout, &reports, cli.quiet, color)
        }
        Format::Json => output::write_sync_json(&mut stdout, &reports),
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
