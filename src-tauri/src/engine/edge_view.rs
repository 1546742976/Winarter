//! Read-only desktop view. A process connection proves a network request,
//! not an open tab. Only an extension snapshot supplies the latter.
use super::Engine;
use crate::rules::{app_key, edge, Action};
use serde_json::{json, Value};
use std::collections::BTreeMap;

impl Engine {
    pub(super) fn edge_view(&self) -> Value {
        let mut profiles = 0;
        let mut granted = 0;
        // Scope the tab flag to the installation that sent the snapshot. A
        // legacy client without a verified path can only identify a process
        // name. It must not borrow an installation from other live traffic.
        let mut active = BTreeMap::new();
        for (id, snapshot) in &self.tabs {
            if id.split(':').next() == Some("edge") {
                profiles += 1;
                if snapshot.granted {
                    granted += 1;
                    for host in &snapshot.hosts {
                        active.insert(
                            (host.as_str(), app_key(&snapshot.app)),
                            (snapshot.app.as_str(), true),
                        );
                    }
                }
            }
        }
        // Keep different installations separate even when they access the
        // same host. Never substitute WebView2, an updater or another browser.
        for c in self.conns.iter().take(1000) {
            let Some(app) = c["app"].as_str().filter(|app| edge::is_edge(app)) else {
                continue;
            };
            let Some(host) = c["host"].as_str().filter(|h| !h.is_empty()) else {
                continue;
            };
            active.entry((host, app_key(app))).or_insert((app, false));
        }
        let p = &self.db.policy;
        let mut sites = Vec::new();
        for ((host, _), (app, tab)) in active {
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
            sites.push(json!({"domain":host,"app":app,"tab":tab,
                    "source":source, "action":next, "fallback":next!=action,
                    "ruleId":rule.filter(|r|!r.automatic).map(|r|&r.id)}));
        }
        json!({"profiles":profiles,"granted":granted,"sites":sites,"exe":edge::EXE})
    }
}
