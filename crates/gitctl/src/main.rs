//! Entry point of the `gitctl` binary.

mod cli;

use clap::Parser;
use cli::Cli;
use tracing_subscriber::filter::LevelFilter;

fn main() {
    let cli = Cli::parse();
    if cli.markdown_help {
        clap_markdown::print_help_markdown::<Cli>();
        return;
    }
    init_logging(cli.verbose);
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
        .with_writer(std::io::stderr)
        .init();
}
