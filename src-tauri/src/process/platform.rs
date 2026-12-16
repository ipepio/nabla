//! Process-tree shutdown on Unix and Windows.

use super::{ExitSignal, Timeouts};
#[cfg(windows)]
use std::process::Command;

/// Graceful-then-force stop of a whole process tree (S5).
/// `exit` is waited on first so an already-dead child costs nothing.
pub(super) fn force_stop(pid: u32, exit: &ExitSignal, timeouts: &Timeouts) {
    // Grace for the child to leave on its own (stdin EOF, or the abort command).
    if exit.wait(timeouts.stop_grace) {
        return;
    }
    signal_terminate(pid);
    if exit.wait(timeouts.kill_grace) {
        return;
    }
    // A child that ignores the polite signal must not outlive the host (S1).
    signal_kill(pid);
    let _ = exit.wait(timeouts.kill_grace);
}

/// Windows creation flag: run without a console window (S1).
/// Shared with `cli.rs` so a CLI call never flashes a console either.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows force-kill invocation for a whole process tree (S5). Built here,
/// unconditionally, so the shape is unit-tested on every platform; only executed
/// under `cfg(windows)`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn kill_tree_args(pid: u32, force: bool) -> Vec<String> {
    let mut args = vec!["/T".to_string()];
    if force {
        args.push("/F".to_string());
    }
    args.push("/PID".to_string());
    args.push(pid.to_string());
    args
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: i32) {
    // SAFETY: kill() only reads its two integer arguments. A pid that is already
    // gone (or a group already empty) returns ESRCH, which is the desired state.
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
}

// The terminate/kill pair is shared with `cli.rs`: one process-group kill path
// for every child Nabla owns, never a second, weaker one.
#[cfg(unix)]
pub(crate) fn signal_terminate(pid: u32) {
    signal_group(pid, libc::SIGTERM);
}

#[cfg(unix)]
pub(crate) fn signal_kill(pid: u32) {
    signal_group(pid, libc::SIGKILL);
}

#[cfg(windows)]
pub(crate) fn signal_terminate(pid: u32) {
    run_taskkill(pid, false);
}

#[cfg(windows)]
pub(crate) fn signal_kill(pid: u32) {
    run_taskkill(pid, true);
}

#[cfg(windows)]
fn run_taskkill(pid: u32, force: bool) {
    let _ = Command::new("taskkill")
        .args(kill_tree_args(pid, force))
        .status();
}
