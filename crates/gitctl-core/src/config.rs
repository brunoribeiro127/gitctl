//! The config of a root, `.gitctl/config.toml`.

pub mod edit;

use std::backtrace::Backtrace;
use std::fmt;
use std::fs;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer};

use crate::duration::parse_duration;
use crate::exec;
use crate::glob::Selection;
use crate::source::{Group, Host, ProviderKind, Source};
use crate::sync;

/// The config of a root, as the commands use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The group the root belongs to, or the whole host.
    pub source: Source,
    /// The repos of the source that belong to the root.
    pub selection: Selection,
    /// Defaults for sync.
    pub sync: Limits,
    /// Defaults for exec.
    pub exec: Limits,
}

/// How much a command does at the same time, and for how long. What is not set
/// has gitctl's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// How many repos are worked on at the same time.
    pub jobs: Option<NonZeroU16>,
    /// How long the work of one step may take.
    pub timeout: Option<Duration>,
}

impl Config {
    /// Reads the config file at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, is not valid TOML, has an
    /// unknown key or an invalid value, has no source, or has no group for a
    /// host that needs one.
    pub(crate) fn load(path: &Path) -> Result<Self, ConfigError> {
        load_file(path).map(Self::from)
    }
}

/// Every setting of a root with the value in effect, for the user to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The group the root belongs to, or the whole host.
    pub source: Source,
    /// The globs of the repos that belong to the root.
    pub include: Setting<Vec<String>>,
    /// The globs of the repos that are left out.
    pub exclude: Setting<Vec<String>>,
    /// The limits of sync.
    pub sync: LimitSettings,
    /// The limits of exec.
    pub exec: LimitSettings,
}

/// The value of a setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting<T> {
    /// The value in effect.
    pub value: T,
    /// Whether the config file does not set it.
    pub is_default: bool,
}

impl<T> Setting<T> {
    fn new(value: Option<T>, default: T) -> Self {
        Self {
            is_default: value.is_none(),
            value: value.unwrap_or(default),
        }
    }
}

/// The [`Limits`] in effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitSettings {
    /// How many repos are worked on at the same time.
    pub jobs: Setting<usize>,
    /// How long the work of one step may take.
    pub timeout: Setting<Duration>,
}

impl Settings {
    /// Reads the config file at `path`.
    ///
    /// # Errors
    ///
    /// The same as [`Config::load`].
    pub(crate) fn load(path: &Path) -> Result<Self, ConfigError> {
        load_file(path).map(Self::from)
    }
}

/// The text of a new config file that holds only `source`, with all of its repos.
/// They are included by default too, but someone who adds an archived repo to
/// `include` would otherwise leave out the rest.
///
/// Host and group are written as they are: neither can hold a character that
/// TOML would need escaped.
pub(crate) fn new_config_text(source: &Source) -> String {
    let group = source
        .group
        .as_ref()
        .map_or_else(String::new, |group| format!("group = \"{group}\"\n"));
    format!(
        "[source]\nprovider = \"{}\"\nhost = \"{}\"\n{group}include = [\"**\"]\n",
        source.provider.name(),
        source.host,
    )
}

fn load_file(path: &Path) -> Result<ConfigFile, ConfigError> {
    let error = |cause| ConfigError {
        path: path.to_path_buf(),
        cause,
        backtrace: Backtrace::capture(),
    };
    let text = fs::read_to_string(path).map_err(|cause| error(Cause::Read(cause)))?;
    parse(&text).map_err(error)
}

/// Says what is wrong with `config`, the content of a config file, if it is not valid.
fn check(config: &[u8]) -> Result<(), String> {
    let text = str::from_utf8(config).map_err(|error| error.to_string())?;
    parse(text).map(drop).map_err(|cause| cause.to_string())
}

fn parse(text: &str) -> Result<ConfigFile, Cause> {
    let file: ConfigFile = toml::from_str(text).map_err(|error| Cause::Parse(Box::new(error)))?;
    if file.source.group.is_none() && file.source.host.is_public() {
        return Err(Cause::NeedsGroup(file.source.host));
    }
    Ok(file)
}

/// The config file as it is written.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    source: SourceSection,
    #[serde(default)]
    sync: LimitsSection,
    #[serde(default)]
    exec: LimitsSection,
}

impl From<ConfigFile> for Config {
    fn from(file: ConfigFile) -> Self {
        let SourceSection {
            include, exclude, ..
        } = &file.source;
        Self {
            selection: Selection::new(
                include.as_deref().unwrap_or_default(),
                exclude.as_deref().unwrap_or_default(),
            ),
            source: file.source.into(),
            sync: file.sync.into(),
            exec: file.exec.into(),
        }
    }
}

impl From<ConfigFile> for Settings {
    fn from(mut file: ConfigFile) -> Self {
        let sync = sync::Options::default();
        let exec = exec::Options::default();
        Self {
            include: Setting::new(file.source.include.take(), vec!["**".to_owned()]),
            exclude: Setting::new(file.source.exclude.take(), Vec::new()),
            source: file.source.into(),
            sync: file.sync.with_defaults(sync.jobs, sync.timeout),
            exec: file.exec.with_defaults(exec.jobs, exec.timeout),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceSection {
    provider: ProviderName,
    #[serde(deserialize_with = "from_text")]
    host: Host,
    #[serde(default, deserialize_with = "some_from_text")]
    group: Option<Group>,
    include: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
}

impl From<SourceSection> for Source {
    fn from(section: SourceSection) -> Self {
        Self {
            provider: match section.provider {
                ProviderName::Github => ProviderKind::GitHub,
                ProviderName::Gitlab => ProviderKind::GitLab,
            },
            host: section.host,
            group: section.group,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ProviderName {
    Github,
    Gitlab,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitsSection {
    jobs: Option<NonZeroU16>,
    #[serde(default, deserialize_with = "duration")]
    timeout: Option<Duration>,
}

impl LimitsSection {
    fn with_defaults(self, jobs: usize, timeout: Duration) -> LimitSettings {
        LimitSettings {
            jobs: Setting::new(self.jobs.map(|jobs| usize::from(jobs.get())), jobs),
            timeout: Setting::new(self.timeout, timeout),
        }
    }
}

impl From<LimitsSection> for Limits {
    fn from(section: LimitsSection) -> Self {
        Self {
            jobs: section.jobs,
            timeout: section.timeout,
        }
    }
}

fn from_text<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: FromStr<Err: fmt::Display>,
{
    String::deserialize(deserializer)?
        .parse()
        .map_err(serde::de::Error::custom)
}

fn some_from_text<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: FromStr<Err: fmt::Display>,
{
    from_text(deserializer).map(Some)
}

fn duration<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Duration>, D::Error> {
    parse_duration(&String::deserialize(deserializer)?)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

/// A config file that cannot be used.
#[derive(Debug)]
pub struct ConfigError {
    path: PathBuf,
    cause: Cause,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    Read(std::io::Error),
    Parse(Box<toml::de::Error>),
    NeedsGroup(Host),
}

impl ConfigError {
    /// The config file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file could not be read, as opposed to having wrong content.
    #[must_use]
    fn is_read_failure(&self) -> bool {
        matches!(self.cause, Cause::Read(_))
    }

    /// Where the error was created, if backtraces are turned on.
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path.display();
        if self.is_read_failure() {
            write!(f, "cannot read {path}: {}", self.cause)
        } else {
            write!(f, "{path} is not valid: {}", self.cause)
        }
    }
}

/// What is wrong, without the file it is in.
impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "{error}"),
            Self::Parse(error) => f.write_str(error.to_string().trim_end()),
            Self::NeedsGroup(host) => {
                write!(f, "{host} needs a group, such as `group = \"acme\"`")
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.cause {
            Cause::Read(error) => Some(error),
            Cause::Parse(error) => Some(error),
            Cause::NeedsGroup(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str =
        "[source]\nprovider = \"gitlab\"\nhost = \"gitlab.com\"\ngroup = \"acme\"\n";

    fn source() -> Source {
        Source {
            provider: ProviderKind::GitLab,
            host: "gitlab.com".parse().unwrap(),
            group: Some("acme".parse().unwrap()),
        }
    }

    #[test]
    fn a_new_file_holds_only_the_source() {
        let text = format!("{SOURCE}include = [\"**\"]\n");
        assert_eq!(new_config_text(&source()), text);
        let config = Config::from(parse(&text).unwrap());
        assert_eq!(config.source, source());
        assert_eq!(config.selection, Selection::new(&["**".to_owned()], &[]));
        assert_eq!(config.sync, Limits::default());
        assert_eq!(config.exec, Limits::default());
    }

    #[test]
    fn the_group_is_left_out_for_a_whole_host() {
        let source = Source {
            host: "git.acme.dev".parse().unwrap(),
            group: None,
            ..source()
        };
        let text = "[source]\nprovider = \"gitlab\"\nhost = \"git.acme.dev\"\ninclude = [\"**\"]\n";
        assert_eq!(new_config_text(&source), text);
        assert_eq!(Config::from(parse(text).unwrap()).source, source);
    }

    #[test]
    fn the_selection_and_defaults_are_read() {
        let text = format!(
            "{SOURCE}include = [\"platform/**\"]\nexclude = [\"archive/*\"]\n[sync]\njobs = 3\ntimeout = \"30s\"\n[exec]\njobs = 2\n"
        );
        let config = Config::from(parse(&text).unwrap());
        assert_eq!(
            config.selection,
            Selection::new(&["platform/**".to_owned()], &["archive/*".to_owned()])
        );
        assert_eq!(
            config.sync,
            Limits {
                jobs: NonZeroU16::new(3),
                timeout: Some(Duration::from_secs(30)),
            }
        );
        assert_eq!(
            config.exec,
            Limits {
                jobs: NonZeroU16::new(2),
                timeout: None,
            }
        );
    }

    #[test]
    fn wrong_content_is_rejected_with_the_problem() {
        for (text, problem) in [
            (String::new(), "missing field `source`"),
            (format!("{SOURCE}{SOURCE}"), "duplicate key"),
            ("[source".to_owned(), "line 1"),
            (format!("{SOURCE}token = \"x\"\n"), "unknown field `token`"),
            (format!("{SOURCE}[sinc]\n"), "unknown field `sinc`"),
            (
                format!("{SOURCE}[sync]\nexcludes = []\n"),
                "unknown field `excludes`",
            ),
            (format!("{SOURCE}[sync]\njobs = 0\n"), "nonzero"),
            (
                format!("{SOURCE}[sync]\ntimeout = \"5d\"\n"),
                "unknown unit `d`",
            ),
            (
                SOURCE.replace("gitlab\"", "bitbucket\""),
                "unknown variant `bitbucket`",
            ),
            (SOURCE.replace("gitlab.com", "--x"), "`--x` is not a host"),
            (
                SOURCE.replace("group = \"acme\"\n", ""),
                "gitlab.com needs a group",
            ),
            (SOURCE.replace("acme", "../x"), "`../x` is not a group"),
        ] {
            let error = ConfigError {
                path: PathBuf::from("config.toml"),
                cause: parse(&text).unwrap_err(),
                backtrace: Backtrace::disabled(),
            };
            let message = error.to_string();
            assert!(
                message.starts_with("config.toml is not valid: "),
                "{message}"
            );
            assert!(message.contains(problem), "{message}");
        }
    }
}
