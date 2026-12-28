use crate::{
    http::Controller,
    rules::*,
    storage::{self, verge, yaml},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::PathBuf,
};
const SCRIPT_LIMIT: u64 = 4 * 1024 * 1024;
const RECOVERY_LIMIT: u64 = 64 * 1024 * 1024;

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
    current_with_limit(SCRIPT_LIMIT)
}
fn current_with_limit(limit: u64) -> Result<Profile> {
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
        path.is_file() && !path.is_symlink() && path.metadata()?.len() < limit,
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
pub(crate) fn unreachable(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind;
    error.downcast_ref::<std::io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            ErrorKind::ConnectionRefused
                | ErrorKind::NotFound
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::NotConnected
                | ErrorKind::TimedOut
                | ErrorKind::WouldBlock
        )
    })
}
#[cfg(test)]
#[test]
fn offline_edits_require_transport_failure() {
    for kind in [
        std::io::ErrorKind::NotFound,
        std::io::ErrorKind::ConnectionRefused,
        std::io::ErrorKind::TimedOut,
    ] {
        assert!(unreachable(
            &anyhow::Error::new(std::io::Error::from(kind)).context("controller")
        ));
    }
    assert!(!unreachable(
        &std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()
    ));
    assert!(!unreachable(&anyhow::anyhow!("控制接口拒绝请求 HTTP 503")));
}
pub fn targets(v: &Value) -> Vec<String> {
    let mut names: Vec<_> = v["proxies"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.iter())
        .filter(|(name, p)| {
            proxy_name(name)
                && !matches!(
                    p["type"].as_str(),
                    Some("Direct" | "Reject" | "Pass" | "Compatible")
                )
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
            if p["all"].is_array() || p["now"].as_str().is_some_and(|s| !s.is_empty()) {
                // Groups do not necessarily publish a delay sample of their
                // own. Re-evaluate their current members on each observation.
                failed.remove(name);
            } else if p["alive"] == false {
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
    // Build the reverse edges once. A selector depends on its selected member,
    // a load balancer needs one good member, a relay needs the whole chain.
    // Only propagate from real leaves. Cycles with no usable exit stay unavailable.
    let Some(proxies) = v["proxies"].as_object() else {
        return HashSet::new();
    };
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut needed: HashMap<&str, usize> = HashMap::new();
    let mut ready = VecDeque::new();
    for (key, p) in proxies {
        let name = key.as_str();
        if !proxy_name(name)
            || p["alive"] == false
            || failed.contains(name)
            || !p.is_object()
            || matches!(
                p["type"].as_str(),
                Some("Direct" | "Reject" | "Pass" | "Compatible")
            )
        {
            continue;
        }
        if let Some(members) = p["all"]
            .as_array()
            .filter(|_| matches!(p["type"].as_str(), Some("LoadBalance" | "Relay")))
        {
            needed.insert(
                name,
                if p["type"] == "Relay" {
                    members.len()
                } else {
                    1
                },
            );
            for member in members.iter().filter_map(Value::as_str) {
                parents.entry(member).or_default().push(name);
            }
        } else if let Some(next) = p["now"].as_str().filter(|s| !s.is_empty()) {
            needed.insert(name, 1);
            parents.entry(next).or_default().push(name);
        } else if !p["all"].is_array() {
            // No health sample yet is different from an explicit failure.
            ready.push_back(name);
        }
    }
    let mut result = HashSet::new();
    while let Some(child) = ready.pop_front() {
        if !result.insert(child.to_owned()) {
            continue;
        }
        for parent in parents.remove(child).unwrap_or_default() {
            if let Some(n) = needed.get_mut(parent).filter(|n| **n > 0) {
                *n -= 1;
                if *n == 0 {
                    ready.push_back(parent)
                }
            }
        }
    }
    result
}
fn strip(cfg: &mut Value, owned: bool) -> Result<()> {
    let rules = cfg["rules"].as_array_mut().context("运行配置缺少 rules")?;
    if rules.iter().any(|r| r == ENTRY) {
        ensure!(owned, "存在未接管的同名规则");
        rules.retain(|r| r != ENTRY)
    }
    if let Some(s) = cfg.get_mut("sub-rules").and_then(Value::as_object_mut) {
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
    for r in policy.routes() {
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
    let reserved = serde_json::to_string(RESERVED)?;
    let output = format!(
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
   sub['{KEY}'] = rows.map(row => row[0]+','+(row[1].find(n => n && names.indexOf(n)>=0 && {reserved}.indexOf(n)<0) || row[2]));
   c['sub-rules'] = sub;
   c.rules = ['{ENTRY}'].concat(c.rules || []);
 }}
 return c;
}}
"#
    );
    ensure!(
        (output.len() as u64) < SCRIPT_LIMIT,
        "生成后的订阅脚本达到 4 MiB，请先缩减原脚本或规则"
    );
    Ok(output)
}
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    Absent,
    Rules,
    Games,
    Invalid,
}
impl Entry {
    fn expected(lines: &[String]) -> Self {
        if lines.is_empty() {
            Self::Absent
        } else {
            Self::Rules
        }
    }
    pub(crate) fn matches(self, lines: &[String]) -> bool {
        self == Self::expected(lines) || (self == Self::Games && !lines.is_empty())
    }
    pub(crate) fn inspect(live: &Value) -> Result<Self> {
        let rows = live["rules"].as_array().context("内核没有返回规则")?;
        let mut found = Self::Absent;
        for (position, row) in rows.iter().enumerate() {
            let kind = match row["proxy"].as_str() {
                Some(KEY) => Self::Rules,
                Some(SESSION) => Self::Games,
                _ => continue,
            };
            if position != 0 || row["extra"]["disabled"] == true {
                return Ok(Self::Invalid);
            }
            found = kind;
        }
        Ok(found)
    }
    pub(crate) fn read(api: &Controller) -> Result<Self> {
        Self::inspect(&api.get("/rules")?)
    }
    fn confirm(self, api: &Controller) -> Result<()> {
        ensure!(
            Self::read(api)? == self,
            "内核未加载预期规则，请检查入口顺序和启用状态"
        );
        Ok(())
    }
}
fn matches_live(api: &Controller, lines: &[String]) -> Result<bool> {
    Ok(Entry::read(api)? == Entry::expected(lines))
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
    let mut expected = Entry::expected(stable.lines);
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
        expected = Entry::Games;
    }
    ensure!(
        Entry::read(api)?.matches(stable.lines),
        "当前首条规则不属于 Winarter"
    );
    owned()?;
    let result = api.reload(&proposed).and_then(|_| {
        expected.confirm(api)?;
        owned()
    });
    if result.is_err() && owned().is_ok() {
        api.reload(&stable_config)
            .and_then(|_| Entry::expected(stable.lines).confirm(api))
            .context("游戏端口恢复失败，请重新激活订阅")?;
    }
    result
}
// Older journals have no phase. They may have already reloaded the running core.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Phase {
    FileOnly,
    #[default]
    MayBeLive,
}
#[derive(Serialize, Deserialize)]
struct Pending {
    before: String,
    after: String,
    file: String,
    profile: String,
    #[serde(default)]
    phase: Phase,
}

fn same_script(p: &Profile, expected: &str) -> Result<()> {
    let now = current_with_limit(RECOVERY_LIMIT)?;
    ensure!(
        p.id == now.id && p.file == now.file,
        "当前为其他订阅，已暂停同步"
    );
    ensure!(
        fs::read_to_string(&now.path)? == expected,
        "订阅扩展已在外部修改，已停止覆盖。请先检查原脚本备份"
    );
    Ok(())
}

pub(crate) fn verify_link(link: &Link) -> Result<()> {
    let p = current()?;
    ensure!(
        p.id == link.profile && p.file == link.file,
        "当前为其他订阅，已暂停同步"
    );
    ensure!(
        fs::read_to_string(&p.path)? == link.installed,
        "订阅扩展已在外部修改，已暂停同步"
    );
    Ok(())
}

pub(crate) fn has_pending() -> Result<bool> {
    Ok(storage::load::<Option<Pending>>("pending.json")?.is_some())
}

impl Pending {
    // state.json is atomically replaced and is the only commit point.
    fn committed<'a>(&'a self, link: Option<&'a Link>) -> Result<&'a str> {
        if let Some(link) = link {
            ensure!(
                link.profile == self.profile
                    && link.file == self.file
                    && (link.installed == self.before || link.installed == self.after),
                "未完成的事务与本地接入记录不符"
            );
            return Ok(&link.installed);
        }
        match (
            self.before.starts_with(BEGIN),
            self.after.starts_with(BEGIN),
        ) {
            (false, true) => Ok(&self.before),
            (true, false) => Ok(&self.after),
            _ => bail!("未完成的接入缺少可核对的原始脚本"),
        }
    }
}

pub(crate) fn recover(
    link: Option<&Link>,
    lines: &[String],
    before_reload: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let Some(p) = storage::load::<Option<Pending>>("pending.json")? else {
        return Ok(());
    };
    // Legacy 0.1.11 could write a wrapper over the normal read limit. Only
    // this recovery path may read such a file and it must match the journal.
    let profile = current_with_limit(RECOVERY_LIMIT)?;
    ensure!(
        p.file == profile.file && p.profile == profile.id,
        "接入操作中断，请切回原订阅再恢复"
    );
    let expected = p.committed(link)?;
    ensure!(
        (expected.len() as u64) < SCRIPT_LIMIT,
        "恢复目标超出脚本上限，请检查脚本备份"
    );
    let old = fs::read_to_string(&profile.path)?;
    ensure!(
        old == p.before || old == p.after,
        "脚本已在外部更改，请人工检查备份"
    );
    if old != expected {
        same_script(&profile, &old)?;
        storage::write(&profile.path, expected.as_bytes())?;
    }
    same_script(&profile, expected)?;
    if p.phase == Phase::MayBeLive {
        // Do not restore a saved YAML snapshot. Rebuild from the current
        // profile and only our last committed rows. A listener will be
        // recreated by the normal refresh with fresh credentials if needed.
        let config = runtime()?;
        let api = Controller::from(&config)?;
        let live = Entry::read(&api).context("脚本已还原，等待内核上线确认恢复")?;
        let lines = if link.is_some() { lines } else { &[] };
        let mut base = config.clone();
        ensure!(
            base["sub-rules"].get(SESSION).is_none(),
            "原订阅存在同名临时规则，已暂停恢复"
        );
        strip(&mut base, true)?;
        if live != Entry::Absent || !lines.is_empty() || p.before != p.after {
            let restore = inject(&base, lines)?;
            same_script(&profile, expected)?;
            ensure!(runtime()? == config, "运行配置已变动，暂停恢复");
            before_reload()?;
            api.reload(&restore)
                .context("脚本已还原，运行中内核尚未恢复")?;
        }
        Entry::expected(lines).confirm(&api)?;
        same_script(&profile, expected)?;
    }
    storage::save("pending.json", &Value::Null)
}
pub struct Applied {
    pub link: Option<Link>,
    pub warnings: Vec<String>,
    pub lines: Vec<String>,
    pub(crate) regional: crate::region::State,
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
    ensure!(!has_pending()?, "上次接入尚未恢复，暂时无法离线解除");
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
            phase: Phase::FileOnly,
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
        recover(old.as_ref(), &[], || Ok(()))?;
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
    previous_region: &crate::region::State,
    commit: impl FnOnce(&Applied) -> Result<()>,
) -> Result<Applied> {
    ensure!(!has_pending()?, "上次接入尚未恢复，暂时无法同步");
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
    let mut regional = crate::region::State::default();
    let (lines, warnings) = if let Some(p) = policy {
        p.validate_link()?;
        let available = usable(&proxies, failed);
        if old.is_some() {
            regional.clone_from(previous_region);
        }
        regional.update(p, &proxies, &available);
        p.compile_with(Some(&available), &regional.plan)?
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
        regional,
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
    // Once Verge can see the new script, it may load it even before our
    // explicit PUT (for instance when Verge or the whole machine restarts).
    let pending = Pending {
        phase: Phase::MayBeLive,
        before: before.clone(),
        after: after.clone(),
        file: profile.file.clone(),
        profile: profile.id.clone(),
    };
    storage::save("pending.json", &pending)?;
    same_script(&profile, &before)?;
    if after != before {
        storage::write(&profile.path, after.as_bytes())?;
    }
    let outcome = (|| -> Result<()> {
        same_script(&profile, &after)?;
        api.reload(&proposed)?;
        done.forward.verify(
            mode["mixed-port"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0),
        )?;
        Entry::expected(&done.lines).confirm(&api)?;
        same_script(&profile, &after)?;
        commit(&done)
    })();
    if let Err(e) = outcome {
        if same_script(&profile, &after).is_err() {
            bail!("订阅并发变化，请检查脚本备份并重新激活原订阅")
        }
        if after != before {
            storage::write(&profile.path, before.as_bytes())?;
        }
        let previous_entry = if rollback["rules"][0] == ENTRY {
            Entry::Rules
        } else {
            Entry::Absent
        };
        if api
            .reload(&rollback)
            .and_then(|_| previous_entry.confirm(&api))
            .is_err()
        {
            bail!("脚本已恢复，内核状态未确认，请重新激活订阅。{e}")
        }
        storage::save("pending.json", &Value::Null)?;
        bail!("应用失败，已恢复旧配置。{e}")
    }
    let _ = storage::save("pending.json", &Value::Null);
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_script_limit_counts_encoded_bytes_before_writes() {
        let p = Policy::default();
        let prefix = "function main(c){return c;}\n//";
        let base = script(prefix, &p).unwrap().len();
        let valid = format!("{prefix}{}", "x".repeat(SCRIPT_LIMIT as usize - base - 1));
        assert_eq!(script(&valid, &p).unwrap().len(), SCRIPT_LIMIT as usize - 1);
        for suffix in ["x", "xx", "测"] {
            assert!(script(&(valid.clone() + suffix), &p)
                .unwrap_err()
                .to_string()
                .contains("4 MiB"));
        }
    }
    #[test]
    fn reserved_names_are_never_compiled_as_user_targets() {
        for name in RESERVED {
            let mut policy:Policy=serde_json::from_value(json!({
                "defaultProxy":"Fallback", "rules":[
                    {"id":"n","domain":"n.test","app":"","action":"named","target":name,"backup":name}
                ]
            })).unwrap();
            policy.normalize().unwrap();
            let mut known = HashSet::from(["Fallback".to_string(), (*name).to_owned()]);
            for available in [None, Some(&known)] {
                assert_eq!(
                    policy.compile(available).unwrap().0,
                    ["DOMAIN-SUFFIX,n.test,Fallback"]
                );
            }
            let cfg = json!({"proxies":{(*name):{"alive":true}}});
            assert!(!targets(&cfg).contains(&name.to_string()));
            assert!(script("", &policy)
                .unwrap()
                .contains(&serde_json::to_string(RESERVED).unwrap()));
            policy.default_proxy = (*name).into();
            known.remove("Fallback");
            for available in [None, Some(&known)] {
                assert_eq!(
                    policy.compile(available).unwrap().0,
                    ["DOMAIN-SUFFIX,n.test,REJECT"]
                );
            }
        }
    }
    #[test]
    fn groups_follow_health_and_ignore_cycles_without_exits() {
        let mut v = json!({"proxies":{
            "A":{"alive":false}, "B":{"alive":false}, "New":{"type":"Socks5"},
            "Pool":{"type":"LoadBalance","alive":true,"now":"","all":["A","B"]},
            "Select":{"type":"Selector","now":"Pool","all":["Pool","New"]},
            "Nested":{"type":"LoadBalance","all":["Select","New"]},
            "Chain":{"type":"Relay","all":["A","New"]},
            "P":{"type":"LoadBalance","all":["Q"]},"Q":{"now":"P"},
            "CycleWithExit":{"type":"LoadBalance","all":["CycleWithExit","New"]}
        }});
        let mut failed = HashSet::new();
        let first = usable(&v, &mut failed);
        for n in ["A", "B", "Pool", "Select", "Chain", "P", "Q"] {
            assert!(!first.contains(n), "{n}");
        }
        for n in ["New", "Nested", "CycleWithExit"] {
            assert!(first.contains(n), "{n}");
        }
        v["proxies"]["A"]["alive"] = json!(true);
        assert!(!usable(&v, &mut failed).contains("Pool"));
        v["proxies"]["A"]["history"] = json!([{"delay":20}]);
        v["proxies"]["Pool"]["alive"] = json!(false);
        assert!(!usable(&v, &mut failed).contains("Pool"));
        v["proxies"]["Pool"]["alive"] = json!(true);
        let restored = usable(&v, &mut failed);
        for n in ["A", "Pool", "Select", "Chain"] {
            assert!(restored.contains(n), "{n}");
        }
    }
    #[test]
    fn live_entry_requires_a_single_enabled_first_target() {
        let rows = |items: Value| Entry::inspect(&json!({"rules":items})).unwrap();
        let enabled = json!({"proxy":KEY,"extra":{"disabled":false}});
        let lines = vec!["DOMAIN,one.test,DIRECT".to_owned()];
        for bad in [
            json!([{"proxy":KEY,"extra":{"disabled":true}}]),
            json!([{"proxy":"DIRECT"},enabled]),
            json!([enabled, enabled]),
            json!([enabled,{"proxy":SESSION}]),
            json!([{"proxy":"DIRECT","payload":KEY}]),
        ] {
            assert!(!rows(bad).matches(&lines));
        }
        assert_eq!(rows(json!([enabled])), Entry::Rules);
        assert!(rows(json!([{"proxy":SESSION}])).matches(&lines));
        assert!(!rows(json!([{"proxy":SESSION}])).matches(&[]));
        assert!(rows(json!([{"proxy":"DIRECT"}])).matches(&[]));
        assert!(Entry::inspect(&json!({})).is_err());
    }
    #[test]
    fn committed_state_decides_recovery_for_link_edit_and_unlink() {
        let managed = format!("{BEGIN}demo");
        let old = Link {
            profile: "abc".into(),
            file: "test.js".into(),
            installed: managed.clone(),
            original: "original".into(),
        };
        let mut p: Pending = serde_json::from_value(
            json!({"before":old.original,"after":managed,"file":old.file,"profile":old.profile}),
        )
        .unwrap();
        assert!(p.phase == Phase::MayBeLive);
        assert_eq!(p.committed(None).unwrap(), old.original);
        assert_eq!(p.committed(Some(&old)).unwrap(), managed);
        std::mem::swap(&mut p.before, &mut p.after);
        assert_eq!(p.committed(None).unwrap(), old.original);
        assert_eq!(p.committed(Some(&old)).unwrap(), managed);
        p.after = format!("{BEGIN}new");
        assert_eq!(p.committed(Some(&old)).unwrap(), managed);
        assert!(p.committed(None).is_err());
        let newer = Link {
            installed: p.after.clone(),
            ..old
        };
        assert_eq!(p.committed(Some(&newer)).unwrap(), p.after);
        p.profile = "elsewhere".into();
        assert!(p.committed(Some(&newer)).is_err());
    }
}
