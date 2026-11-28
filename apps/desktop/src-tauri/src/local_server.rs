//! The desktop app on this machine's Zealot service (Z-E17-013 R10). The
//! daemon (`zealot-server local`) runs as a per-user service that
//! `zealot-server service install` sets up; the app never starts one
//! itself. It reads the service's `service.json` in the data folder, checks
//! it answers, and asks the service manager to start, stop or restart it.
//! Quitting the app leaves it running. First-run setup makes the data
//! folder (`local init` or `replica init`) and ends with `service install`.
//!
//! - **Binary:** the one `service.json` names; for setup, `ZEALOT_SERVER_BIN`,
//!   else `zealot-server` beside the app's executable, else on `PATH`.
//! - **Data folder:** `ZEALOT_DATA_DIR`, else the OS app data folder:
//!   `zealot` (`zealot-dev` for Zealot Dev, so a test build never opens the
//!   real one).
//! - **Service:** `zealot` on port 8457, `zealot-dev` on 8458 for Zealot Dev
//!   (`ZEALOT_SERVICE_NAME` and `ZEALOT_SERVICE_PORT` override, for tests).
//! - **Local token:** kept in the OS keychain by `service install`.
//! - **Log:** `logs/server.log` in the data folder, written by the daemon.

use std::{
    fs::File,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

const KEYCHAIN_SERVICE: &str = "Zealot local token";
/// This build's version with the git commit, compared with the daemon's.
pub const APP_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("ZEALOT_GIT_COMMIT"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No service for this data folder.
    NotInstalled,
    /// Installed, not running.
    Stopped,
    /// The daemon holds the folder but doesn't answer yet (migrating).
    Starting,
    Running,
}

/// The app's handle on the local service. It keeps no state: the service
/// manager and the daemon do.
#[derive(Default)]
pub struct LocalServer;

/// What the app shows about the local server.
#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub status: Status,
    /// What to tell the person, with the command to run, when it isn't running.
    pub message: Option<String>,
    pub url: Option<String>,
    pub data_dir: String,
    pub log_path: String,
    pub binary: Option<String>,
    /// A database exists in the data folder.
    pub initialized: bool,
    /// The data folder is a replica of a hub.
    pub replica: bool,
    /// The service's name, once installed.
    pub service: Option<String>,
    pub app_version: String,
    /// The running daemon's version, when it answers.
    pub daemon_version: Option<String>,
}

/// The URL and token the app connects with.
#[derive(Debug, Clone, Serialize)]
pub struct Connection {
    pub url: String,
    pub token: String,
}

/// What `service install` wrote into the data folder.
#[derive(Debug, Clone, Deserialize)]
pub struct ServiceFile {
    pub name: String,
    pub port: u16,
    pub binary: PathBuf,
}

impl ServiceFile {
    pub fn read(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join("service.json")).ok()?;
        serde_json::from_str(&text).ok()
    }
}

/// The service this build of the app uses: `zealot` on 8457, or
/// `zealot-dev` on 8458 for Zealot Dev.
pub fn service_for(identifier: &str) -> (String, u16) {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (name, port) = if identifier.ends_with(".dev") {
        ("zealot-dev", 8458)
    } else {
        ("zealot", 8457)
    };
    (
        env("ZEALOT_SERVICE_NAME").unwrap_or_else(|| name.to_string()),
        env("ZEALOT_SERVICE_PORT")
            .and_then(|p| p.parse().ok())
            .unwrap_or(port),
    )
}

pub const NOT_INSTALLED: &str =
    "Zealot isn't set up as a service on this computer.\nSet it up: zealot-server service install";
pub const STOPPED: &str =
    "Zealot isn't running on this computer.\nStart it: zealot-server service start";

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
        return Ok(std::fs::read_to_string(file)
            .ok()
            .map(|t| t.trim().to_string()));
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
        .find_map(|l| {
            l.split_once("local token for ")
                .and_then(|(_, rest)| rest.split_once(": "))
        })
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
        let service = ServiceFile::read(dir);
        let (status, daemon_version) = match &service {
            None => (Status::NotInstalled, None),
            Some(sf) => match daemon_version(sf.port) {
                Some(v) => (Status::Running, Some(v)),
                None if folder_locked(dir) => (Status::Starting, None),
                None => (Status::Stopped, None),
            },
        };
        let message = match status {
            Status::NotInstalled => Some(NOT_INSTALLED.to_string()),
            Status::Stopped => Some(STOPPED.to_string()),
            Status::Starting | Status::Running => None,
        };
        Info {
            status,
            message,
            url: service
                .as_ref()
                .map(|sf| format!("http://127.0.0.1:{}", sf.port)),
            data_dir: dir.to_string_lossy().into_owned(),
            log_path: log_path(dir).to_string_lossy().into_owned(),
            binary: server_binary(dir).map(|b| b.to_string_lossy().into_owned()),
            initialized: dir.join("zealot.db").is_file(),
            replica: dir.join("replica.json").is_file(),
            service: service.map(|sf| sf.name),
            app_version: APP_VERSION.to_string(),
            daemon_version,
        }
    }

    /// First run: make the data folder a standalone notebook or a copy of a
    /// hub, then install it as this machine's service, which connects the
    /// clients and keeps the app's token (R10).
    pub fn setup(&self, dir: &Path, service: (&str, u16), setup: Setup) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if dir.join("zealot.db").exists() {
            return Err(format!("{} already holds a Zealot database", dir.display()));
        }
        let bin = need_binary()?;
        let mut cmd = Command::new(&bin);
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
                    .args([
                        "init",
                        "--hub",
                        hub,
                        "--username",
                        username,
                        "--device",
                        device,
                    ])
                    .env("ZEALOT_HUB_PASSWORD", password);
            }
        }
        let stdout = run_server(cmd, "setup failed")?;
        // Kept now so the app can connect even if the install below fails;
        // install replaces it.
        if let Some(token) = token_from(&stdout) {
            keep_token(dir, &token)?;
        }
        self.install(dir, service)
    }

    /// `zealot-server service install` for this folder: the service, the
    /// clients' profile and the app's token.
    pub fn install(&self, dir: &Path, (name, port): (&str, u16)) -> Result<(), String> {
        let mut cmd = Command::new(need_binary()?);
        cmd.args([
            "service",
            "install",
            "--name",
            name,
            "--port",
            &port.to_string(),
            "--data-dir",
        ])
        .arg(dir);
        run_server(cmd, "service install failed").map(|_| ())
    }

    /// Connect to the service, starting it if it's installed and stopped,
    /// and wait until it answers.
    pub fn start(&self, dir: &Path) -> Result<Connection, String> {
        let sf = ServiceFile::read(dir).ok_or(NOT_INSTALLED)?;
        if daemon_version(sf.port).is_none() {
            self.control(dir, &sf, "start")?;
            wait_until_up(dir, sf.port)?;
        }
        self.connection(dir, &sf)
    }

    /// Stop the service; it starts again at the next login or `start`.
    pub fn stop(&self, dir: &Path) -> Result<(), String> {
        let sf = ServiceFile::read(dir).ok_or(NOT_INSTALLED)?;
        self.control(dir, &sf, "stop")
    }

    pub fn restart(&self, dir: &Path) -> Result<Connection, String> {
        let sf = ServiceFile::read(dir).ok_or(NOT_INSTALLED)?;
        self.control(dir, &sf, "restart")?;
        // The old process may still answer for a moment.
        std::thread::sleep(Duration::from_millis(500));
        wait_until_up(dir, sf.port)?;
        self.connection(dir, &sf)
    }

    fn connection(&self, dir: &Path, sf: &ServiceFile) -> Result<Connection, String> {
        let token = stored_token(dir)?.ok_or(
            "this computer has no token for the local service; run `zealot-server service install` again",
        )?;
        Ok(Connection {
            url: format!("http://127.0.0.1:{}", sf.port),
            token,
        })
    }

    fn control(&self, dir: &Path, sf: &ServiceFile, verb: &str) -> Result<(), String> {
        let bin = server_binary(dir).ok_or_else(|| need_binary().unwrap_err())?;
        let mut cmd = Command::new(bin);
        cmd.args(["service", verb, "--name", &sf.name, "--data-dir"])
            .arg(dir);
        run_server(cmd, &format!("service {verb} failed")).map(|_| ())
    }

    /// A backup bundle of the whole local state (database and media), with
    /// the server's own backup command, safe while the daemon runs. Returns
    /// where it went.
    pub fn backup(&self, dir: &Path) -> Result<String, String> {
        let bin = server_binary(dir).ok_or_else(|| need_binary().unwrap_err())?;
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

/// The binary the folder's service runs, else the one setup would use.
fn server_binary(dir: &Path) -> Option<PathBuf> {
    ServiceFile::read(dir)
        .map(|sf| sf.binary)
        .filter(|b| b.is_file())
        .or_else(binary)
}

/// Run a zealot-server command; its last error line on failure.
fn run_server(mut cmd: Command, failed: &str) -> Result<String, String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run zealot-server: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or(failed);
        return Err(msg
            .trim_start_matches("Error: ")
            .trim_matches('"')
            .to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Migrations run before the daemon listens; give a large database time.
fn wait_until_up(dir: &Path, port: u16) -> Result<(), String> {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        if healthy(port) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!(
        "Zealot didn't answer within 60 seconds. The end of its log:\n{}",
        log_tail(dir, 5)
    ))
}

/// Whether a daemon holds the folder's lock (it may still be migrating).
fn folder_locked(dir: &Path) -> bool {
    let path = dir.join("daemon.lock");
    let Ok(file) = File::options().write(true).open(&path) else {
        return false;
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// The daemon's version from `GET /health/version`, if it answers.
pub fn daemon_version(port: u16) -> Option<String> {
    let mut stream =
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))
            .ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    stream
        .write_all(b"GET /health/version HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .ok()?;
    let mut text = String::new();
    stream.read_to_string(&mut text).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.") || head.get(9..12) != Some("200") {
        return None;
    }
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    Some(json["version"].as_str().unwrap_or("unknown").to_string())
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

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zealot-ls-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn reads_the_token_from_setup_output() {
        let out = "holding scope 1 (alexander) as owner\nlocal token for alexander: abc123\n";
        assert_eq!(token_from(out).as_deref(), Some("abc123"));
        assert_eq!(token_from("nothing here"), None);
    }

    #[test]
    fn dev_builds_use_their_own_folder_and_service() {
        if std::env::var("ZEALOT_DATA_DIR").is_ok() || std::env::var("ZEALOT_SERVICE_NAME").is_ok()
        {
            return;
        }
        assert!(data_dir("com.zealot.desktop.dev").ends_with("zealot-dev"));
        assert!(data_dir("com.zealot.desktop").ends_with("zealot"));
        assert_eq!(service_for("com.zealot.desktop"), ("zealot".into(), 8457));
        assert_eq!(
            service_for("com.zealot.desktop.dev"),
            ("zealot-dev".into(), 8458)
        );
    }

    #[test]
    fn without_a_service_it_says_how_to_set_one_up() {
        let dir = temp("none");
        let info = LocalServer.info(&dir);
        assert_eq!(info.status, Status::NotInstalled);
        assert!(
            info.message
                .unwrap()
                .contains("zealot-server service install")
        );
        assert!(
            LocalServer
                .start(&dir)
                .unwrap_err()
                .contains("isn't set up as a service")
        );
    }

    #[test]
    fn an_installed_service_that_does_not_answer_is_stopped() {
        let dir = temp("stopped");
        let port = free_port();
        std::fs::write(
            dir.join("service.json"),
            format!(r#"{{"name":"zealot","port":{port},"binary":"/nonexistent","data_dir":"x","manager":"systemd","unit":"x"}}"#),
        )
        .unwrap();
        let info = LocalServer.info(&dir);
        assert_eq!(info.status, Status::Stopped);
        assert_eq!(info.service.as_deref(), Some("zealot"));
        assert!(
            info.message
                .unwrap()
                .contains("zealot-server service start")
        );
        assert_eq!(info.url, Some(format!("http://127.0.0.1:{port}")));
    }

    #[test]
    fn a_locked_folder_that_does_not_answer_is_starting() {
        let dir = temp("starting");
        std::fs::write(
            dir.join("service.json"),
            format!(
                r#"{{"name":"zealot","port":{},"binary":"/x"}}"#,
                free_port()
            ),
        )
        .unwrap();
        let lock = File::create(dir.join("daemon.lock")).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(LocalServer.info(&dir).status, Status::Starting);
        drop(lock);
        assert_eq!(LocalServer.info(&dir).status, Status::Stopped);
    }

    #[test]
    fn a_closed_port_is_not_healthy() {
        let port = free_port();
        assert!(!healthy(port));
        assert_eq!(daemon_version(port), None);
    }

    #[test]
    fn the_app_version_carries_the_commit() {
        assert!(APP_VERSION.contains('+'));
    }

    /// The whole life with the real binary and a real service: set up
    /// (which installs the service), connect, the daemon outlives a
    /// stop/start of the app's handle, stop, start, uninstall. Runs when
    /// `ZEALOT_SERVER_BIN` and `ZEALOT_TEST_SERVICE` (a throwaway service
    /// name) are set; it installs a user service under that name.
    #[test]
    fn runs_the_real_service() {
        let (Ok(bin), Ok(name)) = (
            std::env::var("ZEALOT_SERVER_BIN"),
            std::env::var("ZEALOT_TEST_SERVICE"),
        ) else {
            eprintln!("skipped: set ZEALOT_SERVER_BIN and ZEALOT_TEST_SERVICE");
            return;
        };
        assert!(Path::new(&bin).is_file());
        // SAFETY: tests that read these run in this one test.
        unsafe {
            std::env::set_var("ZEALOT_TOKEN_STORE", "file");
            std::env::set_var(
                "ZEALOT_CONFIG",
                std::env::temp_dir().join(format!("zealot-ls-cfg-{}.toml", std::process::id())),
            );
        }
        let dir = temp("real");
        let port = free_port();
        let server = LocalServer;
        server
            .setup(
                &dir,
                (&name, port),
                Setup::Standalone {
                    username: "me".into(),
                },
            )
            .unwrap();
        assert!(
            server
                .setup(
                    &dir,
                    (&name, port),
                    Setup::Standalone {
                        username: "me".into()
                    }
                )
                .is_err()
        );
        let first = server.start(&dir).unwrap();
        assert_eq!(first.url, format!("http://127.0.0.1:{port}"));
        let info = server.info(&dir);
        assert_eq!(info.status, Status::Running);
        assert_eq!(
            info.daemon_version.as_deref().map(|v| v.contains('+')),
            Some(true)
        );
        assert_eq!(info.service.as_deref(), Some(name.as_str()));

        let bundle = server.backup(&dir).unwrap();
        assert!(Path::new(&bundle).exists(), "{bundle}");

        server.stop(&dir).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(server.info(&dir).status, Status::Stopped);
        let again = server.start(&dir).unwrap();
        assert_eq!(again.url, first.url);
        let restarted = server.restart(&dir).unwrap();
        assert_eq!(restarted.url, first.url);

        let out = Command::new(&bin)
            .args(["service", "uninstall", "--name", &name, "--data-dir"])
            .arg(&dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(server.info(&dir).status, Status::NotInstalled);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
