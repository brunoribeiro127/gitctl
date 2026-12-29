//! What the tests of several commands share.

use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use tempfile::TempDir;

/// The config `gitctl init gitlab.com/acme` writes.
pub const CONFIG: &str = r#"[[sources]]
provider = "gitlab"
host = "gitlab.com"
group = "acme"
"#;

/// The value of `PATH` that puts the fake `glab` before a real one. The fake
/// answers from the folder in the `FAKE_GLAB` variable.
pub fn path_with_fake_glab() -> OsString {
    let mut path = OsString::from(fake_glab());
    path.push(if cfg!(windows) { ";" } else { ":" });
    path.push(std::env::var_os("PATH").unwrap());
    path
}

/// The folder holding the fake `glab`, compiled on first use.
fn fake_glab() -> &'static Path {
    static FOLDER: OnceLock<TempDir> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = tempfile::tempdir().unwrap();
            let status = Command::new("rustc")
                .args(["--edition", "2024", "-o"])
                .arg(folder.path().join(format!("glab{EXE_SUFFIX}")))
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/glab.rs"))
                .status()
                .unwrap();
            assert!(status.success(), "the fake glab does not compile");
            folder
        })
        .path()
}
