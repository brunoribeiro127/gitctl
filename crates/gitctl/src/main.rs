//! Entry point of the `gitctl` binary.

mod output;
mod progress_line;

use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::error::{ContextKind, ContextValue};
use clap::{CommandFactory, Parser};
use clap_complete::Shell;
use gitctl::cli::{
    AuthCommand, CleanArgs, Cli, Command, ConfigCommand, DoctorArgs, ExecArgs, Format, InitArgs,
    ListArgs, PruneArgs, SelectionArgs, StatusArgs, SyncArgs,
};
use gitctl_core::auth::LoginTarget;
use gitctl_core::clean::{self, CleanReport, Cleaned, Selected};
use gitctl_core::config::Limits;
use gitctl_core::config::edit::{ConfigEdit, EditResult};
use gitctl_core::discover::Leftover;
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
    #[cfg(windows)]
    if process::is_stop_request() {
        return ExitCode::SUCCESS;
    }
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
        Command::Clean(args) => run_clean(&cli, &directory, args),
        Command::Auth(args) => run_auth(&cli, &directory, &args.command),
        Command::Config(args) => run_config(&cli, &directory, args.command),
        Command::Man(args) => print_man_page(&args.command),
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

/// The root that `directory` is in, for a command that only works in one. `None` if there
/// is nothing to `verb`, after saying why.
fn find_root(directory: &Path, verb: &str) -> Option<Root> {
    if !check_folder(directory) {
        return None;
    }
    match Root::find(directory) {
        Ok(Some(root)) => return Some(root),
        Ok(None) => eprintln!(
            "error: not in a root, so there is nothing to {verb}. Run `gitctl init` to make one"
        ),
        Err(error) => eprintln!("error: cannot read {}: {error}", directory.display()),
    }
    None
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

/// Whether the user's editor is open. Ctrl-C is a key like any other in many editors.
static IS_EDITOR_OPEN: AtomicBool = AtomicBool::new(false);

/// Makes Ctrl-C and requests to terminate stop the programs gitctl runs, which
/// do not get them themselves, and then gitctl. Not while the user's editor is open.
fn stop_on_interrupt() {
    let result = ctrlc::set_handler(|| {
        if IS_EDITOR_OPEN.load(Ordering::SeqCst) {
            return;
        }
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
            leftovers: Vec::new(),
        }),
    });
    let RootReport {
        repos,
        not_compared,
        leftovers,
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
    warn_about_leftovers(&leftovers);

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
    // Its config is one of the things to check, so it is not read here.
    let Some(root) = find_root(directory, "check") else {
        return ExitCode::FAILURE;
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

fn run_clean(cli: &Cli, directory: &Path, args: &CleanArgs) -> ExitCode {
    let Some(root) = find_root(directory, "clean") else {
        return ExitCode::FAILURE;
    };
    match clean_root(cli, &root, args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn clean_root(cli: &Cli, root: &Root, args: &CleanArgs) -> Result<ExitCode, String> {
    let config = root.config().map_err(|error| error.to_string())?;
    let selected = if args.unused {
        Selected::Unused
    } else {
        Selected::Named {
            repos: args.repos.clone(),
            force: args.force,
        }
    };

    stop_on_interrupt();
    let plan = with_progress(cli, "checking", |on_progress| {
        clean::plan(root, &config, &selected, on_progress)
    })
    .map_err(|error| error.to_string())?;
    if plan.reports().is_empty() {
        eprintln!("no repo is archived or gone from the host");
    }
    let removable = plan.removable();
    if args.dry_run || removable == 0 {
        return Ok(print_clean(cli, plan.reports()));
    }
    if !args.yes && !confirm_clean(plan.reports(), removable) {
        return Ok(ExitCode::FAILURE);
    }
    let Cleaned { repos, leftovers } =
        with_progress(cli, "removing", |on_progress| plan.remove(on_progress))
            .map_err(|error| error.to_string())?;
    warn_about_leftovers(&leftovers);
    Ok(print_clean(cli, &repos))
}

fn print_clean(cli: &Cli, reports: &[CleanReport]) -> ExitCode {
    print_rows(cli, &reports.iter().map(Row::from).collect::<Vec<_>>())
}

/// Shows what would be removed and what not, and asks whether to go ahead. All of it goes
/// to stderr, so that stdout only has the results.
fn confirm_clean(reports: &[CleanReport], removable: usize) -> bool {
    let mut stderr = io::stderr().lock();
    let color = uses_color(&stderr);
    let rows: Vec<_> = reports.iter().map(Row::from).collect();
    // If it cannot be shown, the question cannot be read either.
    let is_shown = output::write_text(&mut stderr, &rows, false, color)
        .and_then(|()| writeln!(stderr))
        .is_ok();
    drop(stderr);
    let repos = output::repos_text(removable);
    is_shown
        && confirm(
            "removing repos",
            &format!("Remove {repos} from disk? This cannot be undone."),
        )
}

fn run_auth(cli: &Cli, directory: &Path, command: &AuthCommand) -> ExitCode {
    if !check_folder(directory) {
        return ExitCode::FAILURE;
    }
    match auth(cli, directory, command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn auth(cli: &Cli, directory: &Path, command: &AuthCommand) -> Result<ExitCode, String> {
    let (AuthCommand::Login(args) | AuthCommand::Status(args)) = command;
    let target = LoginTarget::find(directory, args.host.clone(), args.provider.map(Into::into))
        .map_err(|error| error.to_string())?;
    stop_on_interrupt();
    if matches!(command, AuthCommand::Login(_)) {
        check_can_use_terminal(cli, "logging in")?;
        target.log_in().map_err(|error| error.to_string())?;
    }
    let report = target.check();
    Ok(print_results(
        report.state.fails_run(),
        |out, color| match cli.output {
            Format::Text => output::write_login_text(out, &report, cli.quiet, color),
            Format::Json => output::write_login_json(out, &report),
        },
    ))
}

/// Checks that `action` can have the terminal to itself.
fn check_can_use_terminal(cli: &Cli, action: &str) -> Result<(), String> {
    if cli.output == Format::Json {
        return Err(format!("{action} has no JSON output. Leave out `-o json`"));
    }
    let has_terminal =
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal();
    if has_terminal {
        Ok(())
    } else {
        Err(format!("{action} needs a terminal"))
    }
}

fn run_config(cli: &Cli, directory: &Path, command: ConfigCommand) -> ExitCode {
    let verb = match command {
        ConfigCommand::Show => "show",
        ConfigCommand::Edit => "edit",
    };
    let Some(root) = find_root(directory, verb) else {
        return ExitCode::FAILURE;
    };
    let result = match command {
        ConfigCommand::Show => show_config(cli, &root),
        ConfigCommand::Edit => edit_config(cli, &root),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn show_config(cli: &Cli, root: &Root) -> Result<ExitCode, String> {
    let settings = root.settings().map_err(|error| error.to_string())?;
    Ok(print_results(false, |out, _| match cli.output {
        Format::Text => output::write_settings_text(out, &settings),
        Format::Json => output::write_settings_json(out, &settings),
    }))
}

fn edit_config(cli: &Cli, root: &Root) -> Result<ExitCode, String> {
    check_can_use_terminal(cli, "editing the config")?;
    stop_on_interrupt();
    let config = root::config_path(root.path());
    // Short when it is below the current folder.
    let config = std::env::current_dir()
        .ok()
        .and_then(|current| config.strip_prefix(current).ok())
        .unwrap_or(&config)
        .display();
    let mut edit = ConfigEdit::new(root).map_err(|error| error.to_string())?;
    loop {
        IS_EDITOR_OPEN.store(true, Ordering::SeqCst);
        let result = edit.open_editor();
        IS_EDITOR_OPEN.store(false, Ordering::SeqCst);
        match result.map_err(|error| error.to_string())? {
            EditResult::Saved => return Ok(print_bytes(format!("updated {config}\n").as_bytes())),
            EditResult::Unchanged => {
                return Ok(print_bytes(format!("no changes to {config}\n").as_bytes()));
            }
            EditResult::NotValid(problem) => {
                eprintln!("error: the config is not valid: {problem}");
                if !asks_to_edit_again() {
                    eprintln!("no changes to {config}");
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
    }
}

/// Asks whether to open the editor again. Only a clear no drops what the user typed.
fn asks_to_edit_again() -> bool {
    ask("Edit again? [Y/n]").is_some_and(|answer| !is_no(&answer))
}

/// Whether a typed answer means no.
fn is_no(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "n" | "no")
}

/// Says what earlier runs left behind that cannot be deleted.
fn warn_about_leftovers(leftovers: &[Leftover]) {
    for Leftover { path, reason } in leftovers {
        eprintln!(
            "warning: cannot delete {}, which an earlier run left behind: {reason}. Delete it yourself once that is solved",
            path.display()
        );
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
    let color = uses_color(&stdout);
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

/// Whether to use colors in what is written to `stream`.
fn uses_color(stream: &impl IsTerminal) -> bool {
    stream.is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
}

/// Prints the manual page of gitctl, or of its command `names`, such as `auth login`, as
/// roff.
fn print_man_page(names: &[String]) -> ExitCode {
    let mut root = Cli::command();
    // Building names subcommands the way their pages expect: `gitctl-sync`.
    root.build();
    let page = names
        .iter()
        .try_fold(&root, |command, name| command.find_subcommand(name));
    let Some(page) = page.cloned() else {
        eprintln!("error: gitctl has no command named `{}`", names.join(" "));
        return ExitCode::FAILURE;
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

/// Asks whether to go ahead with `--reset`.
fn confirm_reset(directory: &Path) -> bool {
    confirm(
        "--reset",
        &format!(
            "Dirty and diverged repos below {} will have their edits stashed and their default branch reset to the remote. Continue?",
            directory.display()
        ),
    )
}

/// Asks `question` in the terminal. Without a terminal the answer is no, and it says that
/// `action` needs `--yes`.
fn confirm(action: &str, question: &str) -> bool {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        eprintln!("error: {action} needs --yes when not run in a terminal");
        return false;
    }
    ask(&format!("{question} [y/N]")).is_some_and(|answer| is_yes(&answer))
}

/// Asks `question` in the terminal and returns the line that is typed. `None` if the input
/// has ended, e.g. with Ctrl-D.
fn ask(question: &str) -> Option<String> {
    eprint!("{question} ");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    match io::stdin().lock().read_line(&mut answer) {
        Ok(1..) => Some(answer),
        Ok(0) | Err(_) => None,
    }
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
    use super::{is_no, is_yes};

    #[test]
    fn only_y_or_yes_confirms() {
        for answer in ["y\n", "Y", " yes ", "YES\r\n"] {
            assert!(is_yes(answer), "{answer:?}");
        }
        for answer in ["", "\n", "n", "no", "yep", "sure"] {
            assert!(!is_yes(answer), "{answer:?}");
        }
    }

    #[test]
    fn only_n_or_no_declines() {
        for answer in ["n\n", "N", " no ", "NO\r\n"] {
            assert!(is_no(answer), "{answer:?}");
        }
        for answer in ["\n", "y", "yes", "nope", "what"] {
            assert!(!is_no(answer), "{answer:?}");
        }
    }
}
