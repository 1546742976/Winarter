use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
pub fn home() -> Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("WINARTER_TEST_ROOT") {
        return Ok(PathBuf::from(path).join("data"));
    }
    Ok(dirs::data_local_dir()
        .context("无法定位本地目录")?
        .join("Winarter"))
}
pub fn verge() -> Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("WINARTER_TEST_ROOT") {
        return Ok(PathBuf::from(path).join("verge"));
    }
    Ok(dirs::data_dir()
        .context("无法定位配置目录")?
        .join("io.github.clash-verge-rev.clash-verge-rev"))
}
pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("路径无效")?;
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    if dir == home()? {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
pub fn save<T: Serialize>(name: &str, t: &T) -> Result<()> {
    write(&home()?.join(name), &serde_json::to_vec_pretty(t)?)
}
pub fn load<T: DeserializeOwned + Default>(name: &str) -> Result<T> {
    let p = home()?.join(name);
    if !p.try_exists()? {
        return Ok(T::default());
    }
    Ok(serde_json::from_slice(&fs::read(p)?).context("本地数据格式损坏，已停止写入")?)
}
pub fn yaml(file: &Path) -> Result<serde_json::Value> {
    ensure!(file.metadata()?.len() < 64 * 1024 * 1024, "配置文件过大");
    serde_yaml::from_slice(&fs::read(file)?).map_err(|_| {
        anyhow::anyhow!(
            "无法解析 {}，未修改配置",
            file.file_name().unwrap_or_default().to_string_lossy()
        )
    })
}
