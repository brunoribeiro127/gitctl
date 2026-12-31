//! Tests for how `gitctl` treats its command line as a whole. Spec 001 lists
//! this behavior under "Binary", without criterion IDs.

use std::process::{Command, Stdio};

use clap::CommandFactory;
use gitctl::cli::Cli;

/// Runs gitctl with `args` and returns its exit code.
fn exit_code(args: &[&str]) -> Option<i32> {
    Command::new(env!("CARGO_BIN_EXE_gitctl"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()
        .and_then(|status| status.code())
}

#[test]
fn help_and_version_succeed() {
    assert_eq!(exit_code(&["--help"]), Some(0));
    assert_eq!(exit_code(&["--version"]), Some(0));
}

#[test]
fn a_missing_command_fails() {
    assert_eq!(exit_code(&[]), Some(1));
    assert_eq!(exit_code(&["-q"]), Some(1));
}

#[test]
fn an_unknown_flag_fails() {
    assert_eq!(exit_code(&["sync", "--no-such-flag"]), Some(1));
}

/// Runs gitctl with `args` and returns its exit code and standard output.
fn run(args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_gitctl"))
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// Adds the names of `command` and of all commands in it to `all`, each as the words to
/// type after `gitctl`.
fn add_commands(command: &clap::Command, words: &[String], all: &mut Vec<Vec<String>>) {
    all.push(words.to_vec());
    for inner in command.get_subcommands() {
        let words = [words, &[inner.get_name().to_owned()]].concat();
        add_commands(inner, &words, all);
    }
}

#[test]
fn man_prints_the_page_of_gitctl_and_of_every_command() {
    let mut commands = Vec::new();
    add_commands(&Cli::command(), &[], &mut commands);
    assert!(commands.contains(&vec!["auth".to_owned(), "login".to_owned()]));
    for words in commands {
        let mut args = vec!["man"];
        args.extend(words.iter().map(String::as_str));
        let (code, page) = run(&args);
        assert_eq!(code, Some(0), "{args:?}");
        let name = [&["gitctl".to_owned()], &words[..]].concat().join("-");
        assert!(page.contains(&format!(".TH {name} 1")), "{args:?}: {page}");
    }
}

#[test]
fn man_of_an_unknown_command_fails() {
    assert_eq!(exit_code(&["man", "nope"]), Some(1));
    assert_eq!(exit_code(&["man", "auth", "nope"]), Some(1));
}

#[test]
fn strategies_cannot_be_combined() {
    assert_eq!(exit_code(&["sync", "--fetch-only", "--autostash"]), Some(1));
    assert_eq!(exit_code(&["sync", "--fetch-only", "--reset"]), Some(1));
    assert_eq!(exit_code(&["sync", "--autostash", "--reset"]), Some(1));
}

#[test]
fn completions_print_a_script_for_each_shell() {
    for shell in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let (code, script) = run(&["completions", shell]);
        assert_eq!(code, Some(0), "{shell}");
        assert!(script.contains("gitctl"), "{shell}: {script}");
    }
}

#[test]
fn completions_for_an_unknown_shell_fail() {
    assert_eq!(exit_code(&["completions", "nope"]), Some(1));
}
