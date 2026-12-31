//! A stand-in for `glab`, compiled and put on `PATH` by the tests.
//!
//! It answers from files in the folder `FAKE_GLAB` names: `calls` gets a line
//! per call, `logged-out` is the error that fails the login check,
//! `projects.json` is the list of projects, `failure` is the error that ends the
//! listing, and `protocol` is the git protocol, SSH without the file. `protocol-failure` is
//! the error when asked for it.
//!
//! `auth login` is in `login.rs`.
//!
//! One project is answered with the file of its path, with `-` for `/`, e.g.
//! `project-acme-api`. Without the file it is not found. If there is one ending in
//! `.failure` instead, the call fails with that error. The merge requests of a commit
//! are in `project-acme-api-repository-commits-<commit>-merge_requests`.

mod login;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, fs};

fn main() -> ExitCode {
    let folder = PathBuf::from(env::var_os("FAKE_GLAB").expect("FAKE_GLAB is set"));
    let args: Vec<String> = env::args().skip(1).collect();
    let mut calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("calls"))
        .expect("calls can be written");
    writeln!(calls, "{}", args.join(" ")).expect("calls can be written");

    if args == ["--version"] {
        println!("glab 1.80.0 (abc1234)");
        return ExitCode::SUCCESS;
    }
    if args[0] == "auth" {
        return login::log_in(&folder);
    }
    if args.starts_with(&["api".to_owned(), "user".to_owned()]) {
        if let Ok(failure) = fs::read_to_string(folder.join("logged-out")) {
            eprintln!("{failure}");
            return ExitCode::FAILURE;
        }
        println!(r#"{{"username":"ana"}}"#);
        return ExitCode::SUCCESS;
    }
    if args.starts_with(&["config".to_owned(), "get".to_owned()]) {
        if let Ok(failure) = fs::read_to_string(folder.join("protocol-failure")) {
            eprintln!("{failure}");
            return ExitCode::FAILURE;
        }
        let protocol = fs::read_to_string(folder.join("protocol"));
        println!("{}", protocol.as_deref().unwrap_or("ssh"));
        return ExitCode::SUCCESS;
    }
    let project = args[1].strip_prefix("projects/");
    if let Some(path) = project {
        let path = path.split('?').next().unwrap_or_default();
        let file = format!("project-{}", path.replace("%2F", "-").replace('/', "-"));
        let missing = if path.contains("/commits/") {
            "glab: 404 Commit Not Found (HTTP 404)"
        } else {
            "glab: 404 Project Not Found (HTTP 404)"
        };
        if let Ok(project) = fs::read_to_string(folder.join(&file)) {
            print!("{project}");
            return ExitCode::SUCCESS;
        }
        let failure = fs::read_to_string(folder.join(file + ".failure"));
        eprintln!("{}", failure.as_deref().unwrap_or(missing));
        return ExitCode::FAILURE;
    }
    if let Ok(projects) = fs::read_to_string(folder.join("projects.json")) {
        print!("{projects}");
    }
    if let Ok(failure) = fs::read_to_string(folder.join("failure")) {
        eprintln!("{failure}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
