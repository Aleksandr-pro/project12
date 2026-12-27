//! Running verification commands and recording exactly what happened.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

use cortex_core::error::{Error, Result};

#[derive(Debug, Clone)]
pub struct CommandResult {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub timed_out: bool,
}

impl CommandResult {
    pub fn success(&self) -> bool {
        !self.timed_out && self.status == 0
    }

    pub fn summary(&self) -> String {
        let mut s = format!(
            "$ {} {}\n  exit={} in {} ms",
            self.program,
            self.args.join(" "),
            if self.timed_out { "timeout".to_string() } else { self.status.to_string() },
            self.duration_ms
        );
        if !self.stdout.trim().is_empty() {
            let tail: String = self.stdout.trim().chars().take(2000).collect();
            s.push_str(&format!("\n  stdout: {}", tail));
        }
        if !self.stderr.trim().is_empty() {
            let tail: String = self.stderr.trim().chars().take(1000).collect();
            s.push_str(&format!("\n  stderr: {}", tail));
        }
        s
    }
}

fn temp_file(tag: &str) -> Result<(std::path::PathBuf, std::fs::File)> {
    let path = std::env::temp_dir().join(format!(
        "cortex-cmd-{}-{}-{}-{}.txt",
        std::process::id(),
        cortex_core::time::now().millis(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
        tag
    ));
    let file = std::fs::File::create(&path)?;
    Ok((path, file))
}

/// Run a shell command with a hard timeout.
///
/// Output goes to temporary files rather than pipes: a killed process must not
/// be able to stall the reader by keeping a pipe open. A timeout is never
/// reported as success.
pub fn run_command(cmd: &str, cwd: &Path, timeout: Duration) -> Result<CommandResult> {
    let start = Instant::now();
    let (out_path, out_file) = temp_file("out")?;
    let (err_path, err_file) = temp_file("err")?;
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .spawn()
        .map_err(|e| Error::Verify(format!("cannot spawn `sh -c {}`: {}", cmd, e)))?;

    let status: i32;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                status = st.code().unwrap_or(-1);
                break;
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    status = -1;
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(Error::Verify(format!("wait failed: {}", e))),
        }
    }

    let stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&err_path).unwrap_or_default();
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&err_path);

    Ok(CommandResult {
        program: "sh".to_string(),
        args: vec![format!("-c {}", cmd)],
        cwd: cwd.display().to_string(),
        status,
        stdout,
        stderr,
        duration_ms: start.elapsed().as_millis() as u64,
        timed_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_stdout_and_status() {
        let r = run_command("echo hello", Path::new("/"), Duration::from_secs(10)).unwrap();
        assert!(r.success());
        assert_eq!(r.stdout.trim(), "hello");
    }

    #[test]
    fn nonzero_exit_is_not_success() {
        let r = run_command("exit 3", Path::new("/"), Duration::from_secs(10)).unwrap();
        assert!(!r.success());
        assert_eq!(r.status, 3);
    }

    #[test]
    fn timeout_is_reported_and_never_success() {
        let r = run_command("sleep 5", Path::new("/"), Duration::from_millis(150)).unwrap();
        assert!(r.timed_out);
        assert!(!r.success());
        assert!(r.duration_ms < 3000);
    }

    #[test]
    fn captures_stderr() {
        let r = run_command("echo oops >&2", Path::new("/"), Duration::from_secs(10)).unwrap();
        assert!(r.stderr.contains("oops"));
    }
}
