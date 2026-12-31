//! Entry point of the `gitctl` binary.

mod output;
mod progress_line;

use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue};
use clap::{CommandFactory, Parser};
use clap_complete::Shell;
use gitctl::cli::{
    Cli, Command, DoctorArgs, ExecArgs, Format, InitArgs, ListArgs, PruneArgs, SelectionArgs,
    StatusArgs, SyncArgs,
};
use gitctl_core::config::Limits;
use gitctl_core::doctor;
use gitctl_core::exec;
use gitctl_core::glob::{RepoFilter, Selection};
use gitctl_core::list;
use gitctl_core::process;
use gitctl_core::progress::Progress;
use gitctl_core::prune;
use gitctl_core::root::{self, Root};
use gitctl_core::source::Source;
use gitctl_core::status;
use gitctl_core::sync::{self, Options, RootReport, WhenBlocked};
use output::{Code, Row};
use progress_line::ProgressLine;
use tracing_subscriber::filter::LevelFilter;

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(mut error) => {
            if lacks_dashes(std::env::args_os()) {
                let tip = "put `--` before the command to run, and options of gitctl before it";
                error.insert(
                    ContextKind::Suggested,
                    ContextValue::StyledStrs(vec![tip.into()]),
                );
            }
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
        Command::Status(args) => run_status(&cli, &directory, args),
        Command::List(args) => run_list(&cli, &directory, args),
        Command::Exec(args) => run_exec(&cli, &directory, args),
        Command::Prune(args) => run_prune(&cli, &directory, args),
        Command::Doctor(args) => run_doctor(&cli, &directory, args),
        Command::Man(args) => print_man_page(args.command.as_deref()),
        Command::Completions(args) => print_completions(args.shell),
    }
}

/// Whether `args`, which are not valid, are for `gitctl exec` but have no `--`.
fn lacks_dashes(args: impl Iterator<Item = OsString>) -> bool {
    let args: Vec<_> = args.collect();
    !args.iter().any(|arg| arg == "--")
        && Cli::command()
            .ignore_errors(true)
            .try_get_matches_from(args)
            .is_ok_and(|matches| matches.subcommand_name() == Some("exec"))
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
        progress_line::show_listing(&args.address);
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

/// Does `work` while a progress line, if there is to be one, shows how far it is.
/// `action` is what is done to the repos, e.g. `syncing`.
fn with_progress<T>(
    cli: &Cli,
    action: &'static str,
    work: impl FnOnce(&(dyn Fn(Progress<'_>) + Sync)) -> T,
) -> T {
    if !shows_progress(cli) {
        return work(&|_| {});
    }
    let line = ProgressLine::new(action);
    let result = work(&|progress| line.update(progress));
    ProgressLine::clear();
    result
}

/// Checks that `directory`, the folder to run in, is one, and says so if not.
fn check_folder(directory: &Path) -> bool {
    let is_folder = directory.is_dir();
    if !is_folder {
        eprintln!("error: {} is not a folder", directory.display());
    }
    is_folder
}

/// What a command works with.
struct Scope {
    /// The root that the folder is in, with its group.
    root: Option<(Root, Source)>,
    /// The root, or the folder itself when it is in none.
    folder: PathBuf,
    /// The repos to work with.
    filter: RepoFilter,
    /// Defaults for sync.
    sync: Limits,
    /// Defaults for exec.
    exec: Limits,
}

/// Finds the scope of a command run in `directory`, or says why it has none.
fn find_scope(directory: &Path, selection: &SelectionArgs) -> Option<Scope> {
    if !check_folder(directory) {
        return None;
    }
    let in_run = Selection::new(&selection.include, &selection.exclude);
    match scope_of(directory, in_run) {
        Ok(scope) => Some(scope),
        Err(error) => {
            eprintln!("error: {error}");
            None
        }
    }
}

fn scope_of(directory: &Path, in_run: Selection) -> Result<Scope, String> {
    match Root::find(directory) {
        Ok(Some(root)) => match root.config() {
            Ok(config) => Ok(Scope {
                folder: root.path().to_path_buf(),
                root: Some((root, config.source)),
                filter: RepoFilter {
                    in_root: config.selection,
                    in_run,
                },
                sync: config.sync,
                exec: config.exec,
            }),
            Err(error) => Err(error.to_string()),
        },
        Ok(None) => Ok(Scope {
            root: None,
            folder: directory.to_path_buf(),
            filter: RepoFilter {
                in_root: Selection::default(),
                in_run,
            },
            sync: Limits::default(),
            exec: Limits::default(),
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
        eprintln!("warning: Ctrl-C will not stop what gitctl runs: {error}");
    }
}

fn run_sync(cli: &Cli, directory: &Path, args: &SyncArgs) -> ExitCode {
    let Some(Scope {
        root,
        folder,
        filter,
        sync: defaults,
        ..
    }) = find_scope(directory, &args.selection)
    else {
        return ExitCode::FAILURE;
    };
    if args.reset && !args.yes && !confirm_reset(&folder) {
        return ExitCode::FAILURE;
    }

    let fallback = Options::default();
    let options = Options {
        filter,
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

    stop_on_interrupt();
    let result = with_progress(cli, "syncing", |on_progress| match &root {
        Some((root, source)) => sync::sync_root(root, source, &options, on_progress),
        None => sync::sync(&folder, &options, on_progress).map(|repos| RootReport {
            repos,
            not_compared: None,
        }),
    });
    let RootReport {
        repos,
        not_compared,
    } = match result {
        Ok(report) => report,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(reason) = not_compared {
        eprintln!("warning: the repos on disk were not compared with the host: {reason}");
    }

    print_rows(cli, &repos.iter().map(Row::from).collect::<Vec<_>>())
}

fn run_status(cli: &Cli, directory: &Path, args: &StatusArgs) -> ExitCode {
    let Some(scope) = find_scope(directory, &args.selection) else {
        return ExitCode::FAILURE;
    };
    stop_on_interrupt();
    match status::status(&scope.folder, &scope.filter) {
        Ok(repos) => print_rows(cli, &repos.iter().map(Row::from).collect::<Vec<_>>()),
        Err(error) => {
            eprintln!("error: cannot read {}: {error}", scope.folder.display());
            ExitCode::FAILURE
        }
    }
}

fn run_list(cli: &Cli, directory: &Path, args: &ListArgs) -> ExitCode {
    let Some(scope) = find_scope(directory, &args.selection) else {
        return ExitCode::FAILURE;
    };
    let result = if args.remote {
        let Some((root, source)) = &scope.root else {
            eprintln!(
                "error: not in a root, so there is no host to ask. Run `gitctl init` to make one, or leave out --remote"
            );
            return ExitCode::FAILURE;
        };
        stop_on_interrupt();
        let show_progress = shows_progress(cli);
        if show_progress {
            progress_line::show_listing(source);
        }
        let result = list::on_host(root, source, &scope.filter).map_err(|error| error.to_string());
        if show_progress {
            ProgressLine::clear();
        }
        result
    } else {
        list::on_disk(&scope.folder, &scope.filter)
            .map_err(|error| format!("cannot read {}: {error}", scope.folder.display()))
    };
    match result {
        Ok(repos) => print_rows(cli, &repos.iter().map(Row::from).collect::<Vec<_>>()),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_exec(cli: &Cli, directory: &Path, args: &ExecArgs) -> ExitCode {
    // clap makes sure that there is one.
    let Some((program, program_args)) = args.command.split_first() else {
        return ExitCode::FAILURE;
    };
    let Some(scope) = find_scope(directory, &args.selection) else {
        return ExitCode::FAILURE;
    };
    let fallback = exec::Options::default();
    let options = exec::Options {
        filter: scope.filter,
        jobs: args
            .jobs
            .or(scope.exec.jobs)
            .map_or(fallback.jobs, |jobs| usize::from(jobs.get())),
        timeout: args
            .timeout
            .or(scope.exec.timeout)
            .unwrap_or(fallback.timeout),
    };

    stop_on_interrupt();
    let result = with_progress(cli, "running", |on_progress| {
        exec::exec(&scope.folder, program, program_args, &options, on_progress)
    });
    match result {
        Ok(runs) => print_rows(cli, &runs.iter().map(Row::from).collect::<Vec<_>>()),
        Err(error) => {
            eprintln!("error: cannot read {}: {error}", scope.folder.display());
            ExitCode::FAILURE
        }
    }
}

fn run_prune(cli: &Cli, directory: &Path, args: &PruneArgs) -> ExitCode {
    let Some(scope) = find_scope(directory, &args.selection) else {
        return ExitCode::FAILURE;
    };
    let options = prune::Options {
        filter: scope.filter,
        dry_run: args.dry_run,
    };
    stop_on_interrupt();
    let source = scope.root.as_ref().map(|(_, source)| source);
    let result = with_progress(cli, "pruning", |on_progress| {
        prune::prune(&scope.folder, source, &options, on_progress)
    });
    match result {
        Ok(repos) => print_rows(cli, &repos.iter().map(Row::from).collect::<Vec<_>>()),
        Err(error) => {
            eprintln!("error: cannot read {}: {error}", scope.folder.display());
            ExitCode::FAILURE
        }
    }
}

fn run_doctor(cli: &Cli, directory: &Path, args: &DoctorArgs) -> ExitCode {
    if !check_folder(directory) {
        return ExitCode::FAILURE;
    }
    // Its config is one of the things to check, so it is not read here.
    let root = match Root::find(directory) {
        Ok(Some(root)) => root,
        Ok(None) => {
            eprintln!(
                "error: not in a root, so there is nothing to check. Run `gitctl init` to make one"
            );
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("error: cannot read {}: {error}", directory.display());
            return ExitCode::FAILURE;
        }
    };
    let options = doctor::Options {
        selection: Selection::new(&args.selection.include, &args.selection.exclude),
        fix: args.fix,
    };
    stop_on_interrupt();
    let result = with_progress(cli, "checking", |on_progress| {
        doctor::doctor(&root, &options, on_progress)
    });
    match result {
        Ok(report) => {
            let rows: Option<Vec<_>> = report
                .repos
                .as_ref()
                .map(|repos| repos.iter().map(Row::from).collect());
            let fails = report.checks.iter().any(|check| check.result.fails_run())
                || rows.iter().flatten().any(|row| row.code.fails_run());
            print_results(fails, |out, color| match cli.output {
                Format::Text => output::write_doctor_text(
                    out,
                    &report.checks,
                    rows.as_deref(),
                    cli.quiet,
                    color,
                ),
                Format::Json => output::write_doctor_json(out, &report.checks, rows.as_deref()),
            })
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Prints the results, and fails if one of them makes the run fail.
fn print_rows<C: Code>(cli: &Cli, rows: &[Row<'_, C>]) -> ExitCode {
    let fails = rows.iter().any(|row| row.code.fails_run());
    print_results(fails, |out, color| match cli.output {
        Format::Text => output::write_text(out, rows, cli.quiet, color),
        Format::Json => output::write_json(out, rows),
    })
}

/// Prints what `write` writes, which is told whether to use colors. Fails if that is not
/// possible, or if the run `fails` because of its results.
fn print_results(
    fails: bool,
    write: impl FnOnce(&mut io::StdoutLock<'_>, bool) -> io::Result<()>,
) -> ExitCode {
    let mut stdout = io::stdout().lock();
    let color =
        stdout.is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    let written = write(&mut stdout, color);
    if let Err(error) = written.and_then(|()| stdout.flush()) {
        if error.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("error: cannot write the results: {error}");
        }
        return ExitCode::FAILURE;
    }
    if fails {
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
