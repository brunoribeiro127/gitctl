//! The user's editor, which is the one that git opens for commit messages.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus};

use crate::git::{DEFAULT_TIMEOUT, Git, did_not_finish_text, git_failed_text};
use crate::process;

/// The editor that git opens for commit messages.
#[derive(Debug)]
pub(crate) struct Editor {
    /// What the user has set, for a shell to run: it can have options.
    command: String,
    /// The shell that git uses.
    shell: String,
}

impl Editor {
    /// What the user has set, e.g. `code --wait`.
    pub(crate) fn command(&self) -> &str {
        &self.command
    }

    /// Asks git, in `dir`, or says why it does not know.
    pub(crate) fn find(git: &dyn Git, dir: &Path) -> Result<Self, String> {
        let ask = |name| {
            let command = format!("var {name}");
            let output = git
                .run(dir, &["var", name])
                .map_err(|error| did_not_finish_text(&error, &command, DEFAULT_TIMEOUT))?;
            if output.success {
                Ok(output.stdout.trim_end().to_owned())
            } else {
                Err(git_failed_text(&command, &output.stderr))
            }
        };
        Ok(Self {
            command: ask("GIT_EDITOR")?,
            // git before 2.46 does not tell.
            shell: ask("GIT_SHELL_PATH").unwrap_or_else(|_| "sh".to_owned()),
        })
    }

    /// Opens `file` in the terminal, until the user closes the editor.
    pub(crate) fn open(&self, file: &Path) -> io::Result<ExitStatus> {
        let mut command = Command::new(&self.shell);
        command
            .arg("-c")
            .arg(format!("{} \"$@\"", self.command))
            .arg(&self.command)
            .arg(file);
        if cfg!(windows) {
            command.env("PATH", self.path_with_shell());
        }
        process::run_in_terminal(&mut command)
    }

    /// `PATH` with the folder of the shell. On Windows, that is where git has its own
    /// editors, and only git itself finds them.
    fn path_with_shell(&self) -> OsString {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folder = Path::new(&self.shell).parent().map(Path::to_path_buf);
        std::env::join_paths(std::env::split_paths(&path).chain(folder)).unwrap_or(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{Output, RunError};

    /// A git that answers every command with what the function returns for its last word.
    struct FakeGit(fn(&str) -> Result<Output, RunError>);

    impl Git for FakeGit {
        fn run(&self, _dir: &Path, args: &[&str]) -> Result<Output, RunError> {
            self.0(args.last().unwrap())
        }
    }

    fn output(success: bool, stdout: &str, stderr: &str) -> Output {
        Output {
            success,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    #[test]
    fn the_editor_is_found_with_a_git_that_does_not_tell_its_shell() {
        let old_git = FakeGit(|name| {
            Ok(match name {
                "GIT_EDITOR" => output(true, "code --wait\n", ""),
                _ => output(false, "", "usage: git var (-l | <variable>)"),
            })
        });
        let editor = Editor::find(&old_git, Path::new(".")).unwrap();
        assert_eq!(
            (editor.command.as_str(), editor.shell.as_str()),
            ("code --wait", "sh")
        );
    }

    #[test]
    fn without_an_editor_git_says_why() {
        let find = |git| Editor::find(&FakeGit(git), Path::new(".")).unwrap_err();
        assert_eq!(
            find(|_| Ok(output(
                false,
                "",
                "error: Terminal is dumb, but EDITOR unset\n"
            ))),
            "git var GIT_EDITOR failed: error: Terminal is dumb, but EDITOR unset"
        );
        let missing = find(|_| Err(RunError::Spawn(io::ErrorKind::NotFound.into())));
        assert!(missing.starts_with("could not run git: "), "{missing}");
    }

    #[test]
    fn the_folder_of_the_shell_is_last_in_the_path_of_the_editor() {
        let folder = std::env::temp_dir();
        let editor = Editor {
            command: "vi".to_owned(),
            shell: folder.join("sh").to_str().unwrap().to_owned(),
        };
        let path = editor.path_with_shell();
        let last = std::env::split_paths(&path).last().unwrap();
        // The temp folder of some systems ends with a slash.
        assert_eq!(last.components().as_path(), folder.components().as_path());
    }
}
