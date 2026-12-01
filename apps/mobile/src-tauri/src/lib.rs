//! Zealot on the phone: a real replica inside the app (Spec R2, Z-E17-010).
//!
//! The app runs [`EmbeddedReplica`] in its own process, on a data folder in
//! the app's private storage. The screens reach it on localhost with a local
//! token, as desktop clients reach the daemon, and only the replica talks
//! to the hub. Setup happens once, from the sign-in screen
//! ([`connect_hub`]).
//!
//! The phone suspends the app soon after it leaves the screen, so the
//! replica syncs only while the app runs: it pushes as the app leaves
//! ([`WindowEvent::Suspended`]) and serves again and pulls as it comes back
//! ([`WindowEvent::Resumed`]), telling the screens the session again in
//! case the local server moved to another port.

use std::{path::PathBuf, sync::Arc};

use tauri::Manager;
use zealot_local::{EmbeddedReplica, ReplicaSetup, Session};

/// Hands a link to the system: Safari for web addresses, Mail, Phone.
/// Only these schemes may leave the app.
#[tauri::command]
fn open_external(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if !["http://", "https://", "mailto:", "tel:"].iter().any(|scheme| lower.starts_with(scheme)) {
        return Err("only http, https, mailto and tel links open outside the app".into());
    }
    open_with_system(&app, url)
}

#[cfg(target_os = "ios")]
fn open_with_system(app: &tauri::AppHandle, url: String) -> Result<(), String> {
    use objc2::MainThreadMarker;
    use objc2_foundation::{NSDictionary, NSString, NSURL};
    use objc2_ui_kit::UIApplication;

    app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(target) = NSURL::URLWithString(&NSString::from_str(&url)) else { return };
        let options = NSDictionary::new();
        // SAFETY: a valid URL, no options, no completion handler, on the main thread.
        unsafe {
            UIApplication::sharedApplication(mtm).openURL_options_completionHandler(&target, &options, None);
        }
    })
    .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "ios"))]
fn open_with_system(_app: &tauri::AppHandle, _url: String) -> Result<(), String> {
    Err("the system opener is only available on iOS".into())
}

/// The event that tells the screens the local session after a resume.
const SESSION_EVENT: &str = "local-session";

/// The replica's data folder: `zealot` in the app's data folder.
fn data_dir(app: &tauri::App) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| format!("no app data folder: {e}"))?
        .join("zealot"))
}

/// The local session if the app is connected to a hub (starting the local
/// server on first call), or `None` before setup.
#[tauri::command]
async fn local_session(
    replica: tauri::State<'_, Arc<EmbeddedReplica>>,
) -> Result<Option<Session>, String> {
    replica.start().await
}

/// Connect this phone to a hub: sign in, keep the device key in the
/// keychain, copy every scope the person belongs to, and serve it locally.
#[tauri::command]
async fn connect_hub(
    replica: tauri::State<'_, Arc<EmbeddedReplica>>,
    hub: String,
    username: String,
    password: String,
    device: String,
) -> Result<Session, String> {
    replica
        .connect(ReplicaSetup {
            hub,
            username,
            password,
            device,
            key_store: "keychain".into(),
        })
        .await
        .inspect_err(|err| tracing::warn!(%err, "connecting to the hub failed"))
}

/// Ask the replica for a pull now (the person's "sync now").
#[tauri::command]
async fn sync_now(
    replica: tauri::State<'_, Arc<EmbeddedReplica>>,
) -> Result<Option<Session>, String> {
    replica.resume().await
}

/// The app's log: `logs/app.log` in the data folder, started afresh when it
/// passes this size. A phone has no terminal, so this is where to look.
const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Log to `logs/app.log` in the data folder, and to stderr (Xcode's
/// console). Falls back to stderr alone when the file can't be opened.
fn init_log(dir: &std::path::Path) {
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,tower_http=info"));
    let path = dir.join("logs").join("app.log");
    let file = std::fs::create_dir_all(dir.join("logs")).and_then(|_| {
        let fresh = std::fs::metadata(&path).map(|m| m.len() > LOG_MAX_BYTES).unwrap_or(false);
        std::fs::OpenOptions::new()
            .create(true)
            .append(!fresh)
            .write(true)
            .truncate(fresh)
            .open(&path)
    });
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false);
    let _ = match file {
        Ok(file) => builder
            .with_writer(std::sync::Mutex::new(file).and(std::io::stderr))
            .try_init(),
        Err(_) => builder.try_init(),
    };
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_http::init())
        .setup(|app| {
            let dir = data_dir(app)?;
            init_log(&dir);
            tracing::info!(folder = %dir.display(), "replica data folder");
            app.manage(Arc::new(EmbeddedReplica::new(&dir)?));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![local_session, connect_hub, sync_now, open_external])
        .on_window_event(on_window_event)
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Push as the app leaves the screen; serve again and pull as it returns.
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    #[cfg(mobile)]
    {
        use tauri::Emitter;
        let app = window.app_handle().clone();
        let replica = Arc::clone(&*app.state::<Arc<EmbeddedReplica>>());
        match event {
            tauri::WindowEvent::Suspended => {
                tauri::async_runtime::spawn(async move { replica.push_now().await });
            }
            tauri::WindowEvent::Resumed => {
                tauri::async_runtime::spawn(async move {
                    match replica.resume().await {
                        Ok(Some(session)) => {
                            let _ = app.emit(SESSION_EVENT, session);
                        }
                        Ok(None) => {}
                        Err(err) => tracing::warn!(%err, "resuming the replica failed"),
                    }
                });
            }
            _ => {}
        }
    }
    #[cfg(not(mobile))]
    let _ = (window, event, SESSION_EVENT);
}
