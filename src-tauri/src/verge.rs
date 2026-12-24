use crate::{
    http::Controller,
    rules::*,
    storage::{self, verge, yaml},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, path::PathBuf};

const BEGIN: &str = "// Winarter managed v1\n";
pub(crate) const SESSION: &str = "winarter-game-ports-v1";
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Link {
    pub profile: String,
    pub file: String,
    pub original: String,
    pub installed: String,
}
pub struct Profile {
    pub id: String,
    pub path: PathBuf,
    pub file: String,
}
pub fn current() -> Result<Profile> {
    let home = verge()?;
    let meta = yaml(&home.join("profiles.yaml")).context("未找到 Verge 订阅列表")?;
    let id = meta["current"].as_str().context("未激活订阅")?;
    let items = meta["items"].as_array().context("订阅列表无效")?;
    let item = items
        .iter()
        .find(|v| v["uid"] == id)
        .context("请激活订阅")?;
    let uid = item["option"]["script"]
        .as_str()
        .context("请在 Verge 为当前订阅创建扩展脚本")?;
    ensure!(
        items
            .iter()
            .filter(|v| v["option"]["script"] == uid)
            .count()
            == 1,
        "此脚本由多个订阅共用，请先分离"
    );
    let file = items
        .iter()
        .find(|v| v["type"] == "script" && v["uid"] == uid)
        .and_then(|v| v["file"].as_str())
        .context("未找到当前订阅的扩展脚本")?;
    ensure!(
        file.ends_with(".js")
            && !file.contains(['/', '\\', ':'])
            && !file.eq_ignore_ascii_case("Script.js"),
        "拒绝修改全局或外部脚本"
    );
    let path = home.join("profiles").join(file);
    ensure!(
        path.is_file() && !path.is_symlink() && path.metadata()?.len() < 4 * 1024 * 1024,
        "扩展脚本不可用"
    );
    Ok(Profile {
        id: id.into(),
        file: file.into(),
        path,
    })
}
pub fn runtime() -> Result<Value> {
    yaml(&verge()?.join("clash-verge.yaml")).context("未找到 Clash Verge Rev 运行配置")
}
pub fn controller() -> Result<Controller> {
    Controller::from(&runtime()?)
}
pub fn targets(v: &Value) -> Vec<String> {
    let mut names: Vec<_> = v["proxies"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.iter())
        .filter(|(name, p)| {
            safe(name)
                && !matches!(
                    name.as_str(),
                    "DIRECT"
                        | "GLOBAL"
                        | "COMPATIBLE"
                        | "PASS"
                        | "PASS-RULE"
                        | "REJECT"
                        | "REJECT-DROP"
                )
                && !matches!(p["type"].as_str(), Some("Direct" | "Reject" | "Pass"))
        })
        .map(|(s, _)| s.clone())
        .collect();
    names.sort_by_key(|n| (!v["proxies"][n]["all"].is_array(), n.clone()));
    names
}
pub fn usable(v: &Value, failed: &mut HashSet<String>) -> HashSet<String> {
    // Reloading a Mihomo config can reset alive=true and discard a node's
    // delay history. Require a successful observation before using it again.
    if let Some(proxies) = v["proxies"].as_object() {
        failed.retain(|n| proxies.contains_key(n));
        for (name, p) in proxies {
            if p["alive"] == false {
                failed.insert(name.clone());
            } else if p["alive"] == true
                && p["history"]
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|h| h["delay"].as_u64())
                    .is_some_and(|d| d > 0)
            {
                failed.remove(name);
            }
        }
    }
    targets(v)
        .into_iter()
        .filter(|name| {
            let mut cur = name.as_str();
            for _ in 0..24 {
                let p = &v["proxies"][cur];
                if matches!(
                    cur,
                    "DIRECT" | "REJECT" | "PASS" | "COMPATIBLE" | "REJECT-DROP"
                ) || failed.contains(cur)
                    || !p.is_object()
                    || matches!(
                        p["type"].as_str(),
                        Some("Direct" | "Reject" | "Pass" | "Compatible")
                    )
                {
                    return false;
                }
                match p["now"].as_str() {
                    Some(next) if !next.is_empty() && next != cur => cur = next,
                    _ if p["all"].is_array()
                        && p["type"] != "LoadBalance"
                        && p["type"] != "Relay" =>
                    {
                        return false
                    }
                    _ => return true,
                }
            }
            false
        })
        .collect()
}
fn strip(cfg: &mut Value, owned: bool) -> Result<()> {
    let rules = cfg["rules"].as_array_mut().context("运行配置缺少 rules")?;
    if rules.iter().any(|r| r == ENTRY) {
        ensure!(owned, "存在未接管的同名规则");
        rules.retain(|r| r != ENTRY)
    }
    if let Some(s) = cfg["sub-rules"].as_object_mut() {
        ensure!(owned || !s.contains_key(KEY), "子规则名称冲突");
        s.remove(KEY);
    }
    Ok(())
}
fn inject(base: &Value, lines: &[String]) -> Result<Value> {
    let mut cfg = base.clone();
    if !lines.is_empty() {
        cfg["rules"]
            .as_array_mut()
            .context("缺少规则")?
            .insert(0, json!(ENTRY));
        if cfg["sub-rules"].is_null() {
            cfg["sub-rules"] = json!({})
        }
        ensure!(cfg["sub-rules"].is_object(), "不支持的子规则格式");
        cfg["sub-rules"][KEY] = json!(lines);
    }
    Ok(cfg)
}

// Kept separate from Link/Db. Listener passwords exist only for the current
// worker and must never appear in state.json or in a subscription script.
#[derive(Clone, Default)]
pub(crate) struct Forward {
    #[cfg(windows)]
    pub lane: Option<std::sync::Arc<crate::gateway::Lane>>,
}
impl Forward {
    fn prepare(
        policy: Option<&Policy>,
        _lines: &[String],
        _mode: &Value,
        _base: &Value,
    ) -> Result<Self> {
        if policy.is_some_and(|p| p.bypass_clash) {
            #[cfg(not(windows))]
            bail!("独立直连当前支持 Windows");
            #[cfg(windows)]
            {
                // TUN can be turned on externally after opt-in. Keep normal
                // rule editing available while independent routing is paused.
                if _mode["tun"]["enable"] != false {
                    return Ok(Self::default());
                }
                return Ok(Self {
                    lane: Some(std::sync::Arc::new(crate::gateway::Lane::new(
                        _lines, _base,
                    )?)),
                });
            }
        }
        Ok(Self::default())
    }
    pub(crate) fn active(&self) -> bool {
        #[cfg(windows)]
        {
            self.lane.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    pub(crate) fn verify(&self, _port: u16) -> Result<()> {
        #[cfg(windows)]
        if let Some(lane) = &self.lane {
            lane.verify(_port)?;
        }
        Ok(())
    }
    fn config(&self, base: &Value, lines: &[String]) -> Result<Value> {
        let cfg = inject(base, lines)?;
        #[cfg(windows)]
        if let Some(lane) = &self.lane {
            let mut cfg = cfg;
            lane.decorate(&mut cfg)?;
            return Ok(cfg);
        }
        Ok(cfg)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Live<'a> {
    pub lines: &'a [String],
    pub forward: &'a Forward,
}
// The per-profile script is run again when Verge rebuilds a subscription.
// Keep the original function scoped, and resolve names against the new subscription.
pub fn script(original: &str, policy: &Policy) -> Result<String> {
    ensure!(
        !original.contains(BEGIN) && !original.contains("Winarter managed v1"),
        "发现其他接入记录，请先恢复备份"
    );
    let mut spec = vec![];
    let last = match policy.last_resort {
        Action::Follow => "PASS",
        Action::Direct => "DIRECT",
        _ => "REJECT",
    };
    for r in policy.rules.iter().filter(|r| !r.disabled) {
        let (targets, end) = match r.action {
            Action::Proxy => (vec![&policy.default_proxy, &r.backup], last),
            Action::Named => (vec![&r.target, &r.backup, &policy.default_proxy], last),
            Action::Block => (vec![], "REJECT"),
            Action::Direct => (vec![], "DIRECT"),
            Action::Follow => (vec![], "PASS"),
        };
        spec.push(json!([r.condition(), targets, end]));
    }
    let original = if original.trim().is_empty() {
        "function main(c){return c;}"
    } else {
        original
    };
    let specs = serde_json::to_string(&spec)?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(format!(
        r#"{BEGIN}function main(config, profileName) {{
 const prev = (function() {{
{original}
 return main;
 }})();
 const c = prev(config, profileName);
 const names = (c.proxies || []).concat(c['proxy-groups'] || []).map(p=>p.name);
 const rows = {specs};
 const sub = c['sub-rules'] || {{}};
 if (Object.prototype.hasOwnProperty.call(sub,'{KEY}')) throw Error('Winarter: duplicate sub-rule');
 if (rows.length) {{
   sub['{KEY}'] = rows.map(row => row[0]+','+(row[1].find(n => n && names.indexOf(n)>=0 && ['DIRECT','GLOBAL','COMPATIBLE','PASS','REJECT','REJECT-DROP'].indexOf(n)<0) || row[2]));
   c['sub-rules'] = sub;
   c.rules = ['{ENTRY}'].concat(c.rules || []);
 }}
 return c;
}}
"#
    ))
}
fn matches_live(api: &Controller, lines: &[String]) -> Result<bool> {
    let rules = api.get("/rules")?;
    let has = rules["rules"]
        .as_array()
        .context("内核没有返回规则")?
        .iter()
        .any(|x| x["proxy"] == KEY || x["payload"] == KEY);
    Ok(has != lines.is_empty())
}

// A session is a RAM-only replacement for our own sub-rule. It never goes
// into the subscription script, backups, export or state.json.
pub(crate) enum Session<'a> {
    Games(Option<&'a [String]>),
    Shutdown,
}
pub(crate) fn session(
    api: &Controller,
    link: &Link,
    stable: Live<'_>,
    edit: Session<'_>,
) -> Result<()> {
    let owned = || -> Result<()> {
        let p = current()?;
        ensure!(
            p.id == link.profile
                && p.file == link.file
                && fs::read_to_string(p.path)? == link.installed,
            "订阅发生变化，已停止同步游戏端口"
        );
        Ok(())
    };
    owned()?;
    let mut base = runtime()?;
    let entry = ENTRY.replace(KEY, SESSION);
    ensure!(
        (!stable.lines.is_empty() || stable.forward.active())
            && base["sub-rules"].get(SESSION).is_none()
            && !base["rules"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r == &entry)),
        "游戏子规则名称冲突"
    );
    strip(&mut base, true)?;
    let stable_config = stable.forward.config(&base, stable.lines)?;
    let mut proposed = match edit {
        Session::Shutdown => inject(&base, stable.lines)?,
        Session::Games(_) => stable_config.clone(),
    };
    let mut expected = KEY;
    if let Session::Games(Some(lines)) = edit {
        ensure!(!stable.lines.is_empty(), "未配置游戏规则");
        let config = api.get("/configs")?;
        ensure!(
            config["mode"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("rule"))
                && config["find-process-mode"] != "off",
            "请启用规则模式和进程匹配"
        );
        proposed["rules"][0] = json!(entry);
        proposed["sub-rules"]
            .as_object_mut()
            .context("子规则格式无效")?
            .remove(KEY);
        proposed["sub-rules"][SESSION] = json!(lines);
        expected = SESSION;
    }
    let live = api.get("/rules")?;
    let first = &live["rules"][0];
    ensure!(
        (stable.lines.is_empty() && matches!(edit, Session::Shutdown) && matches_live(api, &[])?)
            || ((first["proxy"] == KEY || first["proxy"] == SESSION)
                && first["extra"]["disabled"] != true),
        "当前首条规则不属于 Winarter"
    );
    owned()?;
    let result = api.reload(&proposed).and_then(|_| {
        let live = api.get("/rules")?;
        ensure!(
            if stable.lines.is_empty() {
                matches_live(api, &[])?
            } else {
                live["rules"][0]["proxy"] == expected
            },
            "临时分流配置未确认"
        );
        owned()
    });
    if result.is_err() && owned().is_ok() {
        api.reload(&stable_config)
            .context("游戏端口恢复失败，请重新激活订阅")?;
    }
    result
}
#[derive(Serialize, Deserialize)]
struct Pending {
    before: String,
    after: String,
    file: String,
    profile: String,
}
pub fn recover(link: &Option<Link>) -> Result<()> {
    let Some(p) = storage::load::<Option<Pending>>("pending.json")? else {
        return Ok(());
    };
    let current = current()?;
    ensure!(
        p.file == current.file && p.profile == current.id,
        "接入操作中断，请切回原订阅再恢复"
    );
    let old = fs::read_to_string(&current.path)?;
    ensure!(
        old == p.before || old == p.after,
        "脚本已在外部更改，请人工检查备份"
    );
    let expected = if link.as_ref().is_some_and(|l| l.installed == p.after)
        || link.is_none() && !p.after.starts_with(BEGIN)
    {
        p.after
    } else {
        p.before
    };
    if old != expected {
        storage::write(&current.path, expected.as_bytes())?
    }
    storage::save("pending.json", &Value::Null)
}
pub struct Applied {
    pub link: Option<Link>,
    pub warnings: Vec<String>,
    pub lines: Vec<String>,
    pub(crate) forward: Forward,
}
// Verge rebuilds its generated YAML on activation. Until then an old entry
// can remain there even after we restored the script and live config.
fn snapshot(profile: &Profile, original: &str, cfg: &Value) -> Result<()> {
    storage::save(
        "script-backup.json",
        &json!({
            "profile": profile.id, "file": profile.file, "original": original,
            "retired": cfg["sub-rules"][KEY]
        }),
    )
}
fn known_entry(profile: &Profile, original: &str, cfg: &Value) -> bool {
    let Ok(backup) = storage::load::<Value>("script-backup.json") else {
        return false;
    };
    backup["profile"] == profile.id
        && backup["file"] == profile.file
        && backup["original"] == original
        && backup["retired"].is_array()
        && backup["retired"] == cfg["sub-rules"][KEY]
        && cfg["rules"]
            .as_array()
            .is_some_and(|r| r.iter().any(|s| s == ENTRY))
}
// An offline restore may only undo a byte-for-byte match to our installation.
// We cannot verify an offline core, so the UI explicitly asks for reactivation.
pub fn detach_offline(old: &Option<Link>, commit: impl FnOnce() -> Result<()>) -> Result<()> {
    recover(old)?;
    let link = old.as_ref().context("尚未接入")?;
    let profile = current()?;
    ensure!(
        link.file == profile.file && link.profile == profile.id,
        "请切回原订阅"
    );
    ensure!(
        fs::read_to_string(&profile.path)? == link.installed,
        "扩展脚本已在外部修改，无法自动还原"
    );
    snapshot(&profile, &link.original, &runtime().unwrap_or_default())?;
    storage::save(
        "pending.json",
        &Pending {
            before: link.installed.clone(),
            after: link.original.clone(),
            profile: profile.id.clone(),
            file: profile.file.clone(),
        },
    )?;
    ensure!(
        fs::read_to_string(&profile.path)? == link.installed && current()?.id == profile.id,
        "订阅刚刚发生变动，已取消"
    );
    storage::write(&profile.path, link.original.as_bytes())?;
    if let Err(e) = commit() {
        recover(old)?;
        return Err(e);
    }
    let _ = storage::save("pending.json", &Value::Null);
    Ok(())
}
pub(crate) fn apply(
    old: &Option<Link>,
    policy: Option<&Policy>,
    previous: Option<Live<'_>>,
    failed: &mut HashSet<String>,
    commit: impl FnOnce(&Applied) -> Result<()>,
) -> Result<Applied> {
    recover(old)?;
    let profile = current()?;
    let before = fs::read_to_string(&profile.path)?;
    let original = if let Some(link) = old {
        ensure!(
            link.profile == profile.id && link.file == profile.file,
            "请切回接入时的订阅，再操作或解除接入"
        );
        ensure!(
            link.installed == before,
            "订阅扩展已在外部修改，已停止覆盖。请先检查原脚本备份"
        );
        &link.original
    } else {
        ensure!(policy.is_some(), "尚未接入");
        &before
    };
    let mut base = runtime()?;
    let api = Controller::from(&base)?;
    let mode = api.get("/configs")?;
    ensure!(
        policy.is_none()
            || mode["mode"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("rule")),
        "请先在 Verge 启用规则模式"
    );
    let proxies = api.get("/proxies")?;
    let (lines, warnings) = if let Some(p) = policy {
        p.validate_link()?;
        p.compile(Some(&usable(&proxies, failed)))?
    } else {
        (vec![], vec![])
    };
    let after = if let Some(p) = policy {
        script(original, p)?
    } else {
        original.clone()
    };
    let link = policy.map(|_| Link {
        profile: profile.id.clone(),
        file: profile.file.clone(),
        original: original.clone(),
        installed: after.clone(),
    });
    let forward = Forward::prepare(policy, &lines, &mode, &base)?;
    let done = Applied {
        forward,
        link,
        warnings,
        lines,
    };
    let retired = old.is_none() && known_entry(&profile, original, &base);
    let mut rollback = base.clone();
    strip(&mut base, old.is_some() || retired)?;
    if retired && matches_live(&api, &[])? {
        rollback = base.clone();
    }
    if let Some(prev) = previous {
        rollback = prev.forward.config(&base, prev.lines)?
    }
    let proposed = done.forward.config(&base, &done.lines)?;
    // Save only the user's extension script. Do not duplicate proxy credentials or subscription URLs.
    if old.is_none() || policy.is_none() {
        snapshot(&profile, original, &runtime()?)?
    }
    storage::save(
        "pending.json",
        &Pending {
            before: before.clone(),
            after: after.clone(),
            file: profile.file.clone(),
            profile: profile.id.clone(),
        },
    )?;
    ensure!(
        fs::read_to_string(&profile.path)? == before && current()?.id == profile.id,
        "订阅刚刚发生变动，已取消"
    );
    if after != before {
        storage::write(&profile.path, after.as_bytes())?;
    }
    let outcome = (|| -> Result<()> {
        api.reload(&proposed)?;
        done.forward.verify(
            mode["mixed-port"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0),
        )?;
        ensure!(matches_live(&api, &done.lines)?, "内核未加载预期规则");
        ensure!(
            current()?.id == profile.id && fs::read_to_string(&profile.path)? == after,
            "订阅发生变动"
        );
        commit(&done)
    })();
    if let Err(e) = outcome {
        if current().ok().is_none_or(|p| p.id != profile.id)
            || fs::read_to_string(&profile.path)? != after
        {
            bail!("订阅并发变化，请检查脚本备份并重新激活原订阅")
        }
        if after != before {
            storage::write(&profile.path, before.as_bytes())?;
        }
        if api.reload(&rollback).is_err() {
            bail!("脚本已恢复，内核状态未确认，请重新激活订阅。{e}")
        }
        storage::save("pending.json", &Value::Null)?;
        bail!("应用失败，已恢复旧配置。{e}")
    }
    let _ = storage::save("pending.json", &Value::Null);
    Ok(done)
}
