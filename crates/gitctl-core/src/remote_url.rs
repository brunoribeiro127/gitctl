//! URLs of remotes: which are safe to clone, and which name the same repo.

use std::fmt;
use std::path::Path;

use crate::git::Git;
use crate::provider::Protocol;

/// Checks a URL sent by a host (P-11) before git gets it. The error says what
/// is wrong.
///
/// Only plain SSH and HTTPS URLs pass. Others can make git run a command, such
/// as `ext::sh -c ...`, read a local folder, or be taken for an option.
pub(crate) fn check(url: &str, protocol: Protocol) -> Result<(), String> {
    let (name, is_valid) = match protocol {
        Protocol::Ssh => ("SSH", is_ssh(url)),
        Protocol::Https => ("HTTPS", is_https(url)),
    };
    if is_valid {
        Ok(())
    } else {
        Err(format!("the host gave no valid {name} URL for it"))
    }
}

/// `ssh://git@host:22/path` or `git@host:path`.
fn is_ssh(url: &str) -> bool {
    let (address, path) = if let Some(rest) = url.strip_prefix("ssh://") {
        match rest.split_once('/') {
            Some((address, path)) => (address, path),
            None => return false,
        }
    } else {
        match url.split_once(':') {
            // A port has no place here: what follows the colon is the path.
            // One letter is a drive: git on Windows takes `C:\repo` for a folder.
            Some((address, path))
                if address.len() > 1 && !address.contains('/') && !path.starts_with("//") =>
            {
                (address, path)
            }
            _ => return false,
        }
    };
    let (user, host) = address.rsplit_once('@').unwrap_or(("git", address));
    is_word(user) && is_host(host) && is_path(path)
}

fn is_https(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(host, path)| is_host(host) && is_path(path))
}

/// Letters, digits, `.`, `_` and `-`, not starting with `-`, which would make
/// it an option of `ssh`.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_host(text: &str) -> bool {
    let (name, port) = text.split_once(':').unwrap_or((text, "0"));
    is_word(name) && port.parse::<u16>().is_ok()
}

fn is_path(text: &str) -> bool {
    !text.is_empty()
        // `host::path` would name a remote helper to run.
        && !text.starts_with([':', '-'])
        && !text.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// `url` with the path `new` in place of `old`, and the rest as the user wrote it. None
/// if `old` is not its whole path, which a rule of `insteadOf` can hide a part of, or if
/// `new` is not safe in a URL.
pub(crate) fn with_path(url: &str, old: &str, new: &str) -> Option<String> {
    let end = url.trim_end_matches('/').len();
    let end = match end.checked_sub(".git".len()) {
        Some(dot) if url.get(dot..end)?.eq_ignore_ascii_case(".git") => dot,
        _ => end,
    };
    let start = end.checked_sub(old.len())?;
    let before = url.get(..start)?;
    let is_old = url.get(start..end)?.eq_ignore_ascii_case(old) && before.ends_with(['/', ':']);
    (is_old && is_path(new)).then(|| format!("{before}{new}{}", &url[end..]))
}

/// The user's `insteadOf` rules.
#[derive(Debug, Default)]
pub(crate) struct Rewrites {
    /// What a URL starts with, and what replaces it.
    rules: Vec<(String, String)>,
}

impl Rewrites {
    /// The arguments of the git command whose output [`Self::parse`] reads.
    pub(crate) const COMMAND: [&'static str; 4] =
        ["config", "--null", "--get-regexp", r"^url\..*\.insteadof$"];

    pub(crate) fn parse(output: &str) -> Self {
        let rules = output
            .split('\0')
            .filter_map(|entry| {
                let (key, prefix) = entry.split_once('\n')?;
                let base = key.strip_prefix("url.")?.strip_suffix(".insteadof")?;
                Some((prefix.to_owned(), base.to_owned()))
            })
            .collect();
        Self { rules }
    }

    /// The URL git really uses for `url`: the longest matching rule applies.
    pub(crate) fn apply(&self, url: &str) -> String {
        self.rules
            .iter()
            .filter(|(prefix, _)| url.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
            .map_or_else(
                || url.to_owned(),
                |(prefix, base)| format!("{base}{}", &url[prefix.len()..]),
            )
    }
}

/// What tells whether two URLs name the same repo: the host and the path,
/// without protocol, user, port, `.git` ending and case.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RemoteId {
    /// Empty for a local folder.
    host: String,
    path: String,
}

impl RemoteId {
    /// The name of the host, without user and port.
    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    /// The path on the host.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn of(url: &str) -> Self {
        // A folder on Windows, such as `C:\repo`, which git also takes with `/`.
        let is_drive = |address: &str| address.len() == 1;
        let folder = url
            .split_once(':')
            .filter(|(address, _)| is_drive(address))
            .map(|_| url.replace('\\', "/"));
        let url = folder.as_deref().unwrap_or(url);
        let (address, path) = if let Some((_, rest)) = url.split_once("://") {
            rest.split_once('/').unwrap_or((rest, ""))
        } else {
            match url.split_once(':') {
                Some((address, path)) if !address.contains('/') && !is_drive(address) => {
                    (address, path)
                }
                _ => ("", url),
            }
        };
        let host = address.rsplit_once('@').map_or(address, |(_, host)| host);
        let host = host.split_once(':').map_or(host, |(name, _)| name);
        let path = path.trim_matches('/').to_ascii_lowercase();
        Self {
            host: host.to_ascii_lowercase(),
            path: path.strip_suffix(".git").unwrap_or(&path).to_owned(),
        }
    }
}

/// As shown to the user. A URL can hold a password, and this never does.
impl fmt::Display for RemoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.is_empty() {
            return f.write_str("a local folder");
        }
        let text = format!("{}/{}", self.host, self.path);
        f.write_str(&text.replace(char::is_control, "?"))
    }
}

/// The `origin` of a clone.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    /// As it is in the config of the clone.
    pub(crate) written: RemoteId,
    /// As git uses it, after the `insteadOf` rules that apply to the clone.
    pub(crate) used: RemoteId,
}

impl Origin {
    /// Reads the `origin` of the repo in `dir`. None if it has none, or if it cannot be
    /// read: what is done to the repo then says why.
    pub(crate) fn read(git: &dyn Git, dir: &Path) -> Option<Self> {
        let keys = r"^(remote\.origin\.url|url\..*\.insteadof)$";
        let output = git
            .run(dir, &["config", "--null", "--get-regexp", keys])
            .ok()?;
        Self::parse(&output.stdout)
    }

    fn parse(output: &str) -> Option<Self> {
        // Git fetches from the first one if there are several.
        let url = output
            .split('\0')
            .find_map(|entry| entry.strip_prefix("remote.origin.url\n"))?;
        Some(Self {
            written: RemoteId::of(url),
            used: RemoteId::of(&Rewrites::parse(output).apply(url)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_urls_of_the_protocol_are_accepted() {
        for url in [
            "git@gitlab.com:acme/api.git",
            "gitlab.com:acme/api.git",
            "ssh://git@git.acme.dev:2222/acme/api.git",
        ] {
            assert_eq!(check(url, Protocol::Ssh), Ok(()), "{url}");
            assert!(check(url, Protocol::Https).is_err(), "{url}");
        }
        for url in [
            "https://gitlab.com/acme/api.git",
            "https://git.acme.dev:8443/acme/api.git",
        ] {
            assert_eq!(check(url, Protocol::Https), Ok(()), "{url}");
            assert!(check(url, Protocol::Ssh).is_err(), "{url}");
        }
    }

    #[test]
    fn urls_that_could_run_something_are_refused() {
        for url in [
            "",
            "--upload-pack=touch x",
            "-oProxyCommand=x:y",
            "ext::sh -c 'touch x'",
            "file:///etc",
            "/etc",
            "../other",
            r"C:\repos\api.git",
            "C:/repos/api.git",
            "c:api.git",
            "http://gitlab.com/acme/api.git",
            "ssh://-oProxyCommand=touch/x",
            "ssh://git@-oProxyCommand=touch/x",
            "git@host",
            "git@host:",
            "git@host:-x",
            "git@host:a b",
            "https://user:secret@gitlab.com/acme/api.git",
            "https://gitlab.com",
            "https://gitlab.com/a\nb",
        ] {
            assert!(check(url, Protocol::Ssh).is_err(), "{url}");
            assert!(check(url, Protocol::Https).is_err(), "{url}");
        }
    }

    #[test]
    fn urls_of_the_same_repo_have_the_same_id() {
        let id = RemoteId::of("https://gitlab.com/acme/api");
        for url in [
            "git@gitlab.com:acme/api.git",
            "ssh://git@GitLab.com:22/Acme/api.git/",
            "https://ana@gitlab.com/acme/api.git",
        ] {
            assert_eq!(RemoteId::of(url), id, "{url}");
        }
        for url in [
            "git@gitlab.com:acme/api2.git",
            "git@git.acme.dev:acme/api.git",
            "/acme/api",
        ] {
            assert_ne!(RemoteId::of(url), id, "{url}");
        }
        assert_eq!(RemoteId::of("file:///srv/a.git"), RemoteId::of("/srv/a"));
        let folder = RemoteId::of(r"C:\srv\acme/a.git");
        assert_eq!(folder, RemoteId::of("c:/srv/acme/a"));
        assert_eq!(folder.to_string(), "a local folder");
    }

    #[test]
    fn only_the_path_of_a_url_is_replaced() {
        for (url, expected) in [
            (
                "git@gitlab.com:acme/old.git",
                "git@gitlab.com:acme/a/new.git",
            ),
            (
                "https://ana@gitlab.com/Acme/Old",
                "https://ana@gitlab.com/acme/a/new",
            ),
            (
                "ssh://git@host:22/acme/old.git/",
                "ssh://git@host:22/acme/a/new.git/",
            ),
            ("gl:acme/old", "gl:acme/a/new"),
        ] {
            let replaced = with_path(url, "acme/old", "acme/a/new");
            assert_eq!(replaced.as_deref(), Some(expected));
        }
        for url in [
            "work:old.git",
            "git@host:x/acme/older",
            "git@host:big-acme/old",
            "é",
            "",
        ] {
            assert_eq!(with_path(url, "acme/old", "acme/new"), None, "{url}");
        }
        assert_eq!(with_path("git@host:acme/old", "acme/old", "acme/n w"), None);
    }

    #[test]
    fn ids_are_shown_without_secrets_and_control_characters() {
        for (url, shown) in [
            (
                "https://ana:secret@GitLab.com/Acme/api.git",
                "gitlab.com/acme/api",
            ),
            ("git@gitlab.com:acme/a\u{1b}pi", "gitlab.com/acme/a?pi"),
            ("/srv/api.git", "a local folder"),
        ] {
            assert_eq!(RemoteId::of(url).to_string(), shown);
        }
    }

    #[test]
    fn an_origin_is_read_with_the_rules_that_apply_to_it() {
        let origin = Origin::parse(
            "url.git@gitlab.com:.insteadof\ngl:\0remote.origin.url\ngl:acme/api\0remote.origin.url\nother\0",
        )
        .unwrap();
        assert_eq!(origin.written, RemoteId::of("gl:acme/api"));
        assert_eq!(origin.used, RemoteId::of("git@gitlab.com:acme/api"));
        assert_eq!(Origin::parse("url.x.insteadof\ny\0"), None);
    }

    #[test]
    fn the_longest_rewrite_applies() {
        let rewrites = Rewrites::parse(
            "url.git@gitlab.com:.insteadof\nhttps://gitlab.com/\0url./srv/.insteadof\nhttps://gitlab.com/acme/\0",
        );
        assert_eq!(
            rewrites.apply("https://gitlab.com/x/y"),
            "git@gitlab.com:x/y"
        );
        assert_eq!(rewrites.apply("https://gitlab.com/acme/y"), "/srv/y");
        assert_eq!(rewrites.apply("https://other/x"), "https://other/x");
    }
}
