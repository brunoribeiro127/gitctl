//! The login of the fake `glab` and `gh`, which asks a question in the terminal.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::{fs, io};

/// Logs in when the answer is `y`: the file `logged-out` in `folder` is deleted, unless
/// there is one named `login-is-refused`.
pub fn log_in(folder: &Path) -> ExitCode {
    print!("Log in with a browser? [y/N] ");
    io::stdout().flush().expect("the question can be shown");
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .expect("the answer can be read");
    if answer.trim() != "y" {
        eprintln!("the login was cancelled");
        return ExitCode::FAILURE;
    }
    if !folder.join("login-is-refused").exists() {
        fs::remove_file(folder.join("logged-out")).expect("nobody is logged in yet");
    }
    ExitCode::SUCCESS
}
