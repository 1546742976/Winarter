#[cfg(not(windows))]
use crate::rules::Policy;
#[cfg(not(windows))]
pub fn notify(p: &Policy, _linked: bool, _down: bool, _exit: bool, _revision: u64) -> String {
    if p.protect {
        "平台尚未适配"
    } else {
        "已关闭"
    }
    .into()
}
#[cfg(not(windows))]
pub fn check_upgrade() -> anyhow::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn confirm_upgrade() -> anyhow::Result<()> {
    Ok(())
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
        broker::windows_powershell,
        rules::{basename, Action, Policy},
    };
    use anyhow::{bail, ensure, Context, Result};
    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};
    use std::{
        collections::{HashMap, HashSet},
        ffi::OsString,
        ptr::{null, null_mut},
        sync::{mpsc, OnceLock},
        time::Duration,
    };
    use windows_service::{
        define_windows_service,
        service::*,
        service_control_handler::{self, ServiceControlHandlerResult},
        service_dispatcher,
        service_manager::{ServiceManager, ServiceManagerAccess},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, HANDLE},
        NetworkManagement::WindowsFilteringPlatform::*,
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, QueryDosDeviceW, VerQueryValueW,
            VS_FIXEDFILEINFO,
        },
        System::{
            SystemInformation::GetTickCount64,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    use winreg::{enums::*, RegKey};

    const KEY: &str = r"Software\Winarter\Guard";
    const SERVICE: &str = "WinarterGuard";
    const REGISTRATION: &str = r"SYSTEM\CurrentControlSet\Services\WinarterGuard";
    const MAX_APPS: usize = 512;
    const MAX_BYTES: usize = 524_288;
    const FRESH_MS: u64 = 5500;
    const EXPIRES_MS: u64 = 10_000;
    #[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
    struct Request {
        apps: Vec<String>,
        down: bool,
        // Legacy workers publish only apps and down. A worker-specific key
        // also prevents a restarted worker accepting a prior confirmation.
        #[serde(default)]
        revision: u64,
        #[serde(default)]
        instance: String,
    }
    #[derive(Serialize, Deserialize, Default)]
    struct Receipt {
        owner: String,
        revision: u64,
        digest: String,
        seen: u64,
        eligible: usize,
        blocked: usize,
        idle: bool,
        message: String,
        #[serde(default)]
        upgrade: String,
    }
    #[derive(Deserialize)]
    struct UpgradeTicket {
        nonce: String,
        seen: u64,
    }
    fn upgrade_ticket(key: &RegKey) -> Result<Option<UpgradeTicket>> {
        let raw: String = match key.get_value("UpgradeTicket") {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let ticket: UpgradeTicket = serde_json::from_str(&raw)?;
        Ok((now().abs_diff(ticket.seen) <= 30_000 && !ticket.nonce.is_empty()).then_some(ticket))
    }
    // Do the final ownership and policy check inside the service, immediately
    // before accepting the updater's stop. Normal explicit service management
    // does not create an upgrade ticket.
    fn may_stop(sid: &str) -> Result<bool> {
        let key = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(KEY)?;
        let Some(ticket) = upgrade_ticket(&key)? else {
            return Ok(true);
        };
        let raw: String = key.get_value("Receipt")?;
        let ack: Receipt = serde_json::from_str(&raw)?;
        Ok(ack.upgrade == ticket.nonce
            && now().abs_diff(ack.seen) <= FRESH_MS
            && idle_for_upgrade(sid, read_policy(sid)?.as_ref(), Some(&ack), ""))
    }
    fn digest(data: &str) -> String {
        Sha256::digest(data.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
    impl Receipt {
        fn matches(&self, sid: &str, revision: u64, policy: &str, clock: u64) -> bool {
            self.owner == sid
                && self.revision == revision
                && clock.abs_diff(self.seen) <= FRESH_MS
                && self.digest == digest(policy)
        }
    }
    fn current_sid() -> Result<&'static str> {
        static SID: OnceLock<String> = OnceLock::new();
        if let Some(sid) = SID.get() {
            return Ok(sid);
        }
        // SAFETY: TOKEN_USER and its SID live in this aligned allocation.
        // The process token and the system-allocated string are each freed once.
        unsafe {
            let mut token = null_mut();
            ensure!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0,
                "无法读取账户"
            );
            let mut data = [0usize; 128];
            let mut len = 0;
            let ok = GetTokenInformation(
                token,
                TokenUser,
                data.as_mut_ptr().cast(),
                size_of_val(&data) as u32,
                &mut len,
            );
            CloseHandle(token);
            ensure!(
                ok != 0 && len as usize >= size_of::<TOKEN_USER>(),
                "无法读取账户标识"
            );
            let sid = (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let mut text = null_mut();
            ensure!(
                ConvertSidToStringSidW(sid, &mut text) != 0,
                "无法转换账户标识"
            );
            let _owned = Descriptor(text.cast());
            let mut n = 0;
            while *text.add(n) != 0 {
                n += 1;
            }
            let value = String::from_utf16(std::slice::from_raw_parts(text, n))?;
            Ok(SID.get_or_init(|| value))
        }
    }
    fn registered_owner(key: &RegKey) -> Result<String> {
        let image: String = key.get_value("ImagePath")?;
        let (_, sid) = image
            .rsplit_once(" --guard ")
            .context("保护服务注册信息异常")?;
        ensure!(
            sid.starts_with("S-1-") && sid[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-'),
            "保护服务所属账户无效"
        );
        Ok(sid.to_owned())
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
            .open_subkey(REGISTRATION)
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

    #[derive(Default, Debug)]
    struct Gaps {
        volume: usize,
        capacity: usize,
        bytes: usize,
    }
    fn bounded_request(
        mut apps: Vec<String>,
        previous: &[String],
        down: bool,
        revision: u64,
        mut volume_ok: impl FnMut(&str) -> bool,
    ) -> Result<(String, Gaps)> {
        static INSTANCE: OnceLock<String> = OnceLock::new();
        let mut req = Request {
            apps: vec![],
            down,
            revision,
            instance: INSTANCE
                .get_or_init(|| uuid::Uuid::new_v4().to_string())
                .clone(),
        };
        let mut bytes = serde_json::to_vec(&req)?.len();
        let mut gaps = Gaps::default();
        // Keep still-requested, already covered paths ahead of new ones.
        let prior: HashSet<_> = previous.iter().collect();
        apps.sort_by_key(|path| !prior.contains(path));
        let mut volumes = HashMap::new();
        for path in apps {
            if !*volumes
                .entry(path.as_bytes()[0])
                .or_insert_with(|| volume_ok(&path))
            {
                gaps.volume += 1;
                continue;
            }
            if req.apps.len() == MAX_APPS {
                gaps.capacity += 1;
                continue;
            }
            // Include JSON escaping, UTF-8, delimiters and the request header.
            let extra = serde_json::to_vec(&path)?.len() + usize::from(!req.apps.is_empty());
            if bytes + extra >= MAX_BYTES {
                gaps.bytes += 1;
                continue;
            }
            bytes += extra;
            req.apps.push(path);
        }
        let data = serde_json::to_string(&req)?;
        ensure!(data.len() < MAX_BYTES, "保护请求过大");
        Ok((data, gaps))
    }
    pub fn notify(p: &Policy, linked: bool, down: bool, exit: bool, revision: u64) -> String {
        #[cfg(debug_assertions)]
        if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
            return "测试隔离".into();
        }
        let enabled = p.protect && linked && !exit;
        let service = match RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(REGISTRATION) {
            Ok(key) => key,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return if !p.protect || exit {
                    "已关闭"
                } else {
                    "未安装保护服务"
                }
                .into();
            }
            Err(_) => return "无法确认保护服务".into(),
        };
        let (apps, missing) = if enabled {
            protected_apps(p)
        } else {
            (vec![], 0)
        };
        let result = (|| -> Result<String> {
            let sid = current_sid()?;
            if registered_owner(&service)? != sid {
                return Ok("保护服务属于其他账户，本账户未受保护".into());
            }
            let (mine, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY)?;
            let prior: Option<String> = mine.get_value("Policy").ok();
            let old = prior
                .as_deref()
                .filter(|s| s.len() < MAX_BYTES)
                .and_then(|s| serde_json::from_str::<Request>(s).ok())
                .unwrap_or_default();
            let (data, gaps) =
                bounded_request(apps, &old.apps, enabled && down, revision, |path| {
                    device_path(path).is_ok()
                })?;
            if prior.as_ref() != Some(&data) {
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
            let status = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(KEY)?;
            let mut message = match status.get_value::<String, _>("Receipt") {
                Ok(raw) => {
                    let ack: Receipt = serde_json::from_str(&raw)?;
                    if ack.owner != sid {
                        "保护服务账户未匹配".to_owned()
                    } else if now().abs_diff(ack.seen) > FRESH_MS {
                        "服务未响应".to_owned()
                    } else if !ack.matches(sid, revision, &data, now()) {
                        "等待确认当前保护规则".to_owned()
                    } else {
                        ack.message
                    }
                }
                Err(_) => "等待保护服务确认，请检查服务版本".to_owned(),
            };
            for (count, reason) in [
                (missing, "需完整路径"),
                (gaps.volume, "所在卷不可用"),
                (gaps.capacity, "超出 512 个应用上限"),
                (gaps.bytes, "超出请求大小上限"),
            ] {
                if count > 0 {
                    message.push_str(&format!(" · {count} 条{reason}"));
                }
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
    #[test]
    fn guard_capacity_preserves_previous_targets_and_bounds_escaped_bytes() -> Result<()> {
        let mut apps: Vec<_> = (0..MAX_APPS)
            .map(|n| format!(r"c:\tools\{n}.exe"))
            .collect();
        let (data, gaps) = bounded_request(apps.clone(), &[], true, 7, |_| true)?;
        let before: Request = serde_json::from_str(&data)?;
        assert_eq!(before.apps.len(), 512);
        assert_eq!(gaps.capacity, 0);
        apps.insert(0, r"c:\tools\extra.exe".into());
        let (data, gaps) = bounded_request(apps, &before.apps, true, 8, |_| true)?;
        assert_eq!(serde_json::from_str::<Request>(&data)?.apps, before.apps);
        assert_eq!(gaps.capacity, 1);
        let long: Vec<_> = (0..MAX_APPS)
            .map(|n| format!(r"c:\{}\{n}.exe", "x\\".repeat(497)))
            .collect();
        let (data, gaps) = bounded_request(long, &[], false, 9, |_| true)?;
        assert!(gaps.bytes > 0 && data.len() < MAX_BYTES);
        Ok(())
    }
    #[test]
    fn guard_unavailable_drive_never_disables_an_independent_target() -> Result<()> {
        let apps = vec![r"x:\lost\game.exe".into(), r"c:\tools\browser.exe".into()];
        let (data, gaps) = bounded_request(apps.clone(), &[], false, 1, |s| s.starts_with("c:"))?;
        assert_eq!(gaps.volume, 1);
        assert_eq!(serde_json::from_str::<Request>(&data)?.apps, &apps[1..]);
        let (targets, skipped) = resolve_targets(&apps, |path| {
            ensure!(path.starts_with("c:"), "unmounted");
            Ok(wide(path))
        });
        assert_eq!(targets, [wide(&apps[1])]);
        assert_eq!(skipped, 1);
        Ok(())
    }
    #[test]
    fn guard_receipt_binds_account_revision_exact_request_and_age() {
        let ack = Receipt {
            owner: "S-1-5-1".into(),
            revision: 2,
            seen: 7_000,
            digest: digest("original"),
            ..Default::default()
        };
        assert!(ack.matches("S-1-5-1", 2, "original", 7_200));
        assert!(!ack.matches("S-1-5-2", 2, "original", 7_200));
        assert!(!ack.matches("S-1-5-1", 3, "original", 7_200));
        assert!(!ack.matches("S-1-5-1", 2, "changed", 7_200));
        assert!(!ack.matches("S-1-5-1", 2, "original", 15_000));
    }
    #[test]
    fn guard_update_requires_confirmed_idle_in_both_protocols() {
        let sid = "S-1-5-1";
        let legacy = "保护待命 · 1 个应用";
        let mut policy = (
            Request {
                apps: vec![r"c:\demo.exe".into()],
                ..Default::default()
            },
            "ok".into(),
        );
        assert!(idle_for_upgrade(sid, Some(&policy), None, legacy));
        for state in ["已阻断 1 个应用", "未确认", "", "保护未生效"] {
            assert!(!idle_for_upgrade(sid, Some(&policy), None, state));
        }
        let mut ack = Receipt {
            owner: sid.into(),
            digest: "ok".into(),
            idle: true,
            ..Default::default()
        };
        assert!(idle_for_upgrade(sid, Some(&policy), Some(&ack), ""));
        assert!(!idle_for_upgrade("S-1-5-2", Some(&policy), Some(&ack), ""));
        ack.blocked = 1;
        assert!(!idle_for_upgrade(sid, Some(&policy), Some(&ack), legacy));
        ack.blocked = 0;
        policy.0.down = true;
        assert!(!idle_for_upgrade(sid, Some(&policy), Some(&ack), legacy));
        assert!(!idle_for_upgrade(sid, Some(&policy), None, legacy));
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
        fn block(apps: &[Vec<u16>], sid: &str) -> Result<Self> {
            ensure!(apps.len() <= MAX_APPS, "保护应用过多");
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
                let mut nt = path.clone();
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
    fn read_policy(sid: &str) -> Result<Option<(Request, String)>> {
        let key = match RegKey::predef(HKEY_USERS).open_subkey(format!(r"{sid}\{KEY}")) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let seen: u64 = match key.get_value("Heartbeat") {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if now().abs_diff(seen) >= EXPIRES_MS {
            return Ok(None);
        }
        let policy: String = key.get_value("Policy")?;
        ensure!(policy.len() < MAX_BYTES, "请求过大");
        Ok(Some((serde_json::from_str(&policy)?, digest(&policy))))
    }
    fn resolve_targets(
        paths: &[String],
        mut resolve: impl FnMut(&str) -> Result<Vec<u16>>,
    ) -> (Vec<Vec<u16>>, usize) {
        let mut targets = vec![];
        for path in paths {
            if targets.len() == MAX_APPS {
                break;
            }
            if let Ok(nt) = resolve(path) {
                targets.push(nt);
            }
        }
        let skipped = paths.len() - targets.len();
        (targets, skipped)
    }
    fn publish(key: &RegKey, receipt: &Receipt) -> Result<()> {
        // One atomic value binds the status to its owner, exact request and
        // timestamp. Seen/Status are retained for legacy installations only.
        key.set_value("Receipt", &serde_json::to_string(receipt)?)?;
        if key.get_value::<String, _>("Status").ok().as_ref() != Some(&receipt.message) {
            key.set_value("Status", &receipt.message)?;
        }
        key.set_value("Seen", &receipt.seen)?;
        Ok(())
    }
    fn run() -> Result<()> {
        let sid = std::env::args().nth(2).context("缺少用户")?;
        ensure!(
            sid.starts_with("S-1-") && sid[4..].chars().all(|c| c.is_ascii_digit() || c == '-'),
            "SID 无效"
        );
        let (tx, rx) = mpsc::channel();
        let owner = sid.clone();
        let h = service_control_handler::register(SERVICE, move |event| match event {
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            ServiceControl::Stop => {
                if !may_stop(&owner).unwrap_or(false) {
                    return ServiceControlHandlerResult::Other(1061); // ERROR_SERVICE_CANNOT_ACCEPT_CTRL
                }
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
            let mut receipt = Receipt {
                owner: sid.clone(),
                ..Default::default()
            };
            match read_policy(&sid) {
                Ok(None) => {
                    session = None;
                    active.clear();
                    receipt.message = "服务待命".into();
                    receipt.idle = true;
                }
                Ok(Some((req, stamp))) => {
                    receipt.revision = req.revision;
                    receipt.digest = stamp;
                    // Resolve each volume in the service account before an
                    // outage as well. One missing disk must not disable others.
                    let (targets, skipped) = resolve_targets(&req.apps, device_path);
                    receipt.eligible = targets.len();
                    receipt.idle = !req.down || req.apps.is_empty();
                    if receipt.idle {
                        session = None;
                        active.clear();
                        receipt.message = format!("保护待命 · {} 个应用", targets.len());
                    } else {
                        if targets.is_empty() {
                            receipt.message = "保护目标不可用".into();
                        } else if targets != active {
                            // Build the replacement before dropping the old
                            // session. An unsuccessful WFP transaction leaves
                            // every previous filter in place.
                            match Session::block(&targets, &sid) {
                                Ok(next) => {
                                    session = Some(next);
                                    active = targets;
                                }
                                Err(e) => receipt.message = format!("保护更新失败 · {e}"),
                            }
                        }
                        if receipt.message.is_empty() {
                            receipt.message = format!("已阻断 {} 个应用", active.len());
                        } else {
                            receipt
                                .message
                                .push_str(&format!(" · 保留原有 {} 个应用", active.len()));
                        }
                    }
                    if skipped != 0 {
                        receipt
                            .message
                            .push_str(&format!(" · {skipped} 个路径或卷不可用或超出上限"));
                    }
                }
                Err(_) => {
                    receipt.message = format!("保护请求异常 · 保留原有 {} 个应用", active.len());
                }
            }
            receipt.blocked = active.len();
            receipt.seen = now();
            if receipt.idle && receipt.blocked == 0 {
                if let Ok(Some(ticket)) = upgrade_ticket(&ack) {
                    receipt.upgrade = ticket.nonce;
                }
            }
            publish(&ack, &receipt)?;
            if rx.recv_timeout(Duration::from_millis(700)).is_ok() {
                break;
            }
        }
        drop(session);
        publish(
            &ack,
            &Receipt {
                owner: sid,
                seen: now(),
                message: "服务已停止".into(),
                ..Default::default()
            },
        )?;
        h.set_service_status(status(ServiceState::Stopped))?;
        Ok(())
    }
    fn idle_for_upgrade(
        sid: &str,
        policy: Option<&(Request, String)>,
        receipt: Option<&Receipt>,
        legacy_status: &str,
    ) -> bool {
        if policy.is_some_and(|(r, _)| r.down && !r.apps.is_empty()) {
            return false;
        }
        if let Some(ack) = receipt {
            return ack.owner == sid
                && ack.idle
                && ack.blocked == 0
                && match policy {
                    Some((request, hash)) => {
                        ack.revision == request.revision && ack.digest == *hash
                    }
                    None => ack.digest.is_empty(),
                };
        }
        // Through 0.1.11 Guard only published these two idle messages.
        // An unknown message must never count as permission to clear filters.
        legacy_status == "服务待命" || legacy_status.starts_with("保护待命 · ")
    }
    fn check_idle(after: Option<u64>) -> Result<()> {
        #[cfg(debug_assertions)]
        if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
            return Ok(());
        }
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let registration = match machine.open_subkey(REGISTRATION) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let sid = current_sid()?;
        ensure!(
            registered_owner(&registration)? == sid,
            "请在安装保护服务的账户升级"
        );
        let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
        let service = scm.open_service(SERVICE, ServiceAccess::QUERY_STATUS)?;
        match service.query_status()?.current_state {
            ServiceState::Stopped => return Ok(()),
            ServiceState::Running => (),
            _ => bail!("保护服务状态正在变化"),
        }
        let status = machine.open_subkey(KEY)?;
        let receipt: Option<Receipt> = match status.get_value::<String, _>("Receipt") {
            Ok(raw) => Some(serde_json::from_str(&raw)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let seen = match receipt.as_ref() {
            Some(r) => r.seen,
            None => status.get_value("Seen")?,
        };
        ensure!(
            now().abs_diff(seen) <= FRESH_MS && after.is_none_or(|t| seen > t),
            "保护服务未确认升级"
        );
        let legacy = if receipt.is_none() {
            status.get_value("Status")?
        } else {
            String::new()
        };
        ensure!(
            idle_for_upgrade(sid, read_policy(sid)?.as_ref(), receipt.as_ref(), &legacy),
            "保护服务正在拦截或尚未确认当前规则，请稍后重试"
        );
        Ok(())
    }
    pub fn check_upgrade() -> Result<()> {
        check_idle(None)
    }
    pub fn confirm_upgrade() -> Result<()> {
        let stopped = now();
        loop {
            let check = check_idle(Some(stopped));
            if check.is_ok() || now().saturating_sub(stopped) >= 3_500 {
                return check;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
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
        let output = windows_powershell()?
            .env("WINARTER_GUARD_SOURCE", std::env::current_exe()?)
            .env("WINARTER_GUARD_VERSION", env!("CARGO_PKG_VERSION"))
            .env("WINARTER_GUARD_OWNER", owner)
            .env("WINARTER_GUARD_HASH", digest)
            .args(["-Command", &script])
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
        let output = windows_powershell()?.args(["-Command", &script]).output()?;
        if !output.status.success() {
            bail!("未完成管理员授权或服务操作失败，请检查 Windows 服务 WinarterGuard")
        }
        Ok(())
    }
}
