#[cfg(not(windows))]
use crate::rules::Policy;
#[cfg(not(windows))]
pub fn notify(p: &Policy, _linked: bool, _down: bool, _exit: bool) -> String {
    if p.protect {
        "平台尚未适配"
    } else {
        "已关闭"
    }
    .into()
}
#[cfg(windows)]
pub use win::*;
#[cfg(not(windows))]
pub fn version() -> Option<String> {
    None
}
#[cfg(windows)]
mod win {
    use crate::{
        broker::hidden,
        rules::{basename, Action, Policy},
    };
    use anyhow::{bail, ensure, Context, Result};
    use serde::{Deserialize, Serialize};
    use std::{
        ffi::OsString,
        ptr::{null, null_mut},
        sync::mpsc,
        time::Duration,
    };
    use windows_service::{
        define_windows_service,
        service::*,
        service_control_handler::{self, ServiceControlHandlerResult},
        service_dispatcher,
    };
    use windows_sys::Win32::{
        Foundation::{LocalFree, HANDLE},
        NetworkManagement::WindowsFilteringPlatform::*,
        Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, QueryDosDeviceW, VerQueryValueW,
            VS_FIXEDFILEINFO,
        },
        System::SystemInformation::GetTickCount64,
    };
    use winreg::{enums::*, RegKey};

    const KEY: &str = r"Software\Winarter\Guard";
    const SERVICE: &str = "WinarterGuard";
    #[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
    struct Request {
        apps: Vec<String>,
        down: bool,
    }
    fn now() -> u64 {
        unsafe { GetTickCount64() }
    }
    // Read the installed service image, not the application version or an
    // acknowledgement that could have been left behind by an old process.
    pub fn version() -> Option<String> {
        #[cfg(debug_assertions)]
        if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
            return None;
        }
        let key = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SYSTEM\CurrentControlSet\Services\WinarterGuard")
            .ok()?;
        let path = std::path::PathBuf::from(std::env::var_os("ProgramFiles")?)
            .join(r"WinarterGuard\WinarterGuard.exe");
        let image: String = key.get_value("ImagePath").ok()?;
        if !image
            .to_lowercase()
            .starts_with(&format!("\"{}\" --guard s-1-", path.display()).to_lowercase())
        {
            return Some("unknown".into());
        }
        Some(image_version(&path).unwrap_or_else(|| "unknown".into()))
    }
    fn image_version(path: &std::path::Path) -> Option<String> {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path and sub-block are NUL terminated. The query points
        // into the live version buffer, and its result size is checked.
        unsafe {
            let len = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
            if !(1..=4 * 1024 * 1024).contains(&len) {
                return None;
            }
            let mut data = vec![0u8; len as usize];
            if GetFileVersionInfoW(path.as_ptr(), 0, len, data.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let mut ptr = null_mut();
            let mut size = 0;
            if VerQueryValueW(
                data.as_ptr().cast(),
                wide("\\").as_ptr(),
                &mut ptr,
                &mut size,
            ) == 0
                || ptr.is_null()
                || (size as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
            {
                return None;
            }
            let v = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
            if v.dwSignature != 0xfeef04bd {
                return None;
            }
            Some(format!(
                "{}.{}.{}",
                v.dwProductVersionMS >> 16,
                v.dwProductVersionMS & 0xffff,
                v.dwProductVersionLS >> 16
            ))
        }
    }
    #[cfg(test)]
    #[test]
    fn reads_the_real_version_of_the_installed_format() {
        // Cargo's test executable may lack the application version resource.
        assert!(image_version(std::path::Path::new("missing-winarter-guard.exe")).is_none());
        let known = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\kernel32.dll");
        assert_eq!(image_version(&known).unwrap().split('.').count(), 3);
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn protected_apps(p: &Policy) -> (Vec<String>, usize) {
        let mut seen = std::collections::HashSet::new();
        let mut apps = Vec::new();
        let mut missing = 0;
        for r in p
            .rules
            .iter()
            .filter(|r| !r.disabled && r.domain.is_empty())
        {
            let value = r.app.to_lowercase();
            if seen.contains(basename(&value)) || !seen.insert(value.clone()) {
                continue;
            }
            if !matches!(r.action, Action::Proxy | Action::Named | Action::Block) {
                continue;
            }
            if valid_path(&value) {
                apps.push(value)
            } else {
                missing += 1
            }
        }
        apps.sort();
        (apps, missing)
    }

    pub fn notify(p: &Policy, linked: bool, down: bool, exit: bool) -> String {
        #[cfg(debug_assertions)]
        if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
            return "测试隔离".into();
        }
        let enabled = p.protect && linked && !exit;
        let status = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(KEY);
        if status.is_err() {
            return if !p.protect || exit {
                "已关闭"
            } else {
                "未安装保护服务"
            }
            .into();
        }
        let (apps, missing) = if enabled {
            protected_apps(p)
        } else {
            (vec![], 0)
        };
        let result = (|| -> Result<String> {
            let status = status?;
            let (mine, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY)?;
            let data = serde_json::to_string(&Request {
                apps: apps.clone(),
                down: enabled && down,
            })?;
            if mine.get_value::<String, _>("Policy").ok().as_ref() != Some(&data) {
                mine.set_value("Policy", &data)?
            }
            mine.set_value("Heartbeat", &now())?;
            if !enabled {
                return Ok(if exit || !p.protect {
                    "已关闭"
                } else {
                    "等待接入"
                }
                .into());
            }
            let heartbeat: u64 = status.get_value("Seen")?;
            let message: String = status.get_value("Status")?;
            if now().abs_diff(heartbeat) > 5500 {
                return Ok("服务未响应".into());
            }
            if missing > 0 {
                return Ok(format!("{message} · {missing} 条需完整路径"));
            }
            Ok(message)
        })();
        result.unwrap_or_else(|_| "保护未确认".into())
    }
    fn valid_path(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() > 6
            && b.len() < 1024
            && b[0].is_ascii_alphabetic()
            && b[1..3] == *b":\\"
            && !s[3..].contains([':', '/', '*', '?', '\0'])
            && !s.contains("..")
            && s.to_lowercase().ends_with(".exe")
            && !matches!(
                basename(s).to_ascii_lowercase().as_str(),
                "winarter.exe"
                    | "winarterguard.exe"
                    | "verge-mihomo.exe"
                    | "verge-mihomo-alpha.exe"
                    | "clash-verge.exe"
            )
    }
    #[cfg(test)]
    #[test]
    fn process_guard_respects_first_match_and_ignores_site_only_filters() {
        let p: Policy = serde_json::from_value(serde_json::json!({"manual":true, "rules":[
            {"id":"1","app":"browser.exe","domain":"","action":"direct"},
            {"id":"2","app":r"C:\Demo\Browser.exe","domain":"","action":"proxy"},
            {"id":"3","app":r"C:\Demo\Other.exe","domain":"example.org","action":"proxy"},
            {"id":"4","app":r"C:\Demo\Only.exe","domain":"","action":"proxy"},
            {"id":"5","app":"by-name.exe","domain":"","action":"proxy"}
        ]}))
        .unwrap();
        assert_eq!(protected_apps(&p), (vec![r"c:\demo\only.exe".into()], 1));
        for app in [
            r"\\remote\bad.exe",
            r"C:\..\bad.exe",
            r"C:\Apps\winarter.exe",
            "child.exe",
        ] {
            assert!(!valid_path(app));
        }
    }
    fn checked(code: u32) -> Result<()> {
        ensure!(code == 0, "WFP {code:#x}");
        Ok(())
    }
    // Resolve only a local drive letter. The privileged process never opens a user-supplied path.
    fn device_path(path: &str) -> Result<Vec<u16>> {
        ensure!(valid_path(path), "应用路径不合法");
        let mut buf = [0u16; 1024];
        let n = unsafe { QueryDosDeviceW(wide(&path[..2]).as_ptr(), buf.as_mut_ptr(), 1024) };
        ensure!(n != 0, "未找到卷");
        let end = buf.iter().position(|c| *c == 0).context("卷名无效")?;
        let prefix = String::from_utf16(&buf[..end])?;
        ensure!(
            prefix.starts_with(r"\Device\HarddiskVolume"),
            "只支持本地卷"
        );
        Ok(wide(&format!("{prefix}{}", &path[2..]).to_lowercase()))
    }
    struct Session(HANDLE);
    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                FwpmEngineClose0(self.0);
            }
        }
    }
    struct Descriptor(*mut std::ffi::c_void);
    impl Drop for Descriptor {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
    impl Session {
        fn block(apps: &[String], sid: &str) -> Result<Self> {
            ensure!(apps.len() <= 512, "保护应用过多");
            let mut handle = null_mut();
            let sess = FWPM_SESSION0 {
                flags: FWPM_SESSION_FLAG_DYNAMIC,
                ..Default::default()
            };
            // Dynamic filters are owned by this handle. Closing it on stop or on error removes them.
            unsafe { checked(FwpmEngineOpen0(null(), 10, null(), &sess, &mut handle))? }
            let session = Session(handle);
            let mut raw = null_mut();
            let mut size = 0;
            let sddl = wide(&format!("D:(A;;0x1;;;{sid})"));
            ensure!(
                unsafe {
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        sddl.as_ptr(),
                        1,
                        &mut raw,
                        &mut size,
                    )
                } != 0,
                "SID 无效"
            );
            let _owner = Descriptor(raw);
            let mut sd = FWP_BYTE_BLOB {
                data: raw.cast(),
                size,
            };
            let mut label = wide("Winarter Guard");
            unsafe { checked(FwpmTransactionBegin0(handle, 0))? }
            for path in apps {
                let mut nt = device_path(path)?;
                let mut app = FWP_BYTE_BLOB {
                    data: nt.as_mut_ptr().cast(),
                    size: (nt.len() * 2) as u32,
                };
                let mut conditions = [
                    FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_ALE_APP_ID,
                        matchType: FWP_MATCH_EQUAL,
                        conditionValue: FWP_CONDITION_VALUE0 {
                            r#type: FWP_BYTE_BLOB_TYPE,
                            Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: &mut app },
                        },
                    },
                    FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_ALE_USER_ID,
                        matchType: FWP_MATCH_EQUAL,
                        conditionValue: FWP_CONDITION_VALUE0 {
                            r#type: FWP_SECURITY_DESCRIPTOR_TYPE,
                            Anonymous: FWP_CONDITION_VALUE0_0 { sd: &mut sd },
                        },
                    },
                    FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_FLAGS,
                        matchType: FWP_MATCH_FLAGS_NONE_SET,
                        conditionValue: FWP_CONDITION_VALUE0 {
                            r#type: FWP_UINT32,
                            Anonymous: FWP_CONDITION_VALUE0_0 {
                                uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                            },
                        },
                    },
                ];
                for layer in [
                    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                ] {
                    let filter = FWPM_FILTER0 {
                        displayData: FWPM_DISPLAY_DATA0 {
                            name: label.as_mut_ptr(),
                            description: null_mut(),
                        },
                        layerKey: layer,
                        subLayerKey: FWPM_SUBLAYER_UNIVERSAL,
                        numFilterConditions: 3,
                        filterCondition: conditions.as_mut_ptr(),
                        action: FWPM_ACTION0 {
                            r#type: FWP_ACTION_BLOCK,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    // WFP copies the condition blobs synchronously while the vectors are live.
                    unsafe { checked(FwpmFilterAdd0(handle, &filter, null_mut(), null_mut()))? }
                }
            }
            unsafe { checked(FwpmTransactionCommit0(handle))? }
            Ok(session)
        }
    }
    define_windows_service!(entry, main_service);
    pub fn dispatch() -> Result<()> {
        service_dispatcher::start(SERVICE, entry)?;
        Ok(())
    }
    fn main_service(_: Vec<OsString>) {
        let _ = run();
    }
    fn run() -> Result<()> {
        let sid = std::env::args().nth(2).context("缺少用户")?;
        ensure!(
            sid.starts_with("S-1-") && sid[4..].chars().all(|c| c.is_ascii_digit() || c == '-'),
            "SID 无效"
        );
        let (tx, rx) = mpsc::channel();
        let h = service_control_handler::register(SERVICE, move |event| match event {
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            ServiceControl::Stop => {
                let _ = tx.send(());
                ServiceControlHandlerResult::NoError
            }
            _ => ServiceControlHandlerResult::NotImplemented,
        })?;
        let status = |state| ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP
            } else {
                ServiceControlAccept::empty()
            },
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        };
        let (ack, _) = RegKey::predef(HKEY_LOCAL_MACHINE).create_subkey(KEY)?;
        h.set_service_status(status(ServiceState::Running))?;
        let mut session = None;
        let mut active = vec![];
        loop {
            let read = (|| -> Result<Request> {
                let key = RegKey::predef(HKEY_USERS).open_subkey(format!(r"{sid}\{KEY}"))?;
                let seen: u64 = key.get_value("Heartbeat")?;
                ensure!(now().abs_diff(seen) < 10000, "后台心跳过期");
                let policy: String = key.get_value("Policy")?;
                ensure!(policy.len() < 524288, "请求过大");
                Ok(serde_json::from_str(&policy)?)
            })();
            let mut state = "服务待命".to_string();
            let desired = match read {
                Ok(req) if req.down => req.apps,
                Ok(req) => {
                    state = format!("保护待命 · {} 个应用", req.apps.len());
                    vec![]
                }
                Err(_) => vec![],
            };
            if desired != active {
                if desired.is_empty() {
                    session = None;
                    active.clear()
                } else {
                    match Session::block(&desired, &sid) {
                        Ok(next) => {
                            session = Some(next);
                            active = desired
                        }
                        Err(e) => state = format!("保护未生效 · {e}"),
                    }
                }
            }
            if session.is_some() && !state.contains("未生效") {
                state = format!("已阻断 {} 个应用", active.len())
            }
            if ack.get_value::<String, _>("Status").ok() != Some(state.clone()) {
                ack.set_value("Status", &state)?
            }
            ack.set_value("Seen", &now())?;
            if rx.recv_timeout(Duration::from_millis(700)).is_ok() {
                break;
            }
        }
        drop(session);
        ack.set_value("Status", &"服务已停止")?;
        h.set_service_status(status(ServiceState::Stopped))?;
        Ok(())
    }
    /// Only this executable is eligible as the service image. Never take a
    /// file path or a command from the frontend, service registry, or CLI.
    pub fn sync(elevated: Option<(&str, &str)>) -> Result<()> {
        #[cfg(debug_assertions)]
        ensure!(
            std::env::var_os("WINARTER_TEST_ROOT").is_none(),
            "测试环境不更新服务"
        );
        if elevated.is_none() && version().is_none() {
            return Ok(());
        }
        let (owner, digest) = elevated.unwrap_or_default();
        if elevated.is_some() {
            ensure!(
                owner.starts_with("S-1-")
                    && owner[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    && digest.len() == 64
                    && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "无效的服务升级请求"
            );
        }
        let script = format!(
            "$ErrorActionPreference='Stop'\n& {{\n{}\n}} -Source $env:WINARTER_GUARD_SOURCE -Version $env:WINARTER_GUARD_VERSION -Owner $env:WINARTER_GUARD_OWNER -ExpectedHash $env:WINARTER_GUARD_HASH {}",
            include_str!("../../scripts/update-guard.ps1"),
            if elevated.is_some() { "-Required" } else { "-Prompt" }
        );
        let output = hidden(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
            .current_dir(r"C:\Windows\System32")
            .env("WINARTER_GUARD_SOURCE", std::env::current_exe()?)
            .env("WINARTER_GUARD_VERSION", env!("CARGO_PKG_VERSION"))
            .env("WINARTER_GUARD_OWNER", owner)
            .env("WINARTER_GUARD_HASH", digest)
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()?;
        ensure!(
            output.status.success(),
            "保护服务未同步。请检查管理员授权、服务归属或当前拦截状态，稍后重试。"
        );
        Ok(())
    }
    pub fn setup(remove: bool) -> Result<()> {
        #[cfg(debug_assertions)]
        ensure!(
            std::env::var_os("WINARTER_TEST_ROOT").is_none(),
            "测试环境不安装服务"
        );
        use base64::Engine;
        let command = if remove {
            include_str!("../../scripts/remove-guard.ps1")
        } else {
            include_str!("../../scripts/install-guard.ps1")
        };
        let src = std::env::current_exe()?
            .to_string_lossy()
            .replace('\'', "''");
        let full = format!(
            "$ErrorActionPreference='Stop';$source='{src}';$owner='__CLIENT_SID__';\n{command}"
        );
        // The elevated command is fixed. Pass the original account SID even if UAC uses a different admin.
        let script = format!(
            r#"$ErrorActionPreference='Stop'
 $raw=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))
 $raw=$raw.Replace('__CLIENT_SID__',[Security.Principal.WindowsIdentity]::GetCurrent().User.Value)
 $encoded=[Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($raw))
 $p=Start-Process -FilePath "$PSHOME\powershell.exe" -WindowStyle Hidden -Verb RunAs -Wait -PassThru -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand',$encoded)
 exit $p.ExitCode"#,
            base64::engine::general_purpose::STANDARD.encode(full)
        );
        let output = hidden(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()?;
        if !output.status.success() {
            bail!("未完成管理员授权或服务操作失败，请检查 Windows 服务 WinarterGuard")
        }
        Ok(())
    }
}
