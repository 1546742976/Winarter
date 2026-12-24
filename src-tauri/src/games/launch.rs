//! Desktop-only client hand-off. Never accept an executable or command line
//! from a browser, MCP request, game log or network peer.
use super::library::{launcher_name, local};
use crate::{discovery, rules::basename, storage};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use windows::{
    core::{w, Interface, PCWSTR},
    Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED, STGM_READ,
        },
        UI::{
            Shell::{IShellLinkW, ShellExecuteW, ShellLink, SLGP_RAWPATH},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

const FILE: &str = "game-actions.json";
#[derive(Serialize, Deserialize)]
struct Binding {
    game: String,
    client: String,
    action: String,
    shortcut: PathBuf,
    digest: String,
}

fn pick_link() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut file = [0u16; 32768];
    let filter: Vec<u16> = "加速器生成的游戏快捷方式 (*.lnk)\0*.lnk\0\0"
        .encode_utf16()
        .collect();
    let mut dlg = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_NODEREFERENCELINKS,
        ..Default::default()
    };
    // SAFETY: filter and file live for the duration of the modal file picker.
    if unsafe { GetOpenFileNameW(&mut dlg) } == 0 {
        return None;
    }
    Some(PathBuf::from(decode(&file).ok()?))
}
fn decode(data: &[u16]) -> Result<String> {
    let end = data.iter().position(|&v| v == 0).context("快捷方式过长")?;
    ensure!(end < data.len() - 1, "快捷方式参数过长");
    Ok(String::from_utf16(&data[..end])?)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn parse_link(path: &Path) -> Result<(String, String)> {
    ensure!(
        local(path)
            && path.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
            && path.metadata()?.len() <= 262144,
        "请选择本机加速器的 .lnk 快捷方式"
    );
    let file = wide(path.to_str().context("路径无效")?);
    // Read the link, without resolving, opening it or honoring its working
    // directory. COM stays on its own STA, including all interface drops.
    std::thread::spawn(move || -> Result<(String, String)> {
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe { CoUninitialize() }
            }
        }
        // SAFETY: all buffers are NUL terminated or have lengths passed by the
        // generated Windows bindings. No COM pointers leave this thread.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let _com = Com;
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let data: IPersistFile = shell.cast()?;
            data.Load(PCWSTR(file.as_ptr()), STGM_READ)?;
            let mut target = vec![0u16; 32768];
            let mut args = vec![0u16; 32768];
            shell.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            shell.GetArguments(&mut args)?;
            Ok((decode(&target)?, decode(&args)?))
        }
    })
    .join()
    .map_err(|_| anyhow::anyhow!("快捷方式读取失败"))?
}

fn validated(client: &str, target: &str, args: &str) -> Result<String> {
    ensure!(
        !client.is_empty() && client.eq_ignore_ascii_case(target),
        "快捷方式必须直接指向所选加速器"
    );
    ensure!(
        !args.trim().is_empty() && args.len() <= 4096 && !args.chars().any(char::is_control),
        "请选择带游戏操作参数的加速器快捷方式"
    );
    let mut hash = Sha256::new();
    hash.update(client.as_bytes());
    hash.update([0]);
    hash.update(args.as_bytes());
    use base64::Engine;
    Ok(base64::engine::general_purpose::STANDARD.encode(hash.finalize()))
}

fn installed(client: &str) -> bool {
    let path = Path::new(client);
    if !local(path) || !path.is_file() || !client.to_ascii_lowercase().ends_with(".exe") {
        return false;
    }
    let system = std::env::var_os("SystemRoot").map(PathBuf::from);
    if system.is_some_and(|s| {
        client
            .to_lowercase()
            .starts_with(&s.to_string_lossy().to_lowercase())
    }) {
        return false;
    }
    let blocked = [
        "powershell.exe",
        "pwsh.exe",
        "cmd.exe",
        "mshta.exe",
        "rundll32.exe",
        "wscript.exe",
        "cscript.exe",
        "regsvr32.exe",
        "msiexec.exe",
        "python.exe",
        "node.exe",
        "explorer.exe",
        "conhost.exe",
    ];
    if blocked.contains(&basename(client).to_lowercase().as_str()) {
        return false;
    }
    discovery::installed()
        .into_values()
        .any(|a| a.path.eq_ignore_ascii_case(client) && launcher_name(&a.path, &a.name).is_some())
}

fn open(client: &str, args: &str) -> Result<()> {
    ensure!(
        installed(client),
        "未找到已注册的加速器主程序，请从加速器中操作"
    );
    let parent = Path::new(client)
        .parent()
        .and_then(Path::to_str)
        .context("安装目录不可用")?;
    let stale = crate::direct::stale_launch_vars();
    let redirected = crate::direct::launch_overrides();
    if !stale.is_empty() || !redirected.is_empty() {
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new(client);
        child.current_dir(parent);
        if !args.is_empty() {
            // Preserve the exact bound shortcut arguments. The verified
            // executable is invoked directly, without an intermediate shell.
            child.raw_arg(args);
        }
        for key in stale {
            child.env_remove(key);
        }
        child.envs(redirected);
        match child.spawn() {
            Ok(_) => return Ok(()),
            Err(e) if e.raw_os_error() == Some(740) => {} // let Windows handle UAC below
            Err(e) => return Err(e).context("加速器未打开"),
        }
    }
    let (file, dir, params) = (wide(client), wide(parent), wide(args));
    // SAFETY: only the verified EXE is opened, never a link or shell string.
    // No runas verb. The application controls its own elevation prompt.
    let handle = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR(dir.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    ensure!((handle.0 as isize) > 32, "加速器未打开或已取消授权");
    Ok(())
}

pub(crate) fn client(req: &Value) -> Result<Value> {
    let game = req["game"].as_str().context("缺少游戏")?;
    let exe = req["client"].as_str().context("缺少加速器")?;
    ensure!(
        !game.is_empty()
            && !exe.is_empty()
            && game.len() <= 1024
            && exe.len() <= 1024
            && !exe.contains('\0'),
        "请指定游戏与加速器"
    );
    let mut links: Vec<Binding> = storage::load(FILE)?;
    let selected = |item: &Binding| {
        item.game.eq_ignore_ascii_case(game) && item.client.eq_ignore_ascii_case(exe)
    };
    let status = |entries: &[Binding]| {
        json!({
            "start":entries.iter().any(|s|selected(s)&&s.action=="start"),
            "stop":entries.iter().any(|s|selected(s)&&s.action=="stop")
        })
    };
    let op = req["action"].as_str().unwrap_or("");
    if op == "status" {
        return Ok(status(&links));
    }
    ensure!(
        !(cfg!(debug_assertions) && std::env::var_os("WINARTER_TEST_ROOT").is_some()),
        "隔离测试不启动实际加速器"
    );
    let kind = req["kind"].as_str().unwrap_or("");
    ensure!(matches!(kind, "start" | "stop" | "open"), "未知的加速操作");
    match op {
        "bind" | "unbind" if kind != "open" => {
            if op == "bind" {
                ensure!(installed(exe), "请先安装并选择加速器");
                let Some(path) = pick_link() else {
                    return Ok(status(&links));
                };
                let (target, args) = parse_link(&path)?;
                let digest = validated(exe, &target, &args)?;
                ensure!(
                    !links
                        .iter()
                        .any(|l| selected(l) && l.action != kind && l.digest == digest),
                    "启停快捷方式不能相同"
                );
                links.retain(|l| !selected(l) || l.action != kind);
                ensure!(links.len() < 512, "快捷方式太多");
                links.push(Binding {
                    game: game.into(),
                    client: exe.into(),
                    action: kind.into(),
                    shortcut: path,
                    digest,
                });
            } else {
                links.retain(|l| !selected(l) || l.action != kind);
            }
            storage::save(FILE, &links)?;
            Ok(status(&links))
        }
        "launch" => {
            if let Some(link) = links
                .iter()
                .find(|l| selected(l) && l.action == kind && kind != "open")
            {
                let (target, args) = parse_link(&link.shortcut)?;
                ensure!(
                    validated(exe, &target, &args)? == link.digest,
                    "快捷方式已变更，请重新绑定"
                );
                open(exe, &args)?;
                Ok(json!({"sent":true}))
            } else {
                open(exe, "")?;
                Ok(json!({"sent":false}))
            }
        }
        _ => bail!("操作不支持"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_shortcut_created_by_windows_without_starting_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("游戏加速.lnk");
        let target = std::env::current_exe()?;
        let name = target.to_str().unwrap();
        let (file, exe, args) = (
            wide(path.to_str().unwrap()),
            wide(name),
            wide("start example 测试"),
        );
        // SAFETY: create a local fixture with Windows Shell interfaces. No
        // shortcut is resolved or executed, and the COM apartment is private.
        std::thread::spawn(move || -> Result<()> {
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                let result = (|| -> Result<()> {
                    let shell: IShellLinkW =
                        CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                    shell.SetPath(PCWSTR(exe.as_ptr()))?;
                    shell.SetArguments(PCWSTR(args.as_ptr()))?;
                    let data: IPersistFile = shell.cast()?;
                    data.Save(PCWSTR(file.as_ptr()), true)?;
                    Ok(())
                })();
                CoUninitialize();
                result
            }
        })
        .join()
        .unwrap()?;
        let (actual, arguments) = parse_link(&path)?;
        assert_eq!(arguments, "start example 测试");
        validated(name, &actual, &arguments)?;
        assert!(parse_link(&target).is_err());
        Ok(())
    }
    #[test]
    fn shortcut_is_bound_to_one_program_and_one_unchanged_action() {
        let exe = r"C:\Apps\TestBooster.exe";
        assert!(validated(exe, r"C:\Other\TestBooster.exe", "game").is_err());
        assert!(validated(exe, r"C:\Windows\system32\cmd.exe", "run").is_err());
        assert!(validated(exe, exe, "").is_err());
        assert!(validated(exe, exe, "a\nb").is_err());
        assert_ne!(
            validated(exe, exe, "start 1").unwrap(),
            validated(exe, exe, "start 2").unwrap()
        );
    }
}
