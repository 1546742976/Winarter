//! Windows-only, user-level application diagnostics. All script actions are
//! fixed here. Rule contents and executable paths are never shell commands.
use crate::{broker, storage};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};

const SCRIPT: &[u8] = include_bytes!("../../scripts/app-proxy.ps1");

fn script_path() -> Result<PathBuf> {
    Ok(storage::home()?.join("AppProxy").join("app-proxy.ps1"))
}
fn prepare(script: &Path) -> Result<()> {
    for dir in [storage::home()?, script.parent().unwrap().to_path_buf()] {
        fs::create_dir_all(&dir)?;
        ensure!(
            fs::symlink_metadata(&dir)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "检测目录包含链接"
        );
    }
    if script.try_exists()? {
        let m = fs::symlink_metadata(script)?;
        ensure!(
            m.is_file()
                && m.len() < 1024 * 1024
                && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "守护脚本位置异常"
        );
        if fs::read(script)? == SCRIPT {
            return Ok(());
        }
    }
    storage::write(script, SCRIPT)
}
pub fn sync_installed() -> Result<()> {
    let script = script_path()?;
    if script.try_exists()? {
        prepare(&script)?;
    }
    Ok(())
}
pub fn cleanup() -> Result<()> {
    crate::direct::cleanup()?;
    let script = script_path()?;
    if script.try_exists()? {
        run(&json!({"action":"disable"}))?;
    }
    Ok(())
}
// Only the watcher holds watch.lock without sharing. This read-only probe
// avoids a PowerShell process and a full network scan on every app selection.
fn watching(lock: &Path) -> Result<bool> {
    use std::io::ErrorKind;
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
    match fs::File::open(lock) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => Ok(true),
        Err(e) => Err(e).context("无法读取守护脚本状态"),
    }
}
pub fn run(req: &Value) -> Result<Value> {
    #[cfg(debug_assertions)]
    ensure!(
        std::env::var_os("WINARTER_TEST_ROOT").is_none(),
        "测试环境禁止操作本机代理"
    );
    let mode = match req["action"].as_str() {
        Some("watching") => {
            let lock = script_path()?.with_file_name("watch.lock");
            return Ok(json!(watching(&lock)?));
        }
        Some("check") => "Check",
        Some("configure") => "Configure",
        Some("start") => "Start",
        Some("restart") => "Restart",
        Some("enable") => "Enable",
        Some("disable") => "Disable",
        Some("export") => "Export",
        Some("launch") => "Launch",
        _ => bail!("未知的应用代理操作"),
    };
    let script = script_path()?;
    prepare(&script)?;
    // Pin the script until PowerShell has finished. No profile, downloaded
    // commands, ExecutionPolicy override or privileges inherited from Guard.
    let mut file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&script)?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    ensure!(contents == SCRIPT, "守护脚本校验失败");
    let mut command = broker::windows_powershell()?;
    command
        .arg("-File")
        .arg(&script)
        .args(["-Mode", mode, "-Json"]);
    if mode == "Launch" {
        let rev = req["rev"].as_u64().context("请重新检测")?;
        let id = req["id"].as_str().context("请选择应用")?;
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && !id.starts_with('-')
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "规则编号无效"
        );
        // A launch requires both an exact saved rule and a recent matching
        // worker revision. The script rechecks the executable and connection.
        let db: Value = storage::load("state.json")?;
        let rule = db["policy"]["rules"]
            .as_array()
            .and_then(|rs| rs.iter().find(|r| r["id"] == id))
            .context("未找到应用规则")?;
        let path = rule["app"].as_str().context("缺少应用路径")?;
        ensure!(
            db["rev"] == rev
                && req["app"] == path
                && rule["domain"] == ""
                && rule["disabled"] != true
                && matches!(rule["action"].as_str(), Some("proxy" | "named")),
            "应用规则已变更，请重新检测"
        );
        command
            .args(["-Id", id, "-Revision", &rev.to_string()])
            .env("WINARTER_APP_CONFIRM", path);
    }
    let output = command.output()?;
    ensure!(
        output.status.success(),
        if mode == "Launch" {
            "未启动。请用普通用户身份操作，确认应用已退出、规则生效且本机代理未暂停。"
        } else if matches!(mode, "Start" | "Restart" | "Enable") {
            "未能确认守护脚本启动。请稍后检查代理，若仍未运行，请检查 Windows PowerShell 的脚本执行权限。"
        } else {
            "代理检测未完成，请检查 Windows PowerShell、脚本执行权限和本机配置。"
        }
    );
    let result = serde_json::from_slice(&output.stdout).context("检测结果无效，请重新检测")?;
    if mode == "Export" {
        crate::platform::reveal(script.parent().unwrap())?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_probe_distinguishes_live_lock_from_missing_and_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watch.lock");
        assert!(!watching(&path).unwrap());
        assert!(!path.exists());
        let lock = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(watching(&path).unwrap());
        drop(lock);
        assert!(!watching(&path).unwrap());
    }
}
