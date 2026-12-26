use crate::{broker, storage};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
pub const FIREFOX: &str = "winarter@winarter.local";
pub const CHROME: &str = "chrome-extension://glflgjjfphjaeglhlcogcigiamipdnek/";

// Keep private hosts, application paths and subscription names off the lock screen.
pub fn notify_status(message: &'static str) {
    #[cfg(debug_assertions)]
    if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
        return;
    }
    std::thread::spawn(move || {
        #[cfg(windows)]
        let _ = toast(message);
        #[cfg(target_os = "linux")]
        let _ = broker::hidden("notify-send")
            .args(["Winarter", message])
            .output();
        #[cfg(target_os = "macos")]
        let _ = broker::hidden("/usr/bin/osascript")
            .args([
                "-e",
                &format!(r#"display notification "{message}" with title "Winarter""#),
            ])
            .output();
    });
}

#[cfg(windows)]
fn toast(message: &str) -> windows::core::Result<()> {
    use windows::{
        core::{h, HSTRING},
        Data::Xml::Dom::XmlDocument,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
    };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(r#"<toast><visual><binding template="ToastGeneric"><text>Winarter</text><text>{message}</text></binding></visual></toast>"#)))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(h!("io.winarter.desktop"))?;
    notifier.Show(&ToastNotification::CreateToastNotification(&xml)?)
}
// AppImage mounts are temporary. External registrations need the stable path.
pub(crate) fn launcher_path() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(path) = std::env::var_os("APPIMAGE").map(PathBuf::from) {
        if path.is_absolute() && path.is_file() {
            return Ok(path);
        }
    }
    Ok(std::env::current_exe()?)
}
#[cfg(windows)]
pub fn autostart(change: Option<bool>) -> Result<bool> {
    use winreg::{enums::*, RegKey};
    let key = RegKey::predef(HKEY_CURRENT_USER);
    let path = r"Software\Microsoft\Windows\CurrentVersion\Run";
    let expected = format!("\"{}\" --worker", std::env::current_exe()?.display());
    if let Some(on) = change {
        let (r, _) = key.create_subkey(path)?;
        if on {
            r.set_value("Winarter", &expected)?
        } else if r
            .get_value::<String, _>("Winarter")
            .is_ok_and(|s| s == expected)
        {
            r.delete_value("Winarter")?
        }
    }
    Ok(key
        .open_subkey(path)
        .and_then(|k| k.get_value::<String, _>("Winarter"))
        .is_ok_and(|s| s == expected))
}
// Filenames are shared across installations. Only an exact match to the
// launcher and arguments we would write belongs to this installation.
#[cfg(any(unix, test))]
fn local_registration(file: &Path, expected: &[u8], change: Option<bool>) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(file) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let owned = if let Some(m) = &metadata {
        m.is_file()
            && !m.is_symlink()
            && m.len() == expected.len() as u64
            && std::fs::read(file)? == expected
    } else {
        false
    };
    match change {
        Some(true) if !owned => {
            ensure!(
                metadata.is_none(),
                "已有其他安装或自定义配置，请先检查 {}",
                file.display()
            );
            let dir = file
                .parent()
                .ok_or_else(|| anyhow::anyhow!("配置目录无效"))?;
            std::fs::create_dir_all(dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            std::io::Write::write_all(&mut tmp, expected)?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(file)?;
            Ok(true)
        }
        Some(false) if owned => {
            std::fs::remove_file(file)?;
            Ok(false)
        }
        _ => Ok(owned),
    }
}

#[cfg(not(windows))]
pub fn autostart(change: Option<bool>) -> Result<bool> {
    let exe = launcher_path()?;
    #[cfg(target_os = "linux")]
    let dir = dirs::config_dir().ok_or_else(|| anyhow::anyhow!("配置目录不存在"))?;
    #[cfg(target_os = "linux")]
    let (file, contents) = (
        dir.join("autostart/winarter.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=Winarter\nExec=\"{}\" --worker\n",
            exe.display()
                .to_string()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('`', "\\`")
                .replace('$', "\\$")
                .replace('%', "%%")
        ),
    );
    #[cfg(target_os = "macos")]
    let (file, contents) = (
        dirs::home_dir()
            .unwrap()
            .join("Library/LaunchAgents/io.winarter.worker.plist"),
        format!(
            r#"<plist version="1.0"><dict><key>Label</key><string>io.winarter.worker</string><key>ProgramArguments</key><array><string>{}</string><string>--worker</string></array><key>RunAtLoad</key><true/></dict></plist>"#,
            exe.display()
                .to_string()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
        ),
    );
    local_registration(&file, contents.as_bytes(), change)
}
pub fn register(on: bool) -> Result<()> {
    let name = "io.winarter.bridge";
    let c = json!({"name":name,"description":"Winarter browser bridge","path":launcher_path()?,"type":"stdio","allowed_origins":[CHROME]});
    let mut f = c.clone();
    f.as_object_mut().unwrap().remove("allowed_origins");
    f["allowed_extensions"] = json!([FIREFOX]);
    #[cfg(windows)]
    {
        use winreg::{enums::*, RegKey};
        let user = RegKey::predef(HKEY_CURRENT_USER);
        for (vendor, manifest) in [
            (r"Google\Chrome", &c),
            ("Chromium", &c),
            (r"Microsoft\Edge", &c),
            (r"BraveSoftware\Brave-Browser", &c),
            (r"Vivaldi", &c),
            (r"Opera Software\Opera Stable", &c),
            ("Mozilla", &f),
        ] {
            let file = storage::home()?.join(if vendor == "Mozilla" {
                "firefox-host.json"
            } else {
                "chrome-host.json"
            });
            let key = format!(r"Software\{vendor}\NativeMessagingHosts\{name}");
            if on {
                storage::write(&file, &serde_json::to_vec_pretty(manifest)?)?;
                user.create_subkey(&key)?
                    .0
                    .set_value("", &file.to_string_lossy().as_ref())?
            } else if let Ok(k) = user.open_subkey_with_flags(&key, KEY_READ | KEY_WRITE) {
                if k.get_value::<String, _>("")
                    .is_ok_and(|s| s == file.to_string_lossy())
                {
                    k.delete_value("")?
                }
            }
        }
    }
    #[cfg(unix)]
    {
        let dir = dirs::home_dir().unwrap();
        #[cfg(target_os = "linux")]
        let dirs = [
            ".config/google-chrome/NativeMessagingHosts",
            ".config/chromium/NativeMessagingHosts",
            ".config/microsoft-edge/NativeMessagingHosts",
            ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
            ".config/vivaldi/NativeMessagingHosts",
            ".config/opera/NativeMessagingHosts",
            ".mozilla/native-messaging-hosts",
        ];
        #[cfg(target_os = "macos")]
        let dirs = [
            "Library/Application Support/Google/Chrome/NativeMessagingHosts",
            "Library/Application Support/Microsoft Edge/NativeMessagingHosts",
            "Library/Application Support/Chromium/NativeMessagingHosts",
            "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts",
            "Library/Application Support/Vivaldi/NativeMessagingHosts",
            "Library/Application Support/com.operasoftware.Opera/NativeMessagingHosts",
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        ];
        for folder in dirs {
            let file = dir.join(folder).join(format!("{name}.json"));
            let manifest = if folder.to_lowercase().contains("mozilla") {
                &f
            } else {
                &c
            };
            local_registration(&file, &serde_json::to_vec_pretty(manifest)?, Some(on))?;
        }
    }
    Ok(())
}
#[cfg(test)]
#[test]
fn registrations_are_scoped_to_their_installer() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["worker.plist", "winarter.desktop", "bridge.json"] {
        let file = dir.path().join("owned").join(name);
        assert!(local_registration(&file, b"instance A", Some(true)).unwrap());
        assert!(!local_registration(&file, b"instance B", None).unwrap());
        assert!(local_registration(&file, b"instance B", Some(true)).is_err());
        assert!(!local_registration(&file, b"instance B", Some(false)).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"instance A");
        std::fs::write(&file, b"customized").unwrap();
        assert!(!local_registration(&file, b"instance A", Some(false)).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"customized");
        std::fs::write(&file, b"instance A").unwrap();
        assert!(!local_registration(&file, b"instance A", Some(false)).unwrap());
        assert!(!file.exists());
    }
}

pub fn reveal(path: &Path) -> Result<()> {
    ensure!(path.is_dir(), "目录不存在");
    let launcher = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(launcher).arg(path).spawn()?;
    Ok(())
}
pub fn export() -> Result<Value> {
    let data = broker::call(&json!({"op":"export"}))?;
    let dir = dirs::download_dir()
        .unwrap_or(storage::home()?)
        .join("Winarter");
    let file = dir.join(format!(
        "winarter-{}.yaml",
        &uuid::Uuid::new_v4().to_string()[..8]
    ));
    storage::write(&file, data.as_str().unwrap_or("").as_bytes())?;
    Ok(json!(file))
}
pub fn pick() -> Result<Value> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Controls::Dialogs::*;
        let mut file = [0u16; 32768];
        let filter: Vec<_> = "应用程序 (*.exe)\0*.exe\0\0".encode_utf16().collect();
        let mut dlg = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: filter.as_ptr(),
            lpstrFile: file.as_mut_ptr(),
            nMaxFile: file.len() as u32,
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        if unsafe { GetOpenFileNameW(&mut dlg) } == 0 {
            return Ok(Value::Null);
        }
        let path =
            String::from_utf16_lossy(&file[..file.iter().position(|&c| c == 0).unwrap_or(0)]);
        ensure!(path.to_lowercase().ends_with(".exe"), "请选择 .exe");
        Ok(json!(path))
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let out = broker::hidden("/usr/bin/osascript")
            .args(["-e", "POSIX path of (choose application as alias)"])
            .output()?;
        #[cfg(target_os = "linux")]
        let out = broker::hidden("zenity").arg("--file-selection").output()?;
        let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if !out.status.success() {
            return Ok(Value::Null);
        }
        #[cfg(target_os = "macos")]
        let path = crate::discovery::bundle_executable(&path)
            .ok_or_else(|| anyhow::anyhow!("未找到应用可执行文件"))?;
        ensure!(path.is_file(), "请选择程序文件");
        Ok(json!(path))
    }
}
pub fn desktop(req: Value, resource: PathBuf) -> Result<Value> {
    use crate::mcp_install::{self, Action};
    match req["op"].as_str().unwrap_or("") {
        "pick" => pick(),
        #[cfg(windows)]
        "gameClient" => crate::games::client(&req),
        #[cfg(windows)]
        "gameLibrary" => crate::games::manage(&req),
        "exportFile" => export(),
        "mcpStatus" => mcp_install::run(Action::Status),
        "mcpInstall" => mcp_install::run(Action::Install),
        "mcpRemove" => mcp_install::run(Action::Remove),
        "mcpCheck" => mcp_install::run(Action::Check),
        #[cfg(windows)]
        "edgeSync" => crate::edge_sync::sync(true),
        #[cfg(windows)]
        "edgeStatus" => crate::edge_sync::status(),
        "options" => Ok(
            json!({"autostart":autostart(None)?,"verge":storage::verge()?.join("profiles.yaml").is_file(),"platform":std::env::consts::OS, "guardVersion":crate::guard::version()}),
        ),
        "autostart" => Ok(json!(autostart(req["on"].as_bool())?)),
        #[cfg(windows)]
        "appProxy" => crate::app_proxy::run(&req),
        "register" => {
            register(req["on"] == true)?;
            Ok(Value::Null)
        }
        "extensions" => {
            let path = resource.join("extensions");
            let dir = if path.exists() {
                path
            } else {
                std::env::current_exe()?
                    .parent()
                    .unwrap()
                    .join("extensions")
            };
            reveal(&dir)?;
            Ok(Value::Null)
        }
        "guard" => {
            #[cfg(windows)]
            {
                if req["sync"] == true {
                    ensure!(crate::guard::version().is_some(), "未安装保护服务");
                    crate::guard::sync(None)?;
                } else {
                    crate::guard::setup(req["remove"] == true)?;
                }
                Ok(Value::Null)
            }
            #[cfg(not(windows))]
            {
                bail!("当前仅适配 Windows")
            }
        }
        "restartWorker" => {
            broker::start()?;
            Ok(Value::Null)
        }
        #[cfg(target_os = "macos")]
        "safariPair" => broker::call(&req),
        "state" | "refresh" | "clearHistory" | "apps" | "reconnect" | "retryProxy" | "preview"
        | "save" | "link" | "unlink" | "restoreOffline" | "test" => broker::call(&req),
        _ => bail!("操作不支持"),
    }
}
