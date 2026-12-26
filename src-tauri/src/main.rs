#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager,
};
use winarter::{
    broker,
    mcp_install::{self, Action},
    platform, storage,
};
static CLOSING: AtomicBool = AtomicBool::new(false);
#[tauri::command]
async fn rpc(req: Value, app: tauri::AppHandle) -> Result<Value, String> {
    let resources = app.path().resource_dir().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        platform::desktop(req, resources).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
fn show(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}
fn exit(app: &tauri::AppHandle, all: bool) {
    if CLOSING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let result = if all {
            broker::stop_worker(false)
        } else {
            broker::quit_ui()
        };
        match result {
            Ok(()) => app.exit(0),
            Err(e) => {
                CLOSING.store(false, Ordering::SeqCst);
                show(&app);
                eprintln!("退出失败：{e:#}");
                platform::notify_status("退出失败。请检查 Clash 和临时规则恢复状态后重试。");
            }
        }
    });
}
#[tauri::command]
fn window_action(window: tauri::WebviewWindow, action: String) {
    match action.as_str() {
        "drag" => {
            let _ = window.start_dragging();
        }
        "min" => {
            let _ = window.minimize();
        }
        "max" => {
            if window.is_maximized().unwrap_or(false) {
                let _ = window.unmaximize();
            } else {
                let _ = window.maximize();
            }
        }
        "hide" => {
            let _ = window.hide();
        }
        "quit" => exit(window.app_handle(), false),
        "shutdown" => exit(window.app_handle(), true),
        _ => {}
    }
}
fn main() -> anyhow::Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    match args.get(1).map(String::as_str) {
        Some("--mcp") => return winarter::mcp::stdio(),
        Some("--sync-mcp") => return mcp_install::run(Action::Sync).map(drop),
        Some("--install-mcp" | "--remove-mcp" | "--check-mcp" | "--mcp-status") => {
            let action = match args[1].as_str() {
                "--install-mcp" => Action::Install,
                "--remove-mcp" => Action::Remove,
                "--check-mcp" => Action::Check,
                _ => Action::Status,
            };
            println!("{}", mcp_install::run(action)?);
            return Ok(());
        }
        #[cfg(all(debug_assertions, windows))]
        Some("--ci-host")
            if std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
                && std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && std::env::var_os("WINARTER_TEST_ROOT").is_some() =>
        {
            return platform::register(args.get(2).is_some_and(|v| v == "register"))
        }
        Some("--worker") => return broker::serve(),
        #[cfg(windows)]
        Some("--sync-edge") => {
            println!("{}", winarter::edge_sync::sync(false)?);
            return Ok(());
        }
        #[cfg(windows)]
        Some("--edge-status") => {
            println!("{}", winarter::edge_sync::status()?);
            return Ok(());
        }
        #[cfg(windows)]
        Some("--guard") => return winarter::guard::dispatch(),
        #[cfg(windows)]
        Some("--sync-guard") => return winarter::guard::sync(None),
        #[cfg(windows)]
        Some("--sync-app-proxy") => return winarter::app_proxy::sync_installed(),
        #[cfg(windows)]
        Some("--sync-guard-admin") => {
            anyhow::ensure!(args.len() == 4, "无效的服务升级参数");
            return winarter::guard::sync(Some((&args[2], &args[3])));
        }
        Some("--native") => return broker::native(),
        Some(origin)
            if origin == platform::CHROME
                || args.get(2).is_some_and(|s| s == platform::FIREFOX) =>
        {
            return broker::native()
        }
        Some("--restore-for-uninstall") => return broker::restore_for_removal(),
        #[cfg(windows)]
        Some("--remove-guard") => return winarter::guard::setup(true),
        Some("--stop-worker") => return broker::stop_worker(false),
        Some("--prepare-upgrade") => return broker::stop_worker(true),
        Some("--cleanup") => {
            broker::stop_worker(false)?;
            let mcp = mcp_install::run(Action::Remove).map(drop);
            #[cfg(debug_assertions)]
            if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
                return mcp;
            }
            let _ = platform::register(false);
            let _ = platform::autostart(Some(false));
            #[cfg(windows)]
            winarter::app_proxy::cleanup()?;
            return mcp;
        }
        _ => {}
    }
    let signal = storage::home()?.join("show");
    let Ok(_lock) = broker::single("desktop.lock") else {
        storage::write(&signal, b"1")?;
        return Ok(());
    };
    let _ = broker::start();
    // Also covers portable installs, AppImage and macOS bundle replacement.
    if !cfg!(debug_assertions) || std::env::var_os("WINARTER_TEST_ROOT").is_some() {
        if let Err(err) = mcp_install::run(Action::Sync) {
            eprintln!("MCP 组件未同步，请在设置中重试（{err}）");
            platform::notify_status("MCP 组件未同步，请在设置中重试。");
        }
    }
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![rpc, window_action])
        .setup(move |app| {
            let open = MenuItem::with_id(app, "open", "打开 Winarter", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出界面，保留后台", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop", "完全退出并解除保护", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit, &stop])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("Winarter")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => show(app),
                    "quit" => exit(app, false),
                    "stop" => exit(app, true),
                    _ => {}
                })
                .on_tray_icon_event(|tray, e| {
                    if matches!(
                        e,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        show(tray.app_handle())
                    }
                })
                .build(app)?;
            let h = app.handle().clone();
            std::thread::spawn(move || loop {
                if std::fs::remove_file(&signal).is_ok() {
                    show(&h)
                }
                std::thread::sleep(std::time::Duration::from_millis(650))
            });
            Ok(())
        })
        .on_window_event(|w, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if !CLOSING.load(Ordering::SeqCst) {
                    let _ = w.hide();
                }
            }
        })
        .run(tauri::generate_context!())?;
    Ok(())
}
