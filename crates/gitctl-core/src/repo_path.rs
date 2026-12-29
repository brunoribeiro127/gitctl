//! Where a project of the group goes in a root.

use std::fmt;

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
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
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
}
