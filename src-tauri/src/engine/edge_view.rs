//! Read-only desktop view. A process connection proves a network request,
//! not an open tab. Only an extension snapshot supplies the latter.
use super::Engine;
use crate::rules::{app_key, edge, Action};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn version(value: &Value) -> Option<String> {
    let s = value.as_str()?;
    (s.len() <= 17
        && s.split('.').count() == 3
        && s.split('.')
            .all(|n| n.parse::<u16>().is_ok_and(|v| v.to_string() == n)))
    .then(|| s.to_owned())
}

impl Engine {
    fn edge_profiles(&self) -> impl Iterator<Item = &super::TabSnapshot> {
        self.tabs
            .iter()
            .filter(|(id, s)| {
                id.split(':').next() == Some("edge") && s.received.elapsed().as_secs() < 15
            })
            .map(|(_, s)| s)
    }

    // This endpoint never returns sites or profile identifiers. A file on
    // disk, a successful command and a silent browser are not confirmations.
    pub(super) fn edge_status(&self) -> Value {
        let mut profiles = 0;
        let expected = env!("CARGO_PKG_VERSION");
        let mut confirmed = 0;
        let mut versions = BTreeSet::new();
        let mut workers = BTreeSet::new();
        for snapshot in self.edge_profiles() {
            profiles += 1;
            versions.extend(snapshot.runtime_version.as_deref());
            workers.extend(snapshot.worker_version.as_deref());
            if std::path::Path::new(&snapshot.app).is_absolute()
                && snapshot.runtime_version.as_deref() == Some(expected)
                && snapshot.worker_version.as_deref() == Some(expected)
            {
                confirmed += 1;
            }
        }
        json!({"expected":expected,"versions":versions,"workers":workers,"profiles":profiles,
            "confirmed":confirmed,"verified":profiles>0 && profiles==confirmed})
    }
    pub(super) fn edge_view(&self) -> Value {
        let mut granted = 0;
        let update = self.edge_status();
        // Scope the tab flag to the installation that sent the snapshot. A
        // legacy client without a verified path can only identify a process
        // name. It must not borrow an installation from other live traffic.
        let mut active = BTreeMap::new();
        for snapshot in self.edge_profiles() {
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
        json!({"profiles":update["profiles"],"granted":granted,"sites":sites,"exe":edge::EXE,
            "update":update})
    }
}
