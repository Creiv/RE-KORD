//! Starting the external programs, and stopping yt-dlp for good.
//!
//! Every program the hub runs (yt-dlp, ffmpeg, cloudflared) is started with
//! [`command`] or [`blocking_command`]: the desktop app has no console, and
//! Windows gives each console program it starts a window of its own.
//!
//! The yt-dlp release binaries are PyInstaller one-file executables: the
//! process the hub spawns is a bootloader that runs the real yt-dlp as its
//! child. Tokio's `kill_on_drop` sends SIGKILL to the bootloader only, so an
//! abandoned run (probe timeout, a client that went away, hub shutdown) went on
//! as an orphan: still downloading, and rewriting its `--cookies` copy after
//! the hub had removed it, which left live session cookies on disk.
//!
//! [`isolate`] starts the child as the leader of its own process group and
//! [`GroupKill`] kills that whole group when dropped. [`signal_group`] sends a
//! signal to the group (Cancel). Unix only: on Windows nothing changes.

use std::ffi::OsStr;
use tokio::process::{Child, Command};

/// `CREATE_NO_WINDOW`: the program runs without a console window.
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// An external program, without a window of its own on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(NO_WINDOW);
    cmd
}

/// [`command`] for code that runs on a blocking thread.
pub fn blocking_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(NO_WINDOW);
    }
    cmd
}

/// Start the command in a new process group (its pid becomes the group id).
pub fn isolate(cmd: &mut Command) {
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Kills the child's process group on drop, unless [`GroupKill::disarm`]ed
/// once the child has exited and been waited for (its group id may then be
/// reused). Declare it after anything that must outlive the process, such as
/// the cookie copy: locals drop in reverse order.
#[derive(Debug)]
pub struct GroupKill {
    #[cfg_attr(not(unix), allow(dead_code))]
    pgid: Option<u32>,
}

impl GroupKill {
    /// For a child spawned after [`isolate`].
    pub fn new(child: &Child) -> Self {
        Self { pgid: child.id() }
    }

    /// The process was waited for: nothing left to kill.
    pub fn disarm(&mut self) {
        self.pgid = None;
    }
}

impl Drop for GroupKill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            signal_group(pgid, libc::SIGKILL);
        }
    }
}

/// Send `signal` to the process group led by `pgid` (a child spawned after
/// [`isolate`]).
#[cfg(unix)]
pub fn signal_group(pgid: u32, signal: libc::c_int) {
    if let Ok(pgid) = libc::pid_t::try_from(pgid) {
        if pgid > 1 {
            // SAFETY: plain syscall on a process group we created; no memory involved.
            unsafe {
                libc::killpg(pgid, signal);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    use tokio::io::AsyncBufReadExt;

    fn running(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the pid exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        // A zombie waiting for init to reap it is not running either.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| {
                s.rsplit(')')
                    .next()
                    .and_then(|rest| rest.split_whitespace().next())
                    != Some("Z")
            })
            .unwrap_or(false)
    }

    /// The window only shows on Windows, where no test runs: what can be
    /// checked everywhere is that nothing is started another way.
    #[test]
    fn every_program_is_started_from_here() {
        fn visit(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains("Command::new(") {
                        found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                    }
                }
            }
        }
        let mut found = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        found.sort();
        // `platform.rs`: the sleep helpers of Linux and macOS only.
        assert_eq!(found, ["child_group.rs", "platform.rs"]);
    }

    #[tokio::test]
    async fn dropping_the_guard_kills_grandchildren() {
        // `sh` stands in for the PyInstaller bootloader, `sleep` for yt-dlp.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & echo $!; wait"])
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        isolate(&mut cmd);
        let mut child = cmd.spawn().expect("spawn sh");
        let guard = GroupKill::new(&child);
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let grandchild: i32 = lines
            .next_line()
            .await
            .unwrap()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(running(grandchild));

        drop(guard);
        drop(child);

        let deadline = Instant::now() + Duration::from_secs(5);
        while running(grandchild) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!running(grandchild), "the grandchild outlived the guard");
    }

    #[tokio::test]
    async fn a_disarmed_guard_leaves_the_group_alone() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exit 0"]);
        isolate(&mut cmd);
        let mut child = cmd.spawn().expect("spawn sh");
        let mut guard = GroupKill::new(&child);
        assert!(child.wait().await.unwrap().success());
        guard.disarm();
        assert!(guard.pgid.is_none());
    }
}
