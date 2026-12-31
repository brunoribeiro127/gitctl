//! Where a project of the group goes in a root.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use crate::source::Group;

/// The path of a repo in its root, e.g. `platform/api`.
///
/// It comes from the host (P-11), so it is checked: it always names a folder
/// below the root, and never one that git or gitctl keeps for itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoPath(String);

impl RepoPath {
    /// Checks a path relative to the root. The error says what is wrong.
    pub(crate) fn new(path: &str) -> Result<Self, String> {
        for part in path.split('/') {
            check_part(part)?;
        }
        Ok(Self(path.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Says whether a repo can be put at this path in `root`.
    pub(crate) fn availability(&self, root: &Path) -> io::Result<Availability> {
        let mut folder = root.to_path_buf();
        let mut shown = String::new();
        let mut parts = self.0.split('/').peekable();
        while let Some(part) = parts.next() {
            folder.push(part);
            if !shown.is_empty() {
                shown.push('/');
            }
            shown.push_str(part);

            let metadata = match fs::symlink_metadata(&folder) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(Availability::Free);
                }
                Err(error) => return Err(error),
            };
            if metadata.is_symlink() {
                let is_inside = folder
                    .canonicalize()
                    .and_then(|real| Ok(real.starts_with(root.canonicalize()?)))
                    .unwrap_or(false);
                if !is_inside {
                    return Ok(Availability::Outside);
                }
            }
            let is_last = parts.peek().is_none();
            let git = fs::symlink_metadata(folder.join(".git"));
            if !folder.is_dir() {
                return Ok(Availability::Taken(format!(
                    "{shown} exists and is not a folder"
                )));
            }
            if !is_last {
                if git.is_ok() {
                    return Ok(Availability::Taken(format!(
                        "{shown} is a repo and would hold it"
                    )));
                }
            } else if git.as_ref().is_ok_and(fs::Metadata::is_file) {
                return Ok(Availability::Taken(format!("{shown} is a linked worktree")));
            } else if git.is_ok_and(|git| git.is_dir()) {
                return Ok(Availability::Taken(format!("{shown} is already a repo")));
            } else if metadata.is_symlink() || fs::read_dir(&folder)?.next().is_some() {
                return Ok(Availability::Taken(format!(
                    "{shown} exists and is not a repo"
                )));
            }
        }
        Ok(Availability::Free)
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether a repo can be put at a path.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Availability {
    /// Nothing, or an empty folder.
    Free,
    /// Something the user has there. The text says what.
    Taken(String),
    /// A symbolic link on the way leads out of the root, or nowhere.
    Outside,
}

/// Moves `folder` to `target`, which is free, in one step.
pub(crate) fn move_into_place(folder: &Path, target: &Path) -> io::Result<()> {
    // Only an empty folder can be removed like this. Windows cannot replace it.
    match fs::remove_dir(target) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::rename(folder, target)
}

/// Removes `folder` and those above it in `root`, as long as they are empty.
pub(crate) fn remove_empty_folders(folder: &Path, root: &Path) {
    for folder in folder.ancestors().take_while(|folder| *folder != root) {
        // Fails if there is something in it.
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
}

/// The path of a project without its group, or `None` if it is not in the
/// group. Hosts ignore case in group names, so this does too.
pub(crate) fn without_group<'a>(project: &'a str, group: &Group) -> Option<&'a str> {
    let (start, rest) = project.split_at_checked(group.as_str().len())?;
    if start.eq_ignore_ascii_case(group.as_str()) {
        rest.strip_prefix('/')
    } else {
        None
    }
}

fn check_part(part: &str) -> Result<(), String> {
    let lowercase = part.to_ascii_lowercase();
    if part.is_empty() {
        return Err("its path has an empty part".to_owned());
    }
    // File systems that ignore case would take `.GIT` for `.git`, and Windows
    // also knows it as `git~1`.
    if matches!(lowercase.as_str(), "." | ".." | ".git" | "git~1")
        || lowercase.starts_with(".gitctl")
    {
        return Err(format!("its path has a part named `{part}`"));
    }
    if part.contains(|c: char| c.is_control() || c == '\\')
        || (cfg!(windows) && !is_windows_name(&lowercase))
    {
        return Err("its path has a name that is not allowed here".to_owned());
    }
    Ok(())
}

/// Whether Windows allows a file with this name, given in lowercase.
fn is_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let is_device = matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    !is_device && !name.contains(['<', '>', ':', '"', '|', '?', '*']) && !name.ends_with(['.', ' '])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::link_to_folder;

    #[test]
    fn ordinary_paths_are_kept() {
        for path in ["web", "platform/api-gateway", "a/b/c.js", "x/.github"] {
            assert_eq!(RepoPath::new(path).unwrap().as_str(), path);
        }
    }

    #[test]
    fn paths_that_could_leave_the_root_or_hide_in_git_are_refused() {
        for path in [
            "",
            "/etc",
            "a//b",
            "a/",
            ".",
            "a/../b",
            "../b",
            ".git",
            "a/.GIT/hooks",
            "GIT~1",
            ".gitctl",
            "a/.gitctl-clone-1",
            "a\\b",
            "a\nb",
        ] {
            assert!(RepoPath::new(path).is_err(), "{path:?}");
        }
    }

    #[test]
    fn windows_names_are_told_apart() {
        for name in ["con", "nul.txt", "com1", "a:b", "a.", "a ", "what?"] {
            assert!(!is_windows_name(name), "{name:?}");
        }
        for name in ["console", "com", "common", "a.b"] {
            assert!(is_windows_name(name), "{name:?}");
        }
    }

    #[test]
    fn the_group_is_taken_off() {
        let group: Group = "acme/platform".parse().unwrap();
        assert_eq!(without_group("acme/platform/a/b", &group), Some("a/b"));
        assert_eq!(without_group("Acme/Platform/a", &group), Some("a"));
        for outside in ["acme/platform", "acme/platforms/a", "other/a", "é"] {
            assert_eq!(without_group(outside, &group), None, "{outside}");
        }
    }

    fn look(root: &Path, path: &str) -> Availability {
        RepoPath::new(path).unwrap().availability(root).unwrap()
    }

    #[test]
    fn only_nothing_or_an_empty_folder_is_free() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("empty")).unwrap();
        fs::create_dir_all(root.path().join("full/inside")).unwrap();
        fs::create_dir_all(root.path().join("repo/.git")).unwrap();
        fs::create_dir_all(root.path().join("worktree")).unwrap();
        fs::write(root.path().join("worktree/.git"), "gitdir: /x\n").unwrap();
        fs::write(root.path().join("file"), "").unwrap();

        for free in ["new", "new/deep", "empty", "empty/new", "full/new"] {
            assert_eq!(look(root.path(), free), Availability::Free, "{free}");
        }
        for (path, reason) in [
            ("full", "full exists and is not a repo"),
            ("file", "file exists and is not a folder"),
            ("file/new", "file exists and is not a folder"),
            ("worktree", "worktree is a linked worktree"),
            ("repo", "repo is already a repo"),
            ("repo/new", "repo is a repo and would hold it"),
            ("worktree/new", "worktree is a repo and would hold it"),
        ] {
            assert_eq!(
                look(root.path(), path),
                Availability::Taken(reason.to_owned())
            );
        }
    }

    #[test]
    fn symbolic_links_cannot_lead_outside() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("inside")).unwrap();
        for (target, link) in [
            (outside.path(), "out"),
            (Path::new("/nonexistent/place"), "nowhere"),
            (Path::new("inside"), "alias"),
        ] {
            if !link_to_folder(target, &root.path().join(link)) {
                return;
            }
        }

        for path in ["out", "out/new", "nowhere", "nowhere/new"] {
            assert_eq!(look(root.path(), path), Availability::Outside, "{path}");
        }
        assert_eq!(look(root.path(), "alias/new"), Availability::Free);
        assert!(matches!(look(root.path(), "alias"), Availability::Taken(_)));
    }
}
