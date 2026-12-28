//! The only module that runs git.
//!
//! Every git process gets no input, cannot prompt (P-2), is detached from the
//! terminal so SSH cannot ask for a passphrase or host key, and is stopped
//! after a timeout. The user's git and SSH configuration apply untouched
//! (P-4).

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use wait_timeout::ChildExt;

/// The result of a git process that ran to completion.
#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// Why a git process did not run to completion.
#[derive(Debug)]
pub(crate) enum Error {
    /// git could not be started.
    Spawn(io::Error),
    /// git ran longer than the timeout and was stopped.
    Timeout,
}

/// Runs git commands. A trait so the sync engine can run against a fake.
pub(crate) trait Git: Sync {
    /// Runs `git <args>` in `dir`.
    fn run(&self, dir: &Path, args: &[&str]) -> Result<Output, Error>;
}

/// Runs the `git` executable found on `PATH`.
pub(crate) struct SystemGit {
    /// The program to run: `git`, or a missing one in tests.
    program: &'static str,
    timeout: Duration,
}

impl SystemGit {
    pub(crate) fn new(timeout: Duration) -> Self {
        Self {
            program: "git",
            timeout,
        }
    }
}

impl Git for SystemGit {
    fn run(&self, dir: &Path, args: &[&str]) -> Result<Output, Error> {
        let mut command = Command::new(self.program);
        command
            .args(args)
            .current_dir(dir)
            // HTTPS credential prompts fail instead of asking.
            .env("GIT_TERMINAL_PROMPT", "0")
            // SSH never opens a graphical password prompt.
            .env("SSH_ASKPASS_REQUIRE", "never")
            // Messages gitctl reads are in English whatever the user's locale.
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        detach_from_terminal(&mut command);

        let mut child = command.spawn().map_err(Error::Spawn)?;
        let tree = ProcessTree::new(&child);
        let stdout = read_in_background(child.stdout.take());
        let stderr = read_in_background(child.stderr.take());

        let status = match child.wait_timeout(self.timeout) {
            Ok(Some(status)) => status,
            Ok(None) => {
                // Best effort: the processes may have exited meanwhile.
                tree.kill();
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Timeout);
            }
            Err(error) => return Err(Error::Spawn(error)),
        };

        Ok(Output {
            success: status.success(),
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        })
    }
}

/// Reads a pipe to the end on its own thread, so a full pipe never blocks git.
fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// A git process and everything it starts, such as `ssh`, so a timeout can
/// stop them all.
#[cfg(unix)]
struct ProcessTree {
    /// The child leads its own process group because [`detach_from_terminal`]
    /// started it in a new session.
    group: Option<i32>,
}

#[cfg(unix)]
impl ProcessTree {
    fn new(child: &Child) -> Self {
        Self {
            group: i32::try_from(child.id()).ok(),
        }
    }

    #[expect(
        unsafe_code,
        reason = "kill() is a plain system call that takes no pointers"
    )]
    fn kill(&self) {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        const SIGKILL: i32 = 9;

        if let Some(group) = self.group {
            // SAFETY: kill() only reads its two integer arguments. A negative
            // pid names the process group, which holds only what git started.
            unsafe {
                kill(-group, SIGKILL);
            }
        }
    }
}

/// A git process and everything it starts, such as `ssh.exe`, so a timeout
/// can stop them all. Windows has no process groups: the child is put in a
/// job object, which every process it starts joins too.
#[cfg(windows)]
struct ProcessTree {
    job: Option<std::os::windows::io::OwnedHandle>,
}

#[cfg(windows)]
impl ProcessTree {
    #[expect(
        unsafe_code,
        reason = "creating and filling a job object takes raw handles; each call's contract is checked below"
    )]
    fn new(child: &Child) -> Self {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateJobObjectW(attributes: *const std::ffi::c_void, name: *const u16)
            -> RawHandle;
            fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        }

        // SAFETY: null attributes and a null name ask for an unnamed job with
        // default security. The call returns a new handle, or null on failure.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Self { job: None };
        }
        // SAFETY: `job` is a valid handle that nothing else owns, so it can be
        // closed when the OwnedHandle drops.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        // SAFETY: both handles are valid: the job is owned above, and the
        // child's handle lives as long as `child`, which has not been waited
        // for yet. git is assigned right after it starts, before it has read
        // its config, so it has not started anything outside the job.
        let assigned =
            unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } != 0;
        Self {
            job: assigned.then_some(job),
        }
    }

    #[expect(
        unsafe_code,
        reason = "TerminateJobObject takes a raw handle, valid while self lives"
    )]
    fn kill(&self) {
        use std::os::windows::io::{AsRawHandle, RawHandle};

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
        }

        if let Some(job) = &self.job {
            // SAFETY: the handle is owned by `self` and still open.
            unsafe {
                TerminateJobObject(job.as_raw_handle(), 1);
            }
        }
    }
}

/// Elsewhere only git itself is stopped.
#[cfg(not(any(unix, windows)))]
struct ProcessTree;

#[cfg(not(any(unix, windows)))]
impl ProcessTree {
    fn new(_child: &Child) -> Self {
        Self
    }

    fn kill(&self) {}
}

/// Starts the child in a new session, so it has no controlling terminal and
/// SSH cannot prompt on it.
#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "setsid() is async-signal-safe, so calling it between fork and exec is sound"
)]
fn detach_from_terminal(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    unsafe extern "C" {
        fn setsid() -> i32;
    }

    // SAFETY: the closure runs in the forked child before exec. It only calls
    // setsid(), which is async-signal-safe, and reads errno into an io::Error,
    // which does not allocate.
    unsafe {
        command.pre_exec(|| {
            if setsid() == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

/// Starts the child without a console, so SSH cannot prompt on it.
#[cfg(windows)]
fn detach_from_terminal(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(any(unix, windows)))]
fn detach_from_terminal(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn run(args: &[&str], timeout: Duration) -> Result<Output, Error> {
        let dir = tempfile::tempdir().unwrap();
        SystemGit::new(timeout).run(dir.path(), args)
    }

    /// Runs a shell command through git, the way git runs `ssh` or a hook.
    fn shell(command: &str, timeout: Duration) -> Result<Output, Error> {
        run(&["-c", &format!("alias.x=!{command}"), "x"], timeout)
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn captures_output_and_exit_status() {
        let output = run(&["--version"], LONG).unwrap();
        assert!(output.success);
        assert!(
            output.stdout.starts_with("git version"),
            "{}",
            output.stdout
        );

        let output = run(&["rev-parse", "HEAD"], LONG).unwrap();
        assert!(!output.success);
        assert!(output.stderr.starts_with("fatal:"), "{}", output.stderr);
    }

    #[test]
    fn git_cannot_prompt_and_speaks_english() {
        let output = shell("env", LONG).unwrap();
        for variable in [
            "GIT_TERMINAL_PROMPT=0",
            "SSH_ASKPASS_REQUIRE=never",
            "LC_ALL=C",
        ] {
            assert!(
                output.stdout.lines().any(|line| line == variable),
                "{variable} is not set"
            );
        }
    }

    #[test]
    fn input_is_empty() {
        // `cat` would wait forever if git could read the terminal.
        let output = shell("cat", LONG).unwrap();
        assert!(output.success);
        assert_eq!(output.stdout, "");
    }

    #[cfg(unix)]
    #[test]
    fn git_has_no_terminal_to_prompt_on() {
        let output = shell(
            "(: </dev/tty) 2>/dev/null && echo terminal || echo none",
            LONG,
        )
        .unwrap();
        assert_eq!(output.stdout.trim(), "none");
    }

    #[test]
    fn a_missing_git_is_a_spawn_error() {
        let dir = tempfile::tempdir().unwrap();
        let git = SystemGit {
            program: "gitctl-test-no-such-git",
            timeout: LONG,
        };
        let result = git.run(dir.path(), &["--version"]);
        assert!(
            matches!(&result, Err(Error::Spawn(error)) if error.kind() == io::ErrorKind::NotFound),
            "{result:?}"
        );
    }

    #[test]
    fn a_slow_command_times_out() {
        let started = Instant::now();
        let result = shell("sleep 10", Duration::from_millis(200));
        assert!(matches!(result, Err(Error::Timeout)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
