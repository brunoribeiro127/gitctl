//! What tests set up differently on each system. Other crates get it with the feature
//! `test-util`.

#![expect(clippy::unwrap_used, reason = "a broken setup has to fail the test")]

use std::fs;
use std::path::Path;

/// What cannot be done in a folder, see [`while_denied`].
#[derive(Clone, Copy)]
pub enum Denied {
    /// Listing what is in it.
    Read,
    /// Adding or removing something in it.
    Write,
}

/// Runs `action` while `folder` cannot be read or written. `None` if that does not stop
/// this user, see [`deny`].
pub fn while_denied<T>(denied: Denied, folder: &Path, action: impl FnOnce() -> T) -> Option<T> {
    let result = deny(folder, denied).then(action);
    allow(folder);
    result
}

/// Stops everyone from reading or writing `folder`, until [`allow`]. `false` if that does
/// not stop this user, as for root, so there is nothing to check. In CI it always has to.
#[must_use]
pub fn deny(folder: &Path, denied: Denied) -> bool {
    set_denied(folder, denied);
    let probe = folder.join("probe");
    let is_enforced = match denied {
        Denied::Read => fs::read_dir(folder).is_err(),
        Denied::Write => fs::write(&probe, "").is_err(),
    };
    let _ = fs::remove_file(probe);
    assert_not_skipped_in_ci(is_enforced);
    is_enforced
}

/// A test that cannot check anything on someone's computer has to in CI.
fn assert_not_skipped_in_ci(is_possible: bool) {
    let is_ci = std::env::var_os("CI").is_some();
    assert!(is_possible || !is_ci, "this test checks nothing here");
}

#[cfg(unix)]
fn set_denied(folder: &Path, denied: Denied) {
    set_mode(
        folder,
        match denied {
            Denied::Read => 0o311,
            Denied::Write => 0o555,
        },
    );
}

/// Ends what [`deny`] did.
#[cfg(unix)]
pub fn allow(folder: &Path) {
    set_mode(folder, 0o755);
}

#[cfg(unix)]
fn set_mode(folder: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
}

/// The ID of the group that every user of Windows is in.
#[cfg(windows)]
const EVERYONE: &str = "*S-1-1-0";

#[cfg(windows)]
fn set_denied(folder: &Path, denied: Denied) {
    let rights: &[&str] = match denied {
        Denied::Read => &["(RD)"],
        // Adding files, adding folders, and deleting either. A file can also be deleted by
        // who has the right to on the file itself, so what is in the folder denies that.
        Denied::Write => &["(WD,AD,DC)", "(OI)(CI)(NP)(IO)(DE)"],
    };
    for rights in rights {
        icacls(folder, &["/deny", &format!("{EVERYONE}:{rights}")]);
    }
}

/// Ends what [`deny`] did.
#[cfg(windows)]
pub fn allow(folder: &Path) {
    icacls(folder, &["/remove:d", EVERYONE]);
}

/// Runs the program that changes permissions on Windows.
#[cfg(windows)]
fn icacls(folder: &Path, args: &[&str]) {
    let output = std::process::Command::new("icacls")
        .arg(folder)
        .args(args)
        .output();
    let output = output.unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Makes `link` a symbolic link to the folder `target`. `false` if this user is not
/// allowed to, which is usual on Windows.
#[must_use]
pub fn link_to_folder(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let is_made = std::os::unix::fs::symlink(target, link).is_ok();
    #[cfg(windows)]
    let is_made = std::os::windows::fs::symlink_dir(target, link).is_ok();
    assert_not_skipped_in_ci(is_made);
    is_made
}
