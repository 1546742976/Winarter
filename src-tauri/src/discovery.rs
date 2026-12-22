use crate::rules::{basename, domain};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
#[derive(Clone, Serialize)]
pub struct App {
    pub name: String,
    pub path: String,
    pub running: bool,
    pub online: bool,
    pub installed: bool,
}
#[cfg(windows)]
fn online_pids() -> HashSet<u32> {
    use std::mem::size_of;
    use windows_sys::Win32::{
        NetworkManagement::IpHelper::*,
        Networking::WinSock::{AF_INET, AF_INET6},
    };
    let mut out = HashSet::new();
    // IP Helper returns a DWORD length followed by packed rows aligned to DWORD.
    for af in [AF_INET, AF_INET6] {
        let mut size = 0u32;
        unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut size,
                0,
                af.into(),
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if !(4..32_000_000).contains(&size) {
            continue;
        }
        let mut buf = vec![0u32; size.div_ceil(4) as usize + 512];
        size = (buf.len() * 4) as u32;
        if unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                af.into(),
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        } != 0
        {
            continue;
        }
        let n = buf[0] as usize;
        for i in 0..n {
            macro_rules! read_row {
                ($ty:ty) => {{
                    let len = size_of::<$ty>() / 4;
                    if i >= (buf.len() - 1) / len {
                        break;
                    }
                    // Bounds checked above. Both structures contain only integer fields.
                    let row = unsafe {
                        std::ptr::read_unaligned(buf[1 + i * len..].as_ptr().cast::<$ty>())
                    };
                    if row.dwState == 5 {
                        out.insert(row.dwOwningPid);
                    }
                }};
            }
            if af == AF_INET {
                read_row!(MIB_TCPROW_OWNER_PID)
            } else {
                read_row!(MIB_TCP6ROW_OWNER_PID)
            }
        }
    }
    out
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
fn installed() -> HashMap<String, App> {
    use winreg::{enums::*, RegKey};
    let mut result = HashMap::new();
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
                    let Ok(raw) = entry.get_value::<String, _>(key) else {
                        continue;
                    };
                    let file = raw
                        .split_once(",")
                        .map_or(raw.as_str(), |x| x.0)
                        .trim()
                        .trim_matches('"');
                    let path = std::path::Path::new(file);
                    if file.starts_with(r"\\")
                        || !path.is_absolute()
                        || !file.to_lowercase().ends_with(".exe")
                        || basename(file).to_lowercase().starts_with("unins")
                        || !path.is_file()
                    {
                        continue;
                    }
                    let name = entry
                        .get_value::<String, _>("DisplayName")
                        .unwrap_or_else(|_| basename(file).to_owned());
                    result.entry(file.to_lowercase()).or_insert(App {
                        name,
                        path: file.into(),
                        running: false,
                        online: false,
                        installed: true,
                    });
                }
            }
        }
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
                    s.to_lowercase(),
                    App {
                        name,
                        path: s,
                        running: false,
                        online: false,
                        installed: true,
                    },
                );
            }
        }
    }
    m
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
        let a = apps.entry(path.to_lowercase()).or_insert_with(|| App {
            name: basename(&path).to_owned(),
            path,
            running: true,
            online: false,
            installed: false,
        });
        a.running = true;
        a.online |= active.contains(&pid.as_u32());
    }
    let mut list: Vec<App> = apps.into_values().collect();
    list.sort_by_key(|a| (!a.online, !a.running, !a.installed, a.name.to_lowercase()));
    list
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
            json!({
                "id":c["id"], "host":host, "app":path, "chain":c["chains"],
                "rule":c["rule"], "download":c["download"], "upload":c["upload"]
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
