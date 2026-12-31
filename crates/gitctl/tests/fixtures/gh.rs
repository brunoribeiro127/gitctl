//! A stand-in for `gh`, compiled and put on `PATH` by the tests.
//!
//! It answers from files in the folder `FAKE_GH` names: `calls` gets a line per
//! call, `logged-out` is the error that fails the login check, and `protocol` is
//! the git protocol, SSH without the file. `auth login` is in `login.rs`.
//!
//! An endpoint of the API is answered with the file of its name, without the
//! parameters and with `-` for `/`, e.g. `orgs-acme-repos`. Without the file it is
//! not found, or for a commit, not known. If there is also one ending in `.failure`, the call fails with that
//! error after printing the first.

mod login;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, fs};

fn main() -> ExitCode {
    let folder = PathBuf::from(env::var_os("FAKE_GH").expect("FAKE_GH is set"));
    let args: Vec<String> = env::args().skip(1).collect();
    let mut calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join("calls"))
        .expect("calls can be written");
    writeln!(calls, "{}", args.join(" ")).expect("calls can be written");

    let read = |file: &str| fs::read_to_string(folder.join(file));
    if args[0] == "--version" {
        println!("gh version 2.60.0 (2026-10-01)");
        return ExitCode::SUCCESS;
    }
    if args[0] == "auth" {
        return login::log_in(&folder);
    }
    if args[0] == "config" {
        println!("{}", read("protocol").as_deref().unwrap_or("ssh"));
        return ExitCode::SUCCESS;
    }
    let endpoint = args[1].split('?').next().unwrap_or_default();
    if endpoint == "user" {
        if let Ok(failure) = read("logged-out") {
            eprintln!("{failure}");
            return ExitCode::FAILURE;
        }
        println!(r#"{{"login":"ana"}}"#);
        return ExitCode::SUCCESS;
    }
    let file = endpoint.replace('/', "-");
    let Ok(answer) = read(&file) else {
        if endpoint.contains("/commits/") {
            eprintln!("gh: No commit found for SHA (HTTP 422)");
            return ExitCode::FAILURE;
        }
        println!(r#"{{"message":"Not Found","status":"404"}}"#);
        eprintln!("gh: Not Found (HTTP 404)");
        return ExitCode::FAILURE;
    };
    print!("{answer}");
    if let Ok(failure) = read(&format!("{file}.failure")) {
        eprintln!("{failure}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
