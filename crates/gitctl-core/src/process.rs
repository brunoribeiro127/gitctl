//! Running other programs unattended.
//!
//! Every process gets no input, is detached from the terminal so nothing it
//! starts can prompt on it (P-2), and is stopped after a timeout.
//!
//! Being detached also means that Ctrl-C does not reach them, so [`stop_all`]
//! passes the request on to the ones that are running.
//!
//! The one exception is [`run_in_terminal`], for the login of a host's CLI.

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
    in_terminal: None,
});

struct RunningPrograms {
    /// Set once by [`stop_all`]: nothing starts after it.
    stopping: bool,
    trees: Vec<Arc<ProcessTree>>,
    /// The program that [`run_in_terminal`] waits for.
    in_terminal: Option<Arc<Mutex<Child>>>,
}

impl RunningPrograms {
    /// Whether a program started by [`run_in_terminal`] has not ended.
    fn has_program_in_terminal(&self) -> bool {
        self.in_terminal
            .as_ref()
            .is_some_and(|child| matches!(lock(child).try_wait(), Ok(None)))
    }
}

fn running() -> MutexGuard<'static, RunningPrograms> {
    lock(&RUNNING)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stops every running program with all it started, and lets no new one start.
///
/// For a program that is about to exit: it cannot be undone.
pub fn stop_all() {
    let mut running = running();
    running.stopping = true;
    #[cfg(any(unix, windows))]
    {
        for tree in &running.trees {
            tree.ask_to_stop();
        }
        let start = Instant::now();
        // The program in the terminal gets Ctrl-C from there, so it only needs time.
        while (running.trees.iter().any(|tree| tree.is_running())
            || running.has_program_in_terminal())
            && start.elapsed() < TIME_TO_CLEAN_UP
        {
            thread::sleep(Duration::from_millis(10));
        }
    }
    for tree in &running.trees {
        tree.kill();
    }
    if let Some(child) = &running.in_terminal {
        // Best effort: it has usually ended by itself.
        let _ = lock(child).kill();
    }
}

/// Runs `program` in the terminal of this process, where it can ask questions, until it
/// ends.
///
/// # Errors
///
/// Returns an error if it cannot be started.
pub(crate) fn run_in_terminal(program: &str, args: &[&str]) -> io::Result<ExitStatus> {
    const PAUSE: Duration = Duration::from_millis(20);
    // It would inherit that Ctrl-C is ignored, see `detach_from_terminal`.
    #[cfg(windows)]
    ignore_ctrl_c(false);
    let child = {
        // Held while starting, so stop_all() cannot miss it.
        let mut running = running();
        if running.stopping {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let child = Arc::new(Mutex::new(Command::new(program).args(args).spawn()?));
        running.in_terminal = Some(Arc::clone(&child));
        child
    };
    // Not wait(), which would keep stop_all() from stopping it.
    let ended = loop {
        match lock(&child).try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => break Ok(status),
            Err(error) => break Err(error),
        }
        thread::sleep(PAUSE);
    };
    running().in_terminal = None;
    ended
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
        #[cfg(any(unix, windows))]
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
    /// The ID of the child, which has a console of its own that all it starts share.
    id: u32,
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
            return Self {
                id: child.id(),
                job: None,
            };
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
            id: child.id(),
            job: assigned.then_some(job),
        }
    }

    /// Asks the processes to stop, which lets them clean up first.
    ///
    /// Ctrl-C only reaches the console that its sender is attached to, and this process
    /// has to stay attached to its own. So a copy of it sends the Ctrl-C, see
    /// [`is_stop_request`].
    fn ask_to_stop(&self) {
        use std::os::windows::process::CommandExt;

        const DETACHED_PROCESS: u32 = 0x0000_0008;
        // Best effort: without it, the processes are killed all the same.
        let _ = std::env::current_exe().and_then(|program| {
            Command::new(program)
                .args([STOP_REQUEST, &self.id.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(DETACHED_PROCESS)
                .spawn()
        });
    }

    /// Whether any of the processes is left.
    #[expect(
        unsafe_code,
        reason = "QueryInformationJobObject takes a raw handle and fills a struct"
    )]
    fn is_running(&self) -> bool {
        use std::os::windows::io::{AsRawHandle, RawHandle};

        /// `JOBOBJECT_BASIC_ACCOUNTING_INFORMATION`
        #[repr(C)]
        #[derive(Default)]
        struct Accounting {
            times: [i64; 4],
            page_faults: u32,
            processes: u32,
            active_processes: u32,
            terminated_processes: u32,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryInformationJobObject(
                job: RawHandle,
                class: i32,
                information: *mut Accounting,
                size: u32,
                returned_size: *mut u32,
            ) -> i32;
        }

        const BASIC_ACCOUNTING_INFORMATION: i32 = 1;
        const SIZE: u32 = 48;
        const { assert!(size_of::<Accounting>() == SIZE as usize) };
        let Some(job) = &self.job else {
            return false;
        };
        let mut accounting = Accounting::default();
        // SAFETY: the handle is owned by `self` and still open. The struct has the layout
        // of this class of information and the size that is passed, and outlives the call.
        // The returned size is optional.
        let is_known = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                BASIC_ACCOUNTING_INFORMATION,
                &raw mut accounting,
                SIZE,
                std::ptr::null_mut(),
            )
        } != 0;
        is_known && accounting.active_processes > 0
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

/// Starts the child in a hidden console of its own, so SSH cannot prompt on this one.
#[cfg(windows)]
fn detach_from_terminal(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
    // The child inherits whether Ctrl-C is ignored, as it is when something started
    // gitctl in a process group of its own. It could not be asked to stop then.
    ignore_ctrl_c(false);
}

/// The argument that makes gitctl send Ctrl-C to the program with the ID that follows.
#[cfg(windows)]
const STOP_REQUEST: &str = "__stop";

/// Whether this process was only started to ask a program to stop, which is done then.
/// `main` has to call it first, and exit if so.
#[cfg(windows)]
#[must_use]
pub fn is_stop_request() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != STOP_REQUEST) {
        return false;
    }
    let id = args.next().and_then(|id| id.to_str()?.parse().ok());
    if let Some(id) = id {
        send_ctrl_c(id);
    }
    true
}

/// Sends Ctrl-C to all programs that share the console of the program `id`. This process
/// must not have a console.
#[cfg(windows)]
#[expect(unsafe_code, reason = "these are system calls that take no pointers")]
fn send_ctrl_c(id: u32) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
    }

    const CTRL_C_EVENT: u32 = 0;
    const WHOLE_CONSOLE: u32 = 0;
    // SAFETY: it only reads its integer argument, and fails if the program has ended.
    if unsafe { AttachConsole(id) } == 0 {
        return;
    }
    // It reaches this process too.
    ignore_ctrl_c(true);
    // SAFETY: it only reads its two integer arguments.
    unsafe {
        GenerateConsoleCtrlEvent(CTRL_C_EVENT, WHOLE_CONSOLE);
    }
}

/// Sets whether this process, and those it starts from now on, ignore Ctrl-C.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "SetConsoleCtrlHandler takes a pointer, which is null here"
)]
fn ignore_ctrl_c(is_ignored: bool) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: *const std::ffi::c_void, add: i32) -> i32;
    }

    // SAFETY: without a handler, the call only sets whether Ctrl-C is ignored.
    unsafe {
        SetConsoleCtrlHandler(std::ptr::null(), i32::from(is_ignored));
    }
}

#[cfg(not(any(unix, windows)))]
fn detach_from_terminal(_command: &mut Command) {}
