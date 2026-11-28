//! One daemon per data folder (Z-E17-013 R3–R5).
//!
//! The daemon takes an exclusive OS lock on `daemon.lock` before it touches
//! the database, and holds it until it exits; the OS releases it on any exit,
//! a crash included. `daemon.json` (pid, port, version, start time) is written
//! once the port is bound, for people and tools to read; the lock is the
//! truth. Commands that rewrite the database take the same lock, so they
//! refuse while the daemon runs.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// Exit code for "don't restart me": the folder is already served or the
/// port is taken. Services are set up never to restart on it.
pub const EXIT_NO_RESTART: u8 = 78;

pub const LOCK_FILE: &str = "daemon.lock";
pub const DAEMON_FILE: &str = "daemon.json";
/// Written by a daemon run by a service when it exits on purpose, so
/// `service status` can say why.
pub const EXIT_FILE: &str = "service-exit.json";

/// The version with the git commit, e.g. `0.1.0+61ca3fc1e2`.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("ZEALOT_GIT_COMMIT"));
pub const COMMIT: &str = env!("ZEALOT_GIT_COMMIT");

/// How the process ends: a message and an exit code.
#[derive(Debug)]
pub struct Exit {
    pub code: u8,
    pub message: String,
}

impl Exit {
    pub fn no_restart(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_NO_RESTART,
            message: message.into(),
        }
    }
}

impl From<String> for Exit {
    fn from(message: String) -> Self {
        Self { code: 1, message }
    }
}

impl From<&str> for Exit {
    fn from(message: &str) -> Self {
        Self::from(message.to_string())
    }
}

/// The data folder of a SQLite database file.
pub fn data_dir_of(db_filename: &str) -> PathBuf {
    Path::new(db_filename)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

/// What a running daemon says about itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub pid: u32,
    pub port: i32,
    pub version: String,
    /// RFC 3339.
    pub started_at: String,
}

impl DaemonInfo {
    pub fn read(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(DAEMON_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn write(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(DAEMON_FILE);
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The exclusive lock on a data folder, held while this value lives.
#[derive(Debug)]
pub struct FolderLock {
    _file: File,
}

pub enum LockError {
    /// Another process holds it.
    Held,
    Io(String),
}

impl FolderLock {
    /// Take the lock on `dir`, without waiting.
    pub fn try_take(dir: &Path) -> Result<Self, LockError> {
        std::fs::create_dir_all(dir)
            .map_err(|e| LockError::Io(format!("{}: {e}", dir.display())))?;
        let path = dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| LockError::Io(format!("{}: {e}", path.display())))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => Err(LockError::Held),
            Err(std::fs::TryLockError::Error(e)) => {
                Err(LockError::Io(format!("{}: {e}", path.display())))
            }
        }
    }

    /// Whether a daemon (or a rewriting command) holds the lock on `dir`.
    pub fn is_held(dir: &Path) -> bool {
        if !dir.join(LOCK_FILE).exists() {
            return false;
        }
        matches!(Self::try_take(dir), Err(LockError::Held))
    }

    /// The lock for the daemon itself: a second daemon exits with code 78.
    pub fn for_daemon(dir: &Path) -> Result<Self, Exit> {
        match Self::try_take(dir) {
            Ok(lock) => Ok(lock),
            Err(LockError::Held) => Err(Exit::no_restart(already_running(dir))),
            Err(LockError::Io(e)) => Err(Exit::from(e)),
        }
    }

    /// The lock for a command that rewrites the database: it refuses while
    /// the daemon runs, and holds the lock until it is done so the daemon
    /// can't start under it.
    pub fn for_rewrite(dir: &Path) -> Result<Self, Exit> {
        match Self::try_take(dir) {
            Ok(lock) => Ok(lock),
            Err(LockError::Held) => Err(Exit::from(format!(
                "{}\nstop the daemon first: zealot-server service stop",
                already_running(dir)
            ))),
            Err(LockError::Io(e)) => Err(Exit::from(e)),
        }
    }
}

/// `zealot is already running for <folder> (pid N, port P)`.
pub fn already_running(dir: &Path) -> String {
    match DaemonInfo::read(dir) {
        Some(info) => format!(
            "zealot is already running for {} (pid {}, port {})",
            dir.display(),
            info.pid,
            info.port
        ),
        None => format!(
            "zealot is already running for {} (another process holds {})",
            dir.display(),
            LOCK_FILE
        ),
    }
}

/// Why a service-run daemon last stopped on purpose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceExit {
    pub code: u8,
    pub reason: String,
    /// RFC 3339.
    pub at: String,
}

impl ServiceExit {
    pub fn read(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(EXIT_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn record(dir: &Path, code: u8, reason: &str) {
        let exit = Self {
            code,
            reason: reason.to_string(),
            at: chrono::Utc::now().to_rfc3339(),
        };
        if let Ok(text) = serde_json::to_string_pretty(&exit) {
            let _ = std::fs::write(dir.join(EXIT_FILE), text);
        }
    }

    pub fn clear(dir: &Path) {
        let _ = std::fs::remove_file(dir.join(EXIT_FILE));
    }
}

/// `logs/server.log`, rotated at `max_bytes` keeping `keep` files in all
/// (R5: 10 MB, 3 files: `server.log`, `server.log.1`, `server.log.2`).
pub struct RotatingLog {
    path: PathBuf,
    max_bytes: u64,
    keep: usize,
    file: File,
    size: u64,
}

impl RotatingLog {
    pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
    pub const KEEP: usize = 3;

    pub fn open(path: PathBuf, max_bytes: u64, keep: usize) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            path,
            max_bytes,
            keep: keep.max(1),
            file,
            size,
        })
    }

    fn numbered(&self, n: usize) -> PathBuf {
        PathBuf::from(format!("{}.{n}", self.path.display()))
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        if self.keep == 1 {
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.size = 0;
            return Ok(());
        }
        let _ = std::fs::remove_file(self.numbered(self.keep - 1));
        for n in (1..self.keep - 1).rev() {
            let from = self.numbered(n);
            if from.exists() {
                std::fs::rename(&from, self.numbered(n + 1))?;
            }
        }
        std::fs::rename(&self.path, self.numbered(1))?;
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

impl Write for RotatingLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size > 0 && self.size + buf.len() as u64 > self.max_bytes {
            self.rotate()?;
        }
        let n = self.file.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zealot-daemon-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_daemon_on_the_folder_exits_78_and_names_the_first() {
        let dir = temp();
        let first = FolderLock::for_daemon(&dir).expect("first daemon takes the lock");
        DaemonInfo {
            pid: 4242,
            port: 8457,
            version: VERSION.into(),
            started_at: "2026-11-28T00:00:00Z".into(),
        }
        .write(&dir)
        .unwrap();
        let second = FolderLock::for_daemon(&dir).unwrap_err();
        assert_eq!(second.code, EXIT_NO_RESTART);
        assert_eq!(
            second.message,
            format!(
                "zealot is already running for {} (pid 4242, port 8457)",
                dir.display()
            )
        );
        assert!(FolderLock::is_held(&dir));
        drop(first);
        assert!(!FolderLock::is_held(&dir));
        FolderLock::for_daemon(&dir).expect("the lock is free once the daemon is gone");
    }

    #[test]
    fn rewriting_commands_refuse_while_the_daemon_runs() {
        let dir = temp();
        let _daemon = FolderLock::for_daemon(&dir).unwrap();
        let refused = FolderLock::for_rewrite(&dir).unwrap_err();
        assert_eq!(refused.code, 1);
        assert!(
            refused
                .message
                .ends_with("stop the daemon first: zealot-server service stop")
        );
    }

    #[test]
    fn a_rewriting_command_keeps_the_daemon_out_while_it_runs() {
        let dir = temp();
        let _rewrite = FolderLock::for_rewrite(&dir).unwrap();
        assert_eq!(
            FolderLock::for_daemon(&dir).unwrap_err().code,
            EXIT_NO_RESTART
        );
    }

    #[test]
    fn an_unused_folder_is_not_held() {
        let dir = temp();
        assert!(!FolderLock::is_held(&dir));
        assert!(
            !dir.join(LOCK_FILE).exists(),
            "checking doesn't create the lock file"
        );
    }

    #[test]
    fn the_log_rotates_and_keeps_three_files() {
        let dir = temp();
        let path = dir.join("logs").join("server.log");
        let mut log = RotatingLog::open(path.clone(), 100, 3).unwrap();
        for i in 0..10 {
            log.write_all(format!("{i}{}\n", "x".repeat(58)).as_bytes())
                .unwrap();
        }
        log.flush().unwrap();
        let names: Vec<String> = {
            let mut n: Vec<String> = std::fs::read_dir(dir.join("logs"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            n.sort();
            n
        };
        assert_eq!(names, ["server.log", "server.log.1", "server.log.2"]);
        let current = std::fs::read_to_string(&path).unwrap();
        assert!(current.starts_with('9'), "the newest line is in server.log");
        assert!(std::fs::metadata(&path).unwrap().len() <= 100);
        let older = std::fs::read_to_string(dir.join("logs/server.log.2")).unwrap();
        assert!(
            older.starts_with('7'),
            "older lines move up, the oldest are dropped"
        );
    }

    #[test]
    fn the_log_keeps_appending_across_restarts() {
        let dir = temp();
        let path = dir.join("server.log");
        RotatingLog::open(path.clone(), 1000, 3)
            .unwrap()
            .write_all(b"one\n")
            .unwrap();
        RotatingLog::open(path.clone(), 1000, 3)
            .unwrap()
            .write_all(b"two\n")
            .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
    }

    #[test]
    fn the_version_carries_the_commit() {
        assert!(VERSION.starts_with(env!("CARGO_PKG_VERSION")));
        assert!(VERSION.contains('+'));
        assert!(!COMMIT.is_empty());
    }
}
