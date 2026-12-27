use std::fs::{self, File, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::resolve::ResolvedHooks;

const LOCK_FILE_NAME: &str = "hooks.lock";
const ACTIVE_DIR_NAME: &str = "active_sessions";
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const POST_SIGNAL_CHILD_GRACE: Duration = Duration::from_secs(5);

static LAST_SIGNAL: AtomicI32 = AtomicI32::new(0);
static SIGNAL_COUNT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn handle_termination_signal(sig: libc::c_int) {
    LAST_SIGNAL.store(sig, Ordering::SeqCst);
    SIGNAL_COUNT.fetch_add(1, Ordering::SeqCst);
}

/// Returns the most recent termination signal (`SIGINT`/`SIGTERM`/`SIGHUP`) caught by an
/// active [`SignalTrap`], if any.
pub fn received_termination_signal() -> Option<i32> {
    let sig = LAST_SIGNAL.load(Ordering::SeqCst);
    if sig == 0 { None } else { Some(sig) }
}

/// Installs async-signal-safe handlers for `SIGINT`, `SIGTERM`, and `SIGHUP` so `gamerun`
/// isn't killed before running `on_end` lifecycle hooks (e.g. on terminal `Ctrl+C`, Steam's
/// Stop button, or terminal hangup).
///
/// Because real handler functions (not `SIG_IGN`) are installed, POSIX automatically resets
/// these signals back to `SIG_DFL` in `exec`'d child processes.
pub struct SignalTrap {
    prev_int: Option<libc::sigaction>,
    prev_term: Option<libc::sigaction>,
    prev_hup: Option<libc::sigaction>,
}

impl SignalTrap {
    pub fn install() -> Self {
        LAST_SIGNAL.store(0, Ordering::SeqCst);
        SIGNAL_COUNT.store(0, Ordering::SeqCst);

        Self {
            prev_int: install_handler(libc::SIGINT),
            prev_term: install_handler(libc::SIGTERM),
            prev_hup: install_handler(libc::SIGHUP),
        }
    }

    pub fn received_signal(&self) -> Option<i32> {
        received_termination_signal()
    }

    pub fn signal_count(&self) -> usize {
        SIGNAL_COUNT.load(Ordering::SeqCst)
    }
}

impl Drop for SignalTrap {
    fn drop(&mut self) {
        if let Some(prev) = self.prev_int {
            unsafe {
                let _ = libc::sigaction(libc::SIGINT, &prev, std::ptr::null_mut());
            }
        }
        if let Some(prev) = self.prev_term {
            unsafe {
                let _ = libc::sigaction(libc::SIGTERM, &prev, std::ptr::null_mut());
            }
        }
        if let Some(prev) = self.prev_hup {
            unsafe {
                let _ = libc::sigaction(libc::SIGHUP, &prev, std::ptr::null_mut());
            }
        }
    }
}

fn install_handler(sig: libc::c_int) -> Option<libc::sigaction> {
    unsafe {
        let mut new_action: libc::sigaction = std::mem::zeroed();
        new_action.sa_sigaction = handle_termination_signal as *const () as usize;
        new_action.sa_flags = 0;
        libc::sigemptyset(&mut new_action.sa_mask);

        let mut old_action: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(sig, &new_action, &mut old_action) == 0 {
            Some(old_action)
        } else {
            None
        }
    }
}

/// Result of supervising a spawned game child while a [`SignalTrap`] is installed.
pub enum ChildWaitOutcome {
    Exited(ExitStatus),
    SignaledWhileWaiting {
        signal: i32,
        status: Option<ExitStatus>,
    },
    WaitError(std::io::Error),
}

/// Waits for `child` to exit while monitoring `trap` for `SIGINT`/`SIGTERM`/`SIGHUP`.
///
/// On the first termination signal, forwards the signal to `child` and waits up to
/// [`POST_SIGNAL_CHILD_GRACE`] for `child` to exit cleanly. On a second signal (or once
/// the grace window expires), stops waiting so `on_end` lifecycle hooks still execute.
pub fn wait_child_with_signals(child: &mut Child, trap: &SignalTrap) -> ChildWaitOutcome {
    let child_pid = child.id() as libc::pid_t;
    let mut forwarded_count: usize = 0;
    let mut first_signal_at: Option<Instant> = None;

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Some(sig) = trap.received_signal() {
                    return ChildWaitOutcome::SignaledWhileWaiting {
                        signal: sig,
                        status: Some(status),
                    };
                }
                return ChildWaitOutcome::Exited(status);
            }
            Ok(None) => {
                let count = trap.signal_count();
                if count > forwarded_count {
                    let sig = trap.received_signal().unwrap_or(libc::SIGTERM);
                    if forwarded_count == 0 {
                        // Forward to child so direct `kill -TERM <gamerun>` / Steam Stop also
                        // terminates the wrapped process (for terminal Ctrl+C, the foreground
                        // process group already got SIGINT, so this is harmless).
                        unsafe {
                            let _ = libc::kill(child_pid, sig);
                        }
                        first_signal_at = Some(Instant::now());
                        forwarded_count = count;
                    } else {
                        // Second signal while waiting: stop waiting immediately so `on_end` runs.
                        return ChildWaitOutcome::SignaledWhileWaiting {
                            signal: sig,
                            status: None,
                        };
                    }
                }

                if let Some(t0) = first_signal_at
                    && t0.elapsed() >= POST_SIGNAL_CHILD_GRACE
                {
                    return ChildWaitOutcome::SignaledWhileWaiting {
                        signal: trap.received_signal().unwrap_or(libc::SIGTERM),
                        status: None,
                    };
                }

                thread::sleep(POLL_INTERVAL);
            }
            Err(err) => return ChildWaitOutcome::WaitError(err),
        }
    }
}

/// Tracks active `gamerun` sessions on disk using an exclusive file lock (`File::lock`)
/// and per-PID marker files so `on_start` runs only when the FIRST game starts and `on_end`
/// runs only when the LAST game finishes (with optional `end_delay_ms` grace period).
pub struct ActiveSessionGuard {
    state_dir: PathBuf,
    pid: u32,
    hooks: ResolvedHooks,
    finished: bool,
}

impl ActiveSessionGuard {
    /// Registers `pid` as an active game session. If no other active sessions exist
    /// (after pruning stale PIDs), executes `hooks.on_start`.
    pub fn acquire(state_dir: PathBuf, hooks: ResolvedHooks) -> Self {
        Self::acquire_for_pid(state_dir, std::process::id(), hooks)
    }

    pub fn acquire_for_pid(state_dir: PathBuf, pid: u32, hooks: ResolvedHooks) -> Self {
        let should_run_start = Self::with_lock(&state_dir, |active_dir| {
            let active = prune_and_list_active_pids(active_dir);
            let was_empty = active.is_empty();
            let marker = active_dir.join(pid.to_string());
            let _ = fs::write(marker, b"active\n");
            was_empty
        })
        .unwrap_or(true);

        if should_run_start && !hooks.on_start.is_empty() {
            run_shell_hooks(
                "on_start",
                &hooks.on_start,
                Duration::from_millis(hooks.command_timeout_ms),
            );
        }

        Self {
            state_dir,
            pid,
            hooks,
            finished: false,
        }
    }

    /// Unregisters this session. If no other active sessions remain (including after
    /// `end_delay_ms`, if configured), executes `hooks.on_end`.
    pub fn finish(mut self) {
        let timeout = Duration::from_millis(self.hooks.command_timeout_ms);
        self.finish_inner(false, |cmds| run_shell_hooks("on_end", cmds, timeout));
    }

    /// Unregisters this session and runs `hooks.on_end` immediately without waiting for
    /// `end_delay_ms` (used when interrupted by `SIGINT`/`SIGTERM`/`SIGHUP`).
    pub fn finish_immediate(mut self) {
        let timeout = Duration::from_millis(self.hooks.command_timeout_ms);
        self.finish_inner(true, |cmds| run_shell_hooks("on_end", cmds, timeout));
    }

    /// Testable variant allowing a custom runner callback instead of spawning `sh -c`.
    pub fn finish_with_runner(mut self, runner: impl FnOnce(&[String])) {
        self.finish_inner(false, runner);
    }

    fn finish_inner(&mut self, skip_delay: bool, runner: impl FnOnce(&[String])) {
        if self.finished {
            return;
        }
        self.finished = true;

        let remaining_now = Self::with_lock(&self.state_dir, |active_dir| {
            let _ = fs::remove_file(active_dir.join(self.pid.to_string()));
            prune_and_list_active_pids(active_dir).len()
        })
        .unwrap_or(0);

        if remaining_now > 0 {
            return;
        }

        if !skip_delay && self.hooks.end_delay_ms > 0 {
            let deadline = Instant::now() + Duration::from_millis(self.hooks.end_delay_ms);
            while Instant::now() < deadline {
                if received_termination_signal().is_some() {
                    break;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                thread::sleep(remaining.min(POLL_INTERVAL));
            }
            let remaining_after_delay = Self::with_lock(&self.state_dir, |active_dir| {
                prune_and_list_active_pids(active_dir).len()
            })
            .unwrap_or(0);
            if remaining_after_delay > 0 {
                return;
            }
        }

        if !self.hooks.on_end.is_empty() {
            runner(&self.hooks.on_end);
        }
    }

    fn with_lock<T>(state_dir: &Path, f: impl FnOnce(&Path) -> T) -> Option<T> {
        let active_dir = state_dir.join(ACTIVE_DIR_NAME);
        fs::create_dir_all(&active_dir).ok()?;

        let lock_path = state_dir.join(LOCK_FILE_NAME);
        let lock_file: File = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .ok()?;

        let _ = lock_file.lock();
        let result = f(&active_dir);
        let _ = lock_file.unlock();
        Some(result)
    }
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        if !self.finished {
            let timeout = Duration::from_millis(self.hooks.command_timeout_ms);
            let skip_delay = received_termination_signal().is_some();
            self.finish_inner(skip_delay, |cmds| run_shell_hooks("on_end", cmds, timeout));
        }
    }
}

/// Runs a list of shell commands strictly in order via `sh -c` with non-interactive,
/// skip-on-fail, timeout-protected isolation:
/// - `stdin` is `/dev/null` and the child runs in a new session (`setsid`) with no controlling TTY
///   and `SUDO_ASKPASS` removed, so interactive prompts like `sudo` without `NOPASSWD` fail
///   immediately instead of hanging.
/// - Each command has a bounded `per_command_timeout`; if exceeded, the entire child process
///   group is terminated with `SIGKILL` and reaped so the chain never hangs.
/// - Any non-zero exit, spawn failure, or timeout is logged as a warning and skipped so all
///   subsequent commands in the chain still run in order.
pub fn run_shell_hooks(phase: &str, commands: &[String], per_command_timeout: Duration) {
    let timeout = per_command_timeout.max(Duration::from_millis(100));

    for cmd in commands {
        let trimmed = cmd.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut command = Command::new("sh");
        command
            .args(["-c", trimmed])
            .stdin(Stdio::null())
            .env_remove("SUDO_ASKPASS")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("DEBIAN_FRONTEND", "noninteractive");

        // Detach from any controlling terminal and start a dedicated process group so:
        // 1. `sudo` / TTY password prompts fail immediately instead of blocking.
        // 2. On timeout we can kill the entire process group (`-pgid`) with no leaked children.
        // SAFETY: `setsid()` is async-signal-safe and called in the child right before `exec`.
        unsafe {
            command.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }

        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(err) => {
                eprintln!(
                    "gamerun: warning: failed to spawn {phase} hook (skipping): '{trimmed}': {err}"
                );
                continue;
            }
        };

        let pgid = child.id() as libc::pid_t;
        let deadline = Instant::now() + timeout;

        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        eprintln!(
                            "gamerun: warning: {phase} hook failed with {status} (skipping): {trimmed}"
                        );
                    }
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        eprintln!(
                            "gamerun: warning: {phase} hook timed out after {}ms (killing & skipping): {trimmed}",
                            timeout.as_millis()
                        );
                        // Kill the entire process group led by `child`.
                        unsafe {
                            let _ = libc::kill(-pgid, libc::SIGKILL);
                        }
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    thread::sleep(remaining.min(POLL_INTERVAL));
                }
                Err(err) => {
                    eprintln!(
                        "gamerun: warning: failed waiting on {phase} hook (skipping): '{trimmed}': {err}"
                    );
                    unsafe {
                        let _ = libc::kill(-pgid, libc::SIGKILL);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
    }
}

fn prune_and_list_active_pids(active_dir: &Path) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(active_dir) else {
        return Vec::new();
    };
    let mut alive = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(s) = fname.to_str() else {
            let _ = fs::remove_file(entry.path());
            continue;
        };
        let Ok(pid) = s.parse::<u32>() else {
            let _ = fs::remove_file(entry.path());
            continue;
        };
        if is_pid_alive(pid) {
            alive.push(pid);
        } else {
            let _ = fs::remove_file(entry.path());
        }
    }
    alive
}

fn is_pid_alive(pid: u32) -> bool {
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    if !proc_dir.exists() {
        return false;
    }
    // Treat zombie/dead processes ('Z' or 'X') as no longer active.
    if let Ok(stat) = fs::read_to_string(proc_dir.join("stat"))
        && let Some((_, rest)) = stat.rsplit_once(')')
        && let Some(state) = rest.trim_start().chars().next()
        && matches!(state, 'Z' | 'X')
    {
        return false;
    }
    true
}
