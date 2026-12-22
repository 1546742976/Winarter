//! Read-only local diagnostic. Never print pipe names, secrets, traffic or proxy names.
use anyhow::{ensure, Result};
use winarter::verge;

fn main() -> Result<()> {
    let api = verge::controller()?;
    let version = api.get("/version")?;
    let mode = api.get("/configs")?;
    let targets = verge::targets(&api.get("/proxies")?);
    let version = version["version"].as_str().unwrap_or_default();
    ensure!(!version.is_empty(), "内核未返回版本");
    let mode = mode["mode"]
        .as_str()
        .filter(|m| matches!(*m, "rule" | "global" | "direct"))
        .unwrap_or("unknown");
    let version = if version.len() <= 32
        && version
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'v' | '.'))
    {
        version
    } else {
        "custom"
    };
    println!(
        "Mihomo {version} · mode={mode} · transport={} · targets={} · profile_ready={}",
        api.transport(),
        targets.len(),
        verge::current().is_ok()
    );
    Ok(())
}
