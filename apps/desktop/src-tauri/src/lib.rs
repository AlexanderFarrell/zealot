mod local_server;

#[cfg(target_os = "macos")]
use tauri::{
    Emitter,
    menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu},
};

#[cfg(target_os = "macos")]
const MENU_EVENT: &str = "zealot-menu-command";

#[cfg(target_os = "macos")]
fn item<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    id: &str,
    title: &str,
    accelerator: Option<&str>,
) -> tauri::Result<MenuItem<R>> {
    MenuItem::with_id(app, id, title, true, accelerator)
}

#[cfg(target_os = "macos")]
fn menu<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> tauri::Result<Menu<R>> {
    let new_item = item(app, "new-item", "New Item", Some("CmdOrCtrl+N"))?;
    let new_tab = item(app, "new-tab", "New Tab", Some("CmdOrCtrl+T"))?;
    let close_tab = item(app, "close-tab", "Close Tab", Some("CmdOrCtrl+W"))?;
    let reopen_tab = item(app, "reopen-tab", "Reopen Closed Tab", Some("CmdOrCtrl+Shift+T"))?;
    let today_note = item(
        app,
        "today-note",
        "Open Today's Note",
        Some("CmdOrCtrl+Shift+D"),
    )?;
    let random_item = item(app, "random-item", "Open Random Item", None)?;

    let go_back = item(app, "go-back", "Back", Some("CmdOrCtrl+["))?;
    let go_forward = item(app, "go-forward", "Forward", Some("CmdOrCtrl+]"))?;
    let home = item(app, "go-home", "Home", None)?;
    let daily = item(app, "planner-daily", "Today", Some("CmdOrCtrl+1"))?;
    let weekly = item(app, "planner-weekly", "This Week", Some("CmdOrCtrl+2"))?;
    let monthly = item(app, "planner-monthly", "This Month", Some("CmdOrCtrl+3"))?;
    let annual = item(app, "planner-annual", "This Year", Some("CmdOrCtrl+4"))?;
    let time_blocks_day = item(app, "time-blocks-day", "Time Blocks: Today", None)?;
    let time_blocks_week = item(app, "time-blocks-week", "Time Blocks: This Week", None)?;

    let left_panel = item(app, "toggle-left-panel", "Toggle Left Panel", Some("CmdOrCtrl+B"))?;
    let side_pane = item(app, "toggle-side-pane", "Toggle Right Sidebar", Some("CmdOrCtrl+J"))?;
    let focus_mode = item(app, "focus-mode", "Focus Mode", Some("CmdOrCtrl+."))?;
    let zoom_in = item(app, "zoom-in", "Zoom In", Some("CmdOrCtrl+="))?;
    let zoom_out = item(app, "zoom-out", "Zoom Out", Some("CmdOrCtrl+-"))?;
    let zoom_reset = item(app, "zoom-reset", "Actual Size", Some("CmdOrCtrl+0"))?;

    let media = item(app, "open-media", "Media", Some("CmdOrCtrl+M"))?;
    let analysis = item(app, "open-analysis", "Analysis", Some("CmdOrCtrl+Shift+1"))?;
    let analysis_recent = item(
        app,
        "analysis-recent",
        "Analysis: Recent",
        Some("CmdOrCtrl+Shift+R"),
    )?;
    let rules = item(app, "open-rules", "Rules", Some("CmdOrCtrl+Shift+2"))?;
    let types = item(app, "open-types", "Types", Some("CmdOrCtrl+Alt+Shift+T"))?;
    let settings = item(app, "open-settings", "Settings…", Some("CmdOrCtrl+,"))?;

    let search = item(app, "global-search", "Search Zealot", Some("CmdOrCtrl+O"))?;
    let commands = item(
        app,
        "command-palette",
        "Command Palette…",
        Some("CmdOrCtrl+P"),
    )?;

    let file = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &new_item,
            &new_tab,
            &close_tab,
            &reopen_tab,
            &PredefinedMenuItem::separator(app)?,
            &today_note,
            &random_item,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &go_back,
            &go_forward,
            &home,
            &PredefinedMenuItem::separator(app)?,
            &daily,
            &weekly,
            &monthly,
            &annual,
            &PredefinedMenuItem::separator(app)?,
            &time_blocks_day,
            &time_blocks_week,
            &PredefinedMenuItem::separator(app)?,
            &left_panel,
            &side_pane,
            &focus_mode,
            &PredefinedMenuItem::separator(app)?,
            &zoom_in,
            &zoom_out,
            &zoom_reset,
        ],
    )?;
    let navigate = Submenu::with_items(
        app,
        "Navigate",
        true,
        &[
            &media,
            &analysis,
            &analysis_recent,
            &rules,
            &types,
            &PredefinedMenuItem::separator(app)?,
            &settings,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::fullscreen(app, Some("Enter Full Screen"))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    let help = Submenu::with_items(app, "Help", true, &[&search, &commands])?;

    let app_menu = Submenu::with_items(
        app,
        "Zealot",
        true,
        &[
            &PredefinedMenuItem::about(app, Some("About Zealot"), Some(AboutMetadata::default()))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::services(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;
    Menu::with_items(
        app,
        &[&app_menu, &file, &edit, &view, &navigate, &window, &help],
    )
}

/// True when `url` is the app's own popout page, served from the same place
/// as the main window. Compares scheme, host and port directly: `Url::origin`
/// treats `tauri://localhost` (release builds on macOS) as an opaque origin
/// that never equals another, which denied every popout.
fn is_app_popout(main: &tauri::Url, url: &tauri::Url) -> bool {
    main.scheme() == url.scheme()
        && main.host_str() == url.host_str()
        && main.port_or_known_default() == url.port_or_known_default()
        && url.path() == "/popout.html"
}

/// Where a new popout window goes, in logical pixels: under the cursor for a
/// tab dragged out of the dock (`?at=cursor`), otherwise just below and right
/// of the main window's top-left corner. Either way it is kept inside the work
/// area of the display it lands on.
fn popout_position<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    at_cursor: bool,
    size: tauri::LogicalSize<f64>,
) -> Option<tauri::LogicalPosition<f64>> {
    use tauri::Manager;
    let main = app.get_webview_window("main")?;
    let scale = main.scale_factor().unwrap_or(1.0);
    let anchor = if at_cursor {
        let cursor = app.cursor_position().ok()?;
        // Grab the window near its title bar, like a dragged tab.
        (cursor.x - 40.0 * scale, cursor.y - 20.0 * scale)
    } else {
        let corner = main.outer_position().ok()?;
        (f64::from(corner.x) + 48.0 * scale, f64::from(corner.y) + 48.0 * scale)
    };
    let monitor = app
        .monitor_from_point(anchor.0, anchor.1)
        .ok()
        .flatten()
        .or_else(|| main.current_monitor().ok().flatten())?;
    let area = monitor.work_area();
    let monitor_scale = monitor.scale_factor();
    let (x, y) = clamp_into(
        anchor,
        (size.width * monitor_scale, size.height * monitor_scale),
        (
            f64::from(area.position.x),
            f64::from(area.position.y),
            f64::from(area.size.width),
            f64::from(area.size.height),
        ),
    );
    Some(tauri::LogicalPosition::new(x / monitor_scale, y / monitor_scale))
}

/// Moves a window's top-left so the window fits in `area` (x, y, width, height),
/// pinning it to the top-left when it is bigger than the area.
fn clamp_into(at: (f64, f64), size: (f64, f64), area: (f64, f64, f64, f64)) -> (f64, f64) {
    let (ax, ay, aw, ah) = area;
    let x = at.0.min(ax + aw - size.0).max(ax);
    let y = at.1.min(ay + ah - size.1).max(ay);
    (x, y)
}

/// Opens dockview popouts as real OS windows. Tauri ignores `window.open`
/// unless a window handles it, and dockview needs the returned `Window` to
/// render a tab into, so the new webview must be created as a child of the
/// opener (`window_features` links them on each platform).
fn open_popout<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    url: tauri::Url,
    features: tauri::webview::NewWindowFeatures,
) -> tauri::webview::NewWindowResponse<R> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tauri::{Manager, webview::NewWindowResponse};
    static NEXT_POPOUT: AtomicUsize = AtomicUsize::new(1);

    // Only the app's own popout page; anything else (an external link) stays denied.
    let allowed = app
        .get_webview_window("main")
        .and_then(|main| main.url().ok())
        .is_some_and(|main| is_app_popout(&main, &url));
    if !allowed {
        return NewWindowResponse::Deny;
    }

    let size = features
        .size()
        .unwrap_or(tauri::LogicalSize::new(1000.0, 760.0));
    let at_cursor = url.query_pairs().any(|(key, value)| key == "at" && value == "cursor");
    let position = popout_position(app, at_cursor, size);

    let label = format!("popout-{}", NEXT_POPOUT.fetch_add(1, Ordering::Relaxed));
    let mut builder = tauri::WebviewWindowBuilder::new(
        app,
        label,
        tauri::WebviewUrl::External("about:blank".parse().expect("valid URL")),
    )
    .window_features(features)
    .inner_size(size.width, size.height);
    // Placed here, not from the page's coordinates: WebKit's screen coordinates
    // put popouts in odd spots, especially over VNC or across displays.
    if let Some(position) = position {
        builder = builder.position(position.x, position.y);
    }
    let built = builder
    // Tauri's file drop handler replaces WebKit's, which blocks the HTML5 drag
    // and drop dockview uses to move tabs in; the main window has it off too.
    .disable_drag_drop_handler()
    .title("Zealot")
    .on_document_title_changed(|window, title| {
        let _ = window.set_title(&title);
    })
    .build();
    match built {
        Ok(window) => NewWindowResponse::Create { window },
        Err(_) => NewWindowResponse::Deny,
    }
}

/// The local server's data folder for this build of the app.
fn local_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> std::path::PathBuf {
    local_server::data_dir(&app.config().identifier)
}

#[tauri::command(async)]
fn local_server_info(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
) -> local_server::Info {
    server.info(&local_dir(&app))
}

#[tauri::command(async)]
fn local_server_setup(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
    mode: String,
    username: String,
    hub: Option<String>,
    password: Option<String>,
    device: Option<String>,
) -> Result<(), String> {
    let setup = match mode.as_str() {
        "standalone" => local_server::Setup::Standalone { username },
        "replica" => local_server::Setup::Replica {
            hub: hub.ok_or("the hub's URL is missing")?,
            username,
            password: password.unwrap_or_default(),
            device: device.filter(|d| !d.trim().is_empty()).unwrap_or_else(|| "Desktop".into()),
        },
        other => return Err(format!("unknown setup {other:?}")),
    };
    let (name, port) = local_server::service_for(&app.config().identifier);
    server.setup(&local_dir(&app), (&name, port), setup)
}

/// Install the service for a folder that's set up but has none (R10).
#[tauri::command(async)]
fn local_server_install(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
) -> Result<(), String> {
    let (name, port) = local_server::service_for(&app.config().identifier);
    server.install(&local_dir(&app), (&name, port))
}

#[tauri::command(async)]
fn local_server_start(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
) -> Result<local_server::Connection, String> {
    server.start(&local_dir(&app))
}

#[tauri::command(async)]
fn local_server_stop(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
) -> Result<(), String> {
    server.stop(&local_dir(&app))
}

#[tauri::command(async)]
fn local_server_restart(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
) -> Result<local_server::Connection, String> {
    server.restart(&local_dir(&app))
}

#[tauri::command(async)]
fn local_server_backup(
    app: tauri::AppHandle,
    server: tauri::State<'_, local_server::LocalServer>,
) -> Result<String, String> {
    server.backup(&local_dir(&app))
}

#[tauri::command(async)]
fn local_server_open_folder(app: tauri::AppHandle) -> Result<(), String> {
    let dir = local_dir(&app);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    local_server::open_folder(&dir)
}

#[tauri::command(async)]
fn local_server_logs(app: tauri::AppHandle) -> String {
    local_server::log_tail(&local_dir(&app), 200)
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_opener::init())
        .manage(local_server::LocalServer::default())
        .invoke_handler(tauri::generate_handler![
            local_server_info,
            local_server_setup,
            local_server_install,
            local_server_start,
            local_server_stop,
            local_server_restart,
            local_server_backup,
            local_server_open_folder,
            local_server_logs,
        ])
        // The main window is built here rather than from config ("create": false)
        // so it can handle window.open for popouts.
        .setup(|app| {
            let config = app
                .config()
                .app
                .windows
                .iter()
                .find(|window| window.label == "main")
                .cloned()
                .ok_or("tauri.conf.json has no \"main\" window")?;
            let handle = app.handle().clone();
            tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?
                .on_new_window(move |url, features| open_popout(&handle, url, features))
                .build()?;
            Ok(())
        });

    #[cfg(target_os = "macos")]
    let builder = builder.menu(menu).on_menu_event(|app, event| {
        // Native menus own their accelerators, then delegate the actual work to
        // the web UI's existing command runner.
        let _ = app.emit(MENU_EVENT, event.id().0.as_str());
    });

    builder
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        // The local server is this machine's service: quitting the app
        // leaves it running (Z-E17-013 R10).
        .run(|_app, _event| {});
}

#[cfg(test)]
mod tests {
    use super::{clamp_into, is_app_popout};

    #[test]
    fn keeps_popouts_inside_the_work_area() {
        let area = (0.0, 25.0, 1440.0, 875.0);
        // Already inside: unchanged.
        assert_eq!(clamp_into((100.0, 100.0), (800.0, 600.0), area), (100.0, 100.0));
        // Off the bottom-right: pulled back so the whole window shows.
        assert_eq!(clamp_into((1200.0, 800.0), (800.0, 600.0), area), (640.0, 300.0));
        // Above or left of the area (menu bar): pushed in.
        assert_eq!(clamp_into((-50.0, 0.0), (800.0, 600.0), area), (0.0, 25.0));
        // Bigger than the area: top-left corner of the area.
        assert_eq!(clamp_into((300.0, 300.0), (2000.0, 1200.0), area), (0.0, 25.0));
        // A second display to the right.
        assert_eq!(clamp_into((3000.0, 900.0), (800.0, 600.0), (1440.0, 0.0, 1920.0, 1080.0)), (2560.0, 480.0));
    }

    fn url(s: &str) -> tauri::Url {
        s.parse().unwrap()
    }

    #[test]
    fn allows_the_popout_page_from_every_way_the_app_is_served() {
        // macOS release, Linux/Windows release, and `tauri dev`.
        for main in ["tauri://localhost/", "http://tauri.localhost/item/x", "http://localhost:5175/"] {
            let main = url(main);
            let popout = main.join("/popout.html").unwrap();
            assert!(is_app_popout(&main, &popout), "{popout}");
        }
    }

    #[test]
    fn denies_other_pages_and_other_sites() {
        let main = url("tauri://localhost/");
        assert!(!is_app_popout(&main, &url("tauri://localhost/index.html")));
        assert!(!is_app_popout(&main, &url("https://example.com/popout.html")));
        assert!(!is_app_popout(&url("http://localhost:5175/"), &url("http://localhost:9999/popout.html")));
    }
}
