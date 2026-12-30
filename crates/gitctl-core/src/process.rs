//! Running other programs unattended.
//!
//! Every process gets no input, is detached from the terminal so nothing it
//! starts can prompt on it (P-2), and is stopped after a timeout.
//!
//! Being detached also means that Ctrl-C does not reach them, so [`stop_all`]
//! passes the request on to the ones that are running.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use wait_timeout::ChildExt;

/// The result of a process that ran to completion, with its output as text.
#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// How a process ended, with its output as it is.
#[derive(Debug)]
pub(crate) struct Ended {
    /// `None` if it ran longer than the timeout and was stopped.
    pub(crate) status: Option<ExitStatus>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

/// Why a process did not run to completion.
#[derive(Debug)]
pub(crate) enum RunError {
    /// The program could not be started.
    Spawn(io::Error),
    /// The program ran longer than the timeout and was stopped.
    Timeout,
}

/// How long a program that is asked to stop gets to clean up, before it is
/// killed. git removes its lock files and unfinished clones in that time.
const TIME_TO_CLEAN_UP: Duration = Duration::from_secs(2);

/// The programs started by [`run_to_end`] that have not ended.
static RUNNING: Mutex<RunningPrograms> = Mutex::new(RunningPrograms {
    stopping: false,
    trees: Vec::new(),
});

struct RunningPrograms {
    /// Set once by [`stop_all`]: nothing starts after it.
    stopping: bool,
    trees: Vec<Arc<ProcessTree>>,
}

fn running() -> MutexGuard<'static, RunningPrograms> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops every running program with all it started, and lets no new one start.
///
/// For a program that is about to exit: it cannot be undone.
pub fn stop_all() {
    let mut running = running();
    running.stopping = true;
    #[cfg(unix)]
    {
        for tree in &running.trees {
            tree.ask_to_stop();
        }
        let start = Instant::now();
        while running.trees.iter().any(|tree| tree.is_running())
            && start.elapsed() < TIME_TO_CLEAN_UP
        {
            thread::sleep(Duration::from_millis(10));
        }
    }
    for tree in &running.trees {
        tree.kill();
    }
}

/// A program with all it started, which [`stop_all`] knows about until this is
/// dropped.
struct RunningProgram(Arc<ProcessTree>);

impl RunningProgram {
    /// Starts `command`, unless everything is being stopped.
    fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        // Held while starting, so stop_all() cannot miss a new process.
        let mut running = running();
        if running.stopping {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let child = command.spawn()?;
        let tree = Arc::new(ProcessTree::new(&child));
        running.trees.push(Arc::clone(&tree));
        Ok((child, Self(tree)))
    }
}

impl Drop for RunningProgram {
    fn drop(&mut self) {
        running().trees.retain(|tree| !Arc::ptr_eq(tree, &self.0));
    }
}

/// Makes git and SSH fail where they would ask for a password.
pub(crate) fn never_prompt(command: &mut Command) {
    command
        // HTTPS credential prompts fail instead of asking.
        .env("GIT_TERMINAL_PROMPT", "0")
        // SSH never opens a graphical password prompt.
        .env("SSH_ASKPASS_REQUIRE", "never");
}

/// Runs `command` to the end and returns what it printed as text.
pub(crate) fn run(command: Command, timeout: Duration) -> Result<Output, RunError> {
    let ended = run_to_end(command, timeout).map_err(RunError::Spawn)?;
    let status = ended.status.ok_or(RunError::Timeout)?;
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    Ok(Output {
        success: status.success(),
        stdout: text(ended.stdout),
        stderr: text(ended.stderr),
    })
}

/// Runs `command` until it ends or has to be stopped. It has ended once it has
/// exited and nothing it started can still write to its output.
///
/// # Errors
///
/// Returns an error if it cannot be started.
pub(crate) fn run_to_end(mut command: Command, timeout: Duration) -> io::Result<Ended> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    detach_from_terminal(&mut command);

    let start = Instant::now();
    let time_left = || timeout.saturating_sub(start.elapsed());
    let (mut child, program) = RunningProgram::spawn(&mut command)?;
    let stdout_reader = read_in_background(child.stdout.take());
    let stderr_reader = read_in_background(child.stderr.take());

    let mut status = child.wait_timeout(timeout)?;
    let mut stdout = stdout_reader.recv_timeout(time_left()).ok();
    let mut stderr = stderr_reader.recv_timeout(time_left()).ok();
    if status.is_none() || stdout.is_none() || stderr.is_none() {
        status = None;
        // Best effort: the processes may have exited meanwhile.
        #[cfg(unix)]
        {
            program.0.ask_to_stop();
            let _ = child.wait_timeout(TIME_TO_CLEAN_UP);
        }
        program.0.kill();
        let _ = child.kill();
        let _ = child.wait();
        // With the processes gone, what they printed until then can be read.
        stdout = stdout.or_else(|| stdout_reader.recv_timeout(TIME_TO_CLEAN_UP).ok());
        stderr = stderr.or_else(|| stderr_reader.recv_timeout(TIME_TO_CLEAN_UP).ok());
    }
    Ok(Ended {
        status,
        stdout: stdout.unwrap_or_default(),
        stderr: stderr.unwrap_or_default(),
    })
}

/// Reads a pipe to the end on its own thread, so a full pipe never blocks the
/// program. The bytes are sent once nothing can write to it anymore.
fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        // Nobody waits for it when the program had to be stopped.
        let _ = sender.send(bytes);
    });
    receiver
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

    /// Asks the processes to stop, which lets them clean up first.
    fn ask_to_stop(&self) {
        const SIGTERM: i32 = 15;
        self.signal(SIGTERM);
    }

    /// Stops the processes at once.
    fn kill(&self) {
        const SIGKILL: i32 = 9;
        self.signal(SIGKILL);
    }

    /// Whether any of the processes is left.
    fn is_running(&self) -> bool {
        // Signal 0 is not sent: it only checks that there is a receiver.
        self.signal(0)
    }

    /// Sends `signal` to the processes. Returns whether one could get it.
    #[expect(
        unsafe_code,
        reason = "kill() is a plain system call that takes no pointers"
    )]
    fn signal(&self, signal: i32) -> bool {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }

        self.group.is_some_and(|group| {
            // SAFETY: kill() only reads its two integer arguments. A negative
            // pid names the process group, which holds only what the child started.
            unsafe { kill(-group, signal) == 0 }
        })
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
