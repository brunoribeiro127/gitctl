//! Running other programs unattended.
//!
//! Every process gets no input, is detached from the terminal so nothing it
//! starts can prompt on it (P-2), and is stopped after a timeout.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use wait_timeout::ChildExt;

/// The result of a process that ran to completion.
#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// Why a process did not run to completion.
#[derive(Debug)]
pub(crate) enum RunError {
    /// The program could not be started.
    Spawn(io::Error),
    /// The program ran longer than the timeout and was stopped.
    Timeout,
}

/// Runs `command` to the end and returns what it printed.
pub(crate) fn run(mut command: Command, timeout: Duration) -> Result<Output, RunError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    detach_from_terminal(&mut command);

    let mut child = command.spawn().map_err(RunError::Spawn)?;
    let tree = ProcessTree::new(&child);
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());

    let status = match child.wait_timeout(timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            // Best effort: the processes may have exited meanwhile.
            tree.kill();
            let _ = child.kill();
            let _ = child.wait();
            return Err(RunError::Timeout);
        }
        Err(error) => return Err(RunError::Spawn(error)),
    };

    Ok(Output {
        success: status.success(),
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Reads a pipe to the end on its own thread, so a full pipe never blocks the
/// program.
fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// A process and everything it starts, such as `ssh`, so a timeout can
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
            // pid names the process group, which holds only what the child started.
            unsafe {
                kill(-group, SIGKILL);
            }
        }
    }
}

/// A process and everything it starts, such as `ssh.exe`, so a timeout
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
        // for yet. It is assigned right after it starts, before it has had
        // time to start anything outside the job.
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

/// Elsewhere only the program itself is stopped.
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
