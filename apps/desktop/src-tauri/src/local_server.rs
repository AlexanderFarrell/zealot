//! Local server mode (Z131, Sync v2 Z-E17-007): the desktop app runs
//! `zealot-server local` as a child process, the machine's daemon. The app
//! never touches the database itself; it starts, stops and health-checks the
//! server and talks to it over HTTP like any other server
//! (docs/desktop-mode-boundaries.md, docs/local-mode.md).
//!
//! - **Binary:** `ZEALOT_SERVER_BIN`, else `zealot-server` beside the app's
//!   executable (where a bundled sidecar lands), else on `PATH`.
//! - **Data folder:** `ZEALOT_DATA_DIR`, else the OS app data folder:
//!   `zealot` (`zealot-dev` for Zealot Dev, so a test build never opens the
//!   real one).
//! - **Port:** 8457 when free, else any free localhost port. Only
//!   `127.0.0.1` is used.
//! - **Local token:** the key the app uses against the local server, kept
//!   in the OS keychain.
//! - **Log:** `logs/server.log` in the data folder.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::Serialize;

const DEFAULT_PORT: u16 = 8457;
const KEYCHAIN_SERVICE: &str = "Zealot local token";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Starting,
    Running,
    Unhealthy,
    Error,
}

#[derive(Default)]
pub struct LocalServer {
    inner: Mutex<Inner>,
}

struct Inner {
    child: Option<Child>,
    port: Option<u16>,
    status: Status,
    error: Option<String>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            child: None,
            port: None,
            status: Status::Stopped,
            error: None,
        }
    }
}

/// What the app shows about the local server.
#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub status: Status,
    pub error: Option<String>,
    pub url: Option<String>,
    pub data_dir: String,
    pub log_path: String,
    pub binary: Option<String>,
    /// A database exists in the data folder.
    pub initialized: bool,
    /// The data folder is a replica of a hub.
    pub replica: bool,
}

/// The URL and token the app connects with.
#[derive(Debug, Clone, Serialize)]
pub struct Connection {
    pub url: String,
    pub token: String,
}

pub fn data_dir(identifier: &str) -> PathBuf {
    if let Ok(dir) = std::env::var("ZEALOT_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    let name = if identifier.ends_with(".dev") {
        "zealot-dev"
    } else {
        "zealot"
    };
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(name)
}

fn log_path(dir: &Path) -> PathBuf {
    dir.join("logs").join("server.log")
}

/// The `zealot-server` binary to run.
pub fn binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("ZEALOT_SERVER_BIN")
        && !path.is_empty()
    {
        return Some(PathBuf::from(path));
    }
    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("zealot-server")))
        .filter(|p| p.is_file())
    {
        return Some(beside);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join("zealot-server"))
            .find(|p| p.is_file())
    })
}

fn need_binary() -> Result<PathBuf, String> {
    binary().ok_or_else(|| {
        "zealot-server was not found: install it beside the app or on PATH, or set ZEALOT_SERVER_BIN"
            .to_string()
    })
}

/// 8457 when it's free, else a free port the OS picks.
pub fn pick_port() -> Result<u16, String> {
    if TcpListener::bind(("127.0.0.1", DEFAULT_PORT)).is_ok() {
        return Ok(DEFAULT_PORT);
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("no free localhost port: {e}"))
}

/// `GET /health` answers 200.
pub fn healthy(port: u16) -> bool {
    let Ok(mut stream) =
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(b"GET /health HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut head = [0u8; 16];
    let n = stream.read(&mut head).unwrap_or(0);
    let line = String::from_utf8_lossy(&head[..n]);
    line.starts_with("HTTP/1.") && line.get(9..12) == Some("200")
}

fn token_entry(dir: &Path) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, &dir.to_string_lossy()).map_err(|e| e.to_string())
}

/// `ZEALOT_TOKEN_STORE=file` keeps the token in `local-token` (mode 0600)
/// in the data folder instead of the keychain: for tests and throwaway
/// demos.
fn token_file(dir: &Path) -> Option<PathBuf> {
    (std::env::var("ZEALOT_TOKEN_STORE").as_deref() == Ok("file")).then(|| dir.join("local-token"))
}

fn stored_token(dir: &Path) -> Result<Option<String>, String> {
    if let Some(file) = token_file(dir) {
        return Ok(std::fs::read_to_string(file).ok().map(|t| t.trim().to_string()));
    }
    match token_entry(dir)?.get_password() {
        Ok(t) => Ok(Some(t)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn keep_token(dir: &Path, token: &str) -> Result<(), String> {
    if let Some(file) = token_file(dir) {
        std::fs::write(&file, token).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    token_entry(dir)?
        .set_password(token)
        .map_err(|e| format!("could not keep the local token in the keychain: {e}"))
}

/// The last lines of the server's log.
pub fn log_tail(dir: &Path, lines: usize) -> String {
    let text = std::fs::read_to_string(log_path(dir)).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// The token from a setup command's output: the line `local token for <user>: <token>`.
fn token_from(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|l| l.split_once("local token for ").and_then(|(_, rest)| rest.split_once(": ")))
        .map(|(_, token)| token.trim().to_string())
        .filter(|t| !t.is_empty())
}

pub enum Setup {
    /// Just this computer: a local user and their notebook.
    Standalone { username: String },
    /// A copy of a hub.
    Replica {
        hub: String,
        username: String,
        password: String,
        device: String,
    },
}

impl LocalServer {
    pub fn info(&self, dir: &Path) -> Info {
        let mut inner = self.inner.lock().expect("local server lock");
        refresh(&mut inner, dir);
        Info {
            status: inner.status,
            error: inner.error.clone(),
            url: inner.port.map(|p| format!("http://127.0.0.1:{p}")),
            data_dir: dir.to_string_lossy().into_owned(),
            log_path: log_path(dir).to_string_lossy().into_owned(),
            binary: binary().map(|b| b.to_string_lossy().into_owned()),
            initialized: dir.join("zealot.db").is_file(),
            replica: dir.join("replica.json").is_file(),
        }
    }

    /// First run: make the data folder a standalone notebook or a copy of a
    /// hub, and keep the local token it prints. The server must be stopped.
    pub fn setup(&self, dir: &Path, setup: Setup) -> Result<(), String> {
        self.stop();
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if dir.join("zealot.db").exists() {
            return Err(format!("{} already holds a Zealot database", dir.display()));
        }
        let bin = need_binary()?;
        let mut cmd = Command::new(bin);
        match &setup {
            Setup::Standalone { username } => {
                cmd.args(["local", "--data-dir"])
                    .arg(dir)
                    .args(["init", "--username", username]);
            }
            Setup::Replica {
                hub,
                username,
                password,
                device,
            } => {
                cmd.args(["replica", "--data-dir"])
                    .arg(dir)
                    .args(["init", "--hub", hub, "--username", username, "--device", device])
                    .env("ZEALOT_HUB_PASSWORD", password);
            }
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not run zealot-server: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let msg = stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("setup failed");
            return Err(msg.trim_start_matches("Error: ").trim_matches('"').to_string());
        }
        let token = token_from(&stdout).ok_or("setup printed no local token")?;
        keep_token(dir, &token)
    }

    /// Start the server if it isn't running, wait until it answers, and
    /// return how to connect.
    pub fn start(&self, dir: &Path) -> Result<Connection, String> {
        let token = stored_token(dir)?
            .ok_or("this data folder isn't set up yet; set it up from the connection screen")?;
        let mut inner = self.inner.lock().expect("local server lock");
        refresh(&mut inner, dir);
        if inner.status == Status::Running
            && let Some(port) = inner.port
        {
            return Ok(Connection {
                url: format!("http://127.0.0.1:{port}"),
                token,
            });
        }
        if let Some(mut child) = inner.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let fail = |inner: &mut Inner, msg: String| {
            inner.status = Status::Error;
            inner.error = Some(msg.clone());
            msg
        };
        let bin = match need_binary() {
            Ok(b) => b,
            Err(e) => return Err(fail(&mut inner, e)),
        };
        let port = match pick_port() {
            Ok(p) => p,
            Err(e) => return Err(fail(&mut inner, e)),
        };
        let log = log_path(dir);
        if let Some(parent) = log.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| format!("{}: {e}", log.display()))?;
        let err_file = file.try_clone().map_err(|e| e.to_string())?;
        let child = Command::new(bin)
            .args(["local", "--data-dir"])
            .arg(dir)
            .args(["--port", &port.to_string()])
            .env("RUST_LOG", std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into()))
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(err_file)
            .spawn();
        let child = match child {
            Ok(c) => c,
            Err(e) => return Err(fail(&mut inner, format!("could not start zealot-server: {e}"))),
        };
        inner.child = Some(child);
        inner.port = Some(port);
        inner.status = Status::Starting;
        inner.error = None;

        // Migrations run before it listens; give a large database time.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            if let Some(child) = inner.child.as_mut()
                && let Ok(Some(code)) = child.try_wait()
            {
                inner.child = None;
                let tail = log_tail(dir, 5);
                return Err(fail(
                    &mut inner,
                    format!("zealot-server stopped ({code}) while starting:\n{tail}"),
                ));
            }
            if healthy(port) {
                inner.status = Status::Running;
                return Ok(Connection {
                    url: format!("http://127.0.0.1:{port}"),
                    token,
                });
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err(fail(
            &mut inner,
            "zealot-server didn't answer within 60 seconds".into(),
        ))
    }

    pub fn stop(&self) {
        let mut inner = self.inner.lock().expect("local server lock");
        if let Some(mut child) = inner.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        inner.status = Status::Stopped;
        inner.port = None;
        inner.error = None;
    }

    pub fn restart(&self, dir: &Path) -> Result<Connection, String> {
        self.stop();
        self.start(dir)
    }

    /// A backup bundle of the whole local state (database and media), with
    /// the server's own backup command. Returns where it went.
    pub fn backup(&self, dir: &Path) -> Result<String, String> {
        let bin = need_binary()?;
        let out = Command::new(bin)
            .args(["backup", "create", "--json"])
            .env("DATABASE", "sqlite")
            .env("DB_FILENAME", dir.join("zealot.db"))
            .env("MEDIA_PATH", dir.join("media"))
            .env("BACKUP_PATH", dir.join("backups"))
            .output()
            .map_err(|e| format!("could not run zealot-server: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        let json: serde_json::Value =
            serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
        Ok(json["bundle"].as_str().unwrap_or_default().to_string())
    }
}

/// Bring the status up to date: a child that exited is an error, a running
/// one that doesn't answer is unhealthy.
fn refresh(inner: &mut Inner, dir: &Path) {
    if let Some(child) = inner.child.as_mut()
        && let Ok(Some(code)) = child.try_wait()
    {
        inner.child = None;
        inner.status = Status::Error;
        inner.error = Some(format!("zealot-server stopped ({code}):\n{}", log_tail(dir, 5)));
        return;
    }
    if inner.child.is_some()
        && matches!(inner.status, Status::Running | Status::Unhealthy)
        && let Some(port) = inner.port
    {
        inner.status = if healthy(port) {
            Status::Running
        } else {
            Status::Unhealthy
        };
    }
}

/// Open a folder in the OS file manager.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(opener)
        .arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_token_from_setup_output() {
        let out = "holding scope 1 (alexander) as owner\nlocal token for alexander: abc123\n";
        assert_eq!(token_from(out).as_deref(), Some("abc123"));
        assert_eq!(token_from("nothing here"), None);
    }

    #[test]
    fn dev_builds_use_their_own_folder() {
        if std::env::var("ZEALOT_DATA_DIR").is_ok() {
            return;
        }
        assert!(data_dir("com.zealot.desktop.dev").ends_with("zealot-dev"));
        assert!(data_dir("com.zealot.desktop").ends_with("zealot"));
    }

    #[test]
    fn a_free_port_is_found_when_the_default_is_taken() {
        let _hold = TcpListener::bind(("127.0.0.1", DEFAULT_PORT));
        let port = pick_port().unwrap();
        assert!(port > 0);
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }

    #[test]
    fn a_closed_port_is_not_healthy() {
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(!healthy(port));
    }

    /// The whole life of a local server with the real binary: set up,
    /// start, health, a second start reuses it, a port clash moves it,
    /// stop. Runs when `ZEALOT_SERVER_BIN` points at a built zealot-server.
    #[test]
    fn runs_the_real_server() {
        let Ok(bin) = std::env::var("ZEALOT_SERVER_BIN") else {
            eprintln!("skipped: set ZEALOT_SERVER_BIN");
            return;
        };
        assert!(Path::new(&bin).is_file());
        // SAFETY: tests that read these run in this one test.
        unsafe { std::env::set_var("ZEALOT_TOKEN_STORE", "file") };
        let dir = std::env::temp_dir().join(format!("zealot-ls-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let server = LocalServer::default();

        assert!(server.start(&dir).is_err(), "not set up yet");
        server
            .setup(&dir, Setup::Standalone { username: "me".into() })
            .unwrap();
        assert!(server.setup(&dir, Setup::Standalone { username: "me".into() }).is_err());
        let info = server.info(&dir);
        assert!(info.initialized && !info.replica);

        // Hold 8457 so the server has to find another port.
        let _hold = TcpListener::bind(("127.0.0.1", DEFAULT_PORT));
        let first = server.start(&dir).unwrap();
        assert!(first.url.starts_with("http://127.0.0.1:"));
        assert_eq!(server.info(&dir).status, Status::Running);
        let again = server.start(&dir).unwrap();
        assert_eq!(again.url, first.url, "a running server is reused");
        let port: u16 = first.url.rsplit(':').next().unwrap().parse().unwrap();
        assert!(healthy(port));

        let bundle = server.backup(&dir).unwrap();
        assert!(Path::new(&bundle).exists(), "{bundle}");

        server.stop();
        assert_eq!(server.info(&dir).status, Status::Stopped);
        assert!(!healthy(port));
        assert!(log_tail(&dir, 50).contains("listening") || !log_tail(&dir, 50).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_reports_a_crashed_server() {
        let dir = std::env::temp_dir().join(format!("zealot-ls-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("logs/server.log"), "boom: migration failed\n").unwrap();
        let server = LocalServer::default();
        {
            let mut inner = server.inner.lock().unwrap();
            inner.child = Some(Command::new("false").spawn().unwrap());
            inner.status = Status::Running;
            inner.port = Some(1);
        }
        std::thread::sleep(Duration::from_millis(300));
        let info = server.info(&dir);
        assert_eq!(info.status, Status::Error);
        assert!(info.error.unwrap().contains("migration failed"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
