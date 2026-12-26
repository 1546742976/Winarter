use crate::rules::{app_key, basename, domain};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct App {
    pub name: String,
    pub path: String,
    pub running: bool,
    pub online: bool,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory_created_ms: Option<u64>,
}

// Run once in the native messaging host. Only a live parent can identify an
// installation. Do not search the process list for a similar browser name.
pub(crate) fn native_browser_path() -> Option<String> {
    let mut sys = System::new();
    let mut pid = sysinfo::get_current_pid().ok()?;
    let mut child_started = u64::MAX;
    for depth in 0..=2 {
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
        );
        let process = sys.process(pid)?;
        if process.start_time() > child_started {
            return None;
        }
        if depth > 0 {
            let path = process.exe()?.to_str()?;
            // Chromium on Windows can use cmd.exe as a single intermediary.
            if !(cfg!(windows) && depth == 1 && basename(path).eq_ignore_ascii_case("cmd.exe")) {
                return std::path::Path::new(path)
                    .is_absolute()
                    .then(|| path.to_owned());
            }
        }
        child_started = process.start_time();
        pid = process.parent()?;
    }
    None
}

// Use the date explicitly recorded by the installer. File timestamps also
// change when an app updates or is moved and cannot fill in a missing date.
#[cfg(any(windows, test))]
fn install_date(value: &str) -> Option<String> {
    let s = value.trim();
    if !s.is_ascii() {
        return None;
    }
    let digits = match s.len() {
        8 => s.to_owned(),
        10 if matches!(s.as_bytes()[4], b'-' | b'/') && s.as_bytes()[4] == s.as_bytes()[7] => {
            format!("{}{}{}", &s[..4], &s[5..7], &s[8..])
        }
        _ => return None,
    };
    if !digits.bytes().all(|x| x.is_ascii_digit()) {
        return None;
    }
    let y: u32 = digits[..4].parse().ok()?;
    let m: u32 = digits[4..6].parse().ok()?;
    let d: u32 = digits[6..].parse().ok()?;
    let last = match m {
        2 if y.is_multiple_of(400) || (y.is_multiple_of(4) && !y.is_multiple_of(100)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (y >= 1970 && d > 0 && d <= last).then(|| format!("{y:04}-{m:02}-{d:02}"))
}
#[cfg(windows)]
fn online_pids() -> HashSet<u32> {
    crate::sockets::Snapshot::read(false)
        .tcp
        .into_iter()
        .filter(|row| row.peer.is_some())
        .map(|row| row.pid)
        .collect()
}
#[cfg(target_os = "linux")]
fn online_pids() -> HashSet<u32> {
    use std::fs;
    let mut established = HashSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(data) = fs::read_to_string(table) else {
            continue;
        };
        for line in data.lines().skip(1) {
            let mut fields = line.split_whitespace();
            if fields.nth(3) == Some("01") {
                if let Some(ino) = fields.nth(5).filter(|ino| *ino != "0") {
                    established.insert(format!("socket:[{ino}]"));
                }
            }
        }
    }
    if established.is_empty() {
        return HashSet::new();
    }
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let mut fds = fs::read_dir(entry.path().join("fd")).ok()?.flatten();
            fds.any(|fd| {
                fs::read_link(fd.path())
                    .is_ok_and(|p| p.to_str().is_some_and(|s| established.contains(s)))
            })
            .then_some(pid)
        })
        .collect()
}
#[cfg(target_os = "macos")]
fn online_pids() -> HashSet<u32> {
    // PID-only output, no hostname lookup, restricted to processes visible to the current user.
    let Ok(data) = crate::broker::hidden("/usr/sbin/lsof")
        .args(["-nP", "-iTCP", "-sTCP:ESTABLISHED", "-Fp"])
        .output()
    else {
        return HashSet::new();
    };
    String::from_utf8_lossy(&data.stdout)
        .lines()
        .filter_map(|s| s.strip_prefix('p')?.parse().ok())
        .collect()
}
#[cfg(windows)]
pub(crate) fn installed() -> HashMap<String, App> {
    installed_with(|_, _, _| {})
}

#[cfg(windows)]
pub(crate) fn installed_with(
    mut on_product: impl FnMut(&str, Option<&str>, Option<&str>),
) -> HashMap<String, App> {
    use winreg::{enums::*, RegKey};
    let mut result = HashMap::new();
    // Some uninstall records have a product directory and date but only
    // advertise an uninstaller icon. Require an unambiguous directory match.
    let mut dates: HashMap<String, HashSet<String>> = HashMap::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            for (base, key) in [
                (
                    r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
                    "DisplayIcon",
                ),
                (r"Software\Microsoft\Windows\CurrentVersion\App Paths", ""),
            ] {
                let Ok(dir) = RegKey::predef(hive).open_subkey_with_flags(base, KEY_READ | view)
                else {
                    continue;
                };
                for id in dir.enum_keys().flatten() {
                    let Ok(entry) = dir.open_subkey_with_flags(&id, KEY_READ | view) else {
                        continue;
                    };
                    let date = entry
                        .get_value::<String, _>("InstallDate")
                        .ok()
                        .and_then(|date| install_date(&date));
                    let location = entry
                        .get_value::<String, _>("InstallLocation")
                        .ok()
                        .map(|s| {
                            s.trim()
                                .trim_matches('"')
                                .trim_end_matches(['\\', '/'])
                                .to_owned()
                        })
                        .filter(|s| !s.starts_with(r"\\") && std::path::Path::new(s).is_absolute());
                    if let (Some(dir), Some(stamp)) = (&location, &date) {
                        dates
                            .entry(dir.to_lowercase())
                            .or_default()
                            .insert(stamp.clone());
                    }
                    let name = entry
                        .get_value::<String, _>("DisplayName")
                        .ok()
                        .filter(|name| !name.trim().is_empty());
                    // Some game launchers register only the uninstall program.
                    // Consumers may use its directory, never execute the string.
                    if let Some(title) = name.as_deref().filter(|_| key == "DisplayIcon") {
                        let uninstall = location
                            .is_none()
                            .then(|| entry.get_value::<String, _>("UninstallString").ok())
                            .flatten();
                        on_product(title, location.as_deref(), uninstall.as_deref());
                    }
                    let raw = entry.get_value::<String, _>(key).unwrap_or_default();
                    let icon = raw
                        .split_once(",")
                        .map_or(raw.as_str(), |x| x.0)
                        .trim()
                        .trim_matches('"');
                    let path = std::path::Path::new(icon);
                    let fallback;
                    let file = if !icon.starts_with(r"\\")
                        && path.is_absolute()
                        && icon.to_lowercase().ends_with(".exe")
                        && !basename(icon).to_lowercase().starts_with("unins")
                        && path.is_file()
                    {
                        icon
                    } else if let (Some(root), Some(title)) = (&location, &name) {
                        let Some(client) = crate::games::installed_client(root, title) else {
                            continue;
                        };
                        fallback = client;
                        &fallback
                    } else {
                        continue;
                    };
                    let root = location.filter(|s| {
                        std::path::Path::new(&file.to_lowercase()).starts_with(s.to_lowercase())
                    });
                    // "App Paths" can be seen before the uninstall entry.
                    let app = result.entry(file.to_lowercase()).or_insert_with(|| App {
                        name: basename(file).to_owned(),
                        path: file.into(),
                        installed: true,
                        ..App::default()
                    });
                    if let Some(name) = name {
                        if app.name.eq_ignore_ascii_case(basename(file)) {
                            app.name = name;
                        }
                    }
                    if app.install_date.is_none() {
                        app.install_date = date;
                    }
                    if app.install_root.is_none() {
                        app.install_root = root;
                    }
                }
            }
        }
    }
    for app in result.values_mut().filter(|a| a.install_date.is_none()) {
        let dir = app
            .install_root
            .as_deref()
            .map(std::path::Path::new)
            .or_else(|| std::path::Path::new(&app.path).parent());
        let Some(dir) = dir else { continue };
        if let Some(root) = app.install_root.as_ref() {
            if let Some(values) = dates
                .get(&root.to_lowercase())
                .filter(|values| values.len() == 1)
            {
                app.install_date = values.iter().next().cloned();
                continue;
            }
        }
        // Keep the folder creation time separate from the registered date.
        // The optional estimate is computed locally only for dedicated folders.
        app.directory_created_ms = dir
            .symlink_metadata()
            .ok()
            .filter(|m| m.is_dir() && !m.is_symlink())
            .and_then(|m| m.created().ok())
            .filter(|t| *t <= std::time::SystemTime::now())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| d.as_millis().try_into().ok());
    }
    result
}
#[cfg(target_os = "macos")]
pub fn bundle_executable(bundle: &std::path::Path) -> Option<std::path::PathBuf> {
    let bin = bundle.join("Contents/MacOS");
    let default = bin.join(bundle.file_stem()?);
    if default.is_file() {
        return Some(default);
    }
    let out = crate::broker::hidden("/usr/bin/plutil")
        .args(["-extract", "CFBundleExecutable", "raw", "-o", "-"])
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let value = std::str::from_utf8(&out.stdout).ok()?.trim();
    if value.is_empty() || value.contains('/') {
        return None;
    }
    let exe = bin.join(value);
    exe.is_file().then_some(exe)
}
#[cfg(target_os = "linux")]
fn linux_app(desktop: &std::path::Path) -> Option<(std::path::PathBuf, String)> {
    let contents = std::fs::read_to_string(desktop).ok()?;
    let entry = contents
        .split("[Desktop Entry]")
        .nth(1)?
        .split("\n[")
        .next()?;
    let field = |name: &str| entry.lines().find_map(|l| l.strip_prefix(name));
    if field("Hidden=") == Some("true") || field("Type=") != Some("Application") {
        return None;
    }
    let cmd = field("Exec=")?.trim();
    let exe = if let Some(trimmed) = cmd.strip_prefix('"') {
        trimmed.split_once('"')?.0
    } else {
        let mut args = cmd.split_whitespace();
        let first = args.next()?;
        if first == "env" || first == "/usr/bin/env" {
            args.find(|a| !a.starts_with('-') && !a.contains('='))?
        } else {
            first
        }
    };
    if matches!(
        basename(exe),
        "sh" | "bash" | "flatpak" | "env" | "snap" | "xdg-open"
    ) {
        return None;
    }
    let path = if exe.starts_with('/') {
        std::path::PathBuf::from(exe)
    } else {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(exe))
            .find(|p| p.is_file())?
    };
    let path = std::fs::canonicalize(path).ok()?;
    Some((path, field("Name=").unwrap_or_else(|| basename(exe)).into()))
}
#[cfg(not(windows))]
fn installed() -> HashMap<String, App> {
    use std::path::PathBuf;
    let mut m = HashMap::new();
    #[cfg(target_os = "macos")]
    let roots = [
        Some(PathBuf::from("/Applications")),
        Some(PathBuf::from("/System/Applications")),
        dirs::home_dir().map(|p| p.join("Applications")),
    ];
    #[cfg(target_os = "linux")]
    let roots = [
        Some(PathBuf::from("/usr/share/applications")),
        Some(PathBuf::from("/usr/local/share/applications")),
        dirs::data_dir().map(|p| p.join("applications")),
    ];
    for root in roots.into_iter().flatten() {
        for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let p = entry.path();
            #[cfg(target_os = "macos")]
            let Some((path, name)) = p
                .extension()
                .filter(|e| *e == "app")
                .and_then(|_| bundle_executable(&p))
                .map(|bin| {
                    (
                        bin,
                        p.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                    )
                })
            else {
                continue;
            };
            #[cfg(target_os = "linux")]
            let Some((path, name)) = p
                .extension()
                .filter(|e| *e == "desktop")
                .and_then(|_| linux_app(&p))
            else {
                continue;
            };
            if path.is_file() {
                let s = path.to_string_lossy().to_string();
                m.insert(
                    app_key(&s),
                    App {
                        name,
                        path: s,
                        running: false,
                        online: false,
                        installed: true,
                        ..App::default()
                    },
                );
            }
        }
    }
    m
}
fn mark_running(apps: &mut HashMap<String, App>, path: String, online: bool) {
    let a = apps.entry(app_key(&path)).or_insert_with(|| App {
        name: basename(&path).to_owned(),
        path,
        ..App::default()
    });
    a.running = true;
    a.online |= online;
}
pub fn discover() -> Vec<App> {
    let mut apps = installed();
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let active = online_pids();
    for (pid, process) in system.processes() {
        let Some(file) = process.exe() else { continue };
        let path = file.to_string_lossy().to_string();
        if path.is_empty() {
            continue;
        }
        mark_running(&mut apps, path, active.contains(&pid.as_u32()));
    }
    let mut list: Vec<App> = apps.into_values().collect();
    list.sort_by_key(|a| (!a.online, !a.running, !a.installed, a.name.to_lowercase()));
    list
}
fn port(value: &Value) -> Option<u16> {
    let value = if let Some(n) = value.as_u64() {
        u16::try_from(n).ok()?
    } else {
        value.as_str()?.parse().ok()?
    };
    (value != 0).then_some(value)
}
fn loopback_family(value: &Value) -> Option<u8> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    match value.as_str()?.parse::<IpAddr>().ok()?.to_canonical() {
        IpAddr::V4(Ipv4Addr::LOCALHOST) => Some(4),
        IpAddr::V6(Ipv6Addr::LOCALHOST) => Some(6),
        _ => None,
    }
}
pub fn connections(v: &Value) -> Vec<Value> {
    v["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let m = &c["metadata"];
            let path = m["processPath"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(m["process"].as_str())
                .unwrap_or_default();
            let host = domain(m["host"].as_str().unwrap_or("")).unwrap_or_default();
            let mut connection = json!({
                "id":c["id"], "host":host, "app":path, "chain":c["chains"],
                "rule":c["rule"], "download":c["download"], "upload":c["upload"]
            });
            if m["inboundName"] == "winarter-forward-v1" {
                connection["forwarded"] = json!(true);
            }
            if let Some(protocol) = m["network"]
                .as_str()
                .filter(|s| s.eq_ignore_ascii_case("tcp") || s.eq_ignore_ascii_case("udp"))
            {
                connection["network"] = json!(protocol.to_ascii_lowercase());
                if let Some(p) = port(&m["sourcePort"]) {
                    connection["sourcePort"] = json!(p)
                }
                if let Some(p) = port(&m["destinationPort"]) {
                    connection["destinationPort"] = json!(p)
                }
                // A domain resolved to a loopback IP by a hosts override is
                // not evidence of a direct, game-to-accelerator socket.
                if host.is_empty() || host == "localhost" {
                    if let Some(family) = loopback_family(&m["destinationIP"]) {
                        if loopback_family(&m["sourceIP"]) == Some(family) {
                            connection["loopback"] = json!(family);
                        }
                    }
                }
            }
            connection
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_entries_preserve_both_files_on_case_sensitive_linux() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let mut paths = HashSet::new();
        for name in ["Foo", "foo"] {
            let path = root.path().join(name);
            fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            let desktop = root.path().join(format!("{name}.desktop"));
            fs::write(
                &desktop,
                format!(
                    "[Desktop Entry]\nType=Application\nName={name}\nExec=\"{}\"\n",
                    path.display()
                ),
            )
            .unwrap();
            let (resolved, title) = linux_app(&desktop).unwrap();
            assert_eq!(title, name);
            paths.insert(app_key(resolved.to_str().unwrap()));
        }
        assert_eq!(paths.len(), 2);
    }

    #[test]
    fn process_identity_follows_platform_case_sensitivity() {
        let mut apps = HashMap::new();
        for path in ["/opt/Demo/Foo", "/opt/Demo/foo"] {
            apps.insert(
                app_key(path),
                App {
                    path: path.into(),
                    installed: true,
                    ..App::default()
                },
            );
        }
        mark_running(&mut apps, "/opt/Demo/Foo".into(), true);
        mark_running(&mut apps, "/opt/Demo/Foo".into(), false);
        assert!(apps[&app_key("/opt/Demo/Foo")].online);
        if cfg!(target_os = "linux") {
            assert_eq!(apps.len(), 2);
            assert!(!apps["/opt/Demo/foo"].running);
            assert!(!apps["/opt/Demo/foo"].online);
        } else {
            assert_eq!(apps.len(), 1);
            assert!(apps[&app_key("/opt/Demo/foo")].running);
        }
    }

    #[test]
    fn installer_dates_are_calendar_dates_not_ambiguous_times() {
        for raw in ["20240229", "2024-02-29", " 2024/02/29 "] {
            assert_eq!(install_date(raw).as_deref(), Some("2024-02-29"));
        }
        for raw in [
            "",
            "0",
            "20250229",
            "19000229",
            "20251301",
            "20260431",
            "20260010",
            "2024/02-05",
            "10/01/2025",
            "2025年12月",
        ] {
            assert!(install_date(raw).is_none());
        }
    }

    #[test]
    fn identifies_this_running_program_with_an_established_connection() {
        use std::net::{TcpListener, TcpStream};
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let _client = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let _accepted = server.accept().unwrap();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy();
        assert!(discover()
            .iter()
            .any(|a| a.running && a.online && basename(&a.path).eq_ignore_ascii_case(&name)));
    }

    #[test]
    fn connections_only_expose_the_fields_needed_for_routing() {
        let result = connections(&json!({"connections": [{
            "id":"1", "metadata":{"host":"https://SITE.test/private-path?secret",
            "destinationIP":"private-ip","process":"app", "processPath":"/opt/programs/app"},
            "private-token":"example"
        },{"id":"2","metadata":{"host":"192.0.2.12","process":"other"}}]}));
        assert_eq!(result[0]["host"], "site.test");
        assert_eq!(result[0]["app"], "/opt/programs/app");
        assert_eq!(result[1]["host"], "");
        assert_eq!(result[1]["app"], "other");
        assert!(!serde_json::to_string(&result).unwrap().contains("private"));
    }
}
