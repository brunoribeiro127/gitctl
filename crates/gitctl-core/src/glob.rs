//! Glob patterns for selecting repos by path.

/// A glob matched against a repo path such as `platform/api-gateway`.
///
/// `*` matches within one path segment, `**` matches across segments, and `?`
/// matches one character other than `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Glob {
    pattern: Vec<char>,
}

impl Glob {
    /// Creates a glob from its pattern.
    #[must_use]
    fn new(pattern: &str) -> Self {
        Self {
            pattern: pattern.chars().collect(),
        }
    }

    /// Whether `path` matches the whole pattern.
    #[must_use]
    fn matches(&self, path: &str) -> bool {
        let path: Vec<char> = path.chars().collect();
        matches(&self.pattern, &path)
    }

    fn has_wildcard(&self) -> bool {
        self.pattern.iter().any(|c| matches!(c, '*' | '?'))
    }
}

/// Which repos to work with: the ones `include` matches, without the ones
/// `exclude` matches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Empty means all repos.
    include: Vec<Glob>,
    /// Wins over `include`.
    exclude: Vec<Glob>,
}

impl Selection {
    /// Creates a selection from glob patterns. The default selects every repo.
    #[must_use]
    pub fn new(include: &[String], exclude: &[String]) -> Self {
        let globs = |patterns: &[String]| patterns.iter().map(|glob| Glob::new(glob)).collect();
        Self {
            include: globs(include),
            exclude: globs(exclude),
        }
    }

    /// Whether the repo at `path` is selected.
    #[must_use]
    pub(crate) fn selects(&self, path: &str) -> bool {
        let matches = |globs: &[Glob]| globs.iter().any(|glob| glob.matches(path));
        (self.include.is_empty() || matches(&self.include)) && !matches(&self.exclude)
    }

    /// Whether `include` has the exact `path`, not just a wildcard that
    /// matches it.
    #[must_use]
    pub(crate) fn names(&self, path: &str) -> bool {
        self.include
            .iter()
            .any(|glob| !glob.has_wildcard() && glob.matches(path))
    }
}

/// The repos a command works with: those that belong to the root, narrowed by
/// the flags of the run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoFilter {
    /// From the config of the root. Every repo outside a root.
    pub in_root: Selection,
    /// From the flags. A repo has to be in both.
    pub in_run: Selection,
}

impl RepoFilter {
    /// Whether the repo at `path` is in both.
    #[must_use]
    pub(crate) fn selects(&self, path: &str) -> bool {
        self.in_root.selects(path) && self.in_run.selects(path)
    }

    /// Whether `include`, of the root or the run, has the exact path.
    #[must_use]
    pub(crate) fn names(&self, path: &str) -> bool {
        self.in_root.names(path) || self.in_run.names(path)
    }
}

fn matches(pattern: &[char], path: &[char]) -> bool {
    match pattern {
        [] => path.is_empty(),
        ['*', '*', rest @ ..] => {
            // `**/` also matches no folder at all.
            if let ['/', after_slash @ ..] = rest
                && matches(after_slash, path)
            {
                return true;
            }
            (0..=path.len()).any(|start| matches(rest, &path[start..]))
        }
        ['*', rest @ ..] => {
            for start in 0..=path.len() {
                if matches(rest, &path[start..]) {
                    return true;
                }
                if path.get(start) == Some(&'/') {
                    break;
                }
            }
            false
        }
        ['?', rest @ ..] => {
            matches!(path.first(), Some(c) if *c != '/') && matches(rest, &path[1..])
        }
        [literal, rest @ ..] => path.first() == Some(literal) && matches(rest, &path[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::{Glob, Selection};

    fn check(pattern: &str, path: &str) -> bool {
        Glob::new(pattern).matches(path)
    }

    #[test]
    fn literal_matches_only_itself() {
        assert!(check("platform/api", "platform/api"));
        assert!(!check("platform/api", "platform/api2"));
    }

    #[test]
    fn star_stays_within_one_segment() {
        assert!(check("platform/*", "platform/api"));
        assert!(!check("platform/*", "platform/team/api"));
        assert!(check("*-service", "billing-service"));
    }

    #[test]
    fn double_star_crosses_segments() {
        assert!(check("platform/**", "platform/team/api"));
        assert!(check("**/api", "platform/team/api"));
        assert!(check("**/api", "api"));
        assert!(!check("**/api", "platform/apis"));
    }

    #[test]
    fn question_mark_matches_one_character_but_not_a_slash() {
        assert!(check("ap?", "api"));
        assert!(!check("ap?", "ap/"));
        assert!(!check("ap?", "apis"));
    }

    #[test]
    fn exclude_wins_over_include() {
        let selection = Selection::new(&["platform/*".to_owned()], &["*/web".to_owned()]);
        assert!(selection.selects("platform/api"));
        assert!(!selection.selects("platform/web"));
        assert!(!selection.selects("tools/cli"));
    }

    #[test]
    fn only_an_exact_path_names_a_repo() {
        let selection = Selection::new(
            &["**".to_owned(), "platform/old".to_owned()],
            &["platform/old".to_owned()],
        );
        assert!(selection.names("platform/old"));
        assert!(!selection.names("platform/api"));
        assert!(!Selection::default().names("platform/old"));
    }

    #[test]
    fn an_empty_selection_selects_everything() {
        assert!(Selection::default().selects("platform/api"));
    }
}
