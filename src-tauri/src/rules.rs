use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
pub(crate) mod edge;

pub const KEY: &str = "winarter-v1";
pub const ENTRY: &str = "SUB-RULE,(DST-PORT,1-65535),winarter-v1";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Proxy,
    Direct,
    Follow,
    Named,
    Block,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GameMode {
    Direct,
    Accelerate,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    // Set exclusively on derived rules. A browser or RPC caller cannot
    // supply a generated condition or add it to the persisted policy.
    #[serde(skip_deserializing, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    pub id: String,
    pub domain: String,
    pub app: String,
    pub action: Action,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub backup: String,
    #[serde(default)]
    pub exact: bool,
    #[serde(default)]
    pub disabled: bool,
    // Opt-in belongs to the game. Never store transient ports in the policy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub game_ports: bool,
    // Explicit direct rule for one accelerator installation. Its verified
    // running relay engines may inherit this action in the live config only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accelerator_bypass: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_mode: Option<GameMode>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accelerator: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub rules: Vec<Rule>,
    pub manual: bool,
    pub apps_first: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub edge_auto: bool,
    pub default_proxy: String,
    // Old installations opt in without rewriting their saved rules. Store
    // only an explicit opt-out, even when upgrading through an offline edit.
    #[serde(skip_serializing_if = "enabled")]
    pub same_region: bool,
    pub last_resort: Action,
    pub protect: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_direct: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bypass_clash: bool,
    pub history: bool,
    pub history_paused: bool,
}
fn enabled(value: &bool) -> bool {
    *value
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            rules: vec![],
            manual: false,
            apps_first: false,
            edge_auto: false,
            default_proxy: String::new(),
            same_region: true,
            last_resort: Action::Block,
            protect: true,
            keep_direct: false,
            bypass_clash: false,
            history: false,
            history_paused: false,
        }
    }
}
pub fn domain(input: &str) -> Result<String> {
    let s = input.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    let u = url::Url::parse(&if s.contains("://") {
        s.to_owned()
    } else {
        format!("https://{s}")
    })
    .context("网址无效")?;
    ensure!(
        matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none(),
        "只接受 HTTP(S) 网站或域名"
    );
    let h = u
        .domain()
        .context("请输入域名，不能使用 IP 地址")?
        .trim_end_matches('.')
        .to_lowercase();
    ensure!(
        h.len() <= 253
            && h.split('.').all(|x| !x.is_empty()
                && x.len() <= 63
                && !x.starts_with('-')
                && !x.ends_with('-')
                && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "域名无效"
    );
    Ok(h)
}
// A built-in action cannot act as a user-selected proxy or a fallback.
// This list is also embedded in the per-subscription JavaScript.
pub(crate) const RESERVED: &[&str] = &[
    "DIRECT",
    "GLOBAL",
    "COMPATIBLE",
    "PASS",
    "PASS-RULE",
    "REJECT",
    "REJECT-DROP",
];
pub(crate) fn proxy_name(s: &str) -> bool {
    !s.is_empty() && safe(s) && !RESERVED.contains(&s)
}
pub fn safe(s: &str) -> bool {
    s.len() <= 1024 && s.trim() == s && !s.chars().any(|c| c.is_control() || c == ',')
}
pub fn basename(s: &str) -> &str {
    s.rsplit(['\\', '/']).next().unwrap_or(s)
}
// A path such as "Program Files (x86)" is legal inside a logical AND.
// Unbalanced parentheses could change the boundaries of the expression.
pub(crate) fn valid_app(s: &str) -> bool {
    if !safe(s) || s.contains(['*', '?']) {
        return false;
    }
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' => return false,
            _ => {}
        }
    }
    depth == 0
}
pub(crate) fn app_key(value: &str) -> String {
    if cfg!(target_os = "linux") {
        value.to_owned()
    } else {
        value.to_lowercase()
    }
}
pub(crate) fn same_app(a: &str, b: &str) -> bool {
    if cfg!(target_os = "linux") {
        a == b
    } else if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        app_key(a) == app_key(b)
    }
}
pub(crate) fn app_covers(p: &str, v: &str) -> bool {
    if p.is_empty() {
        true
    } else if p.contains(['\\', '/']) {
        same_app(p, v)
    } else {
        same_app(p, basename(v))
    }
}
fn host_covers(p: &str, h: &str, exact: bool) -> bool {
    p.is_empty() || p == h || (!exact && h.strip_suffix(p).is_some_and(|x| x.ends_with('.')))
}
impl Rule {
    pub fn matches(&self, app: &str, host: &str) -> bool {
        !self.disabled
            && app_covers(&self.app, app)
            && host_covers(&self.domain, host, self.exact)
            && (!self.automatic || !self.domain.is_empty() || edge::dns_host(host))
    }
    fn covers(&self, b: &Rule) -> bool {
        self.matches(&b.app, &b.domain) && (!self.exact || b.exact || self.domain.is_empty())
    }
    pub fn condition(&self) -> String {
        if self.automatic && self.domain.is_empty() {
            return format!(
                "AND,((PROCESS-NAME,{}),(DOMAIN-REGEX,{}))",
                self.app,
                edge::DNS
            );
        }
        let process = if self.app.contains(['\\', '/']) {
            "PROCESS-PATH"
        } else {
            "PROCESS-NAME"
        };
        let host = if self.exact {
            "DOMAIN"
        } else {
            "DOMAIN-SUFFIX"
        };
        match (self.domain.is_empty(), self.app.is_empty()) {
            (true, _) => format!("{process},{}", self.app),
            (_, true) => format!("{host},{}", self.domain),
            _ => format!("AND,(({process},{}),({host},{}))", self.app, self.domain),
        }
    }
}
impl Policy {
    /// Same preference order for rule compilation and manual outage recovery.
    pub(crate) fn proxy_candidates<'a>(&'a self, rule: &'a Rule) -> [&'a str; 3] {
        let preferred = if rule.action == Action::Named {
            &rule.target
        } else {
            &self.default_proxy
        };
        [preferred, &rule.backup, &self.default_proxy]
    }
    pub(crate) fn validate_link(&self) -> Result<()> {
        ensure!(
            !self.default_proxy.is_empty()
                || !self
                    .routes()
                    .any(|r| matches!(r.action, Action::Proxy | Action::Named)),
            "请先在设置中选择默认代理"
        );
        Ok(())
    }
    pub fn normalize(&mut self) -> Result<()> {
        ensure!(self.rules.len() <= 4096, "规则过多");
        ensure!(
            safe(&self.default_proxy)
                && matches!(
                    self.last_resort,
                    Action::Follow | Action::Block | Action::Direct
                ),
            "备用策略不合法"
        );
        let mut ids = HashSet::new();
        for r in &mut self.rules {
            r.app = r.app.trim().to_owned();
            r.domain = domain(&r.domain)?;
            ensure!(
                !r.id.is_empty() && safe(&r.id) && ids.insert(r.id.clone()),
                "重复或空规则 ID"
            );
            ensure!(
                !r.app.is_empty() || !r.domain.is_empty(),
                "请指定应用或网站"
            );
            ensure!(
                valid_app(&r.app) && safe(&r.target) && safe(&r.backup),
                "应用路径含特殊符号或策略名称无效"
            );
            ensure!(
                r.action != Action::Named || !r.target.is_empty(),
                "请选择节点或策略组"
            );
            if r.domain.is_empty() {
                r.exact = false
            } else {
                r.game_ports = false
            }
            if !r.domain.is_empty() || r.action != Action::Direct {
                r.game_mode = None;
            }
            if r.game_mode.is_none() {
                r.accelerator.clear();
            }
            if r.game_mode == Some(GameMode::Direct) {
                r.game_ports = false;
            }
            if !r.domain.is_empty()
                || r.action != Action::Direct
                || r.game_mode.is_some()
                || r.game_ports
                || !r.app.contains(['\\', '/'])
            {
                r.accelerator_bypass = false;
            }
            ensure!(valid_app(&r.accelerator), "加速器路径无效");
        }
        self.apply_order();
        Ok(())
    }
    pub(crate) fn apply_order(&mut self) {
        if !self.manual {
            self.rules.sort_by_key(|r| {
                // An app-specific website is an exception to the app default.
                // Apps-first moves only unscoped sites behind that default.
                let priority = if r.domain.is_empty() {
                    1
                } else if self.apps_first && r.app.is_empty() {
                    2
                } else {
                    0
                };
                (
                    priority,
                    std::cmp::Reverse(r.domain.matches('.').count()),
                    // At the same host an application exception must win even
                    // if a global exact match exists alongside its suffix.
                    r.app.is_empty(),
                    !r.exact,
                    !r.app.contains(['\\', '/']),
                )
            });
        }
    }
    fn conflict_pairs(&self) -> impl Iterator<Item = (usize, usize, bool)> + '_ {
        self.rules.iter().enumerate().filter_map(|(i, r)| {
            if r.disabled {
                return None;
            }
            let (j, a) = self.rules[..i]
                .iter()
                .enumerate()
                .find(|(_, a)| a.covers(r))?;
            Some((i, j, r.covers(a)))
        })
    }
    fn conflict_list(pairs: impl Iterator<Item = (usize, usize, bool)>) -> Value {
        Value::Array(
            pairs
                .map(|(i, j, same)| json!({"index":i,"by":j,"same":same}))
                .collect(),
        )
    }
    pub fn conflicts(&self) -> Value {
        Self::conflict_list(self.conflict_pairs())
    }
    // Positions are for the desktop display only. Inserting or removing an
    // unrelated rule can shift every position without creating a new conflict.
    fn new_conflict_pairs<'a>(
        &'a self,
        previous: &'a Policy,
    ) -> impl Iterator<Item = (usize, usize, bool)> + 'a {
        let known: HashMap<_, _> = previous
            .conflict_pairs()
            .map(|(i, j, same)| ((&previous.rules[i].id, &previous.rules[j].id), same))
            .collect();
        self.conflict_pairs().filter(move |&(i, j, same)| {
            known
                .get(&(&self.rules[i].id, &self.rules[j].id))
                .is_none_or(|duplicate| same && !duplicate)
        })
    }
    pub(crate) fn new_conflicts(&self, previous: &Policy) -> Value {
        Self::conflict_list(self.new_conflict_pairs(previous))
    }
    pub(crate) fn introduces_conflicts(&self, previous: &Policy) -> bool {
        self.new_conflict_pairs(previous).next().is_some()
    }
    pub fn fix(&mut self) {
        // Move a more specific exception above the first broader match. Keep equal entries disabled for recovery.
        let mut sorted: Vec<Rule> = vec![];
        for mut r in std::mem::take(&mut self.rules) {
            if !r.disabled {
                if sorted.iter().any(|a| a.covers(&r) && r.covers(a)) {
                    r.disabled = true
                } else if let Some(i) = sorted.iter().position(|a| a.covers(&r)) {
                    sorted.insert(i, r);
                    continue;
                }
            }
            sorted.push(r);
        }
        self.rules = sorted;
        self.manual = true;
    }
    pub fn compile(
        &self,
        available: Option<&HashSet<String>>,
    ) -> Result<(Vec<String>, Vec<String>)> {
        self.compile_with(available, &Default::default())
    }
    pub(crate) fn compile_with(
        &self,
        available: Option<&HashSet<String>>,
        regional: &crate::region::Plan,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let mut lines = vec![];
        let mut warnings = vec![];
        let mut announced = HashSet::new();
        let last = match self.last_resort {
            Action::Direct => "DIRECT",
            Action::Follow => "PASS",
            _ => "REJECT",
        };
        let mut auto_warning = false;
        for r in self.routes() {
            let target = match r.action {
                Action::Direct => "DIRECT",
                Action::Follow => "PASS",
                Action::Block => "REJECT",
                Action::Named | Action::Proxy => {
                    let candidates = self.proxy_candidates(r);
                    let preferred = candidates[0];
                    if preferred.is_empty() && available.is_none() {
                        bail!("请先设置默认代理策略组")
                    }
                    let candidate = candidates
                        .into_iter()
                        .filter_map(|name| regional.resolve(name))
                        .find(|s| proxy_name(s) && available.is_none_or(|a| a.contains(*s)))
                        .unwrap_or(last);
                    if let Some(switch) = regional.switched(preferred, candidate) {
                        if switch.from != candidate && announced.insert(preferred) {
                            warnings.push(format!("同地区切换 · {} → {}", switch.from, candidate));
                        }
                    } else if candidate != preferred && r.automatic {
                        if !auto_warning {
                            warnings
                                .push(format!("Edge 自动分流的默认代理不可用，改用 {candidate}"));
                            auto_warning = true;
                        }
                    } else if candidate != preferred {
                        warnings.push(format!(
                            "{} {}：{} 不可用，改用 {}",
                            r.app, r.domain, preferred, candidate
                        ))
                    }
                    candidate
                }
            };
            lines.push(format!("{},{target}", r.condition()));
        }
        Ok((lines, warnings))
    }
    pub fn export(&self) -> Result<String> {
        let (lines, _) = self.compile(None)?;
        Ok(serde_yaml::to_string(
            &json!({"rules":if lines.is_empty(){vec![]}else{vec![ENTRY]},"sub-rules":{(KEY):lines}}),
        )?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn rule(id: &str, app: &str, host: &str) -> Rule {
        Rule {
            automatic: false,
            id: id.into(),
            app: app.into(),
            domain: host.into(),
            action: Action::Proxy,
            target: String::new(),
            backup: String::new(),
            exact: false,
            disabled: false,
            game_ports: false,
            accelerator_bypass: false,
            game_mode: None,
            accelerator: String::new(),
        }
    }
    #[test]
    fn edge_auto_compiles_site_exceptions_without_mutating_saved_rules() {
        let edge = if cfg!(target_os = "macos") {
            "Microsoft Edge"
        } else if cfg!(target_os = "linux") {
            "msedge"
        } else {
            "msedge.exe"
        };
        let mut policy: Policy = serde_json::from_value(json!({
            "appsFirst":true, "edgeAuto":true, "defaultProxy":"Overseas",
            "rules":[
                {"id":"edge","domain":"","app":edge,"action":"direct"},
                {"id":"other","domain":"","app":"other.exe","action":"direct"},
                {"id":"site","domain":"example.org","app":"","action":"proxy"},
                {"id":"deny","domain":"deny.google.com","app":edge,"action":"block"}
            ]
        }))
        .unwrap();
        policy.normalize().unwrap();
        let (lines, warnings) = policy.compile(None).unwrap();
        assert!(warnings.is_empty());
        let pos = |line: String| {
            lines
                .iter()
                .position(|s| s == &line)
                .unwrap_or_else(|| panic!("missing {line}"))
        };
        let global = pos("DOMAIN-SUFFIX,example.org,Overseas".into());
        let default = pos(format!("PROCESS-NAME,{edge},DIRECT"));
        assert!(
            global < default,
            "An Edge direct default masked the user's website rule"
        );
        assert!(pos("PROCESS-NAME,other.exe,DIRECT".into()) < global);
        let scoped = |domain: &str, target: &str| {
            pos(format!(
                "AND,((PROCESS-NAME,{edge}),(DOMAIN-SUFFIX,{domain})),{target}"
            ))
        };
        assert!(scoped("deny.google.com", "REJECT") < scoped("google.com", "Overseas"));
        assert!(scoped("google.com", "Overseas") < default);
        assert!(scoped("douyin.com", "DIRECT") < default);
        let original = lines
            .iter()
            .position(|l| l.contains("DOMAIN-REGEX") && l.ends_with(",PASS"))
            .unwrap();
        assert!(original > scoped("douyin.com", "DIRECT") && original < default);
        let mut stored = serde_json::to_value(&policy).unwrap();
        assert_eq!(stored["rules"].as_array().unwrap().len(), 4);
        stored["edgeAuto"] = json!(false);
        let ordinary: Policy = serde_json::from_value(stored).unwrap();
        let (old, _) = ordinary.compile(None).unwrap();
        assert_eq!(old.len(), 4);
        assert_eq!(old[1], format!("PROCESS-NAME,{edge},DIRECT"));
    }
    #[test]
    fn sanitize() {
        assert_eq!(
            domain(" https://GitHub.com:443/x?q=s#y ").unwrap(),
            "github.com"
        );
        for s in [
            "ftp://host",
            "a,b",
            "https://a@evil.org",
            "127.0.0.1",
            "*.cn",
            "http://",
        ] {
            assert!(domain(s).is_err(), "{s}");
        }
    }
    #[test]
    fn program_files_paths() {
        assert!(valid_app(r"C:\Program Files (x86)\Example\demo.exe"));
        assert!(valid_app(
            "/Applications/Sample (Beta).app/Contents/MacOS/Sample"
        ));
        for bad in ["demo,REJECT", "demo)(.exe", "demo(", "bad\nname", "*"] {
            assert!(!valid_app(bad));
        }
    }
    #[test]
    fn paths_and_names_follow_the_platform_case_policy() {
        let upper = "/opt/Demo/Foo";
        let lower = "/opt/Demo/foo";
        for name in [upper, "Foo"] {
            let entry = rule("foo", name, "");
            assert!(entry.matches(upper, ""));
            assert_eq!(entry.matches(lower, ""), !cfg!(target_os = "linux"));
            assert_eq!(entry.matches("/other/Foo", ""), name == "Foo");
        }
        let policy = Policy {
            rules: vec![rule("a", "Foo", ""), rule("b", lower, "")],
            ..Default::default()
        };
        assert_eq!(policy.conflicts() == json!([]), cfg!(target_os = "linux"));
    }
    #[test]
    fn an_edge_suffix_override_wins_over_a_global_exact_rule_at_the_same_host() {
        for apps_first in [false, true] {
            let mut policy = Policy {
                apps_first,
                rules: vec![
                    Rule {
                        action: Action::Direct,
                        exact: true,
                        ..rule("global", "", "example.org")
                    },
                    rule("edge", edge::EXE, "example.org"),
                ],
                ..Default::default()
            };
            policy.normalize().unwrap();
            for host in ["example.org", "child.example.org"] {
                let hit = policy
                    .routes()
                    .find(|r| r.matches(edge::EXE, host))
                    .unwrap();
                assert_eq!(hit.id, "edge");
            }
            assert_eq!(
                policy
                    .routes()
                    .find(|r| r.matches("other", "example.org"))
                    .unwrap()
                    .id,
                "global"
            );
            policy.manual = true;
            policy.rules.reverse();
            policy.normalize().unwrap();
            assert_eq!(
                policy
                    .routes()
                    .find(|r| r.matches(edge::EXE, "example.org"))
                    .unwrap()
                    .id,
                "global"
            );
        }
    }
    #[test]
    fn conflict_identity_survives_insert_remove_and_reorder_but_detects_new_shadows() {
        let previous = Policy {
            manual: true,
            rules: vec![
                rule("a", "", "site.test"),
                rule("b", "", "docs.site.test"),
                rule("c", "", "other.test"),
            ],
            ..Default::default()
        };
        let mut next = previous.clone();
        next.rules
            .insert(0, rule("unrelated", "", "unrelated.test"));
        assert!(!next.introduces_conflicts(&previous));
        next.rules.swap(2, 3);
        assert!(!next.introduces_conflicts(&previous));
        next.rules.pop();
        assert!(!next.introduces_conflicts(&previous));
        next.rules.push(rule("d", "", "new.site.test"));
        assert!(next.introduces_conflicts(&previous));
        let mut changed = previous.clone();
        changed.rules[1].domain = "site.test".into();
        assert!(changed.introduces_conflicts(&previous));
        assert!(!previous.introduces_conflicts(&changed));
        changed.rules[1].domain = "docs.site.test".into();
        changed.rules[0].id = "replacement".into();
        assert!(changed.introduces_conflicts(&previous));
    }
    #[test]
    fn priority() {
        let mut p = Policy {
            rules: vec![
                rule("a", "chrome.exe", ""),
                rule("b", "", "github.com"),
                rule("c", "", "docs.github.com"),
                rule("d", "edge.exe", "github.com"),
            ],
            ..Default::default()
        };
        p.normalize().unwrap();
        assert_eq!(
            p.rules.iter().map(|r| r.id.as_str()).collect::<String>(),
            "cdba"
        );
        assert!(!p.rules[2].matches("", "notgithub.com"));
        p.apps_first = true;
        p.normalize().unwrap();
        assert_eq!(
            p.rules.iter().map(|r| r.id.as_str()).collect::<String>(),
            "dacb"
        );
        assert_eq!(
            p.rules[1].matches(r"C:\Chrome.exe", ""),
            !cfg!(target_os = "linux")
        );
        p.manual = true;
        p.rules.reverse();
        p.fix();
        assert_eq!(p.conflicts(), json!([]));
    }
    #[test]
    fn app_first_keeps_the_browser_site_exception_above_the_browser_default() {
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        let mut p = Policy {
            apps_first: true,
            default_proxy: "Auto".into(),
            rules: vec![
                Rule {
                    action: Action::Direct,
                    ..rule("browser", edge, "")
                },
                rule("global", "", "other.test"),
                rule("exception", edge, "chatgpt.com"),
            ],
            ..Default::default()
        };
        p.normalize().unwrap();
        let route = |app, host| {
            p.rules
                .iter()
                .find(|r| r.matches(app, host))
                .map(|r| r.id.as_str())
        };
        assert_eq!(route(edge, "chatgpt.com"), Some("exception"));
        assert_eq!(route(edge, "ws.chatgpt.com"), Some("exception"));
        assert_eq!(route(edge, "notchatgpt.com"), Some("browser"));
        assert_eq!(route(edge, "other.test"), Some("browser"));
        assert_eq!(route("firefox.exe", "chatgpt.com"), None);
        assert_eq!(route("firefox.exe", "other.test"), Some("global"));
        assert_eq!(p.conflicts(), json!([]));
        let (lines, _) = p.compile(None).unwrap();
        assert_eq!(
            lines[0],
            format!("AND,((PROCESS-PATH,{edge}),(DOMAIN-SUFFIX,chatgpt.com)),Auto")
        );
        assert_eq!(lines[1], format!("PROCESS-PATH,{edge},DIRECT"));
    }
    #[test]
    fn both_auto_modes_respect_scoped_names_paths_and_domain_specificity() {
        let path = r"C:\Apps\browser.exe";
        for apps_first in [false, true] {
            let mut p = Policy {
                apps_first,
                rules: vec![
                    rule("app", path, ""),
                    rule("by-name", "browser.exe", "example.org"),
                    rule("by-path", path, "example.org"),
                    rule("child", "browser.exe", "docs.example.org"),
                    Rule {
                        exact: true,
                        ..rule("exact", path, "docs.example.org")
                    },
                    Rule {
                        disabled: true,
                        ..rule("off", path, "disabled.example.org")
                    },
                ],
                ..Default::default()
            };
            p.normalize().unwrap();
            assert_eq!(p.conflicts(), json!([]));
            for (app, host, expected) in [
                (path, "docs.example.org", "exact"),
                (path, "sub.docs.example.org", "child"),
                (path, "example.org", "by-path"),
                (path, "disabled.example.org", "by-path"),
                (r"D:\Other\browser.exe", "example.org", "by-name"),
                (path, "unrelated.test", "app"),
            ] {
                let hit = p.rules.iter().find(|r| r.matches(app, host)).unwrap();
                assert_eq!(hit.id, expected, "{app} {host}, apps_first={apps_first}");
            }
            let saved = p.clone();
            p.normalize().unwrap();
            assert_eq!(p, saved);
        }
    }
    #[test]
    fn fallback() {
        let mut p = Policy {
            default_proxy: "Auto".into(),
            rules: vec![rule("1", "", "site.org")],
            ..Default::default()
        };
        p.rules[0].action = Action::Named;
        p.rules[0].target = "missing".into();
        assert_eq!(
            p.compile(Some(&HashSet::new())).unwrap().0[0],
            "DOMAIN-SUFFIX,site.org,REJECT"
        );
        assert!(p.compile(Some(&HashSet::from(["Auto".into()]))).unwrap().0[0].ends_with(",Auto"));
    }
}
