//! A terminal that a test runs gitctl in, on every system. The test sees what a user would
//! see on the screen, not the control codes that lead to it.

use std::io::{Read, Write};
use std::num::NonZero;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Large enough that nothing gitctl shows in a test is wrapped or scrolls away.
const ROWS: NonZero<u16> = NonZero::new(50).unwrap();
const COLUMNS: NonZero<u16> = NonZero::new(300).unwrap();

/// How long a program may take to show something or to end.
const LIMIT: Duration = Duration::from_secs(60);

/// What a terminal is asked for its cursor with. Windows asks before it shows anything.
const CURSOR_REQUEST: &[u8] = b"\x1b[6n";

/// A program that runs in a terminal of its own.
pub struct Terminal {
    program: Box<dyn Child + Send + Sync>,
    /// `None` once the terminal is closed.
    connection: Option<Box<dyn MasterPty + Send>>,
    keyboard: Box<dyn Write + Send>,
    output: Receiver<Vec<u8>>,
    screen: vt100::Parser,
}

impl Terminal {
    /// Starts `command` with its arguments, folder and environment.
    pub fn start(command: &Command) -> Self {
        let size = PtySize {
            rows: ROWS.get(),
            cols: COLUMNS.get(),
            ..PtySize::default()
        };
        let pair = native_pty_system().openpty(size).unwrap();
        let output = read_in_background(pair.master.try_clone_reader().unwrap());
        Self {
            program: pair.slave.spawn_command(for_terminal(command)).unwrap(),
            keyboard: pair.master.take_writer().unwrap(),
            connection: Some(pair.master),
            output,
            screen: vt100::Parser::new(ROWS, COLUMNS, 0),
        }
    }

    /// Waits until the screen shows `text`, even if only for a moment.
    pub fn wait_for(&mut self, text: &str) {
        let start = Instant::now();
        let mut is_shown = false;
        while !is_shown {
            let output = self
                .output
                .recv_timeout(LIMIT.saturating_sub(start.elapsed()));
            let Ok(output) = output else {
                panic!("it did not show {text:?}: {}", self.shown());
            };
            // Only control codes remove text, so it is enough to look before each.
            for part in output.chunk_by(|_, next| !next.is_ascii_control()) {
                self.show(part);
                is_shown |= self.shown().contains(text);
            }
        }
    }

    /// Presses `keys`, e.g. `\r` for Enter or `\x03` for Ctrl-C.
    pub fn press(&mut self, keys: &str) {
        self.keyboard.write_all(keys.as_bytes()).unwrap();
    }

    /// Types `answer` and Enter when the program asks a question, after `meanwhile`.
    /// Returns what [`Self::finish`] does.
    pub fn answer(mut self, answer: &str, meanwhile: impl FnOnce()) -> (u32, String) {
        self.wait_for("[y/N]");
        meanwhile();
        self.press(&format!("{answer}\r"));
        self.finish()
    }

    /// Presses Ctrl-C when the program asks a question. Returns what [`Self::finish`] does.
    pub fn interrupt(mut self) -> (u32, String) {
        self.wait_for("[y/N]");
        self.press("\x03");
        self.finish()
    }

    /// Waits until the program ends. Returns its exit code and what the screen shows then.
    pub fn finish(mut self) -> (u32, String) {
        let start = Instant::now();
        let mut code = None;
        loop {
            match self.output.recv_timeout(Duration::from_millis(10)) {
                Ok(output) => self.show(&output),
                Err(RecvTimeoutError::Disconnected) if code.is_some() => break,
                Err(_) => {}
            }
            if code.is_none() {
                code = self.program.try_wait().unwrap();
                if code.is_some() {
                    // On Windows the output only ends once the terminal is closed.
                    self.connection = None;
                }
            }
            assert!(start.elapsed() < LIMIT, "it did not end: {}", self.shown());
        }
        (code.unwrap().exit_code(), self.shown())
    }

    fn show(&mut self, output: &[u8]) {
        self.screen.process(output);
        let mut parts = output.windows(CURSOR_REQUEST.len());
        if parts.any(|part| part == CURSOR_REQUEST) {
            self.keyboard.write_all(b"\x1b[1;1R").unwrap();
        }
    }

    fn shown(&self) -> String {
        self.screen.screen().contents()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Only needed when the test has failed: otherwise the program has ended.
        let _ = self.program.kill();
    }
}

fn for_terminal(command: &Command) -> CommandBuilder {
    let mut builder = CommandBuilder::new(command.get_program());
    builder.args(command.get_args());
    if let Some(folder) = command.get_current_dir() {
        builder.cwd(folder);
    }
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => builder.env(name, value),
            None => builder.env_remove(name),
        }
    }
    builder
}

/// Reads all output on a thread of its own, as closing a terminal on Windows waits until
/// someone has read it.
fn read_in_background(mut reader: Box<dyn Read + Send>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        // On Linux the end of the output is an error.
        while let Ok(count @ 1..) = reader.read(&mut buffer) {
            // After a failed test nobody receives it.
            let _ = sender.send(buffer[..count].to_vec());
        }
    });
    receiver
}
