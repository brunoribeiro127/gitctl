//! Development tasks for gitctl, run with `cargo xtask <task>`.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask docs";

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("docs") {
        docs()
    } else {
        eprintln!("{USAGE}");
        ExitCode::FAILURE
    }
}

/// Writes the command-line reference for the docs site, from the same
/// definitions the binary parses, so the page always matches the real
/// arguments.
fn docs() -> ExitCode {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/src/cli.md");
    let markdown = clap_markdown::help_markdown::<gitctl::cli::Cli>();
    match fs::write(&path, markdown) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: cannot write {}: {error}", path.display());
            ExitCode::FAILURE
        }
    }
}
