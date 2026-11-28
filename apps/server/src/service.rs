//! `zealot-server service ...`: the daemon as a per-user service (Z-E17-013
//! R1, R2, R15). A systemd user unit on Linux, a LaunchAgent on macOS. It
//! starts at login, restarts after a crash but never after exit code 78, and
//! runs `zealot-server local` from the binary that ran `install`.
//!
//! `install` also writes `service.json` into the data folder, so the desktop
//! app and `service status` can find the service for a folder.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

use crate::daemon::{DaemonInfo, FolderLock, ServiceExit};

pub const SERVICE_FILE: &str = "service.json";
pub const DEFAULT_NAME: &str = "zealot";

/// What `install` recorded about the service of a data folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceFile {
    pub name: String,
    pub port: i32,
    /// The binary the service runs.
    pub binary: PathBuf,
    pub data_dir: PathBuf,
    /// `systemd` or `launchd`.
    pub manager: String,
    /// The unit or plist file.
    pub unit: PathBuf,
}

impl ServiceFile {
    pub fn read(dir: &Path) -> Result<Option<Self>, String> {
        let path = dir.join(SERVICE_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn write(&self) -> Result<(), String> {
        let path = self.data_dir.join(SERVICE_FILE);
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// A service to install or manage: its name, folder and port.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub name: String,
    pub data_dir: PathBuf,
    pub port: i32,
}

impl Spec {
    /// Fill the defaults: the folder is the OS data folder's `<name>`; the
    /// port is 8457 for `zealot`, 8458 for `zealot-dev`, and must be given
    /// for any other name.
    pub fn resolve(
        name: Option<String>,
        data_dir: Option<PathBuf>,
        port: Option<i32>,
    ) -> Result<Self, String> {
        let name = name.unwrap_or_else(|| DEFAULT_NAME.to_string());
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(format!(
                "service name {name:?}: use lower-case letters, digits and dashes"
            ));
        }
        let data_dir = data_dir_for(&name, data_dir);
        let port = match (port, name.as_str()) {
            (Some(p), _) => p,
            (None, DEFAULT_NAME) => crate::local::LOCAL_PORT,
            (None, "zealot-dev") => crate::local::LOCAL_PORT + 1,
            (None, other) => return Err(format!("give the {other} service a --port")),
        };
        Ok(Self {
            name,
            data_dir,
            port,
        })
    }
}

/// A service's data folder: the one given, or the OS data folder's `<name>`.
pub fn data_dir_for(name: &str, data_dir: Option<PathBuf>) -> PathBuf {
    data_dir.unwrap_or_else(|| {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(name)
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Manager {
    Systemd,
    Launchd,
}

impl Manager {
    pub fn here() -> Result<Self, String> {
        if cfg!(target_os = "macos") {
            Ok(Self::Launchd)
        } else if cfg!(target_os = "linux") {
            Ok(Self::Systemd)
        } else {
            Err(
                "no service support on this system yet; run `zealot-server local` under your \
                 init system (see docs/local-mode.md, \"Other systems\")"
                    .into(),
            )
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Systemd => "systemd",
            Self::Launchd => "launchd",
        }
    }

    fn from_label(label: &str) -> Result<Self, String> {
        match label {
            "systemd" => Ok(Self::Systemd),
            "launchd" => Ok(Self::Launchd),
            other => Err(format!(
                "unknown service manager {other:?} in {SERVICE_FILE}"
            )),
        }
    }

    /// The unit or plist file for a service name.
    pub fn unit_path(self, name: &str) -> Result<PathBuf, String> {
        match self {
            Self::Systemd => Ok(dirs::config_dir()
                .ok_or("no config folder ($XDG_CONFIG_HOME or ~/.config)")?
                .join("systemd/user")
                .join(format!("{name}.service"))),
            Self::Launchd => Ok(dirs::home_dir()
                .ok_or("no home folder")?
                .join("Library/LaunchAgents")
                .join(format!("{}.plist", launchd_label(name)))),
        }
    }

    pub fn unit_text(self, spec: &Spec, binary: &Path) -> String {
        match self {
            Self::Systemd => systemd_unit(spec, binary),
            Self::Launchd => launchd_plist(spec, binary),
        }
    }
}

pub fn launchd_label(name: &str) -> String {
    format!("com.zealot.server.{name}")
}

/// The service's command line: `zealot-server local --data-dir D --port P`.
fn arguments(spec: &Spec, binary: &Path) -> Vec<String> {
    vec![
        binary.to_string_lossy().into_owned(),
        "local".into(),
        "--data-dir".into(),
        spec.data_dir.to_string_lossy().into_owned(),
        "--port".into(),
        spec.port.to_string(),
    ]
}

/// One systemd ExecStart word, quoted (systemd.service "Command lines";
/// `%` is a specifier, so it doubles).
fn systemd_quote(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

fn systemd_unit(spec: &Spec, binary: &Path) -> String {
    let exec = arguments(spec, binary)
        .iter()
        .map(|w| systemd_quote(w))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "# Written by `zealot-server service install`; run it again to change this.\n\
         [Unit]\n\
         Description=Zealot daemon ({name}) for {dir}\n\
         # Keep retrying; RestartSteps spaces the retries out (systemd 254+).\n\
         StartLimitIntervalSec=0\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exec}\n\
         Environment=ZEALOT_SERVICE={name}\n\
         Environment=ZEALOT_SERVICE_MANAGER=systemd\n\
         Restart=on-failure\n\
         # 78: the folder is already served or the port is taken; restarting won't help.\n\
         RestartPreventExitStatus=78\n\
         RestartSec=5\n\
         RestartSteps=6\n\
         RestartMaxDelaySec=300\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        name = spec.name,
        dir = spec.data_dir.display(),
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// launchd can't skip one exit code, so a daemon run by launchd exits 0
/// where it would exit 78 (see `main.rs`), and `KeepAlive` restarts it only
/// after an unsuccessful exit or a crash.
fn launchd_plist(spec: &Spec, binary: &Path) -> String {
    let args = arguments(spec, binary)
        .iter()
        .map(|a| format!("        <string>{}</string>\n", xml_escape(a)))
        .collect::<String>();
    let log = xml_escape(&spec.data_dir.join("logs/service.out.log").to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <!-- Written by `zealot-server service install`; run it again to change this. -->\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \x20   <key>Label</key>\n\
         \x20   <string>{label}</string>\n\
         \x20   <key>ProgramArguments</key>\n\
         \x20   <array>\n\
         {args}\
         \x20   </array>\n\
         \x20   <key>EnvironmentVariables</key>\n\
         \x20   <dict>\n\
         \x20       <key>ZEALOT_SERVICE</key>\n\
         \x20       <string>{name}</string>\n\
         \x20       <key>ZEALOT_SERVICE_MANAGER</key>\n\
         \x20       <string>launchd</string>\n\
         \x20   </dict>\n\
         \x20   <key>RunAtLoad</key>\n\
         \x20   <true/>\n\
         \x20   <key>KeepAlive</key>\n\
         \x20   <dict>\n\
         \x20       <key>SuccessfulExit</key>\n\
         \x20       <false/>\n\
         \x20   </dict>\n\
         \x20   <key>ThrottleInterval</key>\n\
         \x20   <integer>10</integer>\n\
         \x20   <key>ProcessType</key>\n\
         \x20   <string>Background</string>\n\
         \x20   <key>StandardOutPath</key>\n\
         \x20   <string>{log}</string>\n\
         \x20   <key>StandardErrorPath</key>\n\
         \x20   <string>{log}</string>\n\
         </dict>\n\
         </plist>\n",
        label = xml_escape(&launchd_label(&spec.name)),
        name = xml_escape(&spec.name),
    )
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);
    run("systemctl", &all)
}

fn launchd_domain() -> Result<String, String> {
    let uid = run("id", &["-u"])?;
    Ok(format!("gui/{}", uid.trim()))
}

fn launchd_loaded(name: &str) -> Result<bool, String> {
    let target = format!("{}/{}", launchd_domain()?, launchd_label(name));
    Ok(Command::new("launchctl")
        .args(["print", &target])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false))
}

fn launchd_bootstrap(unit: &Path) -> Result<(), String> {
    run(
        "launchctl",
        &["bootstrap", &launchd_domain()?, &unit.to_string_lossy()],
    )
    .map(|_| ())
}

fn launchd_bootout(name: &str) -> Result<(), String> {
    let target = format!("{}/{}", launchd_domain()?, launchd_label(name));
    run("launchctl", &["bootout", &target]).map(|_| ())
}

/// The binary to put in the service: this one, by absolute path.
fn this_binary() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find this binary: {e}"))?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

/// `install` needs a folder that holds a notebook.
pub fn ensure_set_up(spec: &Spec) -> Result<(), String> {
    if spec.data_dir.join("zealot.db").exists() {
        return Ok(());
    }
    Err(format!(
        "{} has no notebook yet; set it up first with `zealot-server local init --username <you>` \
         or `zealot-server replica init --hub <url> --username <you>`",
        spec.data_dir.display()
    ))
}

/// `service install`: write the unit and `service.json`, then (re)start.
pub fn install(spec: &Spec) -> Result<ServiceFile, String> {
    let manager = Manager::here()?;
    ensure_set_up(spec)?;
    let binary = this_binary()?;
    let unit = manager.unit_path(&spec.name)?;
    if let Some(dir) = unit.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(spec.data_dir.join("logs")).map_err(|e| e.to_string())?;
    std::fs::write(&unit, manager.unit_text(spec, &binary))
        .map_err(|e| format!("{}: {e}", unit.display()))?;
    let file = ServiceFile {
        name: spec.name.clone(),
        port: spec.port,
        binary,
        data_dir: spec.data_dir.clone(),
        manager: manager.label().into(),
        unit: unit.clone(),
    };
    file.write()?;
    ServiceExit::clear(&spec.data_dir);
    match manager {
        Manager::Systemd => {
            let service = format!("{}.service", spec.name);
            systemctl(&["daemon-reload"])?;
            systemctl(&["enable", &service])?;
            systemctl(&["restart", &service])?;
        }
        Manager::Launchd => {
            if launchd_loaded(&spec.name)? {
                launchd_bootout(&spec.name)?;
            }
            launchd_bootstrap(&unit)?;
        }
    }
    Ok(file)
}

/// The service recorded for a folder, or an error saying how to install it.
fn installed(dir: &Path) -> Result<ServiceFile, String> {
    ServiceFile::read(dir)?.ok_or_else(|| {
        format!(
            "no service for {}; install one with `zealot-server service install`",
            dir.display()
        )
    })
}

/// `service uninstall`: stop the service and remove it and `service.json`.
/// The data stays.
pub fn uninstall(dir: &Path) -> Result<ServiceFile, String> {
    let file = installed(dir)?;
    match Manager::from_label(&file.manager)? {
        Manager::Systemd => {
            let service = format!("{}.service", file.name);
            // Already stopped or disabled is fine.
            let _ = systemctl(&["disable", "--now", &service]);
            if file.unit.exists() {
                std::fs::remove_file(&file.unit).map_err(|e| e.to_string())?;
            }
            systemctl(&["daemon-reload"])?;
            let _ = systemctl(&["reset-failed", &service]);
        }
        Manager::Launchd => {
            if launchd_loaded(&file.name)? {
                launchd_bootout(&file.name)?;
            }
            if file.unit.exists() {
                std::fs::remove_file(&file.unit).map_err(|e| e.to_string())?;
            }
        }
    }
    std::fs::remove_file(dir.join(SERVICE_FILE)).map_err(|e| e.to_string())?;
    Ok(file)
}

pub enum Action {
    Start,
    Stop,
    Restart,
}

/// `service start | stop | restart`.
pub fn control(dir: &Path, action: Action) -> Result<ServiceFile, String> {
    let file = installed(dir)?;
    if action_starts(&action) {
        ServiceExit::clear(dir);
    }
    match Manager::from_label(&file.manager)? {
        Manager::Systemd => {
            let service = format!("{}.service", file.name);
            let verb = match action {
                Action::Start => "start",
                Action::Stop => "stop",
                Action::Restart => "restart",
            };
            systemctl(&[verb, &service])?;
        }
        Manager::Launchd => {
            let loaded = launchd_loaded(&file.name)?;
            let target = format!("{}/{}", launchd_domain()?, launchd_label(&file.name));
            match action {
                Action::Start if !loaded => launchd_bootstrap(&file.unit)?,
                Action::Start => run("launchctl", &["kickstart", &target]).map(|_| ())?,
                Action::Restart if !loaded => launchd_bootstrap(&file.unit)?,
                Action::Restart => run("launchctl", &["kickstart", "-k", &target]).map(|_| ())?,
                // Unloads until the next login or `service start`, as a
                // stopped systemd unit stays enabled.
                Action::Stop if loaded => launchd_bootout(&file.name)?,
                Action::Stop => {}
            }
        }
    }
    Ok(file)
}

fn action_starts(action: &Action) -> bool {
    matches!(action, Action::Start | Action::Restart)
}

/// What the service manager says about a service.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ManagerState {
    pub loaded: bool,
    pub running: bool,
    pub pid: Option<u32>,
    /// The manager's words for the last exit, e.g. `exit code 78`.
    pub last_exit: Option<String>,
}

/// Parse `systemctl show -p LoadState,ActiveState,MainPID,ExecMainCode,ExecMainStatus,Result`.
pub fn parse_systemd_show(text: &str) -> ManagerState {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .map(str::trim)
            .unwrap_or("")
    };
    let pid = get("MainPID").parse::<u32>().ok().filter(|p| *p > 0);
    let running = get("ActiveState") == "active";
    // ExecMainCode: 1 exited, 2 killed, 3 dumped (CLD_* codes).
    let last_exit = match (get("ExecMainCode"), get("ExecMainStatus"), get("Result")) {
        ("0" | "", _, _) => None,
        ("1", status, result) => Some(format!("exit code {status} ({result})")),
        (_, signal, result) => Some(format!("killed by signal {signal} ({result})")),
    };
    ManagerState {
        loaded: get("LoadState") == "loaded",
        running,
        pid: if running { pid } else { None },
        last_exit,
    }
}

/// Parse `launchctl print gui/<uid>/<label>`.
pub fn parse_launchd_print(text: &str) -> ManagerState {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(&format!("{key} = ")))
            .map(str::trim)
    };
    let pid = get("pid").and_then(|p| p.parse::<u32>().ok());
    ManagerState {
        loaded: true,
        running: get("state") == Some("running"),
        pid,
        last_exit: get("last exit code")
            .filter(|c| *c != "(never exited)")
            .map(|c| format!("exit code {c}")),
    }
}

fn manager_state(file: &ServiceFile) -> Result<ManagerState, String> {
    match Manager::from_label(&file.manager)? {
        Manager::Systemd => {
            let text = systemctl(&[
                "show",
                &format!("{}.service", file.name),
                "-p",
                "LoadState,ActiveState,MainPID,ExecMainCode,ExecMainStatus,Result",
            ])?;
            Ok(parse_systemd_show(&text))
        }
        Manager::Launchd => {
            let target = format!("{}/{}", launchd_domain()?, launchd_label(&file.name));
            let out = Command::new("launchctl")
                .args(["print", &target])
                .output()
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(parse_launchd_print(&String::from_utf8_lossy(&out.stdout)))
            } else {
                Ok(ManagerState::default())
            }
        }
    }
}

/// `service status` (R15): installed or not, running or not, pid, port and
/// the last exit reason. Works while the daemon is down.
pub fn status(dir: &Path) -> Result<String, String> {
    let mut lines = Vec::new();
    let held = FolderLock::is_held(dir);
    let daemon = DaemonInfo::read(dir).filter(|_| held);
    match ServiceFile::read(dir)? {
        None => {
            lines.push(format!("service: not installed for {}", dir.display()));
            lines.push("install it: zealot-server service install".into());
        }
        Some(file) => {
            let state = manager_state(&file)?;
            lines.push(format!(
                "service: {} ({}, {})",
                file.name,
                file.manager,
                if state.loaded || file.unit.exists() {
                    "installed"
                } else {
                    "unit file missing; run install again"
                }
            ));
            lines.push(format!(
                "state: {}",
                if state.running { "running" } else { "stopped" }
            ));
            if let Some(pid) = state.pid {
                lines.push(format!("pid: {pid}"));
            }
            lines.push(format!("port: {}", file.port));
            lines.push(format!("binary: {}", file.binary.display()));
            if let Some(exit) = ServiceExit::read(dir) {
                lines.push(format!(
                    "last exit: code {} at {}: {}",
                    exit.code, exit.at, exit.reason
                ));
            } else if let Some(exit) = state.last_exit {
                lines.push(format!("last exit: {exit}"));
            }
        }
    }
    lines.push(format!("data folder: {}", dir.display()));
    match daemon {
        Some(info) => lines.push(format!(
            "daemon: pid {} on port {}, version {}, since {}",
            info.pid, info.port, info.version, info.started_at
        )),
        None if held => lines.push("daemon: the folder is locked by another process".into()),
        None => lines.push("daemon: not running".into()),
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            name: "zealot".into(),
            data_dir: PathBuf::from("/home/me/.local/share/zealot"),
            port: 8457,
        }
    }

    #[test]
    fn defaults_follow_the_name() {
        let main = Spec::resolve(None, None, None).unwrap();
        assert_eq!((main.name.as_str(), main.port), ("zealot", 8457));
        assert!(main.data_dir.ends_with("zealot"));
        let dev = Spec::resolve(Some("zealot-dev".into()), None, None).unwrap();
        assert_eq!(dev.port, 8458);
        assert!(dev.data_dir.ends_with("zealot-dev"));
        assert!(Spec::resolve(Some("work".into()), None, None).is_err());
        assert_eq!(
            Spec::resolve(Some("work".into()), None, Some(9000))
                .unwrap()
                .port,
            9000
        );
        assert!(Spec::resolve(Some("Bad Name".into()), None, Some(1)).is_err());
    }

    #[test]
    fn the_systemd_unit_runs_this_binary_and_never_restarts_on_78() {
        let text = systemd_unit(&spec(), Path::new("/opt/zealot bin/zealot-server"));
        assert!(text.contains(
            "ExecStart=\"/opt/zealot bin/zealot-server\" \"local\" \"--data-dir\" \
             \"/home/me/.local/share/zealot\" \"--port\" \"8457\"\n"
        ));
        assert!(text.contains("Restart=on-failure\n"));
        assert!(text.contains("RestartPreventExitStatus=78\n"));
        assert!(text.contains("Environment=ZEALOT_SERVICE=zealot\n"));
        assert!(text.contains("WantedBy=default.target\n"));
    }

    #[test]
    fn systemd_words_escape_specifiers_and_quotes() {
        assert_eq!(systemd_quote("/a%b/\"c\"$d"), "\"/a%%b/\\\"c\\\"$$d\"");
    }

    #[test]
    fn the_launch_agent_keeps_alive_only_after_a_failure() {
        let text = launchd_plist(&spec(), Path::new("/Users/me/bin/zealot-server"));
        assert!(text.contains("<string>com.zealot.server.zealot</string>"));
        assert!(text.contains(
            "        <string>/Users/me/bin/zealot-server</string>\n        <string>local</string>\n"
        ));
        assert!(text.contains("<key>SuccessfulExit</key>\n        <false/>"));
        assert!(
            text.contains("<key>ZEALOT_SERVICE_MANAGER</key>\n        <string>launchd</string>")
        );
        assert!(text.contains("<key>RunAtLoad</key>\n    <true/>"));
    }

    #[test]
    fn plist_strings_are_escaped() {
        let mut s = spec();
        s.data_dir = PathBuf::from("/Users/me/A&B <x>");
        let text = launchd_plist(&s, Path::new("/bin/z"));
        assert!(text.contains("<string>/Users/me/A&amp;B &lt;x&gt;</string>"));
    }

    #[test]
    fn systemd_show_reads_running_and_last_exit() {
        let running = parse_systemd_show(
            "LoadState=loaded\nActiveState=active\nMainPID=1234\nExecMainCode=0\nExecMainStatus=0\nResult=success\n",
        );
        assert_eq!(
            running,
            ManagerState {
                loaded: true,
                running: true,
                pid: Some(1234),
                last_exit: None
            }
        );
        let stopped = parse_systemd_show(
            "LoadState=loaded\nActiveState=failed\nMainPID=0\nExecMainCode=1\nExecMainStatus=78\nResult=exit-code\n",
        );
        assert!(!stopped.running);
        assert_eq!(stopped.pid, None);
        assert_eq!(
            stopped.last_exit.as_deref(),
            Some("exit code 78 (exit-code)")
        );
        let killed = parse_systemd_show(
            "LoadState=loaded\nActiveState=activating\nMainPID=0\nExecMainCode=2\nExecMainStatus=9\nResult=signal\n",
        );
        assert_eq!(
            killed.last_exit.as_deref(),
            Some("killed by signal 9 (signal)")
        );
    }

    #[test]
    fn launchctl_print_reads_pid_and_last_exit() {
        let state = parse_launchd_print(
            "gui/501/com.zealot.server.zealot = {\n\tactive count = 1\n\tstate = running\n\tpid = 777\n\tlast exit code = 0\n}\n",
        );
        assert_eq!(
            state,
            ManagerState {
                loaded: true,
                running: true,
                pid: Some(777),
                last_exit: Some("exit code 0".into())
            }
        );
        let never = parse_launchd_print("\tstate = waiting\n\tlast exit code = (never exited)\n");
        assert!(!never.running);
        assert_eq!(never.last_exit, None);
    }

    #[test]
    fn status_without_a_service_says_how_to_install() {
        let dir = std::env::temp_dir().join(format!("zealot-svc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = status(&dir).unwrap();
        assert!(text.contains("service: not installed"));
        assert!(text.contains("daemon: not running"));
    }
}
