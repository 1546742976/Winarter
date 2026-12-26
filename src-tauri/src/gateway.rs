//! Make a decision before opening a connection to the destination or to Clash.
use crate::rules::{Action, Policy, Rule};
mod lane;
mod owner;
mod profile;
mod server;
mod traffic;
pub(crate) use lane::Lane;
use serde_json::Value;
pub(crate) use server::Service;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, RwLock,
};
use uuid::Uuid;

struct Current {
    revision: u64,
    table: Table,
    lane: Option<Arc<Lane>>,
}

#[derive(Default, Clone)]
pub(crate) struct Hub {
    current: Arc<RwLock<Option<Arc<Current>>>>,
    offline: Arc<AtomicBool>,
    traffic: Arc<traffic::Traffic>,
}

impl Hub {
    #[cfg(test)]
    pub(crate) fn routes_direct(&self, app: &str, host: &str, port: u16) -> bool {
        let current = self.current.read().unwrap();
        current.as_ref().unwrap().table.route(app, host, port) == Route::Direct
    }

    // Incoming connections never wait for a slow controller poll. An edit
    // swaps the immutable routing table; established streams own their socket.
    pub(crate) fn publish(
        &self,
        enabled: bool,
        revision: u64,
        p: &Policy,
        lines: &[String],
        lane: Option<Arc<Lane>>,
        inherited: &crate::games::Inherited,
    ) {
        if !enabled {
            *self.current.write().unwrap() = None;
            self.confirm_offline(false);
            return;
        }
        if self.current.read().unwrap().as_ref().is_some_and(|c| {
            c.revision == revision
                && c.table.inherited == *inherited
                && match (&c.lane, &lane) {
                    (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                    (None, None) => true,
                    _ => false,
                }
        }) {
            return;
        }
        let mut table = Table::new(p, lane.as_ref().map(|_| lines));
        table.inherited = inherited.clone();
        if lane.is_some() {
            self.confirm_offline(false);
        }
        *self.current.write().unwrap() = Some(Arc::new(Current {
            revision,
            table,
            lane,
        }));
    }
    pub(crate) fn confirm_offline(&self, value: bool) {
        self.offline.store(value, Ordering::Release);
    }
    pub(crate) fn merge(&self, connections: &mut Vec<Value>) -> [u64; 2] {
        self.traffic.merge(connections)
    }
    pub(crate) fn close(&self, id: Uuid) -> bool {
        self.traffic.close(id)
    }
}

#[derive(Debug, PartialEq)]
enum Route<'a> {
    Direct,
    Proxy(&'a str),
    Original,
    Unconfigured,
    Deny,
}

struct Table {
    inherited: crate::games::Inherited,
    rows: Vec<(Rule, String)>,
    live: bool,
    keep_direct: bool,
}

impl Table {
    // compile() has already resolved the preferred group, backup and last
    // resort. Never carry those choices over to an unsynchronised policy.
    fn new(policy: &Policy, lines: Option<&[String]>) -> Self {
        let enabled = policy.routes();
        let lines = lines.filter(|lines| {
            enabled.clone().count() == lines.len()
                && enabled.clone().zip(*lines).all(|(r, l)| {
                    l.rsplit_once(',')
                        .is_some_and(|(cond, _)| cond == r.condition())
                })
        });
        let rows = enabled
            .enumerate()
            .map(|(i, r)| {
                let target = match r.action {
                    Action::Direct => "DIRECT",
                    _ => lines
                        .and_then(|list| list[i].rsplit_once(','))
                        .map_or("REJECT", |(_, t)| t),
                };
                (r.clone(), target.to_owned())
            })
            .collect();
        Self {
            rows,
            inherited: Default::default(),
            live: lines.is_some(),
            keep_direct: policy.keep_direct,
        }
    }

    fn route(&self, app: &str, host: &str, port: u16) -> Route<'_> {
        let first = self.rows.iter().find(|(rule, _)| {
            rule.matches(app, host) || self.inherited.matches_tcp(&rule.id, app, port)
        });
        match first.map(|(_, t)| t.as_str()) {
            Some("DIRECT") => Route::Direct,
            Some("REJECT" | "") => Route::Deny,
            Some("PASS") => Route::Original,
            Some(group) => Route::Proxy(group),
            None if self.live => Route::Original,
            None if self.keep_direct => Route::Unconfigured,
            None => Route::Deny,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Policy;
    use serde_json::json;
    use std::collections::HashSet;

    fn policy() -> Policy {
        let mut p: Policy = serde_json::from_value(json!({
            "bypassClash":true, "appsFirst":true,"defaultProxy":"Overseas",
            "rules":[
                {"id":"game","app":"game.exe","domain":"","action":"direct"},
                {"id":"site","app":"","domain":"example.net","action":"direct"},
                {"id":"off","disabled":true,"app":"game.exe","domain":"shop.example.net","action":"direct"},
                {"id":"shop","app":"game.exe","domain":"shop.example.net","action":"named","target":"Store"},
                {"id":"follow","app":"game.exe","domain":"old.example.net","action":"follow"},
                {"id":"denied","app":"game.exe","domain":"blocked.example.net","action":"block"},
                {"id":"work","app":"work.exe","domain":"","action":"proxy"}
            ]
        })).unwrap();
        p.normalize().unwrap();
        p
    }

    #[test]
    fn only_the_selected_relay_inherits_a_game_route() {
        use crate::games::{Accelerator, Game, Relay};
        let mut policy: Policy = serde_json::from_value(json!({"defaultProxy":"Proxy","rules":[
            {"id":"game","app":"game.exe","gamePorts":true,"domain":"","action":"direct"},
            {"id":"domain","app":"","domain":"updates.test","action":"proxy"}
        ]}))
        .unwrap();
        policy.normalize().unwrap();
        let (lines, _) = policy.compile(None).unwrap();
        let engine = r"D:\Games\UU\engine.exe";
        let device = Accelerator {
            app: engine.into(),
            launcher: r"D:\Games\UU\uu.exe".into(),
            running: true,
            games: vec![Game {
                app: r"C:\Game\game.exe".into(),
                ports: vec![
                    Relay {
                        network: "tcp",
                        port: 3123,
                        active: true,
                    },
                    Relay {
                        network: "udp",
                        port: 4123,
                        active: true,
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut table = Table::new(&policy, Some(&lines));
        table.inherited = crate::games::inherited(&policy, std::slice::from_ref(&device), 7897);
        assert_eq!(
            table.route(engine, "updates.test", 3123),
            Route::Proxy("Proxy")
        );
        assert_eq!(table.route(engine, "play.test", 3123), Route::Direct);
        assert_eq!(table.route(engine, "play.test", 4123), Route::Original);
        assert_eq!(
            table.route(r"C:\Other\engine.exe", "play.test", 3123),
            Route::Original
        );
        table.inherited = crate::games::inherited(&policy, &[], 7897);
        assert_eq!(table.route(engine, "play.test", 3123), Route::Original);
    }

    #[test]
    fn edge_auto_routes_use_the_same_independent_socket_and_fail_closed_for_proxy() {
        let mut p = policy();
        p.edge_auto = true;
        let (lines, _) = p
            .compile(Some(&HashSet::from(["Overseas".to_string()])))
            .unwrap();
        let on = Table::new(&p, Some(&lines));
        let off = Table::new(&p, None);
        let path = format!("/browser/{}", crate::rules::edge::EXE.to_ascii_uppercase());
        let edge = path.as_str();
        assert_eq!(
            on.route(edge, "www.youtube.com", 443),
            Route::Proxy("Overseas")
        );
        assert_eq!(on.route(edge, "unknown.example", 443), Route::Original);
        assert_eq!(on.route(edge, "www.douyin.com", 443), Route::Direct);
        assert_eq!(off.route(edge, "www.douyin.com", 443), Route::Direct);
        assert_eq!(off.route(edge, "www.youtube.com", 443), Route::Deny);
        assert_eq!(off.route(edge, "unknown.example", 443), Route::Deny);
        assert_eq!(
            on.route("msedgewebview2.exe", "www.youtube.com", 443),
            Route::Original
        );
        assert_eq!(on.route("game.exe", "www.youtube.com", 443), Route::Direct);
    }

    #[test]
    fn only_independent_routes_survive_core_exit() {
        let p = policy();
        let available = HashSet::from(["Overseas".to_string()]);
        let (lines, _) = p.compile(Some(&available)).unwrap();
        let live = Table::new(&p, Some(&lines));
        let offline = Table::new(&p, None);
        let game = r"C:\Games\GAME.exe";
        for table in [&live, &offline] {
            assert_eq!(table.route(game, "play.test", 443), Route::Direct);
            assert_eq!(table.route("edge.exe", "a.example.net", 443), Route::Direct);
            assert_eq!(table.route(game, "blocked.example.net", 443), Route::Deny);
        }
        assert_eq!(
            live.route(game, "x.shop.example.net", 443),
            Route::Proxy("Overseas")
        );
        assert_eq!(live.route(game, "old.example.net", 443), Route::Original);
        assert_eq!(
            live.route("edge.exe", "badexample.net", 443),
            Route::Original
        );
        assert_eq!(offline.route(game, "shop.example.net", 443), Route::Deny);
        assert_eq!(offline.route("work.exe", "example.net", 443), Route::Deny);
        assert_eq!(offline.route(game, "old.example.net", 443), Route::Deny);
    }
}
