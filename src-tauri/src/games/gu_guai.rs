//! Read only the current acceleration result, not user settings, account
//! details, node addresses, or the game history. A cached port by itself
//! never proves that a game is currently accelerated.
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Session {
    pub title: String,
    pub tcp: Option<u16>,
    pub udp: Option<u16>,
}

fn title(s: &str) -> Option<String> {
    let title = s.split(['<', '＜']).next()?.trim();
    if title.is_empty() || title.chars().count() > 60 || title.chars().any(char::is_control) {
        return None;
    }
    Some(title.to_lowercase().replace([' ', '™', '®'], ""))
}

fn parse(log: &str, config: &str) -> Option<Session> {
    let mut candidate = None;
    let mut connected = false;
    for raw in log.lines() {
        let line = raw.split_once("] ").map(|(_, s)| s).unwrap_or(raw).trim();
        if [
            "停止加速",
            "加速停止",
            "加速结束",
            "结束加速",
            "加速失败",
            "取消加速",
            "断开加速",
            "加速已停止",
            "加速已结束",
            "已停止加速",
            "退出加速",
            "重新加速",
            "加速服务连接失败",
            "加速服务断开",
            "加速中断",
            "开始加速......",
        ]
        .iter()
        .any(|x| line.starts_with(x))
        {
            candidate = None;
            connected = false;
        } else if let Some(s) = line
            .strip_prefix("加速游戏：")
            .or_else(|| line.strip_prefix("加速游戏:"))
        {
            candidate = title(s);
            connected = false;
        } else if line == "加速成功" || line == "加速成功！" {
            connected = candidate.is_some();
        }
    }
    if !connected {
        return None;
    }
    let data =
        serde_json::from_str::<serde_json::Value>(config.trim_start_matches('\u{feff}')).ok()?;
    let port = |k: &str| {
        let v = &data["AccConfigData"][k];
        let p = if let Some(s) = v.as_str() {
            s.parse::<u16>().ok()?
        } else {
            u16::try_from(v.as_u64()?).ok()?
        };
        // Never take over ordinary DNS, HTTPS, or other well-known ports.
        (p > 1023).then_some(p)
    };
    let tcp = port("last_tcp_port");
    let udp = port("last_udp_port");
    (tcp.is_some() || udp.is_some()).then_some(Session {
        title: candidate?,
        tcp,
        udp,
    })
}

fn file(base: &Path, sub: &str, name: &str, tail: bool) -> Option<(String, SystemTime)> {
    let folder = base.join(sub);
    let p = folder.join(name);
    for path in [base, &folder, &p] {
        let attr = path.symlink_metadata().ok()?;
        if attr.is_symlink() {
            return None;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if attr.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
    }
    let mut stream = std::fs::File::open(p).ok()?;
    let meta = stream.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || (!tail && meta.len() > 4096) {
        return None;
    }
    let offset = meta.len().saturating_sub(16384);
    stream.seek(SeekFrom::Start(offset)).ok()?;
    let mut content = Vec::new();
    stream.take(16384).read_to_end(&mut content).ok()?;
    let text = String::from_utf8_lossy(&content).into_owned();
    Some((text, meta.modified().ok()?))
}

pub(super) fn current(exe: &str, started: u64) -> Option<Session> {
    let base = Path::new(exe).parent()?;
    if !base.is_absolute() || exe.starts_with(['\\', '/']) && cfg!(windows) {
        return None;
    }
    let (log, when) = file(base, "log", "jsqlog.txt", true)?;
    let (config, updated) = file(base, "tmp", "acc_config.json", false)?;
    let now = SystemTime::now();
    for stamp in [when, updated] {
        let t = stamp.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
        if stamp > now + Duration::from_secs(3) || (started != 0 && t.saturating_add(3) < started) {
            return None;
        }
    }
    // Ignore a previous session's node choice, including partial updates.
    if when.duration_since(updated).unwrap_or_default() > Duration::from_secs(180)
        || updated.duration_since(when).unwrap_or_default() > Duration::from_secs(180)
    {
        return None;
    }
    parse(&log, &config)
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOG: &str =
        "[2026-01-02 13:00:01] 加速游戏：Apex英雄 <一区>\r\n[2026-01-02 13:00:02] 加速成功\r\n";
    const CFG: &str = r#"{"AccConfigData":{"last_tcp_port":"3130","last_udp_port":4040}}"#;
    #[test]
    fn only_a_successful_current_game_uses_session_ports() {
        let good = parse(LOG, CFG).unwrap();
        assert_eq!(
            good,
            Session {
                title: "apex英雄".into(),
                tcp: Some(3130),
                udp: Some(4040)
            }
        );
        for later in [
            "停止加速",
            "加速结束",
            "加速服务连接失败",
            "加速游戏：其他游戏",
            "开始加速......",
            "断开加速",
            "取消加速",
        ] {
            assert!(parse(&format!("{LOG}{later}"), CFG).is_none());
        }
        assert!(parse("加速游戏：Apex英雄\n加速服务连接成功", CFG).is_none());
        assert!(parse(LOG, "{").is_none());
        assert!(parse(LOG, &CFG.replace("3130", "0").replace("4040", "65536")).is_none());
        assert!(parse(LOG, &CFG.replace("3130", "443").replace("4040", "53")).is_none());
    }
    #[test]
    fn ignore_old_files_on_process_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        for (dir, file, data) in [("log", "jsqlog.txt", LOG), ("tmp", "acc_config.json", CFG)] {
            std::fs::create_dir(base.join(dir)).unwrap();
            std::fs::write(base.join(dir).join(file), data).unwrap();
        }
        let exe = base.join("guguai.exe");
        let p = exe.to_str().unwrap();
        assert!(current(p, 1).is_some());
        assert!(current(p, 4_000_000_000).is_none());
        std::fs::write(base.join("tmp/acc_config.json"), "x".repeat(4097)).unwrap();
        assert!(current(p, 1).is_none());
    }
}
