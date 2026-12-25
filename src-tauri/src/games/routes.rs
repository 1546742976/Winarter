use super::{game_rule, Accelerator};
use crate::{
    http::Controller,
    rules::{valid_app, Action, Policy, Rule},
    verge::{self, Link},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

// One explicitly selected installation, never an unqualified process name
// or a port shared by unrelated applications. Existing user rules win.
fn engine_owner<'a>(policy: &'a Policy, device: &Accelerator) -> Option<&'a Rule> {
    if !device.running
        || device.launcher.is_empty()
        || !valid_app(&device.app)
        || device.launcher.eq_ignore_ascii_case(&device.app)
        || game_rule(&policy.rules, &device.app).is_some()
    {
        return None;
    }
    let rule = game_rule(&policy.rules, &device.launcher)?;
    if !rule.accelerator_bypass
        || rule.action != Action::Direct
        || !rule.app.eq_ignore_ascii_case(&device.launcher)
    {
        return None;
    }
    let base = device.launcher.rsplit_once(['\\', '/'])?.0;
    let child = device.app.get(base.len()..)?;
    if base.len() <= 3
        || !device.app.get(..base.len())?.eq_ignore_ascii_case(base)
        || !child.starts_with(['\\', '/'])
        || child.split(['\\', '/']).any(|s| s == "..")
        || !device.app.to_ascii_lowercase().ends_with(".exe")
    {
        return None;
    }
    Some(rule)
}

// Derive once from the verified game session. Both the live Clash rules
// and the independent endpoint must honor the same process/port scope.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Scope {
    app: String,
    network: Option<(&'static str, u16)>,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Inherited(BTreeMap<String, BTreeSet<Scope>>);
impl Inherited {
    #[cfg(windows)]
    pub(crate) fn matches_tcp(&self, id: &str, app: &str, port: u16) -> bool {
        self.0.get(id).is_some_and(|rows| {
            rows.iter().any(|r| {
                r.app.eq_ignore_ascii_case(app) && r.network.is_none_or(|p| p == ("tcp", port))
            })
        })
    }
}

pub(crate) fn inherited(policy: &Policy, devices: &[Accelerator], mixed: u16) -> Inherited {
    let mut result = Inherited::default();
    if devices.is_empty() {
        return result;
    }
    for rule in policy
        .rules
        .iter()
        .filter(|r| !r.disabled && (r.game_ports || r.accelerator_bypass))
    {
        if rule.accelerator_bypass {
            for d in devices
                .iter()
                .filter(|d| engine_owner(policy, d) == Some(rule))
            {
                result.0.entry(rule.id.clone()).or_default().insert(Scope {
                    app: d.app.clone(),
                    network: None,
                });
            }
            continue;
        }
        if !rule.domain.is_empty() {
            continue;
        }
        for booster in devices
            .iter()
            .filter(|p| p.running && !p.ambiguous && p.games.len() == 1)
        {
            let game = &booster.games[0];
            if game_rule(&policy.rules, &game.app) != Some(rule)
                || devices
                    .iter()
                    .filter(|d| {
                        d.running
                            && d.games
                                .iter()
                                .any(|g| super::same_process(&g.app, &game.app))
                    })
                    .nth(1)
                    .is_some()
                || (!rule.accelerator.is_empty()
                    && !super::same_process(&rule.accelerator, &booster.app)
                    && !super::same_process(&rule.accelerator, &booster.launcher))
                || !valid_app(&booster.app)
                || booster.app.is_empty()
                || game_rule(&policy.rules, &booster.app).is_some()
                || engine_owner(policy, booster).is_some()
            {
                continue;
            }
            for p in &game.ports {
                if p.port > 1023 && mixed != p.port && matches!(p.network, "tcp" | "udp") {
                    result.0.entry(rule.id.clone()).or_default().insert(Scope {
                        app: booster.app.clone(),
                        network: Some((p.network, p.port)),
                    });
                }
            }
        }
    }
    result
}

fn compile_routes(
    policy: &Policy,
    stable: &[String],
    derived: &Inherited,
) -> Option<(Vec<String>, Vec<String>)> {
    if derived.0.is_empty() || stable.len() != policy.routes().count() {
        return None;
    }
    let mut lines = Vec::new();
    let mut ids = Vec::new();
    for (rule, line) in policy.routes().zip(stable) {
        lines.push(line.clone());
        let Some(links) = derived.0.get(&rule.id) else {
            continue;
        };
        let target = line.strip_prefix(&rule.condition())?.strip_prefix(',')?;
        ids.push(rule.id.clone());
        for link in links {
            let mut source = rule.clone();
            source.app = link.app.clone();
            let condition = source.condition();
            lines.push(match link.network {
                Some((network, port)) => {
                    format!("AND,(({condition}),(NETWORK,{network}),(DST-PORT,{port})),{target}")
                }
                None => format!("{condition},{target}"),
            });
        }
    }
    Some((lines, ids))
}

#[cfg(test)]
fn expand(
    policy: &Policy,
    stable: &[String],
    devices: &[Accelerator],
    mixed: u16,
) -> Option<(Vec<String>, Vec<String>)> {
    compile_routes(policy, stable, &inherited(policy, devices, mixed))
}

#[derive(Default)]
pub(crate) struct Routes {
    installed: Option<Vec<String>>,
    present: bool,
    pub active: Vec<String>,
    pub error: String,
    retry: Option<Instant>,
}

impl Routes {
    pub fn observe(&mut self, present: bool) {
        if !present {
            self.installed = None;
            self.active.clear();
        }
        self.present = present;
    }
    pub fn reset(&mut self) {
        *self = Self::default()
    }
    pub fn needed(&self) -> bool {
        self.present || self.retry.is_some()
    }
    pub fn sync(
        &mut self,
        api: &Controller,
        link: &Link,
        stable: verge::Live<'_>,
        policy: &Policy,
        derived: &Inherited,
    ) {
        let desired = compile_routes(policy, stable.lines, derived);
        let next = desired.as_ref().map(|x| &x.0);
        if self.present == next.is_some() && self.installed.as_ref() == next {
            self.retry = None;
            self.error.clear();
            return;
        }
        if self
            .retry
            .is_some_and(|t| t.elapsed() < Duration::from_secs(12))
        {
            return;
        }
        match verge::session(
            api,
            link,
            stable,
            verge::Session::Games(next.map(Vec::as_slice)),
        ) {
            Ok(()) => {
                self.reset();
                if let Some((lines, ids)) = desired {
                    self.present = true;
                    self.installed = Some(lines);
                    self.active = ids;
                }
            }
            Err(e) => {
                // The controller may have accepted a PUT before timing out.
                // Keep recovery armed until its first rule is checked again.
                self.present = true;
                self.installed = None;
                self.active.clear();
                self.retry = Some(Instant::now());
                self.error = e.to_string();
            }
        }
    }
    pub fn stop(
        &mut self,
        api: &Controller,
        link: &Link,
        stable: verge::Live<'_>,
    ) -> anyhow::Result<()> {
        if self.present || stable.forward.active() {
            verge::session(api, link, stable, verge::Session::Shutdown)?;
        }
        self.reset();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::{Game, Relay};
    use serde_json::json;
    fn sample() -> (Policy, Accelerator) {
        let mut policy:Policy=serde_json::from_value(json!({"defaultProxy":"Backup","rules":[
          {"id":"game","app":"r5apex_dx12.exe","gamePorts":true,"domain":"","action":"named","target":"Node"},
          {"id":"domain","domain":"updates.test","app":"","action":"proxy"}
        ]})).unwrap();
        policy.normalize().unwrap();
        let booster = Accelerator {
            name: "古怪".into(),
            launcher: String::new(),
            app: r"D:\Games (x86)\GuGuai.exe".into(),
            running: true,
            ambiguous: false,
            games: vec![Game {
                name: "Apex".into(),
                app: r"D:\steam\r5apex_dx12.exe".into(),
                ports: vec![
                    Relay {
                        network: "tcp",
                        port: 3123,
                        active: true,
                    },
                    Relay {
                        network: "udp",
                        port: 4123,
                        active: false,
                    },
                ],
                ..Default::default()
            }],
        };
        (policy, booster)
    }
    #[test]
    fn edge_auto_retains_selected_accelerator_port_and_original_site_priority() {
        let (mut p, device) = sample();
        p.edge_auto = true;
        let (stable, _) = p.compile(None).unwrap();
        let (lines, ids) = expand(&p, &stable, &[device], 7897).unwrap();
        assert_eq!(ids, ["game"]);
        assert_eq!(lines.len(), stable.len() + 2);
        assert!(lines
            .iter()
            .any(|l| l.contains("DST-PORT,3123") && l.ends_with(",Node")));
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.contains("DOMAIN-SUFFIX,youtube.com"))
                .count(),
            1
        );
    }
    #[test]
    fn insert_only_scoped_ports_in_policy_order_and_keep_fallback() {
        let (p, b) = sample();
        let (stable, _) = p
            .compile(Some(&["Backup".to_string()].into_iter().collect()))
            .unwrap();
        let (lines, ids) = expand(&p, &stable, std::slice::from_ref(&b), 7897).unwrap();
        assert_eq!(ids, ["game"]);
        assert_eq!(&lines[..2], &stable);
        assert_eq!(
            lines[2],
            r"AND,((PROCESS-PATH,D:\Games (x86)\GuGuai.exe),(NETWORK,tcp),(DST-PORT,3123)),Backup"
        );
        assert_eq!(
            lines[3],
            r"AND,((PROCESS-PATH,D:\Games (x86)\GuGuai.exe),(NETWORK,udp),(DST-PORT,4123)),Backup"
        );
        for output in [
            p.export().unwrap(),
            serde_json::to_string(&p).unwrap(),
            verge::script("", &p).unwrap(),
        ] {
            assert!(
                !output.contains("3123") && !output.contains("4123") && !output.contains("GuGuai")
            );
        }
        let (blocked, _) = p.compile(Some(&Default::default())).unwrap();
        assert!(expand(&p, &blocked, &[b], 0)
            .unwrap()
            .0
            .last()
            .unwrap()
            .ends_with(",REJECT"));
        assert!(expand(&p, &stable, &[], 0).is_none());
    }
    #[test]
    fn direct_clears_follow_and_boost_honors_the_selected_client_and_disabled_state() {
        use crate::rules::{Action, GameMode};
        let (mut p, mut b) = sample();
        let check = |p: &Policy, b: &Accelerator| {
            expand(
                p,
                &p.compile(None).unwrap().0,
                std::slice::from_ref(b),
                7897,
            )
        };
        p.rules[1].action = Action::Direct;
        p.rules[1].game_mode = Some(GameMode::Accelerate);
        p.rules[1].accelerator = r"D:\UU\UU.exe".into();
        p.normalize().unwrap();
        assert!(check(&p, &b).is_none());
        b.app = r"D:\UU\UUEngine.exe".into();
        b.launcher = p.rules[1].accelerator.clone();
        assert!(check(&p, &b).unwrap().0[2].ends_with(")),DIRECT"));
        p.rules[1].disabled = true;
        assert!(check(&p, &b).is_none());
        p.rules[1].disabled = false;
        p.rules[1].game_mode = Some(GameMode::Direct);
        p.normalize().unwrap();
        assert!(!p.rules[1].game_ports);
        assert!(check(&p, &b).is_none());
        p.rules[1].action = Action::Proxy;
        p.normalize().unwrap();
        assert!(p.rules[1].accelerator.is_empty());
        assert!(p.rules[1].game_mode.is_none());
    }
    #[test]
    fn coexistence_scopes_live_engines_to_the_selected_install_and_preserves_rules() {
        let (_, mut b) = sample();
        b.launcher = r"D:\Games (x86)\UU\UU.exe".into();
        b.app = r"D:\Games (x86)\UU\bin\UUEngine.exe".into();
        b.games.clear();
        let mut p: Policy = serde_json::from_value(json!({"rules":[
          {"id":"client","app":b.launcher,"acceleratorBypass":true,"domain":"","action":"direct"},
          {"id":"domain","domain":"updates.test","app":"","action":"block"}
        ]}))
        .unwrap();
        p.normalize().unwrap();
        let stable = p.compile(None).unwrap().0;
        let (lines, ids) = expand(&p, &stable, &[b.clone(), b.clone()], 7897).unwrap();
        assert_eq!(ids, ["client"]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[..2], stable);
        assert_eq!(lines[2], format!("PROCESS-PATH,{},DIRECT", b.app));
        assert!(!p.export().unwrap().contains("UUEngine"));
        assert!(expand(&p, &stable, &[], 7897).is_none());
        for bad in [
            r"D:\Games (x86)\UU copy\UUEngine.exe",
            r"D:\Games (x86)\UU\..\UUEngine.exe",
            r"D:\Other\UUEngine.exe",
            "UUEngine.exe",
            &b.launcher,
        ] {
            let mut other = b.clone();
            other.app = bad.into();
            assert!(engine_owner(&p, &other).is_none());
        }
        b.running = false;
        assert!(engine_owner(&p, &b).is_none());
        b.running = true;
        let mut own = p.rules[1].clone();
        own.app = b.app.clone();
        own.id = "explicit".into();
        own.action = Action::Block;
        p.rules.push(own);
        p.normalize().unwrap();
        assert!(!p.rules[2].accelerator_bypass);
        assert!(expand(&p, &p.compile(None).unwrap().0, &[b.clone()], 0).is_none());
        p.rules.pop();
        p.rules[1].disabled = true;
        assert!(engine_owner(&p, &b).is_none());
        p.rules[1].disabled = false;
        p.rules[1].app = "UU.exe".into();
        p.normalize().unwrap();
        assert!(!p.rules[1].accelerator_bypass);
    }
    #[test]
    fn opt_in_only_and_never_override_booster_rules() {
        let (mut p, mut b) = sample();
        let check = |p: &Policy, b: &Accelerator| {
            expand(
                p,
                &p.compile(None).unwrap().0,
                std::slice::from_ref(b),
                7897,
            )
        };
        p.rules[1].game_ports = false;
        assert!(check(&p, &b).is_none());
        p.rules[1].game_ports = true;
        b.ambiguous = true;
        assert!(check(&p, &b).is_none());
        b.ambiguous = false;
        let mut other = b.clone();
        other.app = "OtherClient.exe".into();
        assert!(expand(&p, &p.compile(None).unwrap().0, &[b.clone(), other], 7897).is_none());
        let mut separate = p.rules[1].clone();
        separate.id = "booster".into();
        separate.app = "GuGuai.exe".into();
        separate.game_ports = false;
        p.rules.push(separate);
        assert!(check(&p, &b).is_none());
        p.rules.pop();
        b.games[0].ports[0].port = 7897;
        b.games[0].ports[1].port = 53;
        assert!(check(&p, &b).is_none());
        b.games[0].ports[0].port = 3265;
        b.app = "GuGuai.exe),(MATCH".into();
        assert!(check(&p, &b).is_none());
    }
}
