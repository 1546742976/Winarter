//! Read-only desktop view. A process connection proves a network request,
//! not an open tab. Only an extension snapshot supplies the latter.
use super::Engine;
use crate::rules::{edge, Action};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

impl Engine {
    pub(super) fn edge_view(&self) -> Value {
        let mut profiles = 0;
        let mut granted = 0;
        let mut tabs = BTreeSet::new();
        for (id, snapshot) in &self.tabs {
            if id.split(':').next() == Some("edge") {
                profiles += 1;
                if snapshot.granted {
                    granted += 1;
                    tabs.extend(snapshot.hosts.iter().map(String::as_str));
                }
            }
        }
        // Keep different installations separate even when they access the
        // same host. Never substitute WebView2, an updater or another browser.
        let mut active: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut paths = BTreeSet::new();
        for c in self.conns.iter().take(1000) {
            let Some(app) = c["app"].as_str().filter(|app| edge::is_edge(app)) else {
                continue;
            };
            let Some(host) = c["host"].as_str().filter(|h| !h.is_empty()) else {
                continue;
            };
            paths.insert(app);
            active.entry(host).or_default().insert(app);
        }
        // An idle tab has no process path. Prefer the live installation.
        // If Edge is idle, also consider a unique configured installation.
        // Never guess between multiple paths.
        let p = &self.db.policy;
        if paths.is_empty() && !tabs.is_empty() {
            paths.extend(
                p.rules
                    .iter()
                    .filter(|r| !r.disabled && r.app.contains(['\\', '/']) && edge::is_edge(&r.app))
                    .map(|r| r.app.as_str()),
            );
        }
        let browser = if paths.len() == 1 {
            *paths.first().unwrap()
        } else {
            edge::EXE
        };
        for host in &tabs {
            active
                .entry(host)
                .or_insert_with(|| BTreeSet::from([browser]));
        }
        let mut sites = Vec::new();
        for (host, apps) in active {
            for app in apps {
                let hit = p.routes().enumerate().find(|(_, r)| r.matches(app, host));
                let rule = hit.map(|(_, r)| r);
                let source = match rule {
                    Some(r) if r.automatic && r.action == Action::Follow => "subscription",
                    Some(r) if r.automatic => "automatic",
                    Some(r) if r.domain.is_empty() => "app",
                    Some(_) => "site",
                    None => "subscription",
                };
                let action = rule.map(|r| &r.action).unwrap_or(&Action::Follow);
                // An unavailable group can change the actual compiled target.
                // Do not leak node names to this summary.
                let mut next = action;
                if self.applied && matches!(action, Action::Proxy | Action::Named) {
                    if let Some(line) = hit.and_then(|(i, _)| self.db.lines.get(i)) {
                        next = match line.rsplit_once(',').map(|(_, v)| v) {
                            Some("REJECT" | "REJECT-DROP") => &Action::Block,
                            Some("PASS") => &Action::Follow,
                            Some("DIRECT") => &Action::Direct,
                            _ => action,
                        };
                    }
                }
                sites.push(json!({"domain":host,"app":app,"tab":tabs.contains(host),
                    "source":source, "action":next, "fallback":next!=action,
                    "ruleId":rule.filter(|r|!r.automatic).map(|r|&r.id)}));
            }
        }
        json!({"profiles":profiles,"granted":granted,"sites":sites,"exe":edge::EXE})
    }
}
