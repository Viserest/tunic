//! Start, stop and watch the external program.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

const LOG_LINES: usize = 300;

/// Find `name` in `$PATH` (or accept an existing path with a slash in it).
pub fn find_binary(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Path::new(name).is_file().then(|| PathBuf::from(name));
    }
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':')
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Stopped,
    Running { pid: u32 },
    /// Exited on its own with this code (None = killed by a signal).
    Exited { code: Option<i32> },
}

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    exited: Option<Option<i32>>,
}

/// One supervised child with a log tail.
#[derive(Clone, Default)]
pub struct Supervisor {
    inner: Arc<Mutex<Inner>>,
    log: Arc<Mutex<VecDeque<String>>>,
}

impl Supervisor {
    pub fn new() -> Supervisor {
        Supervisor::default()
    }

    fn push(log: &Mutex<VecDeque<String>>, line: String) {
        let mut l = utils::lock(log);
        if l.len() >= LOG_LINES {
            l.pop_front();
        }
        l.push_back(line);
    }

    /// Spawn `cmd` with stdout and stderr captured into the log. Fails when already running.
    pub fn start(&self, mut cmd: Command) -> Result<u32, String> {
        let mut g = utils::lock(&self.inner);
        if let Some(c) = g.child.as_mut() {
            if c.try_wait().map_err(|e| e.to_string())?.is_none() {
                return Err("already running".into());
            }
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("cannot start {:?}: {e}", cmd.get_program()))?;
        let pid = child.id();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>)]
            .into_iter()
            .flatten()
        {
            let log = self.log.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(stream).lines().map_while(Result::ok) {
                    Supervisor::push(&log, l);
                }
            });
        }
        Supervisor::push(&self.log, format!("[tunic] started pid {pid}"));
        g.child = Some(child);
        g.exited = None;
        Ok(pid)
    }

    pub fn state(&self) -> State {
        let mut g = utils::lock(&self.inner);
        if let Some(c) = g.child.as_mut() {
            match c.try_wait() {
                Ok(None) => return State::Running { pid: c.id() },
                Ok(Some(st)) => {
                    g.exited = Some(st.code());
                    g.child = None;
                }
                Err(_) => {}
            }
        }
        match g.exited {
            Some(code) => State::Exited { code },
            None => State::Stopped,
        }
    }

    /// Terminate the child (SIGKILL; tor and i2pd shut down cleanly enough on that for a supervisor
    /// that restarts them, but prefer the control port's `SIGNAL SHUTDOWN` where available).
    pub fn stop(&self) {
        let mut g = utils::lock(&self.inner);
        if let Some(mut c) = g.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            Supervisor::push(&self.log, "[tunic] stopped".into());
        }
        g.exited = None;
    }

    pub fn log(&self) -> Vec<String> {
        utils::lock(&self.log).iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "timeout");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn runs_logs_and_stops() {
        let s = Supervisor::new();
        assert_eq!(s.state(), State::Stopped);
        let mut c = Command::new("sh");
        c.args(["-c", "echo hello; echo oops >&2; sleep 30"]);
        let pid = s.start(c).unwrap();
        assert_eq!(s.state(), State::Running { pid });
        assert!(s.start(Command::new("sh")).is_err(), "second start refused");
        wait_for(|| s.log().iter().any(|l| l == "hello") && s.log().iter().any(|l| l == "oops"));
        s.stop();
        assert_eq!(s.state(), State::Stopped);
    }

    #[test]
    fn exit_is_reported_and_missing_binary_is_an_error() {
        let s = Supervisor::new();
        let mut c = Command::new("sh");
        c.args(["-c", "exit 3"]);
        s.start(c).unwrap();
        wait_for(|| matches!(s.state(), State::Exited { .. }));
        assert_eq!(s.state(), State::Exited { code: Some(3) });
        let err = s.start(Command::new("/definitely/not/here")).unwrap_err();
        assert!(err.contains("cannot start"), "{err}");
        assert!(find_binary("definitely-not-a-program").is_none());
        assert!(find_binary("sh").is_some());
    }
}
