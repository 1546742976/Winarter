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
#[cfg(not(windows))]
fn online_pids() -> HashSet<u32> {
    HashSet::new()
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
#[cfg(not(windows))]
fn installed() -> HashMap<String, App> {
    let mut m = HashMap::new();
    for root in [
        "/Applications",
        "/usr/share/applications",
        "/usr/local/share/applications",
    ] {
        for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let p = entry.path();
            let path = if let Some("app") = p.extension().and_then(|s| s.to_str()) {
                p.join("Contents/MacOS")
                    .join(p.file_stem().unwrap_or_default())
            } else if p.extension().is_some_and(|e| e == "desktop") {
                let Ok(file) = std::fs::read_to_string(&p) else {
                    continue;
                };
                let Some(exec) = file
                    .lines()
                    .find_map(|l| l.strip_prefix("Exec="))
                    .and_then(|l| l.split_whitespace().next())
                else {
                    continue;
                };
                std::path::Path::new("/usr/bin").join(exec)
            } else {
                continue;
            };
            if path.is_file() {
                let s = path.to_string_lossy().to_string();
                m.insert(
                    s.to_lowercase(),
                    App {
                        name: basename(&s).to_owned(),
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
    v["connections"].as_array().into_iter().flatten().map(|c|{
 let m=&c["metadata"];
 let path=m["processPath"].as_str().filter(|s|!s.is_empty()).or(m["process"].as_str()).unwrap_or_default();
 let host=domain(m["host"].as_str().unwrap_or("")).unwrap_or_default();
 json!({"id":c["id"],"host":host,"app":path,"chain":c["chains"],"rule":c["rule"],"download":c["download"],"upload":c["upload"]})
 }).collect()
}
