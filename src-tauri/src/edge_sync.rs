//! Windows bootstrap for already-installed Edge extensions without an update protocol.
use crate::{broker, platform, rules::same_app};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const VERSION: &str = env!("CARGO_PKG_VERSION");

// The only input to --profile-directory is a known, active Edge profile.
// Never start an inactive profile, scan other vendors or edit browser files.
fn valid_profile(name: &str) -> bool {
    name == "Default"
        || name.strip_prefix("Profile ").is_some_and(|rest| {
            rest.parse::<u32>()
                .is_ok_and(|n| n > 0 && n.to_string() == rest)
        })
}

fn read_json(path: &Path) -> Result<Value> {
    let file = fs::File::open(path)?;
    ensure!(file.metadata()?.len() <= 16 * 1024 * 1024, "Edge 配置过大");
    Ok(serde_json::from_reader(BufReader::new(
        file.take(16 * 1024 * 1024 + 1),
    ))?)
}

fn triple(value: &str) -> Option<[u16; 3]> {
    let mut parts = value.split('.');
    let v = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(v)
}

fn candidates(root: &Path, extension: &Path, retry: bool) -> Result<Vec<String>> {
    let mut matches = Vec::new();
    if !root.join("Local State").is_file() {
        return Ok(matches);
    }
    let current = triple(VERSION).context("客户端版本无效")?;
    let state = read_json(&root.join("Local State"))?;
    let id = platform::CHROME
        .trim_start_matches("chrome-extension://")
        .trim_end_matches('/');
    for profile in state["profile"]["last_active_profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|p| valid_profile(p))
        .take(32)
    {
        if matches.iter().any(|name| name == profile) {
            continue;
        }
        let Ok(prefs) = read_json(&root.join(profile).join("Secure Preferences")) else {
            continue;
        };
        let entry = &prefs["extensions"]["settings"][id];
        let disabled = &entry["disable_reasons"];
        if entry["location"] != 4
            || entry["has_started_service_worker"] != true
            || entry["state"] == 0
            || !(disabled.is_null()
                || disabled == 0
                || disabled.as_array().is_some_and(Vec::is_empty))
            || !entry["path"].as_str().is_some_and(|value| {
                same_app(
                    &value.replace('/', "\\"),
                    &extension.to_string_lossy().replace('/', "\\"),
                )
            })
        {
            continue;
        }
        let Some(registered) = entry["service_worker_registration_info"]["version"]
            .as_str()
            .and_then(triple)
        else {
            continue;
        };
        // Since 0.1.13 the extension can update over its existing native
        // connection without opening an app window. The bootstrap is only
        // needed for earlier builds, or an explicit repair in Settings.
        if (retry && registered <= current) || (registered < [0, 1, 13] && registered < current) {
            matches.push(profile.to_owned());
        }
    }
    Ok(matches)
}

fn standard_process(cmd: &[std::ffi::OsString]) -> bool {
    !cmd.is_empty()
        && !cmd.iter().skip(1).any(|a| {
            let arg = a.to_string_lossy().to_ascii_lowercase();
            [
                "--type",
                "--headless",
                "--user-data-dir",
                "--inprivate",
                "--guest",
            ]
            .iter()
            .any(|flag| arg == *flag || arg.strip_prefix(flag).is_some_and(|s| s.starts_with('=')))
        })
}

// Resolve only the main Edge process of this user/session and use a fixed
// installation path. Never launch an executable named by a browser message.
fn running_edge(local: &Path) -> Option<(sysinfo::Pid, PathBuf)> {
    let mut sys = System::new();
    let me = sysinfo::get_current_pid().ok()?;
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let mut ids: Vec<_> = sys
        .processes_by_exact_name("msedge.exe".as_ref())
        .map(|p| p.pid())
        .collect();
    if ids.is_empty() {
        return None;
    }
    ids.push(me);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&ids),
        true,
        ProcessRefreshKind::nothing()
            .with_user(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_cmd(UpdateKind::Always),
    );
    let own = sys.process(me)?;
    let session = own.session_id()?;
    let user = own.user_id()?;
    let paths: Vec<_> = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(std::iter::once(local.to_path_buf()))
        .filter(|d| d.is_absolute())
        .map(|d| d.join(r"Microsoft\Edge\Application\msedge.exe"))
        .collect();
    let found = sys
        .processes_by_exact_name("msedge.exe".as_ref())
        .find_map(|p| {
            if p.session_id() != Some(session)
                || p.user_id() != Some(user)
                || !standard_process(p.cmd())
            {
                return None;
            }
            let exe = p.exe()?.to_str()?;
            let path = paths
                .iter()
                .find(|path| same_app(exe, &path.to_string_lossy()))?;
            Some((p.pid(), path.clone()))
        });
    found
}

// An old worker may reconnect after an unattended install, or after Edge
// becomes active later. Give the installer's one-time handoff time to finish.
pub(crate) fn legacy_needed(msg: &Value, reply: &Value, elapsed: Duration) -> bool {
    elapsed >= Duration::from_secs(15)
        && msg["kind"] == "sync"
        && msg["browser"]
            .as_str()
            .is_some_and(|b| b.starts_with("edge:"))
        && msg["runtimeVersion"].is_null()
        && reply["edgeTarget"] == VERSION
        && reply["protect"] == false
        && reply["exit"] == false
}

pub fn sync(retry: bool) -> Result<Value> {
    let pending = || json!({"requested":0,"expected":VERSION,"verified":false});
    if cfg!(debug_assertions) && std::env::var_os("WINARTER_TEST_ROOT").is_some() {
        return Ok(pending());
    }
    let local = dirs::data_local_dir().context("无法定位 Edge 配置")?;
    let Some(running) = running_edge(&local) else {
        return Ok(pending());
    };
    let exe = std::env::current_exe()?;
    let extension = exe
        .parent()
        .context("无法定位安装目录")?
        .join("extensions")
        .join("chromium");
    let root = local.join(r"Microsoft\Edge\User Data");
    let profiles = candidates(&root, &extension, retry)?;
    if profiles.is_empty() {
        return Ok(pending());
    }
    let manifest = read_json(&extension.join("manifest.json"))?;
    let identity: Value = serde_json::from_str(include_str!("../../extension/id.json"))?;
    ensure!(
        manifest["version"] == VERSION
            && manifest["name"] == "Winarter"
            && manifest["key"] == identity["key"]
            && [
                "background.js",
                "edge-update.html",
                "edgeBootstrap.js",
                "popup.js"
            ]
            .iter()
            .all(|entry| extension.join(entry).is_file()),
        "Edge 扩展文件不完整，请重新安装 Winarter"
    );
    let _lock = broker::single("edge-update.lock")?;
    let mut requested = 0;
    for profile in profiles {
        if running_edge(&local).as_ref() != Some(&running) {
            break;
        }
        let action = if retry { "retry" } else { "update" };
        let url = format!(
            "{}edge-update.html#{action}-{}",
            platform::CHROME,
            uuid::Uuid::new_v4().simple()
        );
        let mut child = broker::hidden(&running.1)
            .arg(format!("--profile-directory={profile}"))
            .arg(format!("--app={url}"))
            .spawn()?;
        // A secondary launch hands off to the established browser. Never
        // wait on or terminate a user's browser, even if Edge exits mid-call.
        for _ in 0..15 {
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        requested += 1;
    }
    Ok(json!({"requested":requested,"expected":VERSION,"verified":false}))
}

pub fn status() -> Result<Value> {
    let s = broker::call(&json!({"op":"edgeStatus"}))?;
    ensure!(
        s["expected"] == VERSION,
        "Winarter 后台待更新，尚未核验 Edge 扩展"
    );
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::fs;

    #[test]
    fn only_retry_a_legacy_sync_after_the_installer_handoff_and_outside_protection() {
        let legacy = json!({"kind":"sync","browser":"edge:p","tabs":[]});
        let ready = json!({"edgeTarget":VERSION,"protect":false,"exit":false});
        let needed = |msg: &Value, reply: &Value, seconds| {
            legacy_needed(msg, reply, Duration::from_secs(seconds))
        };
        assert!(needed(&legacy, &ready, 20));
        assert!(!needed(&legacy, &ready, 3));
        assert!(!needed(&legacy, &json!({"error":"host offline"}), 20));
        for flag in ["protect", "exit"] {
            let mut paused = ready.clone();
            paused[flag] = json!(true);
            assert!(!needed(&legacy, &paused, 20));
        }
        for (key, value) in [
            ("browser", "chrome:p"),
            ("kind", "get"),
            ("runtimeVersion", VERSION),
        ] {
            let mut other = legacy.clone();
            other[key] = json!(value);
            assert!(!needed(&other, &ready, 20));
        }
    }

    #[test]
    fn ignores_background_children_test_profiles_and_private_windows() {
        let normal = vec!["msedge.exe".into(), "--profile-directory=Default".into()];
        assert!(standard_process(&normal));
        assert!(!standard_process(&[]));
        for arg in [
            "--type=renderer",
            "--headless=new",
            "--user-data-dir=C:/tmp",
            "--guest",
            "--inPrivate",
        ] {
            let mut cmd = normal.clone();
            cmd.push(arg.into());
            assert!(!standard_process(&cmd));
        }
    }

    #[test]
    fn update_only_targets_enabled_managed_extensions_in_active_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ext = root.join("extensions/chromium");
        fs::create_dir_all(&ext).unwrap();
        let id = "glflgjjfphjaeglhlcogcigiamipdnek";
        let profile = |name: &str, path: &Path, version: &str, disabled: Value| {
            fs::create_dir_all(root.join(name)).unwrap();
            let settings = json!({"extensions":{"settings":{(id):{
                "location":4,"path":path,"has_started_service_worker":true,
                "service_worker_registration_info":{"version":version},"disable_reasons":disabled
            }}}});
            fs::write(
                root.join(name).join("Secure Preferences"),
                settings.to_string(),
            )
            .unwrap();
        };
        profile("Default", &ext, "0.1.12", Value::Null);
        profile("Profile 1", &ext, "0.1.11", json!([1]));
        profile("Profile 2", root, "0.1.10", json!([]));
        profile("Profile 3", &ext, "0.1.10", json!([]));
        profile("Profile 4", &ext, env!("CARGO_PKG_VERSION"), json!([]));
        profile("Profile 5", &ext, "40.0.0", json!([]));
        profile("Guest Profile", &ext, "0.1.11", json!([]));
        let state = json!({"profile":{"last_active_profiles":["Default","Profile 1","Profile 2",
            "Profile 4","Profile 5","Guest Profile","../Default","Default","--new-window","Profile 1/../Profile 3"]}});
        fs::write(root.join("Local State"), state.to_string()).unwrap();
        assert_eq!(candidates(root, &ext, false).unwrap(), ["Default"]);
        assert_eq!(
            candidates(root, &ext, true).unwrap(),
            ["Default", "Profile 4"]
        );
        fs::write(
            root.join("Local State"),
            r#"{"profile":{"last_active_profiles":[],"last_used":"Default"}}"#,
        )
        .unwrap();
        assert!(candidates(root, &ext, false).unwrap().is_empty());
    }
}
