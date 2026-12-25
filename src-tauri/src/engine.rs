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

struct TabSnapshot {
    received: Instant,
    hosts: Vec<String>,
    granted: bool,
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
    synced_runtime: Option<std::time::SystemTime>,
    alerts: Vec<String>,
    conns: Vec<Value>,
    game_sample: Option<(Instant, games::Report)>,
    accelerators: Vec<Accelerator>,
    routes: Routes,
    forward: verge::Forward,
    history: Vec<String>,
    active_ids: HashSet<String>,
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
    retry: Option<Instant>,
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
    a.domain == b.domain && a.app.eq_ignore_ascii_case(&b.app) && a.exact == b.exact
}
fn for_browser(rule: &Rule, exe: &str) -> bool {
    rule.app.is_empty() || basename(&rule.app).eq_ignore_ascii_case(exe)
}
fn browser_rules(policy: &Policy, exe: &str) -> Vec<Value> {
    // Only website filters belong in the browser. A matching process-only
    // rule stops traversal exactly where it stops in the core.
    policy
        .routes()
        .filter(|r| for_browser(r, exe))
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
        let fault = verge::recover(&db.link)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        let conflicts = db.policy.conflicts();
        Ok(Self {
            db,
            conflicts,
            history,
            history_fault,
            fault,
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
        let mut next = self.db.clone();
        next.policy = p;
        next.rev += 1;
        // The user can click immediately after closing Verge, before the
        // regular poll notices. Only defer before attempting any write.
        let defer = local_edit
            && linked
            && !preferences_only
            && (!self.online
                || self
                    .api
                    .as_ref()
                    .is_none_or(|api| api.get("/configs").is_err()));
        if defer {
            // Never defer attach/detach, a failed transaction or an automatic
            // retry. Keep the original script intact until ownership is checked
            // against the live profile again.
            ensure!(self.db.link.is_some(), "请先接入 Clash");
            next.policy.validate_link()?;
            next.pending_sync = true;
            storage::save("state.json", &next)?;
            self.alerts.clear();
            self.applied = false;
        } else if !preferences_only && (linked || self.db.link.is_some()) {
            let mut staged = next.clone();
            staged.pending_sync = false;
            let previous = if self.applied {
                Some(verge::Live {
                    lines: &self.db.lines,
                    forward: &self.forward,
                })
            } else {
                None
            };
            let done = verge::apply(
                &self.db.link,
                linked.then_some(&next.policy),
                previous,
                &mut self.failed,
                |a: &Applied| {
                    staged.link = a.link.clone();
                    staged.lines = a.lines.clone();
                    storage::save("state.json", &staged)
                },
            )?;
            next = staged;
            self.forward = done.forward;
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
        self.retry = None;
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
            self.available = verge::usable(&targets, &mut self.failed);
            self.applied = false;
            if let Some(link) = &self.db.link {
                let cur = verge::current()?;
                ensure!(
                    cur.id == link.profile && cur.file == link.file,
                    "当前为其他订阅，已暂停同步"
                );
                ensure!(
                    std::fs::read_to_string(cur.path)? == link.installed,
                    "扩展脚本在外部变更，暂停同步"
                );
                let live = api.get("/rules")?;
                let rows = live["rules"].as_array().context("内核没有返回规则")?;
                let session = rows.first().is_some_and(|v| {
                    v["proxy"] == verge::SESSION && v["extra"]["disabled"] != true
                });
                self.routes.observe(session);
                let present = if self.db.lines.is_empty() {
                    rows.iter().any(|v| v["proxy"] == KEY)
                } else {
                    session
                        || rows
                            .first()
                            .is_some_and(|v| v["proxy"] == KEY && v["extra"]["disabled"] != true)
                };
                self.applied =
                    self.mode.eq_ignore_ascii_case("rule") && (present != self.db.lines.is_empty());
                let (lines, warnings) = self.db.policy.compile(Some(&self.available))?;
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
                if self.db.pending_sync || lines != self.db.lines || changed || needs_forward {
                    self.applied = false;
                }
                if self.applied {
                    self.synced_runtime = stamp;
                    self.retry = None;
                } else if self.mode.eq_ignore_ascii_case("rule")
                    && self.retry.is_none_or(|t| t.elapsed().as_secs() > 20)
                {
                    self.retry = Some(Instant::now());
                    if let Err(e) = self.save_policy(self.db.policy.clone(), true, false) {
                        self.fault = e.to_string();
                        self.applied = false
                    }
                }
            }
        }
        let raw = api.get("/connections")?;
        self.conns = discovery::connections(&raw);
        self.record_traffic([number(&raw["downloadTotal"]), number(&raw["uploadTotal"])]);
        Ok(())
    }
    fn record_traffic(&mut self, totals: [u64; 2]) {
        #[cfg(windows)]
        let totals = {
            let bytes = self.gateway.merge(&mut self.conns);
            [
                totals[0].saturating_add(bytes[0]),
                totals[1].saturating_add(bytes[1]),
            ]
        };
        let now = Instant::now();
        if let Some(last) = self.last {
            let secs = now.duration_since(last).as_secs_f64().max(0.01);
            for (i, total) in totals.iter().enumerate() {
                self.speed[i] = (total.saturating_sub(self.totals[i]) as f64 / secs) as u64
            }
        }
        self.last = Some(now);
        self.totals = totals;
        self.observe_hosts();
    }
    fn observe_hosts(&mut self) {
        // A long-lived connection must not re-create a cleared entry on each tick.
        // Track IDs, never URLs, even while the desktop is closed or recording is paused.
        let enabled =
            !self.db.policy.history_paused && (self.db.policy.history || self.desktop.is_some());
        let mut current = HashSet::new();
        let mut recent = vec![];
        let mut hosts = HashSet::new();
        for c in &self.conns {
            let Some(id) = c["id"].as_str() else { continue };
            let Some(host) = c["host"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            current.insert(id.to_owned());
            if enabled && !self.active_ids.contains(id) && hosts.insert(host) {
                recent.push(host.to_owned());
            }
        }
        self.active_ids = current;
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
        let derived = games::inherited(&self.db.policy, &self.accelerators, self.mixed_port);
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
                let empty = Default::default();
                self.routes.sync(
                    api,
                    link,
                    verge::Live {
                        lines: &self.db.lines,
                        forward: &self.forward,
                    },
                    &self.db.policy,
                    if self.process_off { &empty } else { &derived },
                );
            }
        }
    }
    pub fn tick(&mut self) {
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
        let result = self
            .api
            .clone()
            .context("未检测到可用的本机控制接口")
            .and_then(|api| self.update(&api, full || !self.online));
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
                self.record_traffic([0, 0]);
                self.fault = format!("连接异常 · {e}");
            }
        }
        self.update_games();
        self.guard = crate::guard::notify(
            &self.db.policy,
            self.db.link.is_some(),
            self.outage(),
            self.exiting,
        );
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
            "pendingSync":self.db.pending_sync,
            "directStatus":self.direct_status,
            "bypassPort":self.bypass_port,"bypassStatus":self.bypass_status,"tun":self.tun,
            "bypassCount":self.conns.iter().filter(|c|c["bypass"]==true).count(),
            "legacyDirectCount":self.conns.iter().filter(|c| c["bypass"]!=true && c["chain"].as_array().is_some_and(|chain|chain.first().is_some_and(|hop|hop=="DIRECT")) && self.db.policy.routes().find(|r|matches(r,c)).is_some_and(|r|r.action==Action::Direct)).count(),
            "platform": std::env::consts::OS,
            "online":self.online, "applied":self.applied, "mode":self.mode, "version":self.version,
            "transport":self.api.as_ref().filter(|_| self.online).map(Controller::transport).unwrap_or_default(),
            "targets":self.names, "suggestion":suggestion, "processOff":self.process_off,
            "warnings":self.alerts, "fault":self.fault, "guard":self.guard,
            "speed":self.speed, "totals":self.totals,
            "accelerators":self.accelerators, "gameRoutes":if self.applied {self.routes.active.as_slice()}else{&[]},
            "gameError":self.routes.error,
            "gameLibrary":self.game_sample.as_ref().filter(|(t,_)|t.elapsed()<Duration::from_secs(9)).map(|(_,s)|s.games.as_slice()).unwrap_or_default(),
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
                    "bypassPort":self.bypass_port,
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
            "refresh" => {
                self.refresh_needed = true;
                self.tick()
            }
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
                let conflicts = if self.preferences_only(&policy) {
                    json!([])
                } else {
                    policy.conflicts()
                };
                if op == "preview" {
                    return Ok(
                        json!({"policy":policy,"conflicts":conflicts,"preferences":self.preferences_only(&policy)}),
                    );
                }
                if op == "save" && req["ignore"] != true && conflicts != json!([]) {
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
                self.guard = crate::guard::notify(&self.db.policy, false, false, true);
                return Ok(json!(true));
            }
            "extension" => return self.extension(&req),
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
            _ => "chrome.exe",
        };
        #[cfg(target_os = "linux")]
        let exe = exe.trim_end_matches(".exe");
        let p = &self.db.policy;
        let site = domain(req["domain"].as_str().unwrap_or_default())?;
        match kind {
            "sync" => {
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
                        },
                    );
                }
                let protect = self.outage() && p.protect;
                let rules = if protect {
                    browser_rules(p, exe)
                } else {
                    vec![]
                };
                return Ok(json!({"protect":protect,"rules":rules,"exit":self.exiting}));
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
                ensure!(!site.is_empty(), "无法识别网站");
                let mut rule: Rule = serde_json::from_value(req["rule"].clone())?;
                ensure!(
                    rule.domain == site && for_browser(&rule, exe),
                    "网站或应用不匹配"
                );
                ensure!(rule.action != Action::Block, "不支持的操作");
                let mut next = self.db.policy.clone();
                let selected = next
                    .rules
                    .iter()
                    .position(|x| x.id == rule.id && x.domain == site && for_browser(x, exe));
                ensure!(
                    rule.app.is_empty()
                        || rule.app == exe
                        || selected.is_some_and(|i| next.rules[i].app == rule.app),
                    "不能指定其他程序路径"
                );
                let index =
                    selected.or_else(|| next.rules.iter().position(|x| same_site(x, &rule)));
                if let Some(i) = index {
                    rule.id = next.rules[i].id.clone();
                    if kind == "remove" {
                        next.rules.remove(i);
                    } else {
                        next.rules[i] = rule
                    }
                } else {
                    ensure!(kind == "set", "当前网站没有单独的规则");
                    rule.id = Uuid::new_v4().to_string();
                    next.rules.insert(0, rule)
                }
                next.normalize()?;
                ensure!(
                    next.conflicts() == p.conflicts() || req["ignore"] == true,
                    "出现优先级冲突，请在桌面端检查"
                );
                self.save_policy(next, true, false)?;
                self.tick();
            }
            _ => bail!("未知扩展请求"),
        }
        ensure!(!site.is_empty(), "仅支持网站页面");
        let applies = |r: &&Rule| for_browser(r, exe) && r.matches(&r.app, &site);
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
            .filter(|c| {
                c["host"] == site
                    && basename(c["app"].as_str().unwrap_or("")).eq_ignore_ascii_case(exe)
            })
            .map(|c| &c["chain"])
            .take(5)
            .collect();
        Ok(
            json!({"applied":self.applied,"rev":self.db.rev,"site":site,"exe":exe,"rule":matching,"editable":editable,"targets":self.names,"actual":actual,"defaultProxy":self.db.policy.default_proxy,"warnings":self.alerts.len()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn edge_idle_tab_honors_the_only_known_installation() {
        let mut e = Engine::default();
        let app = format!("/A/{}", edge::EXE);
        e.db.policy = serde_json::from_value(json!({"edgeAuto":true,"rules":[
            {"id":"login","app":app,"domain":"accounts.google.com","action":"direct"}
        ]}))
        .unwrap();
        e.handle(json!({"op":"extension","kind":"sync","browser":"edge:one",
            "tabs":["accounts.google.com"],"tabsAccess":true}))
            .unwrap();
        let state = e.edge_view();
        assert_eq!(state["sites"][0]["app"], app);
        assert_eq!(state["sites"][0]["ruleId"], "login");
        let mut other = e.db.policy.rules[0].clone();
        other.app = format!("/B/{}", edge::EXE);
        other.id = "other".into();
        e.db.policy.rules.push(other);
        let state = e.edge_view();
        assert_eq!(state["sites"][0]["app"], edge::EXE);
        assert_eq!(state["sites"][0]["source"], "automatic");
    }
    #[test]
    fn edge_auto_scans_only_edge_tabs_and_real_edge_network_hosts() {
        let mut e = Engine::default();
        e.db.policy.edge_auto = true;
        let path = format!("/browser/{}", edge::EXE);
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
            e.handle(json!({"op":"extension","kind":"sync","browser":browser,"tabs":tabs,"tabsAccess":true})).unwrap();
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
        e.observe_hosts();
        assert!(e.history.is_empty());
    }

    #[test]
    fn cleared_or_paused_hosts_do_not_reappear_from_held_connections() {
        let mut e = Engine {
            desktop: Some(Instant::now()),
            conns: vec![json!({"host":"one.test","id":"1"})],
            ..Default::default()
        };
        e.observe_hosts();
        assert_eq!(e.history, ["one.test"]);
        e.history.clear();
        e.observe_hosts();
        assert!(e.history.is_empty());
        e.db.policy.history_paused = true;
        e.conns.push(json!({"host":"two.test","id":"2"}));
        e.observe_hosts();
        e.db.policy.history_paused = false;
        e.observe_hosts();
        assert!(e.history.is_empty());
        e.conns.push(json!({"host":"one.test","id":"3"}));
        e.observe_hosts();
        assert_eq!(e.history, ["one.test"]);
        e.close_ui();
        assert!(e.history.is_empty());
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
