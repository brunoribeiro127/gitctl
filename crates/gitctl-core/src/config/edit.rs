//! Editing the config of a root in the user's editor.

use std::backtrace::Backtrace;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::check;
use crate::editor::Editor;
use crate::git::{DEFAULT_TIMEOUT, SystemGit};
use crate::root::{self, Root};

/// An edit of the config of a root. The user works on a copy, which only replaces the
/// config if it is valid.
#[derive(Debug)]
pub struct ConfigEdit {
    config: PathBuf,
    editor: Editor,
    /// What was in the config when the edit started.
    original: Vec<u8>,
    /// What the user made of it so far.
    edited: Vec<u8>,
}

/// What came of closing the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditResult {
    /// The config has the changes.
    Saved,
    /// The config is valid, and there was nothing to save.
    Unchanged,
    /// The copy is not valid, for this reason. The config is as it was.
    NotValid(String),
}

impl ConfigEdit {
    /// Reads the config of `root`, which does not have to be valid, and finds the editor.
    ///
    /// # Errors
    ///
    /// Returns an error if the config cannot be read, or if git does not know an editor.
    pub fn new(root: &Root) -> Result<Self, EditError> {
        let config = root::config_path(root.path());
        let original =
            fs::read(&config).map_err(|error| Cause::Io("read", config.clone(), error))?;
        let git = SystemGit::new(DEFAULT_TIMEOUT);
        Ok(Self {
            editor: Editor::find(&git, root.path()).map_err(Cause::NoEditor)?,
            config,
            edited: original.clone(),
            original,
        })
    }

    /// Opens the editor, with what the user made of the config so far, and waits until it
    /// is closed. Then saves the changes if they are valid.
    ///
    /// # Errors
    ///
    /// Returns an error if the editor fails, if the config was changed by something else
    /// meanwhile, or if a file cannot be read or written.
    pub fn open_editor(&mut self) -> Result<EditResult, EditError> {
        self.edited = self.edit_copy()?;
        if let Err(problem) = check(&self.edited) {
            return Ok(EditResult::NotValid(problem));
        }
        if self.edited == self.original {
            return Ok(EditResult::Unchanged);
        }
        if !fs::read(&self.config).is_ok_and(|config| config == self.original) {
            return Err(Cause::Changed(self.config.clone()).into());
        }
        self.save()
            .map_err(|error| Cause::Io("write", self.config.clone(), error))?;
        Ok(EditResult::Saved)
    }

    /// Has the user edit a copy, and returns what is in it then. The copy is only on disk
    /// while the editor is open.
    fn edit_copy(&self) -> Result<Vec<u8>, EditError> {
        let copy = TempFile::next_to(&self.config);
        fs::write(&copy.0, &self.edited)
            .map_err(|error| Cause::Io("write", copy.0.clone(), error))?;
        let status = self
            .editor
            .open(&copy.0)
            .map_err(|error| Cause::Start(self.editor.command().to_owned(), error))?;
        if !status.success() {
            return Err(Cause::Failed(self.editor.command().to_owned()).into());
        }
        Ok(fs::read(&copy.0).map_err(|error| Cause::Io("read", copy.0.clone(), error))?)
    }

    /// Replaces the config in one step, so it is never half written.
    fn save(&self) -> io::Result<()> {
        // A link to the config stays one.
        let config = fs::canonicalize(&self.config)?;
        let new = TempFile::next_to(&config);
        fs::write(&new.0, &self.edited)?;
        fs::set_permissions(&new.0, fs::metadata(&config)?.permissions())?;
        fs::rename(&new.0, &config)
    }
}

/// A file that is deleted when this is dropped, if it is still there.
struct TempFile(PathBuf);

impl TempFile {
    /// A file in the folder of `config`, with its extension, so an editor treats it the
    /// same. It is not created yet.
    fn next_to(config: &Path) -> Self {
        let name = format!("config-edit-{}.toml", std::process::id());
        Self(config.with_file_name(name))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Best effort: it may not have been created, or it became the config.
        let _ = fs::remove_file(&self.0);
    }
}

/// Why the config could not be edited. The config is as it was.
#[derive(Debug)]
pub struct EditError {
    // Boxed to keep the error small.
    cause: Box<Cause>,
    backtrace: Backtrace,
}

#[derive(Debug)]
enum Cause {
    /// What could not be done with a file, e.g. `read`.
    Io(&'static str, PathBuf, io::Error),
    /// git does not say which editor to use. Holds why.
    NoEditor(String),
    /// The shell for the editor cannot be started.
    Start(String, io::Error),
    /// The editor ended with an error, or the shell did not find it.
    Failed(String),
    /// Something else changed the config while the editor was open.
    Changed(PathBuf),
}

impl From<Cause> for EditError {
    fn from(cause: Cause) -> Self {
        Self {
            cause: Box::new(cause),
            backtrace: Backtrace::capture(),
        }
    }
}

impl EditError {
    /// Where the error was created, if backtraces are turned on.
    #[must_use]
    pub fn backtrace(&self) -> &Backtrace {
        &self.backtrace
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.cause {
            Cause::Io(action, path, error) => {
                write!(f, "cannot {action} {}: {error}", path.display())
            }
            Cause::NoEditor(reason) => write!(f, "cannot find your editor: {reason}"),
            Cause::Start(editor, error) => write!(f, "cannot start the editor `{editor}`: {error}"),
            Cause::Failed(editor) => write!(
                f,
                "the editor `{editor}` failed or was not found, so the config stays as it was"
            ),
            Cause::Changed(path) => write!(
                f,
                "{} was changed while you edited it, so your changes are not saved. Run `gitctl config edit` again",
                path.display()
            ),
        }
    }
}

impl std::error::Error for EditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &*self.cause {
            Cause::Io(_, _, error) | Cause::Start(_, error) => Some(error),
            Cause::NoEditor(_) | Cause::Failed(_) | Cause::Changed(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[test]
    fn an_error_says_what_failed_and_has_its_cause() {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        for (cause, message, has_source) in [
            (
                Cause::Io("write", "config.toml".into(), denied()),
                "cannot write config.toml: ",
                true,
            ),
            (
                Cause::Start("vi".to_owned(), denied()),
                "cannot start the editor `vi`: ",
                true,
            ),
            (
                Cause::NoEditor("git var GIT_EDITOR failed".to_owned()),
                "cannot find your editor: git var GIT_EDITOR failed",
                false,
            ),
        ] {
            let error = EditError::from(cause);
            assert!(error.to_string().starts_with(message), "{error}");
            assert_eq!(error.source().is_some(), has_source, "{error}");
        }
    }
}
