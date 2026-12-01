//! One daemon per data folder, end to end (Z-E17-013 R3, R4, S2): the real
//! binary on a throwaway folder.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_zealot-server");

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zealot-lock-it-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn cmd(dir: &Path) -> Command {
    let mut c = Command::new(BIN);
    c.env("BACKUP_ENABLED", "false")
        .env("ZEALOT_TOKEN_STORE", "file")
        .env_remove("ZEALOT_SERVICE")
        .env_remove("ZEALOT_SERVICE_MANAGER")
        .env("HOME", dir);
    c
}

fn run(dir: &Path, args: &[&str]) -> Output {
    cmd(dir).args(args).output().unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(dir: &Path, data: &Path, port: u16) -> Daemon {
    let child = cmd(dir)
        .args(["local", "--data-dir"])
        .arg(data)
        .args(["--port", &port.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let daemon = Daemon(child);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !data.join("daemon.json").exists() {
        assert!(
            Instant::now() < deadline,
            "the daemon never wrote daemon.json"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    daemon
}

fn standalone(home: &Path) -> PathBuf {
    let data = home.join("data");
    let out = run(
        home,
        &[
            "local",
            "--data-dir",
            data.to_str().unwrap(),
            "init",
            "--username",
            "me",
        ],
    );
    assert!(out.status.success(), "local init: {}", text(&out));
    data
}

#[test]
fn one_daemon_owns_a_folder() {
    let home = temp();
    let data = standalone(&home);
    let port = free_port();
    let mut first = start(&home, &data, port);

    let info: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("daemon.json")).unwrap()).unwrap();
    assert_eq!(info["pid"], first.0.id());
    assert_eq!(info["port"], port);
    assert!(info["version"].as_str().unwrap().contains('+'));
    assert!(
        data.join("logs/server.log").exists(),
        "the daemon writes its own log"
    );

    // A second daemon on the folder, even on another port, exits 78 and names the first.
    let second = run(
        &home,
        &[
            "local",
            "--data-dir",
            data.to_str().unwrap(),
            "--port",
            &free_port().to_string(),
        ],
    );
    assert_eq!(second.status.code(), Some(78), "{}", text(&second));
    assert!(text(&second).contains(&format!(
        "zealot is already running for {} (pid {}, port {port})",
        data.display(),
        first.0.id()
    )));

    // Rewriting commands refuse; allowed ones work.
    for args in [
        vec!["local", "init", "--username", "other"],
        vec!["replica", "repoint", "--hub", "http://127.0.0.1:1"],
        vec!["replica", "promote", "--username", "me"],
    ] {
        let (head, tail) = args.split_at(1);
        let mut full = vec![head[0], "--data-dir", data.to_str().unwrap()];
        full.extend_from_slice(tail);
        let out = run(&home, &full);
        assert!(!out.status.success(), "{args:?} ran under the daemon");
        assert!(
            text(&out).contains("stop the daemon first: zealot-server service stop"),
            "{args:?}: {}",
            text(&out)
        );
    }
    let set_password = run(
        &home,
        &[
            "user",
            "--data-dir",
            data.to_str().unwrap(),
            "set-password",
            "--username",
            "me",
        ],
    );
    assert!(text(&set_password).contains("stop the daemon first"));
    let restore = cmd(&home)
        .env("DATABASE", "sqlite")
        .env("DB_FILENAME", data.join("zealot.db"))
        .args(["restore", "/nonexistent.tar.gz"])
        .output()
        .unwrap();
    assert!(
        text(&restore).contains("stop the daemon first"),
        "{}",
        text(&restore)
    );

    let token = run(
        &home,
        &[
            "replica",
            "--data-dir",
            data.to_str().unwrap(),
            "token",
            "--username",
            "me",
        ],
    );
    assert!(token.status.success(), "replica token: {}", text(&token));
    let status = run(
        &home,
        &["replica", "--data-dir", data.to_str().unwrap(), "status"],
    );
    assert!(status.status.success(), "replica status: {}", text(&status));

    // After a crash the OS frees the lock: a new daemon starts with no cleanup.
    first.0.kill().unwrap();
    first.0.wait().unwrap();
    let _again = {
        std::fs::remove_file(data.join("daemon.json")).unwrap();
        start(&home, &data, port)
    };
}

#[test]
fn a_taken_port_exits_78_and_names_it() {
    let home = temp();
    let data = standalone(&home);
    let squatter = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = squatter.local_addr().unwrap().port();
    let out = run(
        &home,
        &[
            "local",
            "--data-dir",
            data.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ],
    );
    assert_eq!(out.status.code(), Some(78), "{}", text(&out));
    assert!(text(&out).contains(&format!("port {port} is taken")));
    assert!(
        !data.join("daemon.json").exists(),
        "daemon.json is written only once bound"
    );
}

#[test]
fn under_launchd_a_no_restart_exit_is_clean_and_recorded() {
    let home = temp();
    let data = standalone(&home);
    let port = free_port();
    let _first = start(&home, &data, port);
    let out = cmd(&home)
        .env("ZEALOT_SERVICE", "zealot")
        .env("ZEALOT_SERVICE_MANAGER", "launchd")
        .args([
            "local",
            "--data-dir",
            data.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "launchd restarts any failure");
    let exit: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("service-exit.json")).unwrap())
            .unwrap();
    assert_eq!(exit["code"], 78);
    assert!(exit["reason"].as_str().unwrap().contains("already running"));
}

fn get(port: u16, path: &str, key: &str) -> String {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nx-api-key: {key}\r\n\r\n"
    )
    .unwrap();
    let mut body = String::new();
    s.read_to_string(&mut body).unwrap();
    body
}

fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// R4a: with the hub keys unreadable the daemon still serves, says so in
/// /sync/status, and picks the keys up once they can be read.
#[test]
fn the_daemon_starts_without_hub_keys_and_picks_them_up() {
    let home = temp();
    let data = standalone(&home);
    let token = run(
        &home,
        &[
            "replica",
            "--data-dir",
            data.to_str().unwrap(),
            "token",
            "--username",
            "me",
        ],
    );
    let token = String::from_utf8_lossy(&token.stdout).trim().to_string();
    std::fs::write(
        data.join("replica.json"),
        r#"{"hub_url":"http://127.0.0.1:1","device":"t","key_store":"file",
            "users":[{"account_id":1,"username":"me"}]}"#,
    )
    .unwrap();
    let port = free_port();
    let child = cmd(&home)
        .env("ZEALOT_SYNC_SECONDS", "1")
        .args([
            "local",
            "--data-dir",
            data.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _daemon = Daemon(child);
    wait_for("daemon.json", || data.join("daemon.json").exists());
    wait_for("hub keys unavailable", || {
        get(port, "/sync/status", &token).contains("hub keys unavailable")
    });
    let status = get(port, "/sync/status", &token);
    assert!(status.contains("\"keys_available\":false"), "{status}");
    assert!(status.contains("\"requests\":{"), "{status}");
    assert!(
        get(port, "/health", "").ends_with("ok"),
        "local clients are served"
    );

    std::fs::write(data.join("hub-keys.json"), r#"{"1":"a-key"}"#).unwrap();
    wait_for("the key to be picked up", || {
        let status = get(port, "/sync/status", &token);
        status.contains("last_error") && !status.contains("hub keys unavailable")
    });
}

/// Z-E17-024: a daemon started paused never calls the hub, and
/// `replica pause-sync off` while it runs starts syncing.
#[test]
fn a_paused_daemon_leaves_the_hub_alone_until_resumed() {
    let home = temp();
    let data = standalone(&home);
    let token = run(
        &home,
        &[
            "replica",
            "--data-dir",
            data.to_str().unwrap(),
            "token",
            "--username",
            "me",
        ],
    );
    let token = String::from_utf8_lossy(&token.stdout).trim().to_string();
    std::fs::write(
        data.join("replica.json"),
        r#"{"hub_url":"http://127.0.0.1:1","device":"t","key_store":"file",
            "users":[{"account_id":1,"username":"me"}],"sync_paused":true}"#,
    )
    .unwrap();
    std::fs::write(data.join("hub-keys.json"), r#"{"1":"a-key"}"#).unwrap();
    let port = free_port();
    let child = cmd(&home)
        .env("ZEALOT_SYNC_SECONDS", "1")
        .args([
            "local",
            "--data-dir",
            data.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _daemon = Daemon(child);
    wait_for("daemon.json", || data.join("daemon.json").exists());
    wait_for("paused", || {
        get(port, "/sync/status", &token).contains("\"paused\":true")
    });
    std::thread::sleep(Duration::from_secs(4));
    let status = get(port, "/sync/status", &token);
    assert!(
        status.contains("\"last_run\":null"),
        "no sync while paused: {status}"
    );

    let off = run(
        &home,
        &[
            "replica",
            "--data-dir",
            data.to_str().unwrap(),
            "pause-sync",
            "off",
        ],
    );
    assert!(off.status.success(), "{}", text(&off));
    wait_for("a sync after resuming", || {
        let status = get(port, "/sync/status", &token);
        status.contains("\"paused\":false") && !status.contains("\"last_run\":null")
    });
    let config = std::fs::read_to_string(data.join("replica.json")).unwrap();
    assert!(config.contains("\"sync_paused\": false"), "{config}");
}

#[test]
fn health_reports_the_build() {
    let home = temp();
    let data = standalone(&home);
    let port = free_port();
    let _daemon = start(&home, &data, port);
    let body = get(port, "/health/version", "");
    let version = run(&home, &["--version"]);
    let printed = String::from_utf8_lossy(&version.stdout);
    let v = printed.trim().strip_prefix("zealot-server ").unwrap();
    assert!(
        body.contains(&format!("\"version\":\"{v}\"")),
        "{body} vs {v}"
    );
}
