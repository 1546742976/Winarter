use crate::{
    discovery,
    games::{self, Accelerator, Routes},
    http::Controller,
    rules::*,
    storage,
    verge::{self, Applied, Link},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use uuid::Uuid;
mod edge_view;
mod proxy_retry;

struct TabSnapshot {
    received: Instant,
    hosts: Vec<String>,
    granted: bool,
    app: String,
    runtime_version: Option<String>,
    worker_version: Option<String>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Db {
    policy: Policy,
    rev: u64,
    link: Option<Link>,
    #[serde(default)]
    lines: Vec<String>,
    // policy is the user's latest choice. link and lines always describe
    // the last committed Verge installation, including while offline.
    #[serde(
        default,
        rename = "pendingSync",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pending_sync: bool,
}
// Polling can observe a broken entry indefinitely. Do not keep rewriting a
// user's subscription when the core repeatedly rejects the same change.
#[derive(Default)]
struct ReloadBudget {
    runtime: Option<std::time::SystemTime>,
    last: Option<Instant>,
    attempts: u8,
}
impl ReloadBudget {
    fn take(&mut self, stamp: Option<std::time::SystemTime>, now: Instant) -> Result<bool> {
        if stamp != self.runtime {
            *self = Self {
                runtime: stamp,
                ..Self::default()
            };
        }
        ensure!(
            self.attempts < 3,
            "自动重载已暂停，检查订阅后可点击重新检测"
        );
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < Duration::from_secs(20))
        {
            return Ok(false);
        }
        self.attempts += 1;
        self.last = Some(now);
        Ok(true)
    }
}
#[derive(Default)]
pub struct Engine {
    db: Db,
    api: Option<Controller>,
    online: bool,
    mode: String,
    version: String,
    names: Vec<String>,
    available: HashSet<String>,
    failed: HashSet<String>,
    regional: crate::region::State,
    health_checks: proxy_retry::HealthChecks,
    probe_cursor: usize,
    synced_runtime: Option<std::time::SystemTime>,
    alerts: Vec<String>,
    conns: Vec<Value>,
    game_sample: Option<(Instant, games::Report)>,
    accelerators: Vec<Accelerator>,
    routes: Routes,
    forward: verge::Forward,
    history: Vec<String>,
    active_ids: HashSet<String>,
    gateway_ids: HashSet<String>,
    core_sample: Option<[u64; 2]>,
    gateway_sample: [u64; 2],
    recovery_pending: bool,
    history_fault: bool,
    totals: [u64; 2],
    speed: [u64; 2],
    last: Option<Instant>,
    last_refresh: Option<Instant>,
    refresh_needed: bool,
    desktop: Option<Instant>,
    tabs: HashMap<String, TabSnapshot>,
    pub exiting: bool,
    fault: String,
    guard: String,
    pub(crate) direct_status: String,
    #[cfg(windows)]
    pub(crate) gateway: crate::gateway::Hub,
    pub(crate) bypass_port: u16,
    pub(crate) bypass_status: String,
    applied: bool,
    retry: ReloadBudget,
    recovery_retry: ReloadBudget,
    conflicts: Value,
    last_notice: Option<Instant>,
    notice: u8,
    process_off: bool,
    mixed_port: u16,
    tun: Option<bool>,
}
fn runtime_stamp() -> Option<std::time::SystemTime> {
    storage::verge()
        .ok()?
        .join("clash-verge.yaml")
        .metadata()
        .ok()?
        .modified()
        .ok()
}
fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

pub fn matches(r: &Rule, c: &Value) -> bool {
    r.matches(
        c["app"].as_str().unwrap_or_default(),
        c["host"].as_str().unwrap_or_default(),
    )
}
fn same_site(a: &Rule, b: &Rule) -> bool {
    a.domain == b.domain && same_app(&a.app, &b.app) && a.exact == b.exact
}
fn for_browser(rule: &Rule, app: &str) -> bool {
    app_covers(&rule.app, app)
}
fn edit_browser_rule(
    policy: &Policy,
    site: &str,
    app: &str,
    mut rule: Rule,
    remove: bool,
) -> Result<Policy> {
    ensure!(!site.is_empty(), "无法识别网站");
    ensure!(
        rule.domain == site && for_browser(&rule, app),
        "网站或应用不匹配"
    );
    ensure!(rule.action != Action::Block, "不支持的操作");
    let mut next = policy.clone();
    if let Some(i) = next.rules.iter().position(|x| x.id == rule.id) {
        let previous = &next.rules[i];
        ensure!(
            previous.domain == site && for_browser(previous, app),
            "这条规则不属于当前网站或浏览器，请重新打开扩展"
        );
        if remove {
            next.rules.remove(i);
        } else {
            next.rules[i] = rule;
        }
    } else {
        ensure!(!remove, "当前网站没有单独的规则");
        if let Some(existing) = next.rules.iter_mut().find(|x| same_site(x, &rule)) {
            rule.id = existing.id.clone();
            *existing = rule;
        } else {
            rule.id = Uuid::new_v4().to_string();
            next.rules.insert(0, rule);
        }
    }
    next.normalize()?;
    Ok(next)
}
fn browser_rules(policy: &Policy, app: &str) -> Vec<Value> {
    // Only website filters belong in the browser. A matching process-only
    // rule stops traversal exactly where it stops in the core.
    policy
        .routes()
        .filter(|r| for_browser(r, app))
        .take_while(|r| !r.domain.is_empty())
        .map(|r| {
            json!({
                "domain": r.domain,
                "exact": r.exact,
                "block": matches!(r.action, Action::Proxy | Action::Named | Action::Block)
            })
        })
        .collect()
}
impl Engine {
    pub fn start() -> Result<Self> {
        let mut db: Db = storage::load("state.json")?;
        db.policy.normalize()?;
        let loaded = if db.policy.history {
            storage::load::<Vec<String>>("history.json")
        } else {
            Ok(vec![])
        };
        let history_fault = loaded.is_err();
        let history = loaded
            .unwrap_or_default()
            .into_iter()
            .take(500)
            .filter_map(|s| domain(&s).ok().filter(|d| !d.is_empty()))
            .collect();
        let recovery_pending = verge::has_pending().unwrap_or(true);
        let conflicts = db.policy.conflicts();
        Ok(Self {
            db,
            conflicts,
            history,
            history_fault,
            recovery_pending,
            ..Self::default()
        })
    }
    fn preferences_only(&self, p: &Policy) -> bool {
        let mut old = self.db.policy.clone();
        for (r, new) in old.rules.iter_mut().zip(&p.rules) {
            r.game_ports = new.game_ports;
            r.game_mode = new.game_mode.clone();
            r.accelerator.clone_from(&new.accelerator);
        }
        old.history = p.history;
        old.history_paused = p.history_paused;
        old.protect = p.protect;
        old.keep_direct = p.keep_direct;
        p != &self.db.policy && *p == old
    }
    fn save_policy(&mut self, mut p: Policy, linked: bool, local_edit: bool) -> Result<()> {
        p.normalize()?;
        if p.bypass_clash && !self.db.policy.bypass_clash {
            ensure!(
                cfg!(windows) && linked && self.online,
                "请先接入运行中的 Windows Clash Verge"
            );
            ensure!(self.tun == Some(false), "请先关闭 Clash 的 TUN 模式");
        }
        let preferences_only = linked == self.db.link.is_some() && self.preferences_only(&p);
        ensure!(
            !verge::has_pending()?,
            "上次操作尚未恢复，请先重新检测 Clash"
        );
        let mut next = self.db.clone();
        next.policy = p;
        next.rev += 1;
        // The user can click immediately after closing Verge, before the
        // regular poll notices. Only defer before attempting any write.
        let defer = if local_edit && linked && !preferences_only {
            let link = self.db.link.as_ref().context("请先接入 Clash")?;
            verge::verify_link(link)?;
            // A working controller can still report invalid credentials,
            // conflicting ownership or an incomplete reload. None is offline.
            let api = verge::controller()?;
            match api.get("/configs") {
                Ok(_) => false,
                Err(e) if verge::unreachable(&e) => true,
                Err(e) => return Err(e),
            }
        } else {
            false
        };
        if defer {
            // Never defer attach/detach, a failed transaction or an automatic
            // retry. Keep the original script intact until ownership is checked
            // against the live profile again.
            ensure!(self.db.link.is_some(), "请先接入 Clash");
            next.policy.validate_link()?;
            let link = self.db.link.as_ref().context("请先接入 Clash")?;
            verge::script(&link.original, &next.policy)?;
            verge::verify_link(link)?;
            next.pending_sync = true;
            storage::save("state.json", &next)?;
            self.alerts.clear();
            self.applied = false;
        } else if !preferences_only && (linked || self.db.link.is_some()) {
            let mut staged = next.clone();
            staged.pending_sync = false;
            // An automatic retry can start with applied=false even while the
            // last committed rows are still live. The generated YAML can lag
            // behind that state until Verge itself rebuilds the subscription.
            let previous = self.db.link.as_ref().map(|_| verge::Live {
                lines: &self.db.lines,
                forward: &self.forward,
            });
            let done = verge::apply(
                &self.db.link,
                linked.then_some(&next.policy),
                previous,
                &mut self.failed,
                &self.regional,
                |a: &Applied| {
                    staged.link = a.link.clone();
                    staged.lines = a.lines.clone();
                    storage::save("state.json", &staged)
                },
            )?;
            next = staged;
            self.forward = done.forward;
            self.regional = done.regional;
            self.alerts = done.warnings;
            self.applied = linked;
            self.routes.reset();
            self.synced_runtime = runtime_stamp();
            if !linked {
                self.failed.clear();
            }
            self.refresh_needed = true;
        } else {
            storage::save("state.json", &next)?;
        }
        let history_changed = self.db.policy.history != next.policy.history;
        if !preferences_only {
            self.conflicts = next.policy.conflicts();
        }
        self.db = next;
        self.fault.clear();
        self.retry = ReloadBudget::default();
        if history_changed {
            self.history.clear();
            self.history_fault = storage::save("history.json", &self.history).is_err();
        }
        Ok(())
    }
    fn update(&mut self, api: &Controller, full: bool) -> Result<()> {
        if full {
            let config = api.get("/configs")?;
            self.mixed_port = config["mixed-port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .unwrap_or(0);
            self.tun = config["tun"]["enable"].as_bool();
            self.process_off = config["find-process-mode"] == "off";
            self.mode = config["mode"].as_str().unwrap_or_default().to_string();
            self.version = api.get("/version")?["version"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let targets = api.get("/proxies")?;
            self.names = verge::targets(&targets);
            self.applied = false;
            if let Some(link) = &self.db.link {
                if let Err(error) = verge::verify_link(link) {
                    // Keep the active profile visible, but never import failures
                    // from a different subscription into the attached profile.
                    self.available = verge::usable(&targets, &mut HashSet::new());
                    self.routes.reset();
                    self.fault = format!("同步暂停 · {error}");
                    return self.refresh_traffic(api);
                }
            } else {
                self.failed.clear();
            }
            self.available = verge::usable(&targets, &mut self.failed);
            if let Some(link) = &self.db.link {
                if self.fault.starts_with("同步暂停") {
                    self.fault.clear()
                }
                let entry = verge::Entry::read(api)?;
                self.routes.observe(entry == verge::Entry::Games);
                self.applied =
                    self.mode.eq_ignore_ascii_case("rule") && entry.matches(&self.db.lines);
                self.regional
                    .update(&self.db.policy, &targets, &self.available);
                let (lines, warnings) = self
                    .db
                    .policy
                    .compile_with(Some(&self.available), &self.regional.plan)?;
                self.alerts = warnings;
                let stamp = runtime_stamp();
                // Verge may rebuild its script with the same entry name but new
                // target names. Check the generated rows once per file change.
                let changed = if stamp != self.synced_runtime {
                    let config = verge::runtime()?;
                    !lines.is_empty() && config["sub-rules"][KEY] != json!(lines)
                } else {
                    false
                };
                let needs_forward = self.db.policy.bypass_clash
                    && self.tun == Some(false)
                    && (!self.forward.active() || self.forward.verify(self.mixed_port).is_err());
                // Regenerate a pre-0.1.12 wrapper only if its old built-in
                // exclusion list could actually change a saved target.
                let needs_reserved_update = (self.db.policy.default_proxy == "PASS-RULE"
                    || self
                        .db
                        .policy
                        .rules
                        .iter()
                        .any(|r| r.backup == "PASS-RULE" || r.target == "PASS-RULE"))
                    && !matches!(verge::script(&link.original, &self.db.policy), Ok(expected) if expected == link.installed);
                if self.db.pending_sync
                    || lines != self.db.lines
                    || changed
                    || needs_forward
                    || needs_reserved_update
                {
                    self.applied = false;
                }
                if self.applied {
                    self.synced_runtime = stamp;
                    self.retry = ReloadBudget::default();
                    self.fault.clear();
                } else if self.mode.eq_ignore_ascii_case("rule") {
                    match self.retry.take(stamp, Instant::now()) {
                        Err(e) => self.fault = e.to_string(),
                        Ok(false) => {}
                        Ok(true) => {
                            if let Err(e) = self.save_policy(self.db.policy.clone(), true, false) {
                                self.fault = e.to_string();
                                self.applied = false;
                                self.recovery_pending = verge::has_pending().unwrap_or(true);
                            }
                        }
                    }
                }
            }
        }
        self.refresh_traffic(api)
    }
    fn refresh_traffic(&mut self, api: &Controller) -> Result<()> {
        let raw = api.get("/connections")?;
        self.conns = discovery::connections(&raw);
        self.record_traffic(Some([
            number(&raw["downloadTotal"]),
            number(&raw["uploadTotal"]),
        ]));
        Ok(())
    }
    fn record_traffic(&mut self, sample: Option<[u64; 2]>) {
        #[cfg(windows)]
        let gateway = self.gateway.merge(&mut self.conns);
        #[cfg(not(windows))]
        let gateway = [0u64; 2];
        let now = Instant::now();
        let secs = self
            .last
            .map(|t| now.duration_since(t).as_secs_f64().max(0.01));
        for i in 0..2 {
            let core_delta = sample
                .zip(self.core_sample)
                .map_or(0, |(current, last)| current[i].saturating_sub(last[i]));
            let local_delta = gateway[i].saturating_sub(self.gateway_sample[i]);
            self.speed[i] = secs.map_or(0, |s| {
                (core_delta.saturating_add(local_delta) as f64 / s) as u64
            });
            self.totals[i] = gateway[i].saturating_add(sample.map_or(0, |x| x[i]));
        }
        self.last = Some(now);
        self.gateway_sample = gateway;
        self.core_sample = sample;
        self.observe_hosts(sample.is_some());
    }
    fn observe_hosts(&mut self, core_observed: bool) {
        // A failed core poll contains no evidence that its previous connections
        // closed. The independent ingress continues to supply fresh IDs.
        let enabled =
            !self.db.policy.history_paused && (self.db.policy.history || self.desktop.is_some());
        let mut current = HashSet::new();
        let mut local = HashSet::new();
        let mut recent = vec![];
        let mut hosts = HashSet::new();
        for c in &self.conns {
            let Some(id) = c["id"].as_str() else { continue };
            let Some(host) = c["host"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let is_new = if c["bypass"] == true {
                local.insert(id.to_owned());
                !self.gateway_ids.contains(id)
            } else {
                current.insert(id.to_owned());
                !self.active_ids.contains(id)
            };
            if enabled && is_new && hosts.insert(host) {
                recent.push(host.to_owned());
            }
        }
        if core_observed {
            self.active_ids = current;
        }
        self.gateway_ids = local;
        if recent.is_empty() {
            return;
        }
        recent.extend(
            self.history
                .iter()
                .filter(|s| !hosts.contains(s.as_str()))
                .cloned(),
        );
        recent.truncate(500);
        if recent != self.history {
            self.history = recent;
            if self.db.policy.history && !self.history_fault {
                self.history_fault = storage::save("history.json", &self.history).is_err()
            }
        }
    }
    #[cfg(windows)]
    pub(crate) fn should_scan_games(&self) -> bool {
        self.desktop.is_some()
            || self.routes.needed()
            || self
                .db
                .policy
                .rules
                .iter()
                .any(|r| (r.game_ports || r.accelerator_bypass) && !r.disabled)
    }
    #[cfg(windows)]
    pub(crate) fn games_detected(&mut self, sample: games::Report) {
        self.game_sample = Some((Instant::now(), sample));
    }
    fn update_games(&mut self) {
        self.accelerators = self
            .game_sample
            .as_ref()
            .filter(|(t, _)| t.elapsed() < Duration::from_secs(9))
            .map(|(_, sample)| sample.devices(&mut self.conns))
            .unwrap_or_default();
        for c in &mut self.conns {
            if let Some(fields) = c.as_object_mut() {
                fields.remove("loopback");
            }
        }
        let derived = if self.process_off {
            Default::default()
        } else {
            games::inherited(&self.db.policy, &self.accelerators, self.mixed_port)
        };
        #[cfg(windows)]
        self.gateway.publish(
            self.direct_input().bypass,
            self.db.rev,
            &self.db.policy,
            &self.db.lines,
            if self.online && self.applied {
                self.forward.lane.clone()
            } else {
                None
            },
            &derived,
        );
        if !self.online || !self.applied {
            return;
        }
        if let (Some(api), Some(link)) = (&self.api, &self.db.link) {
            if self.routes.needed()
                || (!self.accelerators.is_empty()
                    && self
                        .db
                        .policy
                        .rules
                        .iter()
                        .any(|r| (r.game_ports || r.accelerator_bypass) && !r.disabled))
            {
                self.routes.sync(
                    api,
                    link,
                    verge::Live {
                        lines: &self.db.lines,
                        forward: &self.forward,
                    },
                    &self.db.policy,
                    &derived,
                );
            }
        }
    }
    fn refresh(&mut self) {
        self.refresh_needed = true;
        self.retry = ReloadBudget::default();
        self.recovery_retry = ReloadBudget::default();
        self.tick();
    }
    pub fn tick(&mut self) {
        if self.health_checks.completed() {
            self.refresh_needed = true;
        }
        if self.desktop.is_some_and(|t| t.elapsed().as_secs() > 12)
            && crate::broker::single("desktop.lock").is_ok()
        {
            self.close_ui()
        }
        self.tabs.retain(|_, s| s.received.elapsed().as_secs() < 15);
        let full = self.refresh_needed
            || self
                .last_refresh
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(6));
        if full {
            self.refresh_needed = false;
            self.last_refresh = Some(Instant::now());
            self.api = verge::controller().ok();
        }
        let result = (|| -> Result<()> {
            if full {
                self.recovery_pending = verge::has_pending().unwrap_or(true);
                if self.recovery_pending {
                    verge::recover(self.db.link.as_ref(), &self.db.lines, || {
                        ensure!(
                            self.recovery_retry.take(runtime_stamp(), Instant::now())?,
                            "脚本已还原，等待重试确认内核"
                        );
                        Ok(())
                    })?;
                    self.recovery_pending = false;
                    self.recovery_retry = ReloadBudget::default();
                    self.forward = verge::Forward::default();
                    // The recovery PUT has already restored the committed rows.
                    // Reapplying the same rows from an older Verge YAML here
                    // would publish them twice and spuriously bump the revision.
                    self.synced_runtime = runtime_stamp();
                }
            }
            ensure!(!self.recovery_pending, "上次操作等待内核恢复确认");
            let api = self.api.clone().context("未检测到可用的本机控制接口")?;
            self.update(&api, full || !self.online)
        })();
        match result {
            Ok(()) => {
                self.online = true;
                if self.fault.starts_with("连接异常") {
                    self.fault.clear()
                }
            }
            Err(e) => {
                // A mode switch restarts Mihomo on the other pipe. Re-read
                // the controller on the next poll without replaying any edit.
                self.refresh_needed = self.online;
                self.online = false;
                self.applied = false;
                // A returning core is re-observed before any game routes
                // are rebuilt. Never reuse a stale port from the last session.
                self.routes.reset();
                self.conns.clear();
                self.record_traffic(None);
                if !self.recovery_pending || full || self.fault.is_empty() {
                    self.fault = format!("连接异常 · {e}");
                }
            }
        }
        self.update_games();
        self.guard = crate::guard::notify(
            &self.db.policy,
            self.db.link.is_some(),
            self.outage(),
            self.exiting,
            self.db.rev,
        );
        if self.applied && !self.db.pending_sync && !self.exiting {
            if let Some(api) = self.api.as_ref() {
                self.health_checks.schedule(api, &self.regional.plan.watch);
            }
        }
        self.notify();
    }
    fn notify(&mut self) {
        let (code, message) = if self.outage() && !self.online && self.db.policy.keep_direct {
            (3, "Clash 离线，代理规则暂停。加速器可独立运行。")
        } else if self.outage() {
            (3, "无法确认 Clash 规则状态，请检查代理与断网保护。")
        } else if self.db.link.is_some() && !self.alerts.is_empty() {
            if self.alerts.iter().any(|w| w.ends_with(" REJECT")) {
                (2, "代理和备用均不可用，已阻断受影响的规则。")
            } else if self.regional.plan.switches().next().is_some() {
                (1, "已切换到同地区可用节点，可在安全保护中查看。")
            } else {
                (1, "部分代理不可用，已切换到备用策略。")
            }
        } else {
            self.notice = 0;
            return;
        };
        if code != self.notice
            && (code > self.notice && self.notice != 0
                || self.last_notice.is_none_or(|n| n.elapsed().as_secs() > 45))
        {
            crate::platform::notify_status(message);
            self.last_notice = Some(Instant::now());
            self.notice = code;
        }
    }
    fn outage(&self) -> bool {
        self.db.link.is_some() && (!self.online || !self.applied)
    }
    #[cfg(windows)]
    pub(crate) fn direct_input(&self) -> crate::direct::Input {
        crate::direct::Input {
            enabled: self.db.policy.keep_direct && self.db.link.is_some() && !self.exiting,
            bypass: self.db.policy.bypass_clash
                && self.db.link.is_some()
                && !self.exiting
                && self.tun != Some(true)
                && (!self.online || self.tun == Some(false)),
            online: self.online,
            applied: self.applied,
            port: self.mixed_port,
        }
    }
    fn close_ui(&mut self) {
        self.desktop = None;
        if !self.db.policy.history {
            self.history.clear()
        }
    }
    fn view(&self) -> Value {
        let mut tabs: Vec<&str> = self
            .tabs
            .values()
            .flat_map(|s| s.hosts.iter().map(String::as_str))
            .collect();
        tabs.sort();
        tabs.dedup();
        let suggestion = self
            .names
            .iter()
            .find(|n| self.available.contains(*n))
            .map(String::as_str)
            .unwrap_or("");
        json!({
            "policy":self.db.policy, "rev":self.db.rev, "linked":self.db.link.is_some(),
            "pendingSync":self.db.pending_sync,"recoveryPending":self.recovery_pending,
            "directStatus":self.direct_status,
            "bypassPort":self.bypass_port,"bypassStatus":self.bypass_status,"tun":self.tun,
            "bypassCount":self.conns.iter().filter(|c|c["bypass"]==true).count(),
            "legacyDirectCount":self.conns.iter().filter(|c| c["bypass"]!=true && c["chain"].as_array().is_some_and(|chain|chain.first().is_some_and(|hop|hop=="DIRECT")) && self.db.policy.routes().find(|r|matches(r,c)).is_some_and(|r|r.action==Action::Direct)).count(),
            "platform": std::env::consts::OS,
            "online":self.online, "applied":self.applied, "mode":self.mode, "version":self.version,
            "transport":self.api.as_ref().filter(|_| self.online).map(Controller::transport).unwrap_or_default(),
            "targets":self.names, "suggestion":suggestion, "processOff":self.process_off,
            "warnings":self.alerts, "fault":self.fault, "guard":self.guard,
            "blockedProxyRules": self.applied.then(|| self.blocked_proxy_rules().count()),
            "regionSwitches":self.regional.plan.switches().filter(|_|self.applied).collect::<Vec<_>>(),
            "speed":self.speed, "totals":self.totals,
            "accelerators":self.accelerators, "gameRoutes":if self.applied {self.routes.active.as_slice()}else{&[]},
            "gameError":self.routes.error,
            "gameLibrary":self.game_sample.as_ref().filter(|(t,_)|t.elapsed()<Duration::from_secs(9)).map(|(_,s)|s.games.as_slice()).unwrap_or_default(),
            "unresolvedGames":self.game_sample.as_ref().filter(|(t,_)|t.elapsed()<Duration::from_secs(9)).map(|(_,s)|s.unresolved.as_slice()).unwrap_or_default(),
            "connections":self.conns.iter().take(1000).collect::<Vec<_>>(),
            "connectionCount":self.conns.len(), "history":self.history, "historyFault":self.history_fault, "tabs":tabs,
            "browsers":self.tabs.len(), "edge":self.edge_view(), "conflicts":self.conflicts
        })
    }
    fn reconnect(&mut self, id: &str) -> Result<Value> {
        ensure!(
            self.applied || self.bypass_port != 0,
            "请先将规则应用到 Clash"
        );
        let rule = self
            .db
            .policy
            .rules
            .iter()
            .find(|r| r.id == id && !r.disabled)
            .context("未找到该规则")?;
        let api = self.api.as_ref().filter(|_| self.applied);
        let live = if let Some(api) = api {
            discovery::connections(&api.get("/connections")?)
        } else {
            vec![]
        };
        #[cfg(windows)]
        let live = {
            let mut rows = live;
            self.gateway.merge(&mut rows);
            rows
        };
        let mut closed = 0;
        for c in live {
            if self.db.policy.routes().find(|r| matches(r, &c)) != Some(rule) {
                continue;
            }
            let Some(conn) = c["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()) else {
                continue;
            };
            #[cfg(windows)]
            if c["bypass"] == true {
                if self.gateway.close(conn) {
                    closed += 1;
                }
                continue;
            }
            if api.is_some_and(|api| {
                api.call("DELETE", &format!("/connections/{conn}"), None)
                    .is_ok()
            }) {
                closed += 1
            }
        }
        Ok(json!({"closed":closed}))
    }
    pub fn handle(&mut self, req: Value) -> Result<Value> {
        let op = req["op"].as_str().context("缺少操作")?;
        let rev = number(&req["rev"]);
        match op {
            // The application monitor does not represent an open window. Never
            // send it websites, connection metadata, targets or credentials.
            "proxyState" => {
                return Ok(json!({
                    "rev": self.db.rev, "online":self.online, "applied":self.applied,
                    "linked":self.db.link.is_some(), "processOff":self.process_off,
                    "mixedPort":self.mixed_port, "tun":self.tun,
                    "bypassPort":self.bypass_port,"bypassRequested":self.db.policy.bypass_clash,
                }))
            }
            "state" => {
                self.desktop = Some(Instant::now());
            }
            #[cfg(windows)]
            "rescanGames" => {
                games::request_rescan();
                return Ok(json!(true));
            }
            "refresh" => self.refresh(),
            "clearHistory" => {
                storage::save("history.json", &Vec::<String>::new())?;
                self.history_fault = false;
                self.history.clear()
            }
            "export" => return Ok(json!(self.db.policy.export()?)),
            "reconnect" => return self.reconnect(req["id"].as_str().unwrap_or_default()),
            "restoreOffline" => {
                ensure!(
                    req["rev"].as_u64() == Some(self.db.rev),
                    "规则已变化，请刷新"
                );
                ensure!(!self.online, "内核已恢复，请使用正常解除接入");
                let mut next = self.db.clone();
                next.link = None;
                next.lines.clear();
                next.pending_sync = false;
                next.rev += 1;
                verge::detach_offline(&self.db.link, || storage::save("state.json", &next))?;
                self.db = next;
                self.forward = verge::Forward::default();
                self.routes.reset();
                self.applied = false;
                self.failed.clear();
                self.regional = Default::default();
                self.alerts.clear();
                self.tick();
            }
            "preview" | "save" | "link" | "unlink" => {
                ensure!(
                    req["rev"].is_u64() && rev == self.db.rev,
                    "规则已更新，请刷新后重试"
                );
                let mut policy = if op == "link" || op == "unlink" {
                    self.db.policy.clone()
                } else {
                    serde_json::from_value(req["policy"].clone())?
                };
                if op == "link" {
                    ensure!(self.db.link.is_none(), "此订阅已接入");
                    if let Some(target) = req["defaultProxy"].as_str().filter(|n| !n.is_empty()) {
                        ensure!(
                            self.names.iter().any(|n| n == target),
                            "默认代理不存在，请重新选择"
                        );
                        policy.default_proxy = target.to_owned();
                    }
                }
                policy.normalize()?;
                if req["fix"] == true {
                    policy.fix()
                }
                if op == "preview" {
                    let preferences = self.preferences_only(&policy);
                    let conflicts = if preferences {
                        json!([])
                    } else {
                        policy.new_conflicts(&self.db.policy)
                    };
                    return Ok(
                        json!({"policy":policy,"conflicts":conflicts,"preferences":preferences}),
                    );
                }
                if op == "save"
                    && req["ignore"] != true
                    && policy.introduces_conflicts(&self.db.policy)
                {
                    bail!("规则冲突，请先检查顺序")
                }
                let linked = match op {
                    "link" => true,
                    "unlink" => false,
                    _ => self.db.link.is_some(),
                };
                self.save_policy(policy, linked, op == "save")?;
                self.refresh_needed = true;
                self.tick()
            }
            "test" => {
                let host = domain(req["domain"].as_str().unwrap_or(""))?;
                let app = req["app"].as_str().unwrap_or("");
                let result: Vec<_> = self
                    .db
                    .policy
                    .routes()
                    .filter(|r| r.matches(app, &host))
                    .collect();
                return Ok(json!({"rules":result,"host":host}));
            }
            "quitUi" => {
                self.close_ui();
                return Ok(json!(true));
            }
            "shutdown" => {
                if req["upgrade"] == true {
                    crate::guard::check_upgrade()?;
                }
                if let (Some(api), Some(link)) = (
                    self.api.as_ref().filter(|_| self.online && self.applied),
                    &self.db.link,
                ) {
                    self.routes.stop(
                        api,
                        link,
                        verge::Live {
                            lines: &self.db.lines,
                            forward: &self.forward,
                        },
                    )?;
                }
                self.exiting = true;
                self.close_ui();
                self.guard = crate::guard::notify(&self.db.policy, false, false, true, self.db.rev);
                return Ok(json!(true));
            }
            "extension" => return self.extension(&req),
            "edgeStatus" => return Ok(self.edge_status()),
            _ => bail!("未知操作"),
        }
        Ok(self.view())
    }
    fn extension(&mut self, req: &Value) -> Result<Value> {
        let kind = req["kind"].as_str().unwrap_or("");
        let browser = req["browser"]
            .as_str()
            .unwrap_or("browser")
            .chars()
            .take(80)
            .collect::<String>();
        let name = browser.split(':').next().unwrap_or("");
        #[cfg(target_os = "macos")]
        let exe = match name {
            "firefox" => "firefox",
            "edge" => edge::EXE,
            "opera" => "Opera",
            "brave" => "Brave Browser",
            "vivaldi" => "Vivaldi",
            "safari" => "Safari",
            "chromium" => "Chromium",
            _ => "Google Chrome",
        };
        #[cfg(not(target_os = "macos"))]
        let exe = match name {
            "firefox" => "firefox.exe",
            "edge" => edge::EXE,
            "opera" => "opera.exe",
            "brave" => "brave.exe",
            "vivaldi" => "vivaldi.exe",
            "safari" => "Safari",
            #[cfg(target_os = "linux")]
            "chromium" => "chromium",
            _ => "chrome.exe",
        };
        #[cfg(target_os = "linux")]
        let exe = exe.trim_end_matches(".exe");
        // Native messaging strips all caller-supplied paths and attaches its
        // verified parent. A missing or mismatched path permits only global
        // and process-name rules, never a guess from another installation.
        let browser_path = req["browserPath"].as_str().filter(|path| {
            std::path::Path::new(path).is_absolute() && same_app(basename(path), exe)
        });
        let app = browser_path.unwrap_or(exe);
        let p = &self.db.policy;
        let site = domain(req["domain"].as_str().unwrap_or_default())?;
        match kind {
            "sync" => {
                let target = (cfg!(windows) && name == "edge" && browser_path.is_some())
                    .then_some(env!("CARGO_PKG_VERSION"));
                if let Some(t) = req["tabs"].as_array() {
                    let mut hosts: Vec<_> = t
                        .iter()
                        .take(1000)
                        .filter_map(|s| domain(s.as_str()?).ok())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let granted = req["tabsAccess"].as_bool().unwrap_or(!hosts.is_empty());
                    if !granted {
                        hosts.clear();
                    }
                    self.tabs.insert(
                        browser,
                        TabSnapshot {
                            received: Instant::now(),
                            hosts,
                            granted,
                            app: app.to_owned(),
                            runtime_version: edge_view::version(&req["runtimeVersion"]),
                            worker_version: edge_view::version(&req["workerVersion"]),
                        },
                    );
                }
                let protect = self.outage() && p.protect;
                let rules = if protect {
                    browser_rules(p, app)
                } else {
                    vec![]
                };
                return Ok(
                    json!({"protect":protect,"rules":rules,"exit":self.exiting,"edgeTarget":target,
                    "requestId": req["requestId"].as_u64()}),
                );
            }
            "get" => {}
            "set" | "remove" => {
                ensure!(
                    self.db.link.is_some() && self.applied,
                    "请先在桌面端完成接入"
                );
                ensure!(
                    req["rev"].as_u64() == Some(self.db.rev),
                    "规则已变化，请重新打开扩展"
                );
                let next = edit_browser_rule(
                    p,
                    &site,
                    app,
                    serde_json::from_value(req["rule"].clone())?,
                    kind == "remove",
                )?;
                if req["ignore"] != true && next.introduces_conflicts(p) {
                    return Ok(
                        json!({"conflict":true,"error":"出现新的优先级冲突，部分规则会被覆盖。可在桌面端检查顺序。"}),
                    );
                }
                self.save_policy(next, true, false)?;
                self.tick();
            }
            _ => bail!("未知扩展请求"),
        }
        ensure!(!site.is_empty(), "仅支持网站页面");
        let applies = |r: &&Rule| r.matches(app, &site);
        let path_limited = browser_path.is_none()
            && self.db.policy.rules.iter().any(|r| {
                !r.disabled && r.app.contains(['\\', '/']) && same_app(basename(&r.app), exe)
            });
        let matching = self.db.policy.routes().find(applies);
        let editable = self
            .db
            .policy
            .rules
            .iter()
            .find(|r| r.domain == site && applies(r));
        let actual: Vec<_> = self
            .conns
            .iter()
            .filter(|c| c["host"] == site && same_app(c["app"].as_str().unwrap_or(""), app))
            .map(|c| &c["chain"])
            .take(5)
            .collect();
        Ok(
            json!({"applied":self.applied,"rev":self.db.rev,"site":site,"exe":exe,
                "browserPath":browser_path,"pathLimited":path_limited,"rule":matching,
                "editable":editable,"targets":self.names,"actual":actual,
                "defaultProxy":self.db.policy.default_proxy,"warnings":self.alerts.len()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_preview_and_save_only_prompt_for_new_shadows() {
        let mut e = Engine::default();
        e.db.rev = 7;
        e.db.policy = serde_json::from_value(json!({"manual":true,"rules":[
            {"id":"parent","app":"","domain":"example.test","action":"direct"},
            {"id":"child","app":"","domain":"special.example.test","action":"proxy"}
        ]}))
        .unwrap();
        e.conflicts = e.db.policy.conflicts();
        let mut next = e.db.policy.clone();
        let mut unrelated = next.rules[0].clone();
        unrelated.id = "new".into();
        unrelated.domain = "unrelated.test".into();
        next.rules.insert(0, unrelated);
        let preview =
            |policy: &Policy, fix: bool| json!({"op":"preview","rev":7,"policy":policy,"fix":fix});
        assert_eq!(
            e.handle(preview(&next, false)).unwrap()["conflicts"],
            json!([])
        );
        assert_eq!(
            e.view()["conflicts"],
            json!([{"index":1,"by":0,"same":false}])
        );
        assert_eq!(next.conflicts(), json!([{"index":2,"by":1,"same":false}]));
        // Exercise the save gate without writing to the filesystem. Enabling
        // bypass on an unlinked engine always fails the next validation.
        let save = |policy: &Policy, rev: u64| {
            let mut local = policy.clone();
            local.bypass_clash = true;
            json!({"op":"save","rev":rev,"policy":local})
        };
        assert!(e
            .handle(save(&next, 7))
            .unwrap_err()
            .to_string()
            .contains("请先接入"));
        let mut new_child = next.rules[2].clone();
        new_child.id = "another".into();
        new_child.domain = "other.example.test".into();
        next.rules.push(new_child);
        let warnings = e.handle(preview(&next, false)).unwrap();
        assert_eq!(
            warnings["conflicts"],
            json!([{"index":3,"by":1,"same":false}])
        );
        assert!(e
            .handle(save(&next, 7))
            .unwrap_err()
            .to_string()
            .contains("规则冲突"));
        assert!(e
            .handle(save(&next, 6))
            .unwrap_err()
            .to_string()
            .contains("规则已更新"));
        let fixed = e.handle(preview(&next, true)).unwrap();
        let policy: Policy = serde_json::from_value(fixed["policy"].clone()).unwrap();
        assert_eq!(policy.conflicts(), json!([]));
        assert_eq!(fixed["conflicts"], json!([]));
        assert_eq!(e.db.rev, 7);
    }
    #[test]
    fn edge_auto_decision_respects_exceptions_and_keeps_manual_order() {
        let mut e = Engine::default();
        let edge = edge::EXE;
        e.db.policy = serde_json::from_value(json!({
            "edgeAuto":true,"appsFirst":true,"defaultProxy":"Overseas",
            "rules":[
                {"id":"web","domain":"example.org","app":"","action":"proxy"},
                {"id":"edge","domain":"","app":edge,"action":"direct"},
                {"id":"other","domain":"","app":"chrome.exe","action":"direct"},
                {"id":"secure","domain":"google.com","exact":true,"app":edge,"action":"block"},
                {"id":"override","domain":"accounts.google.com","app":edge,"action":"direct"}
            ]
        }))
        .unwrap();
        e.db.policy.normalize().unwrap();
        for (app, host, action) in [
            (
                edge,
                "https://ACCOUNTS.google.com/login?token=test",
                "direct",
            ),
            (edge, "google.com", "block"),
            (edge, "mail.google.com", "proxy"),
            (edge, "notgoogle.com", "follow"),
            (edge, "a.example.org", "proxy"),
            ("chrome.exe", "a.example.org", "direct"),
            (edge, "lan-device", "direct"),
            (edge, "a.douyin.com", "direct"),
            (edge, "portal.example.edu.cn", "direct"),
            (edge, "youtube.com.evil.net", "follow"),
            (edge, "", "direct"),
        ] {
            let hit = e
                .handle(json!({"op":"test","domain":host,"app":app}))
                .unwrap();
            assert_eq!(hit["rules"][0]["action"], action, "{app} {host}");
        }
        let hit=e.handle(json!({"op":"extension","kind":"get","domain":"www.youtube.com","browser":"edge:1"})).unwrap();
        assert_eq!(hit["rule"]["action"], "proxy");
        assert!(hit["editable"].is_null());
        let filters = browser_rules(&e.db.policy, edge);
        assert!(filters
            .iter()
            .any(|r| r["domain"] == "youtube.com" && r["block"] == true));
        let script = verge::script("", &e.db.policy).unwrap();
        assert!(script.contains("DOMAIN-SUFFIX,youtube.com"));
        e.db.policy.manual = true;
        let hit = e
            .handle(json!({"op":"test","domain":"youtube.com","app":edge}))
            .unwrap();
        assert_eq!(hit["rules"][0]["id"], "edge");
    }
    #[test]
    fn edge_idle_tab_requires_a_verified_installation() {
        let mut e = Engine::default();
        let app = std::env::temp_dir()
            .join("A")
            .join(edge::EXE)
            .display()
            .to_string();
        e.db.policy = serde_json::from_value(json!({"edgeAuto":true,"rules":[
            {"id":"login","app":app,"domain":"accounts.google.com","action":"direct"}
        ]}))
        .unwrap();
        e.handle(json!({"op":"extension","kind":"sync","browser":"edge:one",
            "tabs":["accounts.google.com"],"tabsAccess":true}))
            .unwrap();
        assert_eq!(e.edge_view()["sites"][0]["source"], "automatic");
        e.handle(json!({"op":"extension","kind":"sync","browser":"edge:one",
            "browserPath":app,"tabs":["accounts.google.com"],"tabsAccess":true}))
            .unwrap();
        let state = e.edge_view();
        assert_eq!(state["sites"][0]["app"], app);
        assert_eq!(state["sites"][0]["ruleId"], "login");
        let mut other = e.db.policy.rules[0].clone();
        other.app = format!("/B/{}", edge::EXE);
        other.id = "other".into();
        e.db.policy.rules.push(other);
        assert_eq!(e.edge_view()["sites"][0]["ruleId"], "login");
        e.handle(json!({"op":"extension","kind":"sync","browser":"edge:one",
            "tabs":["accounts.google.com"],"tabsAccess":true}))
            .unwrap();
        let state = e.edge_view();
        assert_eq!(state["sites"][0]["app"], edge::EXE);
        assert_eq!(state["sites"][0]["source"], "automatic");
    }
    #[test]
    fn extension_isolates_paths_for_read_edit_delete_traffic_and_outage() {
        let path = |folder: &str| {
            std::env::temp_dir()
                .join(folder)
                .join(edge::EXE)
                .display()
                .to_string()
        };
        let (a, b) = (path("A"), path("B"));
        let mut e = Engine::default();
        e.db.policy = serde_json::from_value(json!({"manual":true,"protect":true,"rules":[
            {"id":"a","domain":"test.org","app":a,"action":"proxy"},
            {"id":"b","domain":"test.org","app":b,"action":"direct"},
            {"id":"app","domain":"","app":a,"action":"direct"},
            {"id":"global","domain":"example.org","app":"","action":"proxy"}
        ]}))
        .unwrap();
        e.db.link = Some(Link::default());
        e.conns = vec![
            json!({"host":"test.org","app":a,"chain":["Proxy"]}),
            json!({"host":"test.org","app":b,"chain":["DIRECT"]}),
        ];
        let request = |kind: &str, path: &str| {
            json!({"op":"extension","kind":kind,
            "domain":"test.org","browser":"edge:one","browserPath":path,
            "tabs":["test.org"],"tabsAccess":true})
        };
        let result = e.handle(request("get", &b)).unwrap();
        assert_eq!(result["editable"]["id"], "b");
        assert_eq!(result["rule"]["action"], "direct");
        assert_eq!(result["actual"], json!([["DIRECT"]]));
        assert!(!result["pathLimited"].as_bool().unwrap());
        let result = e.handle(request("sync", &b)).unwrap();
        assert_eq!(
            result["rules"],
            json!([
                {"domain":"test.org","exact":false,"block":false},
                {"domain":"example.org","exact":false,"block":true}
            ])
        );
        let state = e.edge_view();
        let sites = state["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 2);
        for row in sites {
            assert_eq!(row["tab"], row["app"] == b);
        }
        assert_eq!(e.handle(request("get", &a)).unwrap()["editable"]["id"], "a");
        let first = &e.db.policy.rules[0];
        let mut second = e.db.policy.rules[1].clone();
        second.action = Action::Proxy;
        let updated =
            edit_browser_rule(&e.db.policy, "test.org", &b, second.clone(), false).unwrap();
        assert_eq!(&updated.rules[0], first);
        assert_eq!(updated.rules[1], second);
        let deleted = edit_browser_rule(&updated, "test.org", &b, second, true).unwrap();
        assert_eq!(&deleted.rules[0], first);
        assert!(!deleted.rules.iter().any(|r| r.id == "b"));
        for app in [edge::EXE, &b] {
            assert!(edit_browser_rule(&updated, "test.org", app, first.clone(), true).is_err());
            let mut changed_scope = first.clone();
            changed_scope.app = app.to_owned();
            assert!(edit_browser_rule(&updated, "test.org", app, changed_scope, false).is_err());
        }
        for unknown in ["", "wrong.exe", "/foo/other"] {
            let result = e.handle(request("get", unknown)).unwrap();
            assert!(result["editable"].is_null() && result["rule"].is_null());
            assert_eq!(result["actual"], json!([]));
            assert_eq!(result["pathLimited"], true);
            let result = e.handle(request("sync", unknown)).unwrap();
            assert_eq!(
                result["rules"],
                json!([
                    {"domain":"example.org","exact":false,"block":true}
                ])
            );
        }
    }
    #[test]
    fn extension_upgrade_targets_only_real_edge_and_waits_for_a_fresh_heartbeat() {
        let mut e = Engine::default();
        let version = env!("CARGO_PKG_VERSION");
        let path = std::env::temp_dir().join(edge::EXE);
        let mut sample = json!({"op":"extension","kind":"sync","browser":"edge:main","tabsAccess":false,
            "tabs":[],"workerVersion":"0.1.12","runtimeVersion":"0.1.12"});
        assert!(e.handle(sample.clone()).unwrap()["edgeTarget"].is_null());
        sample["browserPath"] = json!(path);
        let reply = e.handle(sample.clone()).unwrap();
        if cfg!(windows) {
            assert_eq!(reply["edgeTarget"], version);
        } else {
            assert!(reply["edgeTarget"].is_null());
        }
        let status = |e: &mut Engine| e.handle(json!({"op":"edgeStatus"})).unwrap();
        assert_eq!(status(&mut e)["verified"], false);
        sample["runtimeVersion"] = json!(version);
        sample["workerVersion"] = json!(version);
        e.handle(sample.clone()).unwrap();
        assert_eq!(status(&mut e)["verified"], true);
        sample["browser"] = json!("chrome:other");
        assert!(e.handle(sample).unwrap()["edgeTarget"].is_null());
        e.tabs.get_mut("edge:main").unwrap().received -= Duration::from_secs(16);
        let archived = status(&mut e);
        assert_eq!(archived["verified"], false);
        assert_eq!(archived["profiles"], 0);
        assert!(archived.get("sites").is_none() && e.desktop.is_none());
    }
    #[test]
    fn edge_only_confirms_matching_live_versions_for_every_connected_profile() {
        let mut e = Engine::default();
        let version = env!("CARGO_PKG_VERSION");
        let sync = |id: &str, manifest: &str, worker: &str| {
            json!({"op":"extension", "browser":id, "kind":"sync","tabsAccess":false,
                "browserPath":std::env::temp_dir().join(edge::EXE), "tabs":[],
                "runtimeVersion":manifest, "workerVersion":worker})
        };
        let status =
            |e: &mut Engine| e.handle(json!({"op":"state"})).unwrap()["edge"]["update"].clone();
        assert_eq!(status(&mut e)["verified"], false);
        e.handle(sync("edge:a", version, "0.1.10")).unwrap();
        assert_eq!(status(&mut e)["verified"], false);
        e.handle(sync("edge:a", version, version)).unwrap();
        assert_eq!(status(&mut e)["verified"], true);
        e.handle(sync("chrome:c", "", "")).unwrap();
        assert_eq!(status(&mut e)["verified"], true);
        e.handle(sync("edge:b", "untrusted value", "")).unwrap();
        let mixed = status(&mut e);
        assert_eq!(mixed["verified"], false);
        assert_eq!(mixed["confirmed"], 1);
        assert!(!mixed.to_string().contains("untrusted"));
        e.handle(sync("edge:b", version, version)).unwrap();
        assert_eq!(status(&mut e)["confirmed"], 2);
        assert_eq!(status(&mut e)["verified"], true);
        assert_eq!(status(&mut e)["expected"], version);
    }
    #[test]
    fn edge_auto_scans_only_edge_tabs_and_real_edge_network_hosts() {
        let mut e = Engine::default();
        e.db.policy.edge_auto = true;
        let path = std::env::temp_dir()
            .join("browser")
            .join(edge::EXE)
            .display()
            .to_string();
        e.conns = vec![
            json!({"app":path,"host":"www.douyin.com","chain":["DIRECT"]}),
            json!({"app":path,"host":"www.douyin.com","chain":["DIRECT"]}),
            json!({"app":path,"host":"fonts.gstatic.com","chain":["Route"]}),
            json!({"app":"msedgewebview2.exe","host":"unrelated.example"}),
            json!({"app":"chrome.exe","host":"chrome.example"}),
            json!({"app":path,"host":""}),
        ];
        for (browser, tabs) in [
            (
                "edge:one",
                json!([
                    "https://WWW.DOUYIN.COM/home?secret=hidden",
                    "accounts.google.com",
                    "edge://settings",
                    "127.0.0.1"
                ]),
            ),
            ("edge:two", json!(["accounts.google.com"])),
            ("chrome:one", json!(["private.example"])),
        ] {
            e.handle(
                json!({"op":"extension","kind":"sync","browser":browser,"tabs":tabs,
                "browserPath":path,"tabsAccess":true}),
            )
            .unwrap();
        }
        let view = e.handle(json!({"op":"state"})).unwrap();
        let edge = &view["edge"];
        assert_eq!(edge["profiles"], 2);
        assert_eq!(edge["granted"], 2);
        let sites = edge["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 3);
        let find = |host: &str| sites.iter().find(|r| r["domain"] == host).unwrap();
        assert_eq!(find("www.douyin.com")["tab"], true);
        assert_eq!(find("www.douyin.com")["action"], "direct");
        assert_eq!(find("www.douyin.com")["app"], path);
        assert_eq!(find("fonts.gstatic.com")["tab"], false);
        assert_eq!(find("fonts.gstatic.com")["action"], "proxy");
        assert_eq!(find("accounts.google.com")["tab"], true);
        assert_eq!(find("accounts.google.com")["source"], "automatic");
        assert!(!edge.to_string().contains("hidden"));
        assert!(e.db.policy.rules.is_empty() && e.history.is_empty());
        for browser in ["edge:one", "edge:two"] {
            e.handle(json!({"op":"extension","kind":"sync","browser":browser,"tabs":[],"tabsAccess":false})).unwrap();
        }
        let view = e.handle(json!({"op":"state"})).unwrap();
        assert_eq!(view["edge"]["granted"], 0);
        assert_eq!(view["edge"]["sites"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn proxy_monitor_is_read_only_and_never_opens_desktop_history() {
        let mut e = Engine {
            mixed_port: 47831,
            conns: vec![json!({"host":"private.test","id":"1"})],
            names: vec!["private node".into()],
            ..Default::default()
        };
        let reply = e.handle(json!({"op":"proxyState"})).unwrap();
        assert_eq!(reply["mixedPort"], 47831);
        assert!(!reply.to_string().contains("private"));
        assert!(e.desktop.is_none());
        e.observe_hosts(true);
        assert!(e.history.is_empty());
    }

    #[test]
    fn cleared_or_paused_hosts_do_not_reappear_from_held_connections() {
        let mut e = Engine {
            desktop: Some(Instant::now()),
            conns: vec![json!({"host":"one.test","id":"1"})],
            ..Default::default()
        };
        e.observe_hosts(true);
        assert_eq!(e.history, ["one.test"]);
        e.history.clear();
        e.observe_hosts(true);
        assert!(e.history.is_empty());
        e.db.policy.history_paused = true;
        e.conns.push(json!({"host":"two.test","id":"2"}));
        e.observe_hosts(true);
        e.db.policy.history_paused = false;
        e.observe_hosts(true);
        assert!(e.history.is_empty());
        e.conns.push(json!({"host":"one.test","id":"3"}));
        e.observe_hosts(true);
        assert_eq!(e.history, ["one.test"]);
        e.close_ui();
        assert!(e.history.is_empty());
    }

    #[test]
    fn a_failed_poll_does_not_reinsert_history_or_inflate_speed() {
        let mut e = Engine {
            desktop: Some(Instant::now()),
            ..Default::default()
        };
        let held = json!({"id":"keep","host":"active.test"});
        e.conns.push(held.clone());
        e.record_traffic(Some([2_000_000, 200]));
        assert_eq!(e.history, ["active.test"]);
        e.history.clear();
        e.conns.clear();
        e.record_traffic(None);
        e.record_traffic(None);
        e.conns.push(held);
        e.record_traffic(Some([2_000_000, 200]));
        assert_eq!(e.speed, [0, 0]);
        assert!(e.history.is_empty());
        e.conns.push(json!({"id":"new","host":"new.test"}));
        e.record_traffic(Some([2_000_256, 200]));
        assert_eq!(e.history, ["new.test"]);
        assert!(e.speed[0] > 0);
    }

    #[cfg(windows)]
    #[test]
    fn gateway_drops_game_ports_with_process_matching_and_uses_only_fresh_ports() {
        let mut e = Engine::default();
        e.db.link = Some(Link::default());
        e.db.policy = serde_json::from_value(json!({"bypassClash":true,"rules":[
            {"id":"g","app":"game.exe","domain":"","action":"direct","gamePorts":true},
            {"id":"d","app":"","domain":"own.test","action":"direct"}
        ]}))
        .unwrap();
        e.db.policy.normalize().unwrap();
        e.tun = Some(false);
        let app = r"C:\Booster\relay.exe";
        for (off, port) in [(false, 3111), (true, 3111), (false, 3112)] {
            e.process_off = off;
            let mut report = games::Report::default();
            report.accelerators.push(Accelerator {
                app: app.into(),
                running: true,
                games: vec![games::Game {
                    app: r"C:\Game\game.exe".into(),
                    ports: vec![games::Relay {
                        network: "tcp",
                        port,
                        active: true,
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            });
            e.games_detected(report);
            e.update_games();
            for p in [3111, 3112] {
                assert_eq!(
                    e.gateway.routes_direct(app, "play.test", p),
                    !off && p == port
                );
            }
            assert!(e.gateway.routes_direct("other.exe", "own.test", 443));
            assert!(e.gateway.routes_direct("game.exe", "another.test", 443));
        }
    }

    #[cfg(windows)]
    #[test]
    fn observed_tun_overrides_a_later_sync_error() {
        let mut e = Engine::default();
        e.db.link = Some(Link::default());
        e.db.policy.bypass_clash = true;
        for online in [true, false] {
            e.online = online;
            e.tun = Some(true);
            assert!(!e.direct_input().bypass);
            e.tun = Some(false);
            assert!(e.direct_input().bypass);
        }
    }

    #[test]
    fn invalid_entry_reloads_are_bounded_per_runtime_even_when_recovering() {
        let mut b = ReloadBudget::default();
        let start = Instant::now();
        let stamp = std::time::SystemTime::UNIX_EPOCH;
        let mut puts = 0;
        for i in 0..100 {
            let result = b.take(Some(stamp), start + Duration::from_secs(i));
            if i > 40 {
                assert!(result.is_err());
            }
            if result.unwrap_or(false) {
                puts += 1;
            }
        }
        assert_eq!(puts, 3);
        assert!(b
            .take(
                Some(stamp + Duration::from_secs(1)),
                start + Duration::from_secs(100)
            )
            .unwrap());
    }

    #[test]
    fn a_browser_override_stops_site_protection_at_its_real_priority() {
        let mut p: Policy = serde_json::from_value(json!({"rules":[
            {"id":"app","domain":"","app":"chromium","action":"direct"},
            {"id":"exception","domain":"docs.example.org","app":"","action":"follow"},
            {"id":"site","domain":"example.org","app":"","action":"proxy"}
        ]}))
        .unwrap();
        p.normalize().unwrap();
        let rows = browser_rules(&p, "chromium");
        assert_eq!(rows[0]["block"], false);
        assert_eq!(rows[1]["block"], true);
        p.apps_first = true;
        p.normalize().unwrap();
        assert!(browser_rules(&p, "chromium").is_empty());
        assert_eq!(browser_rules(&p, "firefox").len(), 2);
        let mut scoped = p.rules.iter().find(|r| r.id == "site").unwrap().clone();
        scoped.id = "scoped".into();
        scoped.app = "chromium".into();
        scoped.domain = "private.example.org".into();
        p.rules.push(scoped);
        p.normalize().unwrap();
        assert_eq!(
            browser_rules(&p, "chromium"),
            [json!({"domain":"private.example.org","exact":false,"block":true})]
        );
        assert_eq!(browser_rules(&p, "firefox").len(), 2);
    }
}
