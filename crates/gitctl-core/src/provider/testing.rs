//! A CLI for the tests of the providers.

use std::sync::Mutex;

use super::HostCli;
use crate::process::{Output, RunError};

/// Answers each call with the next response and records the arguments.
pub(super) struct FakeCli {
    responses: Mutex<Vec<Output>>,
    calls: Mutex<Vec<String>>,
}

impl FakeCli {
    pub(super) fn new(mut responses: Vec<Output>) -> Self {
        responses.reverse();
        Self {
            responses: Mutex::new(responses),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl HostCli for &FakeCli {
    fn run(&self, args: &[&str]) -> Result<Output, RunError> {
        self.calls.lock().unwrap().push(args.join(" "));
        Ok(self.responses.lock().unwrap().pop().unwrap())
    }
}

pub(super) fn output(success: bool, stdout: &str, stderr: &str) -> Output {
    Output {
        success,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    }
}
