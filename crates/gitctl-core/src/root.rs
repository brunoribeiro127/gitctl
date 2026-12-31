//! Roots: folders managed by gitctl, marked by a `.gitctl` folder.

use std::backtrace::Backtrace;
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use crate::config::{self, Config, ConfigError, Settings};
use crate::provider::{self, ListError, Provider, UnknownProvider};
use crate::source::{Address, Host, ProviderKind, Source};

/// The folder that marks a root.
const MARKER: &str = ".gitctl";

/// The config file inside [`MARKER`].
const CONFIG_FILE: &str = "config.toml";

/// The file inside [`MARKER`] that a command which changes the root holds a lock on.
const LOCK_FILE: &str = "root.lock";

/// A folder managed by gitctl.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    path: PathBuf,
}

impl Root {
    /// Finds the root that `start` is, or is inside of.
    ///
    /// # Errors
    ///
    /// Returns an error if the path of `start` cannot be resolved.
    pub fn find(start: &Path) -> io::Result<Option<Self>> {
        let start = resolve(start)?;
        Ok(start
            .ancestors()
            .find(|folder| is_root(folder))
            .map(|folder| Self {
                path: folder.to_path_buf(),
            }))
    }

    /// The absolute path of the root.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the config of the root.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or has wrong content.
    pub fn config(&self) -> Result<Config, ConfigError> {
        Config::load(&config_path(&self.path))
    }

    /// Reads every setting of the root, with the defaults for what the config leaves out.
    ///
    /// # Errors
    ///
    /// The same as [`Self::config`].
    pub fn settings(&self) -> Result<Settings, ConfigError> {
        Settings::load(&config_path(&self.path))
    }

    /// Takes the lock of the root, held until the file is dropped or the
    /// process ends.
    pub(crate) fn lock(&self) -> Result<File, LockError> {
        let failed = |error| LockError::Failed(self.path.clone(), error);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.join(MARKER).join(LOCK_FILE))
            .map_err(failed)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(LockError::Taken(self.path.clone())),
            Err(TryLockError::Error(error)) => Err(failed(error)),
        }
    }
}

/// Why the lock of a root could not be taken.
#[derive(Debug)]
pub(crate) enum LockError {
    /// Another process has it.
    Taken(PathBuf),
    Failed(PathBuf, io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Taken(root) => write!(
                f,
                "another gitctl command is changing {}. Try again when it is done",
                root.display()
            ),
            Self::Failed(root, error) => write!(f, "cannot lock {}: {error}", root.display()),
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Taken(_) => None,
            Self::Failed(_, error) => Some(error),
        }
    }
}

/// The config file of the root at `folder`.
#[must_use]
pub fn config_path(folder: &Path) -> PathBuf {
    folder.join(MARKER).join(CONFIG_FILE)
}

/// The result of creating a root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitReport {
    /// The new root.
    pub root: Root,
    /// The group it belongs to, or the whole host.
    pub source: Source,
    /// How many repos it has, without the archived ones.
    pub repos_found: usize,
    /// How many archived repos were left out.
    pub archived_left_out: usize,
}

/// Makes `folder` the root of the group or host at `address`, creating the folder if
/// it is missing. Nothing is written unless the repos can be listed. Without
/// `provider`, the name of the host has to tell its kind.
///
/// # Errors
///
/// Returns an error if the kind of host is not known, it needs a group or
/// cannot have such a one, `folder` is or is inside a root or a repo, the repos cannot be listed,
/// or the files cannot be written.
pub fn init(
    address: Address,
    provider: Option<ProviderKind>,
    folder: &Path,
) -> Result<InitReport, InitError> {
    if address.group.is_none() && address.host.is_public() {
        return Err(Cause::NeedsGroup(address.host).into());
    }
    let kind = provider
        .map_or_else(|| provider::kind_from_name(&address.host), Ok)
        .map_err(Cause::UnknownProvider)?;
    if kind == ProviderKind::GitHub
        && let Some(group) = &address.group
        && let Some((account, _)) = group.as_str().split_once('/')
    {
        let account = account.to_owned();
        return Err(Cause::NotAnAccount(address, account).into());
    }
    let source = Source {
        provider: kind,
        host: address.host,
        group: address.group,
    };
    init_with(&*provider::provider_for(kind), source, folder)
}

fn init_with(
    provider: &dyn Provider,
    source: Source,
    folder: &Path,
) -> Result<InitReport, InitError> {
    let path = resolve(folder).map_err(|error| Cause::Folder(folder.to_path_buf(), error))?;
    if path.exists() && !path.is_dir() {
        let error = io::Error::from(io::ErrorKind::NotADirectory);
        return Err(Cause::Folder(path, error).into());
    }
    for ancestor in path.ancestors() {
        if is_root(ancestor) {
            return Err(Cause::InRoot(ancestor.to_path_buf()).into());
        }
        // A folder in a repo, a file in a linked worktree.
        if fs::symlink_metadata(ancestor.join(".git")).is_ok() {
            return Err(Cause::InRepo(ancestor.to_path_buf()).into());
        }
    }

    let listing =
        provider::list(provider, &source).map_err(|error| Cause::List(error.outside_root()))?;
    write_marker(&path, &source).map_err(|error| Cause::Write(path.clone(), error))?;
    Ok(InitReport {
        root: Root { path },
        source,
        repos_found: listing.repo_count(),
        archived_left_out: listing.archived(),
    })
}

/// Creates the marker folder with its config. A marker without a config would
/// be a broken root, so it is removed if the config cannot be written.
fn write_marker(folder: &Path, source: &Source) -> io::Result<()> {
    let marker = folder.join(MARKER);
    fs::create_dir_all(folder)?;
    fs::create_dir(&marker)?;
    fs::write(config_path(folder), config::new_config_text(source)).inspect_err(|_| {
        // Best effort: the error to report is the first one.
        let _ = fs::remove_dir_all(&marker);
    })
}

fn is_root(folder: &Path) -> bool {
    folder.join(MARKER).is_dir()
}

/// The absolute path of `path`, whose last parts may not exist yet. An empty
/// path is the current folder.
pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    // On Windows, canonical paths have a `\\?\` prefix that git does not accept
    // as a working folder. `absolute` resolves `..` there, as Windows does.
    if cfg!(windows) {
        return std::path::absolute(path);
    }
    match path.canonicalize() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => Ok(resolve(parent)?.join(name)),
                _ => Err(error),
            }
        }
        result => result,
    }
}

/// Why a root could not be created.
#[derive(Debug)]
pub struct InitError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    UnknownProvider(UnknownProvider),
    /// Nobody wants all of a public host.
    NeedsGroup(Host),
    /// GitHub has no groups inside others. Holds what was given and its first
    /// part, which can be an account.
    NotAnAccount(Address, String),
    Folder(PathBuf, io::Error),
    InRoot(PathBuf),
    InRepo(PathBuf),
    List(ListError),
    Write(PathBuf, io::Error),
}

impl From<Cause> for InitError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl InitError {
    /// Whether the folder cannot become a root because of where it is.
    #[must_use]
    pub fn is_folder_taken(&self) -> bool {
        matches!(*self.cause, Cause::InRoot(_) | Cause::InRepo(_))
    }

    /// Whether the group could not be listed.
    #[must_use]
    pub fn is_listing_failure(&self) -> bool {
        matches!(*self.cause, Cause::List(_))
    }

    /// Where the error was created, if backtraces are turned on.
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for InitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::UnknownProvider(error) => write!(f, "{error}"),
            Cause::NeedsGroup(host) => write!(
                f,
                "{host} needs a group, such as {host}/acme. Only a company's own host can be used without one"
            ),
            Cause::NotAnAccount(address, account) => write!(
                f,
                "{address} is not an organization or account on GitHub. Give only its name, such as {}/{account}",
                address.host
            ),
            Cause::Folder(path, error) => {
                write!(f, "cannot use {} as a root: {error}", path.display())
            }
            Cause::InRoot(root) => write!(f, "{} is already a root", root.display()),
            Cause::InRepo(repo) => write!(
                f,
                "{} is a git repository, and a root cannot be one or be inside one",
                repo.display()
            ),
            Cause::List(error) => write!(f, "{error}"),
            Cause::Write(path, error) => {
                write!(f, "cannot create a root in {}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for InitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Folder(_, error) | Cause::Write(_, error) => Some(error),
            // Its message is already this error's message.
            Cause::List(error) => std::error::Error::source(error),
            Cause::UnknownProvider(_)
            | Cause::NeedsGroup(_)
            | Cause::NotAnAccount(..)
            | Cause::InRoot(_)
            | Cause::InRepo(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::provider::{CliFailure, CliInfo, MergedRequest, ProjectList, Protocol};
    use crate::source::Group;

    /// A provider that fails to list the same way every time.
    struct Failing(fn() -> CliFailure);

    impl Provider for Failing {
        fn cli_info(&self) -> CliInfo {
            CliInfo {
                program: "hostcli",
                website: "https://example.com",
            }
        }

        fn list(&self, _host: &Host, _group: Option<&Group>) -> Result<ProjectList, CliFailure> {
            Err(self.0())
        }

        fn find(&self, _host: &Host, _path: &str) -> Result<Option<String>, String> {
            Ok(None)
        }

        fn merged_requests(
            &self,
            _host: &Host,
            _path: &str,
            _commit: &str,
        ) -> Result<Vec<MergedRequest>, String> {
            Ok(Vec::new())
        }

        fn user(&self, _host: &Host) -> Result<String, CliFailure> {
            Err(self.0())
        }

        fn version(&self) -> Result<String, CliFailure> {
            Err(self.0())
        }

        fn protocol(&self, _host: &Host) -> Result<Protocol, CliFailure> {
            Err(self.0())
        }
    }

    fn error_of(failure: fn() -> CliFailure) -> InitError {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("work");
        let source = Source {
            provider: ProviderKind::GitLab,
            host: "git.acme.dev".parse().unwrap(),
            group: Some("acme".parse().unwrap()),
        };
        let error = init_with(&Failing(failure), source, &folder).unwrap_err();
        assert!(error.is_listing_failure());
        assert!(!folder.exists());
        error
    }

    #[test]
    fn a_failed_listing_names_the_cli_of_the_provider_and_what_to_do() {
        let not_installed =
            error_of(|| CliFailure::Spawn(io::Error::from(io::ErrorKind::NotFound)));
        assert!(not_installed.source().is_some());
        assert_eq!(
            not_installed.to_string(),
            "hostcli is not installed, and gitctl needs it to list git.acme.dev/acme. \
             Install it from https://example.com, then run `gitctl auth login git.acme.dev --provider gitlab`"
        );
        let too_slow = error_of(|| CliFailure::Timeout);
        assert!(too_slow.source().is_none());
        assert_eq!(
            too_slow.to_string(),
            "hostcli took too long to list git.acme.dev/acme. \
             Check your connection to git.acme.dev and try again"
        );
    }

    #[test]
    fn an_empty_path_is_the_current_folder() {
        let current = std::env::current_dir().unwrap();
        assert_eq!(resolve(Path::new("")).unwrap(), resolve(&current).unwrap());
    }

    #[test]
    fn a_path_that_does_not_exist_yet_is_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let base = resolve(dir.path()).unwrap();
        fs::create_dir(dir.path().join("a")).unwrap();
        assert_eq!(
            resolve(&dir.path().join("a/../b/c")).unwrap(),
            base.join("b").join("c")
        );
    }

    #[test]
    fn a_root_is_found_from_itself_and_below_but_not_above() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(root.join(MARKER)).unwrap();
        fs::create_dir_all(root.join("a/b")).unwrap();
        let expected = Some(Root {
            path: resolve(&root).unwrap(),
        });
        assert_eq!(Root::find(&root).unwrap(), expected);
        assert_eq!(Root::find(&root.join("a/b")).unwrap(), expected);
        assert_eq!(Root::find(&root.join("a/../..")).unwrap(), None);
    }
}
