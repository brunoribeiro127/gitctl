//! What the tests of several commands share.

use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::{Value, json};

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

/// The folder holding the fake CLIs, compiled on first use. It is in `target`, so every
/// run replaces those of the last one.
fn fake_clis() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fake-clis");
        fs::create_dir_all(&folder).unwrap();
        for program in ["glab", "gh"] {
            compile_fixture(program, &folder);
        }
        folder
    })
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
