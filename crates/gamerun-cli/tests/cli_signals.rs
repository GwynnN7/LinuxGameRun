use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "gamerun-cli-test-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn wait_for_file_contains(path: &PathBuf, needle: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path)
            && text.contains(needle)
        {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

fn run_signal_case(
    label: &str,
    signal_name: &str,
    send_to_process_group: bool,
    expected_code: i32,
) {
    let dir = unique_temp_dir(label);
    let state_dir = dir.join("state");
    let trace_file = dir.join("trace.txt");
    let config_file = dir.join("config.toml");

    let cfg = format!(
        r#"schema_version = 1

[hook_settings]
end_delay_ms = 2500
command_timeout_ms = 3000

[[hooks]]
id = "trace-hook"
name = "Trace Hook"
on_start = ["echo started >> '{trace}'"]
on_end = ["echo ended >> '{trace}'"]

[presets.default]
name = "Default"
hooks = ["trace-hook"]
"#,
        trace = trace_file.display()
    );
    fs::write(&config_file, cfg).unwrap();

    // Place `gamerun` (and its child `sleep 30`) in a dedicated process group (`process_group(0)`)
    // so sending SIGINT to `-pgid` faithfully reproduces terminal Ctrl+C without signaling `cargo test`.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gamerun"));
    cmd.args([
        "--config",
        config_file.to_str().unwrap(),
        "--",
        "sleep",
        "30",
    ])
    .env("XDG_STATE_HOME", &state_dir)
    .env("GAMERUN_NO_ERROR_DIALOG", "1")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .process_group(0);

    let mut child = cmd.spawn().unwrap();
    let pid = child.id();

    assert!(
        wait_for_file_contains(&trace_file, "started", Duration::from_secs(3)),
        "on_start hook did not run in time"
    );
    // Give `gamerun` a moment to spawn `sleep 30`.
    thread::sleep(Duration::from_millis(120));

    let target = if send_to_process_group {
        format!("-{pid}")
    } else {
        pid.to_string()
    };
    let started_sig = Instant::now();
    let kill_status = Command::new("kill")
        .args([&format!("-{signal_name}"), &target])
        .status()
        .unwrap();
    assert!(kill_status.success(), "kill -{signal_name} {target} failed");

    let status = child.wait().unwrap();
    let elapsed = started_sig.elapsed();
    let trace = fs::read_to_string(&trace_file).unwrap_or_default();

    let _ = fs::remove_dir_all(&dir);

    assert_eq!(
        trace, "started\nended\n",
        "expected both on_start and on_end hooks to run on {signal_name}"
    );
    assert_eq!(
        status.code(),
        Some(expected_code),
        "expected exit code {expected_code} for {signal_name}, got {status:?}"
    );
    assert!(
        elapsed < Duration::from_millis(2000),
        "signal termination should skip 2500ms end_delay_ms, took {elapsed:?}"
    );
}

#[test]
fn ctrl_c_sigint_to_process_group_runs_end_hooks_immediately() {
    run_signal_case("sigint-pgid", "INT", true, 130);
}

#[test]
fn sigterm_to_gamerun_terminates_child_and_runs_end_hooks_immediately() {
    run_signal_case("sigterm-pid", "TERM", false, 143);
}
