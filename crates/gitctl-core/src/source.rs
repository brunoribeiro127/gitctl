//! Sources: the group on a git host that a root belongs to, or the whole host.

use std::fmt;
use std::str::FromStr;

/// Where the list of repos comes from: a group on a git host, or all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The kind of git host.
    pub provider: ProviderKind,
    /// The host, e.g. `gitlab.com`.
    pub host: Host,
    /// The group or subgroup, e.g. `acme/platform`. Without it, the source is
    /// every group of the host.
    pub group: Option<Group>,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_address(f, &self.host, self.group.as_ref())
    }
}

/// Writes `gitlab.com/acme`, or only the host without a group.
fn write_address(f: &mut fmt::Formatter<'_>, host: &Host, group: Option<&Group>) -> fmt::Result {
    match group {
        Some(group) => write!(f, "{host}/{group}"),
        None => write!(f, "{host}"),
    }
}

/// The kinds of git host gitctl can list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    /// GitHub, on `github.com` or a company's own.
    GitHub,
    /// GitLab, on `gitlab.com` or self-hosted.
    GitLab,
}

impl ProviderKind {
    /// Every kind, in the order to show them.
    pub(crate) const ALL: [Self; 2] = [Self::GitHub, Self::GitLab];

    /// The name used in the config and in JSON output.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }
}

/// The name of a git host, with a port if it needs one.
///
/// Holds only characters valid in a host name, so it is safe to pass to other
/// programs and to write to the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host(String);

impl Host {
    /// The host as text, in lowercase.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The host without its port.
    pub(crate) fn name(&self) -> &str {
        self.0.split_once(':').map_or(&self.0, |(name, _port)| name)
    }

    /// Whether anyone can have an account on the host. All of such a host is
    /// never what a user wants.
    pub(crate) fn is_public(&self) -> bool {
        matches!(self.name(), "github.com" | "gitlab.com")
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Host {
    type Err = InvalidName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, port) = match text.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (text, None),
        };
        let valid_name = name.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
        if valid_name && port.is_none_or(|port| port.parse::<u16>().is_ok()) {
            Ok(Self(text.to_ascii_lowercase()))
        } else {
            Err(InvalidName(format!(
                "`{text}` is not a host such as gitlab.com"
            )))
        }
    }
}

/// The path of a group on its host, e.g. `acme` or `acme/platform`. On GitHub it
/// is the name of an organization or a personal account.
///
/// Holds only characters that hosts allow in a group path, so it is safe to use
/// in a URL and to write to the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group(String);

impl Group {
    /// The path as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Group {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Group {
    type Err = InvalidName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let valid = text.split('/').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        });
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(InvalidName(format!(
                "`{text}` is not a group such as acme or acme/platform"
            )))
        }
    }
}

/// A host, or a group on it, as typed by the user: `gitlab.com/acme`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    /// The part before the first `/`.
    pub host: Host,
    /// Everything after it, if there is a `/`.
    pub group: Option<Group>,
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_address(f, &self.host, self.group.as_ref())
    }
}

impl FromStr for Address {
    type Err = InvalidName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (host, group) = match text.split_once('/') {
            Some((host, group)) => (host, Some(group.parse()?)),
            None => (text, None),
        };
        Ok(Self {
            host: host.parse()?,
            group,
        })
    }
}

/// A host or group name that is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidName(String);

impl fmt::Display for InvalidName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidName {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_host_and_maybe_a_group() {
        let address: Address = "GitLab.com/acme/Platform".parse().unwrap();
        assert_eq!(address.host.as_str(), "gitlab.com");
        assert_eq!(address.group.as_ref().unwrap().as_str(), "acme/Platform");
        assert_eq!(address.to_string(), "gitlab.com/acme/Platform");

        let address: Address = "git.acme.dev:8443/a_b.c-d".parse().unwrap();
        assert_eq!(address.host.as_str(), "git.acme.dev:8443");
        assert_eq!(address.group.unwrap().as_str(), "a_b.c-d");

        let address: Address = "git.acme.dev".parse().unwrap();
        assert_eq!(address.group, None);
        assert_eq!(address.to_string(), "git.acme.dev");
    }

    #[test]
    fn public_hosts_are_known_with_any_port() {
        let is_public = |host: &str| host.parse::<Host>().unwrap().is_public();
        for host in ["github.com", "GitLab.com", "gitlab.com:443"] {
            assert!(is_public(host), "{host}");
        }
        for host in ["gitlab.acme.dev", "acme.ghe.com", "notgithub.com"] {
            assert!(!is_public(host), "{host}");
        }
    }

    #[test]
    fn malformed_addresses_are_rejected() {
        for text in [
            "",
            "gitlab.com/",
            "/acme",
            "https://gitlab.com/acme",
            "gitlab.com/acme/",
            "gitlab.com//acme",
            "gitlab.com/../acme",
            "gitlab.com/-acme",
            "gitlab.com/ac me",
            "gitlab.com/acme?x=1",
            "gitlab.com/acme%2Fx",
            "gitlab.com/ac\"me",
            "-gitlab.com/acme",
            "gitlab..com/acme",
            "gitlab.com:port/acme",
        ] {
            assert!(
                text.parse::<Address>().is_err(),
                "{text} should be rejected"
            );
        }
    }
}
