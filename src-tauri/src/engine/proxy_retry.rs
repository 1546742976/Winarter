//! A manual retry can refresh Mihomo health, never override a routing decision.
use super::{Action, Engine, Rule};
use crate::rules::proxy_name;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    sync::Mutex,
    thread,
};

// One bounded wave per click. A subscription can contain thousands of proxies.
const MAX_PROBES: usize = 8;

impl Engine {
    pub(super) fn blocked_proxy_rules(&self) -> impl Iterator<Item = &Rule> {
        self.db
            .policy
            .routes()
            .zip(&self.db.lines)
            .filter_map(|(rule, line)| {
                (matches!(rule.action, Action::Proxy | Action::Named) && line.ends_with(",REJECT"))
                    .then_some(rule)
            })
    }

    pub(crate) fn retry_proxy(engine: &Mutex<Self>) -> Result<Value> {
        let lock = || engine.lock().map_err(|_| anyhow!("后台状态异常"));
        let (api, names) = {
            let mut e = lock()?;
            // This also retries deferred sync, validates the subscription and
            // refreshes Guard. Often the core has already recovered by now.
            e.refresh();
            if !e.applied || e.blocked_proxy_rules().next().is_none() {
                return Ok(e.view());
            }
            let Some(api) = e.api.clone() else {
                return Ok(e.view());
            };
            let proxies = api.get("/proxies")?;
            let candidates = e
                .blocked_proxy_rules()
                .flat_map(|r| e.db.policy.proxy_candidates(r));
            let mut names = probe_targets(&proxies, candidates, &e.failed);
            if names.is_empty() {
                return Ok(e.view());
            }
            next_batch(&mut names, &mut e.probe_cursor);
            (api, names)
        };

        // Keep the engine lock free for Guard heartbeats and direct traffic.
        // Never clear the failure cache or infer recovery from a successful
        // HTTP response. The next full poll must see usable nodes and commit.
        thread::scope(|scope| -> Result<()> {
            for name in &names {
                let api = &api;
                thread::Builder::new().spawn_scoped(scope, move || {
                    let _ = api.get(&delay_path(name));
                })?;
            }
            Ok(())
        })?;
        let mut e = lock()?;
        e.refresh_needed = true;
        e.tick();
        Ok(e.view())
    }
}

// Traverse selected routes only. Never probe DIRECT, manually blocked sites,
// unrelated selector members, or a probe URL supplied by the UI.
fn probe_targets<'a>(
    inventory: &'a Value,
    candidates: impl IntoIterator<Item = &'a str>,
    failed: &HashSet<String>,
) -> Vec<String> {
    let mut queue = VecDeque::new();
    let mut seen = HashSet::new();
    let mut result = vec![];
    for name in candidates {
        if seen.insert(name) {
            queue.push_back(name);
        }
    }
    let proxies = &inventory["proxies"];
    while let Some(name) = queue.pop_front() {
        let p = &proxies[name];
        if !proxy_name(name)
            || matches!(name, "." | "..")
            || !p.is_object()
            || matches!(
                p["type"].as_str(),
                Some("Direct" | "Reject" | "Pass" | "Compatible")
            )
        {
            continue;
        }
        if matches!(p["type"].as_str(), Some("LoadBalance" | "Relay")) {
            for member in p["all"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if seen.insert(member) {
                    queue.push_back(member);
                }
            }
        } else if let Some(member) = p["now"].as_str().filter(|s| !s.is_empty()) {
            if seen.insert(member) {
                queue.push_back(member);
            }
        } else if !p["all"].is_array() && (p["alive"] == false || failed.contains(name)) {
            result.push(name.to_owned());
        }
    }
    result
}

// Repeat clicks must eventually reach every failed target, even when the
// first few are persistently down. Never change the user's actual rule order.
fn next_batch(names: &mut Vec<String>, cursor: &mut usize) {
    if names.len() <= MAX_PROBES {
        *cursor = 0;
        return;
    }
    let total = names.len();
    names.rotate_left(*cursor % total);
    *cursor = (*cursor + MAX_PROBES) % total;
    names.truncate(MAX_PROBES);
}

fn delay_path(name: &str) -> String {
    let segment = url::form_urlencoded::byte_serialize(name.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    let url = if cfg!(debug_assertions) && std::env::var_os("WINARTER_TEST_ROOT").is_some() {
        "http://127.0.0.1/generate_204"
    } else {
        "https://www.gstatic.com/generate_204"
    };
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("url", url)
        .finish();
    format!("/proxies/{segment}/delay?timeout=1800&expected=204&{query}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_only_automatic_denials_in_compiled_route_order() {
        let mut engine = Engine::default();
        engine.db.policy = serde_json::from_value(json!({
            "defaultProxy":"Group", "edgeAuto":true,
            "rules":[
                {"id":"a","domain":"deny.test","app":"","action":"block"},
                {"id":"b","domain":"lost.test","app":"","action":"named","target":"Primary","backup":"Backup"},
                {"id":"c","domain":"","app":"msedge.exe","action":"direct"},
                {"id":"d","domain":"other.test","app":"","action":"proxy","disabled":true}
            ]
        })).unwrap();
        engine.db.policy.normalize().unwrap();
        let p = &engine.db.policy;
        engine.db.lines = p.compile(Some(&HashSet::new())).unwrap().0;
        assert!(engine.view()["blockedProxyRules"].is_null());
        engine.applied = true;
        let blocked: Vec<_> = engine.blocked_proxy_rules().collect();
        assert!(blocked.len() > 1);
        assert_eq!(blocked[0].id, "b");
        assert_eq!(
            p.proxy_candidates(blocked[0]),
            ["Primary", "Backup", "Group"]
        );
        assert!(blocked[1..].iter().all(|r| r.automatic));
        assert_eq!(engine.view()["blockedProxyRules"], blocked.len());
        engine.db.lines = p.compile(Some(&HashSet::from(["Group".into()]))).unwrap().0;
        assert_eq!(engine.view()["blockedProxyRules"], 0);
        assert!(engine
            .db
            .lines
            .iter()
            .any(|r| r == "DOMAIN-SUFFIX,deny.test,REJECT"));
    }

    #[test]
    fn large_retry_sets_are_bounded_without_starving_later_targets() {
        let names: Vec<_> = (0..MAX_PROBES * 3 + 1).map(|i| i.to_string()).collect();
        let mut covered = HashSet::new();
        let mut cursor = 0;
        for _ in 0..4 {
            let mut batch = names.clone();
            next_batch(&mut batch, &mut cursor);
            assert_eq!(batch.len(), MAX_PROBES);
            covered.extend(batch);
        }
        assert_eq!(covered.len(), names.len());
    }

    #[test]
    fn only_failed_selected_leaves_are_probed_once() {
        let proxies = json!({"proxies":{
            "A":{"type":"Selector","now":"Pool","all":["Pool","Other"]},
            "Pool":{"type":"LoadBalance","all":["Leaf","Retry","OK","Cycle"]},
            "Cycle":{"now":"A"},"Leaf":{"alive":false},"Other":{"alive":false},
            "Retry":{"alive":true,"history":[]},"OK":{"alive":true},
            "Blocked":{"type":"Reject","alive":false},"Local":{"type":"Direct","alive":false},
            "DIRECT":{"alive":false},"..":{"alive":false}
        }});
        let failed = HashSet::from(["Retry".to_string()]);
        let names = probe_targets(
            &proxies,
            [
                "A", "Missing", "A", "Blocked", "Local", "DIRECT", "..", "Pool",
            ],
            &failed,
        );
        assert_eq!(names, ["Leaf", "Retry"]);
        let url = delay_path("香港 2+/?#%");
        assert!(url.starts_with("/proxies/%E9%A6%99%E6%B8%AF%202%2B%2F%3F%23%25/delay?"));
        assert!(!url.contains(' '));
    }
}
