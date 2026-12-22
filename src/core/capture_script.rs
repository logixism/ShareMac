//! Runs the user's shell command on a capture file (ShareX "Actions").

use std::fs::{self, File};
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

use crate::platform::files;
use crate::platform::task::{self, Priority};

const TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How much of the script's last error line is shown.
const MAX_ERROR_LENGTH: usize = 160;

/// Runs `command` in a login zsh, so tools from Homebrew are found, with the file's path as `$1`. Returns `None` when
/// it exited with 0, else a short description of what went wrong.
pub async fn run(command: String, file: PathBuf) -> Option<String> {
    task::background(Priority::UserInitiated, move || {
        let log = files::temp_dir().join(format!("ShareMac-script-{:X}.log", Uuid::new_v4()));
        let problem = match execute(&command, &file, &log) {
            Ok((status, timed_out)) => describe(status, timed_out, &log),
            Err(_) => Some("The script could not be started".to_owned()),
        };
        // It is missing only when it could not be created.
        let _ = fs::remove_file(&log);
        problem
    })
    .await
}

/// Waits for the script to exit; the flag tells whether it was asked to stop because it took too long.
fn execute(command: &str, file: &Path, log: &Path) -> io::Result<(ExitStatus, bool)> {
    let mut shell = Command::new("/bin/zsh");
    shell.args(["-l", "-c", command, "sharemac"]).arg(file);
    if let Some(folder) = file.parent() {
        shell.current_dir(folder);
    }
    // Background queues block most signals and the child inherits that, so it would never see the SIGTERM below.
    // SAFETY: the closure only makes calls that are allowed between fork and exec.
    unsafe { shell.pre_exec(unblock_signals) };
    // A file, not a pipe: nothing has to drain it while the script runs.
    let errors = File::create(log).map_or_else(|_| Stdio::null(), Stdio::from);
    let mut child = shell.stdin(Stdio::null()).stdout(Stdio::null()).stderr(errors).spawn()?;
    let started = Instant::now();
    let mut timed_out = false;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, timed_out));
        }
        if !timed_out && started.elapsed() >= TIMEOUT {
            timed_out = true;
            // SAFETY: the child has not been waited for yet, so its id is not reused.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn unblock_signals() -> io::Result<()> {
    let mut none: libc::sigset_t = 0;
    // SAFETY: both pointers are valid for the calls, and the previous mask is not asked for.
    let result = unsafe {
        libc::sigemptyset(&mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &none, ptr::null_mut())
    };
    if result == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(result)) }
}

fn describe(status: ExitStatus, timed_out: bool, log: &Path) -> Option<String> {
    if status.success() {
        return None;
    }
    if timed_out && status.signal().is_some() {
        return Some("The script was stopped after a minute".to_owned());
    }
    let errors = fs::read_to_string(log).unwrap_or_default();
    let last_line = errors.trim().rsplit('\n').next().unwrap_or_default();
    if last_line.is_empty() {
        let code = status.code().or(status.signal()).unwrap_or_default();
        return Some(format!("The script failed (exit {code})"));
    }
    let end = last_line.grapheme_indices(true).nth(MAX_ERROR_LENGTH).map_or(last_line.len(), |(end, _)| end);
    Some(format!("The script failed: {}", &last_line[..end]))
}
