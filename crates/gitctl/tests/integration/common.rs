//! What the tests of several commands share.

use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::{Value, json};
use tempfile::TempDir;

/// The config `gitctl init gitlab.com/acme` writes.
pub const CONFIG: &str = r#"[source]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
"#;

/// A repo as GitHub describes it. `path` is the owner and the name.
pub fn github_repo(path: &str) -> Value {
    json!({
        "full_name": path,
        "owner": { "login": path.split('/').next().unwrap() },
        "archived": false,
        "ssh_url": format!("git@github.com:{path}.git"),
        "clone_url": format!("https://github.com/{path}.git"),
    })
}

/// Makes the fake `gh` in `folder` know `account`, which is an `Organization` or
/// a `User`, with the repos in its own list.
pub fn github_account(folder: &Path, account: &str, kind: &str, repos: &[Value]) {
    let list = if kind == "Organization" {
        "orgs"
    } else {
        "users"
    };
    fs::write(
        folder.join(format!("users-{account}")),
        json!({ "login": account, "type": kind }).to_string(),
    )
    .unwrap();
    fs::write(
        folder.join(format!("{list}-{account}-repos")),
        json!(repos).to_string(),
    )
    .unwrap();
}

/// The value of `PATH` that puts the fake `glab` and `gh` before the real ones.
/// They answer from the folders in the `FAKE_GLAB` and `FAKE_GH` variables.
pub fn path_with_fake_clis() -> OsString {
    let mut path = OsString::from(fake_clis());
    path.push(if cfg!(windows) { ";" } else { ":" });
    path.push(std::env::var_os("PATH").unwrap());
    path
}

/// The folder holding the fake CLIs, compiled on first use.
fn fake_clis() -> &'static Path {
    static FOLDER: OnceLock<TempDir> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = tempfile::tempdir().unwrap();
            for program in ["glab", "gh"] {
                compile_fixture(program, folder.path());
            }
            folder
        })
        .path()
}

/// Compiles the program `name` of the fixtures into `folder`, and returns its path.
pub fn compile_fixture(name: &str, folder: &Path) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let program = folder.join(format!("{name}{EXE_SUFFIX}"));
    let status = Command::new("rustc")
        .args(["--edition", "2024", "-o"])
        .arg(&program)
        .arg(fixtures.join(format!("{name}.rs")))
        .status()
        .unwrap();
    assert!(status.success(), "the fixture {name} does not compile");
    program
}

/// The arguments that make the program `script` run `command` in a terminal of its own.
/// It types there what it gets as input, and prints what the terminal shows. Windows has
/// no such program.
#[cfg(unix)]
pub fn script_args(command: &[&str]) -> Vec<String> {
    let mut args = vec!["-q".to_owned()];
    if cfg!(target_os = "macos") {
        args.push("/dev/null".to_owned());
        args.extend(command.iter().map(|&word| word.to_owned()));
    } else {
        // On Linux it takes the command as one text for a shell.
        let quoted: Vec<_> = command
            .iter()
            .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
            .collect();
        args.extend(["-ec".to_owned(), quoted.join(" "), "/dev/null".to_owned()]);
    }
    args
}
