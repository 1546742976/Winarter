//! Optional per-user stdio connector. Only an explicit install creates the
//! receipt. Neither a normal launch nor an update opts a user in.
use crate::{broker, mcp, platform, storage};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize, Deserialize)]
struct Receipt {
    schema: u8,
    version: String,
    sha256: String,
}

fn version(s: &str) -> Result<[u16; 3]> {
    let [a, b, c]: [&str; 3] = s
        .split('.')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| anyhow::anyhow!("MCP 版本无效"))?;
    Ok([a.parse()?, b.parse()?, c.parse()?])
}

fn hash(path: &Path) -> Result<String> {
    let mut input = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let size = input.read(&mut buf)?;
        if size == 0 {
            use std::fmt::Write as _;
            let mut hex = String::with_capacity(64);
            for byte in digest.finalize() {
                write!(hex, "{byte:02X}")?;
            }
            return Ok(hex);
        }
        digest.update(&buf[..size]);
    }
}

// Never follow a redirect at a managed directory or file.
fn exists(path: &Path, directory: bool) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "MCP 路径包含链接"
        );
    }
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        },
        "MCP 路径类型异常"
    );
    Ok(true)
}

struct Connector {
    dir: PathBuf,
    exe: PathBuf,
    receipt: PathBuf,
}
impl Connector {
    fn new(home: &Path) -> Result<Self> {
        let dir = home.join("MCP");
        exists(home, true)?;
        exists(&dir, true)?;
        Ok(Self {
            exe: dir.join(format!("winarter-mcp{}", std::env::consts::EXE_SUFFIX)),
            receipt: dir.join("installed.json"),
            dir,
        })
    }

    fn installed(&self) -> Result<Option<Receipt>> {
        if !exists(&self.receipt, false)? {
            return Ok(None);
        }
        ensure!(self.receipt.metadata()?.len() <= 1024, "MCP 安装记录过大");
        let mut record: Receipt =
            serde_json::from_slice(&fs::read(&self.receipt)?).context("MCP 安装记录损坏")?;
        ensure!(
            record.schema == 1
                && record.sha256.len() == 64
                && record.sha256.bytes().all(|v| v.is_ascii_hexdigit()),
            "MCP 安装记录无效"
        );
        version(&record.version)?;
        record.sha256.make_ascii_uppercase();
        Ok(Some(record))
    }

    // A live Windows client may hold the old image open. Move it out of the
    // stable command path, then reap it once that client has disconnected.
    fn retire(&self, digest: &str) -> Result<PathBuf> {
        let old = self
            .dir
            .join(format!("retired-{digest}-{}.old", uuid::Uuid::new_v4()));
        fs::rename(&self.exe, &old).context("无法替换 MCP 服务，请断开客户端后重试")?;
        Ok(old)
    }

    fn reap(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some((digest, id)) = name
                .to_str()
                .and_then(|s| s.strip_prefix("retired-"))
                .and_then(|s| s.strip_suffix(".old"))
                .and_then(|s| s.split_once('-'))
            else {
                continue;
            };
            let path = entry.path();
            if digest.len() == 64
                && uuid::Uuid::parse_str(id).is_ok()
                && exists(&path, false).unwrap_or(false)
                && hash(&path).is_ok_and(|h| h == digest)
            {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn update(&self, source: &Path, explicit: bool) -> Result<()> {
        let installed = self.installed()?;
        if let Some(record) = &installed {
            ensure!(
                version(&record.version)? <= version(VERSION)?,
                "MCP 版本更新，请先升级 Winarter"
            );
        } else if !explicit {
            return Ok(());
        }
        let present = exists(&self.exe, false)?;
        ensure!(
            !present || installed.is_some(),
            "MCP 目标位置已有其他文件，请先移走该文件"
        );
        let digest = hash(source)?;
        let current = present.then(|| hash(&self.exe)).transpose()?;
        if let (Some(record), Some(actual)) = (&installed, &current) {
            ensure!(
                *actual == record.sha256 || *actual == digest,
                "MCP 文件已被改动，请先移走该文件后修复"
            );
            if record.version == VERSION && *actual == digest && record.sha256 == digest {
                return Ok(());
            }
        }

        fs::create_dir_all(&self.dir)?;
        let record = serde_json::to_vec(&Receipt {
            schema: 1,
            version: VERSION.into(),
            sha256: digest.clone(),
        })?;
        if current.as_ref() == Some(&digest) {
            return storage::write(&self.receipt, &record);
        }
        let mut staged = tempfile::NamedTempFile::new_in(&self.dir)?;
        std::io::copy(&mut fs::File::open(source)?, &mut staged)?;
        staged.flush()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staged
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        staged.as_file().sync_all()?;
        ensure!(hash(staged.path())? == digest, "MCP 安装文件校验失败");
        let old = current.as_deref().map(|d| self.retire(d)).transpose()?;
        let result = (|| -> Result<()> {
            drop(staged.persist_noclobber(&self.exe)?);
            if let Err(e) = storage::write(&self.receipt, &record) {
                fs::remove_file(&self.exe)?;
                return Err(e);
            }
            Ok(())
        })();
        if let Some(old) = old {
            if result.is_err() {
                fs::rename(old, &self.exe).context("未能恢复之前的 MCP 文件")?;
            } else {
                let _ = fs::remove_file(old);
            }
        }
        result
    }

    fn remove(&self) -> Result<()> {
        let Some(record) = self.installed()? else {
            return Ok(());
        };
        let old = if exists(&self.exe, false)? {
            ensure!(
                hash(&self.exe)? == record.sha256,
                "MCP 文件已被改动，已保留该文件"
            );
            Some(self.retire(&record.sha256)?)
        } else {
            None
        };
        if let Err(e) = fs::remove_file(&self.receipt) {
            if let Some(old) = old {
                fs::rename(old, &self.exe)?;
            }
            return Err(e.into());
        }
        if let Some(old) = old {
            let _ = fs::remove_file(old);
        }
        let _ = fs::remove_dir(&self.dir); // Only when empty.
        Ok(())
    }

    fn status(&self, source: &Path) -> Result<Value> {
        let Some(record) = self.installed()? else {
            return Ok(json!({}));
        };
        let ready = record.version == VERSION
            && exists(&self.exe, false)?
            && hash(source)? == record.sha256
            && hash(&self.exe)? == record.sha256;
        Ok(json!({"version":record.version, "command":ready.then_some(&self.exe)}))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Status,
    Install,
    Sync,
    Remove,
    Check,
}

pub fn run(action: Action) -> Result<Value> {
    let connector = Connector::new(&storage::home()?)?;
    if action != Action::Install && !exists(&connector.dir, true)? {
        ensure!(action != Action::Check, "请先安装 MCP 服务");
        return Ok(json!({}));
    }
    let _lock = broker::single("mcp-install.lock").context("MCP 组件正在操作，请稍后重试")?;
    let source = platform::launcher_path()?;
    match action {
        Action::Sync | Action::Install => {
            connector.reap();
            connector.update(&source, action == Action::Install)?;
            if action == Action::Sync {
                return Ok(json!({}));
            }
        }
        Action::Remove => {
            connector.reap();
            connector.remove()?;
            return Ok(json!({}));
        }
        Action::Status | Action::Check => {}
    }
    let status = connector.status(&source)?;
    if action == Action::Check {
        ensure!(status["command"].is_string(), "请先安装或更新 MCP 服务");
        return mcp::check(&connector.exe);
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_respects_opt_in_and_preserves_unrelated_files() -> Result<()> {
        let home = tempfile::tempdir()?;
        let c = Connector::new(home.path())?;
        let app = home.path().join("app");
        c.update(&app, false)?;
        assert!(!c.dir.exists());
        fs::write(&app, b"release A")?;
        c.update(&app, true)?;
        assert_eq!(c.status(&app)?["command"], json!(c.exe));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(c.exe.metadata()?.permissions().mode() & 0o777, 0o700);
        }
        fs::write(c.dir.join("keep"), b"other")?;
        fs::write(&app, b"release B")?;
        assert!(c.status(&app)?["command"].is_null());
        c.update(&app, false)?;
        assert_eq!(fs::read(&c.exe)?, b"release B");
        assert_eq!(c.installed()?.unwrap().sha256, hash(&app)?);
        fs::remove_file(&c.exe)?;
        assert!(c.status(&app)?["command"].is_null());
        c.update(&app, true)?;
        c.remove()?;
        c.update(&app, false)?;
        assert!(!c.exe.exists() && !c.receipt.exists());
        assert_eq!(fs::read(c.dir.join("keep"))?, b"other");
        Ok(())
    }

    #[test]
    fn never_overwrite_unowned_modified_or_newer_executables() -> Result<()> {
        let home = tempfile::tempdir()?;
        let c = Connector::new(home.path())?;
        let app = home.path().join("app");
        fs::write(&app, b"app")?;
        fs::create_dir(&c.dir)?;
        fs::write(&c.exe, b"other")?;
        assert!(c.update(&app, true).is_err());
        c.update(&app, false)?;
        c.remove()?;
        assert_eq!(fs::read(&c.exe)?, b"other");
        fs::remove_file(&c.exe)?;
        c.update(&app, true)?;
        fs::write(&c.exe, b"changed")?;
        assert!(c.status(&app)?["command"].is_null());
        assert!(c.update(&app, false).is_err());
        assert!(c.remove().is_err());
        let mut record = c.installed()?.unwrap();
        record.version = "65535.0.0".into();
        record.sha256 = hash(&c.exe)?;
        fs::write(&c.receipt, serde_json::to_vec(&record)?)?;
        assert!(c.update(&app, false).is_err());
        assert!(c.update(&app, true).is_err());
        fs::write(&c.receipt, b"{}")?;
        assert!(c.remove().is_err());
        assert!(c.update(&app, false).is_err());
        assert_eq!(fs::read(&c.exe)?, b"changed");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn reject_redirected_mcp_path() -> Result<()> {
        let home = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        std::os::unix::fs::symlink(other.path(), home.path().join("MCP"))?;
        assert!(Connector::new(home.path()).is_err());
        assert_eq!(fs::read_dir(other.path())?.count(), 0);
        Ok(())
    }
}
