use super::{Fields, Probe, Settings};
use crate::{sockets::Snapshot, storage};
use anyhow::{ensure, Context, Result};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    ptr::{null, null_mut},
    time::Duration,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use windows_sys::Win32::{
    Networking::WinInet::*,
    UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    },
};
use winreg::{enums::*, RegKey};

pub(super) const KEYS: [&str; 5] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "WS_PROXY",
    "WSS_PROXY",
];
const NET: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const LIMIT: Duration = Duration::from_millis(700);

fn listeners(port: u16) -> Vec<Pid> {
    let mut owners = Vec::new();
    for row in Snapshot::read(false).tcp {
        if row.peer.is_none()
            && row.local.port() == port
            && (row.local.ip().is_unspecified() || row.local.ip().is_loopback())
        {
            owners.push(Pid::from_u32(row.pid));
        }
    }
    owners
}

fn owned(owners: &[Pid]) -> bool {
    if owners.is_empty() {
        return false;
    }
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(owners),
        true,
        ProcessRefreshKind::nothing(),
    );
    owners.iter().all(|id| {
        sys.process(*id).is_some_and(|p| {
            matches!(
                p.name().to_string_lossy().to_ascii_lowercase().as_str(),
                "verge-mihomo.exe" | "verge-mihomo-alpha.exe"
            )
        })
    })
}

pub(crate) fn core_owner(port: u16) -> Option<u32> {
    let owners = listeners(port);
    let pid = *owners.first()?;
    (owners.iter().all(|p| *p == pid) && owned(&owners)).then(|| pid.as_u32())
}

pub(super) fn foreign_listener(port: u16) -> bool {
    let owners = listeners(port);
    !owners.is_empty() && !owned(&owners)
}

// Probe only the known loopback port. A timeout, another listener or a
// failed SOCKS5 negotiation is NOT evidence that the proxy has stopped.
pub(super) fn probe(port: u16, online: bool) -> Probe {
    if port == 0 {
        return Probe::Unknown;
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let owners = listeners(port);
    if (online && !owned(&owners)) || (!online && !owners.is_empty()) {
        return Probe::Unknown;
    }
    // Windows retries a refused loopback connection for roughly two seconds.
    // A shorter timeout would never distinguish shutdown from a hung core.
    let timeout = if online {
        LIMIT
    } else {
        Duration::from_secs(4)
    };
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => return Probe::Refused,
        Ok(s) if online => s,
        _ => return Probe::Unknown,
    };
    let mut reply = [0u8; 2];
    let got = stream
        .set_read_timeout(Some(LIMIT))
        .and_then(|_| stream.set_write_timeout(Some(LIMIT)))
        .and_then(|_| stream.write_all(&[5, 1, 0]))
        .and_then(|_| stream.read_exact(&mut reply));
    if got.is_ok() && reply == [5, 0] && owners == listeners(port) {
        Probe::Verified
    } else {
        Probe::Unknown
    }
}

// Query the UI flags and set just the default connection flags. Do not edit
// the binary Connections key, proxy address, bypass list or VPN profiles.
fn lan_flags(set: Option<u32>) -> Result<u32> {
    let mut option = INTERNET_PER_CONN_OPTIONW {
        dwOption: if set.is_some() {
            INTERNET_PER_CONN_FLAGS
        } else {
            INTERNET_PER_CONN_FLAGS_UI
        },
        Value: INTERNET_PER_CONN_OPTIONW_0 {
            dwValue: set.unwrap_or_default(),
        },
    };
    let mut size = size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32;
    let mut list = INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size,
        dwOptionCount: 1,
        pOptions: &mut option,
        ..Default::default()
    };
    // SAFETY: one live DWORD option and a correctly sized list, with a null
    // connection for LAN. WinINet never returns a string for this option.
    unsafe {
        if set.is_some() {
            ensure!(
                InternetSetOptionW(
                    null(),
                    INTERNET_OPTION_PER_CONNECTION_OPTION,
                    (&list as *const INTERNET_PER_CONN_OPTION_LISTW).cast(),
                    size
                ) != 0,
                "系统代理更新失败"
            );
            InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
            InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
        } else {
            ensure!(
                InternetQueryOptionW(
                    null(),
                    INTERNET_OPTION_PER_CONNECTION_OPTION,
                    (&mut list as *mut INTERNET_PER_CONN_OPTION_LISTW).cast(),
                    &mut size
                ) != 0,
                "系统代理读取失败"
            );
        }
        Ok(option.Value.dwValue)
    }
}

fn paused(user: &RegKey) -> Result<bool> {
    let config: serde_json::Value = storage::load("AppProxy/compat.json")?;
    let Some(key) = config["pauseKey"].as_str() else {
        return Ok(false);
    };
    ensure!(
        !key.is_empty()
            && key.len() <= 64
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "未知的暂停标记"
    );
    match user
        .open_subkey(format!(r"Software\{key}"))
        .and_then(|k| k.get_value::<String, _>("PausedProxyVariables"))
    {
        Ok(names) => Ok(!names.is_empty()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn set_server(port: u16) -> Result<()> {
    let mut value: Vec<u16> = format!("127.0.0.1:{port}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut option = INTERNET_PER_CONN_OPTIONW {
        dwOption: INTERNET_PER_CONN_PROXY_SERVER,
        Value: INTERNET_PER_CONN_OPTIONW_0 {
            pszValue: value.as_mut_ptr(),
        },
    };
    let size = size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32;
    let list = INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size,
        dwOptionCount: 1,
        pOptions: &mut option,
        ..Default::default()
    };
    // SAFETY: only the LAN server option is present. The terminated UTF-16
    // buffer, option and list are live until WinINet returns.
    unsafe {
        ensure!(
            InternetSetOptionW(
                null(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                (&list as *const INTERNET_PER_CONN_OPTION_LISTW).cast(),
                size
            ) != 0,
            "无法切换 Windows 代理地址"
        );
        InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
        InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
    }
    Ok(())
}

pub(super) fn proxy_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn env_masks(env: &RegKey, port: u16) -> Result<(u8, u8)> {
    use winreg::types::ToRegValue;
    let url = proxy_url(port).to_reg_value();
    let mut active = 0;
    let mut suspended = 0;
    for (i, key) in KEYS.iter().enumerate() {
        match env.get_raw_value(key) {
            Ok(v) if v.vtype == REG_SZ && v.bytes == [0, 0] => suspended |= 1 << i,
            Ok(v) if v.vtype == REG_SZ && v.bytes == url.bytes => active |= 1 << i,
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok((active, suspended))
}

pub(super) struct User;

impl super::Desktop for User {
    fn settings(&self, port: u16) -> Result<Settings> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let mut s = Settings::default();
        if !paused(&user)? {
            if let Ok(env) = user.open_subkey("Environment") {
                (s.active.vars, s.suspended.vars) = env_masks(&env, port)?;
            }
        }
        let net = user.open_subkey(NET)?;
        let flags = lan_flags(None)?;
        // Leave PACs, per-protocol settings, machine policies and third-party
        // proxy managers alone. Only ever remember an exact IPv4 loopback match.
        if flags & PROXY_TYPE_AUTO_PROXY_URL != 0
            || !net
                .get_value::<String, _>("AutoConfigURL")
                .unwrap_or_default()
                .is_empty()
            || RegKey::predef(HKEY_LOCAL_MACHINE)
                .open_subkey(
                    r"Software\Policies\Microsoft\Windows\CurrentVersion\Internet Settings",
                )
                .and_then(|k| k.get_value::<u32, _>("ProxySettingsPerUser"))
                .is_ok_and(|v| v == 0)
        {
            s.managed_elsewhere = true;
            return Ok(s);
        }
        let matched =
            net.get_value::<String, _>("ProxyServer").ok() == Some(format!("127.0.0.1:{port}"));
        let on = flags & PROXY_TYPE_PROXY != 0;
        let enabled = net.get_value::<u32, _>("ProxyEnable").unwrap_or(0);
        if (on && !matched) || enabled != u32::from(on) {
            s.managed_elsewhere = true;
            return Ok(s);
        }
        if matched && matches!(flags, 1 | 3 | 9 | 11) {
            if on {
                s.active.lan = flags;
            } else {
                s.suspended.lan = flags | PROXY_TYPE_PROXY;
            }
        }
        Ok(s)
    }

    fn redirect(&self, from: u16, to: u16, fields: Fields) -> Result<()> {
        ensure!(from != to && from > 0 && to > 0, "本机端口无效");
        let user = RegKey::predef(HKEY_CURRENT_USER);
        if fields.lan != 0 {
            let now = self.settings(from)?;
            ensure!(
                !now.managed_elsewhere && (now.active.lan != 0 || now.suspended.lan != 0),
                "系统代理已被修改"
            );
            set_server(to)?;
        }
        if fields.vars != 0 {
            let env = user.open_subkey_with_flags("Environment", KEY_READ | KEY_SET_VALUE)?;
            let url = proxy_url(to);
            let change = (|| -> Result<()> {
                for (i, key) in KEYS.iter().enumerate() {
                    if fields.vars & (1 << i) != 0
                        && env_masks(&env, from)?.0 & (1 << i) != 0
                        && !paused(&user)?
                    {
                        env.set_value(key, &url)?;
                    }
                }
                Ok(())
            })();
            notify_environment();
            change?;
        }
        Ok(())
    }

    fn wants_proxy(&self) -> bool {
        storage::verge()
            .and_then(|d| storage::yaml(&d.join("verge.yaml")))
            .is_ok_and(|v| v["enable_system_proxy"] == true)
    }

    fn apply(&self, port: u16, fields: Fields, restore: bool) -> Result<()> {
        let now = self.settings(port)?;
        let eligible = if restore { now.suspended } else { now.active };
        ensure!(fields.common(eligible) == fields, "代理设置已变化");
        if fields.lan != 0 {
            let expected = if restore {
                fields.lan & !PROXY_TYPE_PROXY
            } else {
                fields.lan
            };
            ensure!(lan_flags(None)? == expected, "系统代理已变化");
            lan_flags(Some(expected ^ PROXY_TYPE_PROXY))?;
        }
        if fields.vars == 0 {
            return Ok(());
        }
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let env = user.open_subkey_with_flags("Environment", KEY_READ | KEY_SET_VALUE)?;
        let value = if restore {
            proxy_url(port)
        } else {
            String::new()
        };
        let change = (|| -> Result<()> {
            for (i, key) in KEYS.iter().enumerate() {
                if fields.vars & (1 << i) == 0 {
                    continue;
                }
                let (active, suspended) = env_masks(&env, port)?;
                let ready = if restore { suspended } else { active };
                if ready & (1 << i) != 0 && !paused(&user)? {
                    env.set_value(key, &value).context("代理变量更新失败")?;
                }
            }
            Ok(())
        })();
        notify_environment();
        change
    }
}

fn notify_environment() {
    // SAFETY: the NUL-terminated static string outlives all recipients. This
    // runs on the monitor thread, never under the engine/Guard lock.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            windows_sys::w!("Environment") as isize,
            SMTO_ABORTIFHUNG,
            150,
            null_mut(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct::Desktop;
    use std::net::TcpListener;

    #[test]
    fn closed_is_distinct_from_an_unrelated_listener() {
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = other.local_addr().unwrap().port();
        assert!(foreign_listener(port));
        assert_eq!(probe(port, true), Probe::Unknown);
        assert_eq!(probe(port, false), Probe::Unknown);
        drop(other);
        assert!(!foreign_listener(port));
        assert_eq!(probe(port, false), Probe::Refused);
    }

    #[test]
    #[ignore = "read-only diagnostics on a Windows installation with Clash running"]
    fn local_inspection() {
        let cfg = crate::verge::runtime().unwrap();
        let port = cfg["mixed-port"].as_u64().unwrap() as u16;
        assert_eq!(probe(port, true), Probe::Verified);
        let s = User.settings(port).unwrap();
        println!(
            "verified current port, LAN flags {}, matching vars {}, configured {}",
            s.active.lan,
            s.active.vars.count_ones(),
            User.wants_proxy()
        );
    }
}
