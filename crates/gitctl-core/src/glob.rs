//! Glob patterns for selecting repos by path.

/// A glob matched against a repo path such as `platform/api-gateway`.
///
/// `*` matches within one path segment, `**` matches across segments, and `?`
/// matches one character other than `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glob {
    pattern: Vec<char>,
}

impl Glob {
    /// Creates a glob from its pattern.
    #[must_use]
    pub fn new(pattern: &str) -> Self {
        Self {
            pattern: pattern.chars().collect(),
        }
    }

    /// Whether `path` matches the whole pattern.
    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        let path: Vec<char> = path.chars().collect();
        matches(&self.pattern, &path)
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
    use super::Glob;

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
}
