//! Resolve a failed route within the region of its original exit. Nothing in
//! this module writes to Clash selectors or changes the user's saved policy.
mod labels;
#[cfg(test)]
mod tests;
use crate::rules::{proxy_name, Action, Policy};
use labels::region;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Default)]
pub(crate) struct State {
    previous: HashMap<String, Selection>,
    pub plan: Plan,
}

#[derive(Clone, Default)]
pub(crate) struct Plan {
    pub changes: BTreeMap<String, Change>,
    // A shared node is checked once, regardless of how many rules use it.
    pub watch: BTreeMap<String, bool>,
}
#[derive(Clone, Serialize)]
pub(crate) struct Change {
    pub from: String,
    pub to: Option<String>,
}
impl Plan {
    pub fn resolve<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        match self.changes.get(name) {
            None => Some(name),
            // Do not silently accept a different country picked by URLTest.
            // Continue through the user's explicit backup and final action.
            Some(change) => change.to.as_deref(),
        }
    }
    pub fn switched(&self, target: &str, candidate: &str) -> Option<&Change> {
        self.changes
            .get(target)
            .filter(|s| s.to.as_deref() == Some(candidate))
    }
    pub fn switches(&self) -> impl Iterator<Item = &Change> {
        self.changes
            .values()
            .filter(|c| c.to.as_ref().is_some_and(|to| to != &c.from))
    }
    fn watch(&mut self, name: &str, urgent: bool) {
        *self.watch.entry(name.to_owned()).or_default() |= urgent;
    }
}

#[derive(Clone)]
struct Selection {
    node: String,
    group: Option<String>,
    provider: Option<String>,
    auto: bool,
    diverged: bool,
}

fn usable_type(name: &str, item: &Value) -> bool {
    proxy_name(name)
        && !matches!(name, "." | "..")
        && item.is_object()
        && !matches!(
            item["type"].as_str(),
            Some("Direct" | "Reject" | "RejectDrop" | "Pass" | "Compatible" | "Dns" | "DNS")
        )
}

fn leaf(name: &str, item: &Value) -> bool {
    usable_type(name, item)
        && !item["all"].is_array()
        && item["now"].as_str().is_none_or(str::is_empty)
        && !matches!(
            item["type"].as_str(),
            Some("Selector" | "Fallback" | "URLTest" | "LoadBalance" | "Relay" | "Smart")
        )
}

fn selected(proxies: &Value, target: &str, previous: Option<&Selection>) -> Option<Selection> {
    let mut name = target;
    let mut group = None;
    let mut auto = false;
    let mut diverged = false;
    // Only descend into the selected branch. A load balancer or a relay
    // has no single replaceable exit. Bound bad/cyclic subscription data.
    for _ in 0..32 {
        let item = &proxies[name];
        // A subscription refresh may remove a known leaf. Reuse its last
        // scope, never infer a new scope from a missing group or a typo.
        if item.is_null() {
            return previous
                .filter(|old| old.node == name && old.group == group)
                .cloned();
        }
        if !usable_type(name, item) {
            return None;
        }
        if leaf(name, item) {
            return Some(Selection {
                node: name.to_owned(),
                group,
                provider: item["provider-name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from),
                auto,
                diverged,
            });
        }
        let automatic = match item["type"].as_str()? {
            "URLTest" | "Fallback" => true,
            "Selector" => false,
            _ => return None,
        };
        let now = item["now"].as_str().unwrap_or("");
        let fixed = item["fixed"]
            .as_str()
            .filter(|n| automatic && !n.is_empty());
        let choice = fixed.unwrap_or(now);
        if !item["all"].as_array()?.iter().any(|v| v == choice) {
            return None;
        }
        group = Some(name.to_owned());
        auto = automatic && fixed.is_none();
        diverged |= choice != now;
        name = choice;
    }
    None
}

fn delay(item: &Value) -> Option<u64> {
    item["history"].as_array()?.last()?["delay"].as_u64()
}

impl State {
    pub fn update(&mut self, policy: &Policy, inventory: &Value, available: &HashSet<String>) {
        let mut prev = std::mem::take(self);
        if !policy.same_region {
            return;
        }
        let proxies = &inventory["proxies"];
        let Some(all) = proxies.as_object() else {
            return;
        };
        let targets = policy
            .routes()
            .filter(|r| matches!(r.action, Action::Named | Action::Proxy))
            .map(|r| policy.proxy_candidates(r)[0])
            .collect::<BTreeSet<_>>();
        if targets.is_empty() {
            return;
        }
        // Only concrete endpoints can be used as alternates, never a group
        // whose name merely happens to mention the requested region.
        let mut regions = HashMap::<_, Vec<&str>>::new();
        for (name, item) in all {
            if leaf(name, item) {
                if let Some(code) = region(name) {
                    regions.entry(code).or_default().push(name)
                }
            }
        }
        for target in targets {
            let previous = prev.previous.remove(target);
            let Some(mut choice) = selected(proxies, target, previous.as_ref()) else {
                continue;
            };
            // An automatic group can move abroad before the next poll.
            // A manual selector/fixed change is always an explicit new choice.
            if let Some(old) = previous {
                if old.auto
                    && choice.auto
                    && old.group == choice.group
                    && old.node != choice.node
                    && (!available.contains(&old.node)
                        || (old.diverged && region(&old.node) != region(&choice.node)))
                {
                    choice = old;
                    choice.diverged = true;
                }
            }
            let original = choice.node.as_str();
            let Some(code) = region(original) else {
                continue;
            };
            let members = choice
                .group
                .as_ref()
                .and_then(|g| proxies[g]["all"].as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<HashSet<_>>()
                });
            let provider = choice.provider.as_deref();
            let in_scope = |name: &str| {
                members.as_ref().is_none_or(|m| m.contains(name))
                    && provider.is_none_or(|p| proxies[name]["provider-name"] == p)
            };
            let peers = regions
                .get(code)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&name| name != original && in_scope(name))
                .collect::<Vec<_>>();
            let failed =
                choice.diverged || !available.contains(target) || !available.contains(original);
            if in_scope(original)
                && leaf(original, &proxies[original])
                && (!peers.is_empty() || failed)
            {
                self.plan.watch(original, failed);
            }
            if failed {
                let current = prev
                    .plan
                    .changes
                    .get(target)
                    .filter(|c| c.from == original)
                    .and_then(|c| c.to.as_deref());
                // A reload can clear latency history. Keep the already verified
                // exit until it fails; never choose a new one without evidence.
                let good = |name: &str| {
                    let p = &proxies[name];
                    available.contains(name)
                        && p["alive"] == true
                        && delay(p).map_or(current == Some(name), |ms| ms > 0)
                };
                let best = peers
                    .iter()
                    .copied()
                    .filter(|&name| good(name))
                    .min_by_key(|&name| {
                        (
                            current != Some(name),
                            delay(&proxies[name]).unwrap_or(u64::MAX),
                            name,
                        )
                    });
                // If a fixed exit is back but the group hasn't caught up yet,
                // route to the verified fixed exit instead of its foreign now.
                let next = if choice.diverged
                    && in_scope(original)
                    && leaf(original, &proxies[original])
                    && good(original)
                {
                    Some(original)
                } else {
                    best
                };
                if let Some(name) = next {
                    self.plan.watch(name, true);
                } else {
                    for name in peers {
                        self.plan.watch(name, true);
                    }
                }
                self.plan.changes.insert(
                    target.to_owned(),
                    Change {
                        from: original.to_owned(),
                        to: next.map(String::from),
                    },
                );
            }
            self.previous.insert(target.to_owned(), choice);
        }
    }
}
