use super::*;
use crate::verge::usable;
use serde_json::json;
fn policy(target: &str) -> Policy {
    let mut policy: Policy = serde_json::from_value(json!({
        "defaultProxy":target, "rules":[
            {"id":"one","app":"","domain":"one.test","action":"proxy"},
            {"id":"two","app":"","domain":"two.test","action":"proxy"},
            {"id":"three","app":"","domain":"manual.test","action":"block"},
            {"id":"four","app":"","domain":"keep.test","action":"direct"}
        ]
    }))
    .unwrap();
    policy.normalize().unwrap();
    policy
}
fn node(ms: u64) -> Value {
    json!({"alive":ms>0,"type":"Socks5","history":[{"delay":ms}]})
}
fn compile(state: &mut State, p: &Policy, inv: &Value) -> (Vec<String>, Vec<String>) {
    let avail = usable(inv, &mut HashSet::new());
    state.update(p, inv, &avail);
    p.compile_with(Some(&avail), &state.plan).unwrap()
}
fn inventory() -> Value {
    json!({"proxies":{
        "Auto":{"type":"URLTest","fixed":"2x专线-日本-2","now":"香港原生IP-1","all":["2x专线-日本-2","日本-1","Tokyo 03","香港原生IP-1"]},
        "2x专线-日本-2":node(0),"日本-1":node(56),"Tokyo 03":node(62),"香港原生IP-1":node(5),"JP outside":node(1),
    }})
}
#[test]
fn label_matching_uses_whole_tokens_and_consistent_region_markers() {
    for (name, code) in [
        ("🇯🇵 2x专线-日本-2", "JP"),
        ("日本cdn3|电信高速|2倍率", "JP"),
        ("日本 東京 Tokyo-JP01", "JP"),
        ("🇸🇬 02", "SG"),
        ("jp-2", "JP"),
        ("香港原生IP-1|勿跑大流量", "HK"),
        ("HK01 IPLC", "HK"),
        ("TW 1 台湾", "TW"),
        ("臺北2", "TW"),
        ("新加坡 2", "SG"),
        ("美西 洛杉矶", "US"),
        ("美國聖何塞", "US"),
        ("HONG KONG", "HK"),
        ("United Kingdom", "GB"),
        ("🇬🇧 London", "GB"),
        ("美国凤凰城|hy2", "US"),
        ("KR首尔", "KR"),
        ("加拿大 IPv6", "CA"),
        ("印度尼西亚", "ID"),
        ("印度", "IN"),
        ("德国-1", "DE"),
        ("US - San Jose", "US"),
    ] {
        assert_eq!(region(name), Some(code), "{name}");
    }
    for name in [
        "RUSH",
        "cluster",
        "Singapore via Japan",
        "日本→香港",
        "🇺🇸东京",
        "🇯🇵 套餐到期",
        "JP 剩余流量",
        "节点-1",
        "DIRECT",
        "香港官网",
        "Auto",
        "🇭",
        "🇯🇵🇭🇰",
        "https://foo.jp",
    ] {
        assert_eq!(region(name), None, "{name}");
    }
}
#[test]
fn fixed_failed_exit_beats_an_automatic_move_abroad_without_editing_the_policy() {
    let p = policy("Auto");
    assert!(p.same_region);
    let original = serde_json::to_value(&p).unwrap();
    assert!(original.get("sameRegion").is_none());
    let mut state = State::default();
    let mut inv = inventory();
    let (lines, warnings) = compile(&mut state, &p, &inv);
    assert_eq!(
        lines,
        [
            "DOMAIN-SUFFIX,one.test,日本-1",
            "DOMAIN-SUFFIX,two.test,日本-1",
            "DOMAIN-SUFFIX,manual.test,REJECT",
            "DOMAIN-SUFFIX,keep.test,DIRECT"
        ]
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("同地区"));
    assert_eq!(state.plan.watch.len(), 2);
    assert!(!state.plan.watch.contains_key("香港原生IP-1"));
    inv["proxies"]["Tokyo 03"] = node(21);
    assert_eq!(compile(&mut state, &p, &inv).0, lines); // no churn
    inv["proxies"]["日本-1"]["history"] = json!([]);
    assert_eq!(compile(&mut state, &p, &inv).0, lines); // core reload
    inv["proxies"]["日本-1"] = node(0);
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",Tokyo 03"));
    inv["proxies"]["Tokyo 03"] = node(0);
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",REJECT"));
    inv["proxies"]["2x专线-日本-2"] = node(35);
    // The group may continue to report an unrelated exit for one poll.
    let (restored, warnings) = compile(&mut state, &p, &inv);
    assert!(restored[0].ends_with(",2x专线-日本-2") && warnings.is_empty());
    assert_eq!(state.plan.switches().count(), 0);
    inv["proxies"]["Auto"]["now"] = json!("2x专线-日本-2");
    let (normal, warnings) = compile(&mut state, &p, &inv);
    assert!(normal[0].ends_with(",Auto") && warnings.is_empty());
    assert_eq!(serde_json::to_value(&p).unwrap(), original);
    assert!(p.export().unwrap().contains("one.test,Auto"));
}
#[test]
fn nested_selector_keeps_the_last_healthy_region_and_respects_manual_changes() {
    let p = policy("Parent");
    let mut state = State::default();
    let mut inv = inventory();
    inv["proxies"]["Parent"] =
        json!({"type":"Selector","now":"Auto","all":["Auto","香港原生IP-1"]});
    inv["proxies"]["Auto"]["fixed"] = json!("");
    inv["proxies"]["Auto"]["now"] = json!("2x专线-日本-2");
    inv["proxies"]["2x专线-日本-2"] = node(42);
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",Parent"));
    inv["proxies"]["2x专线-日本-2"] = node(0);
    inv["proxies"]["Auto"]["now"] = json!("香港原生IP-1");
    for _ in 0..3 {
        assert!(compile(&mut state, &p, &inv).0[0].ends_with(",日本-1"))
    }
    inv["proxies"]["2x专线-日本-2"] = node(37);
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",2x专线-日本-2"));
    inv["proxies"]["Parent"]["now"] = json!("香港原生IP-1");
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",Parent"));
    assert!(state.plan.changes.is_empty());
}
#[test]
fn removed_leaf_must_have_a_known_scope_and_cannot_cross_providers() {
    let p = policy("JP-1");
    let mut state = State::default();
    let mut inv = json!({"proxies":{"JP-1":node(15),"JP-2":node(78),"JP-3":node(10)}});
    for key in ["JP-1", "JP-2"] {
        inv["proxies"][key]["provider-name"] = json!("first");
    }
    inv["proxies"]["JP-3"]["provider-name"] = json!("another");
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",JP-1"));
    inv["proxies"].as_object_mut().unwrap().remove("JP-1");
    for _ in 0..2 {
        assert!(compile(&mut state, &p, &inv).0[0].ends_with(",JP-2"));
    }
    assert!(!state.plan.watch.contains_key("JP-1"));
    assert!(compile(&mut State::default(), &p, &inv).0[0].ends_with(",REJECT"));
    inv["proxies"]["JP-1"] = node(64);
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",JP-1"));
}
#[test]
fn unknown_unconfirmed_wrong_provider_and_builtins_do_not_bypass_the_backup() {
    let mut inv = json!({"proxies":{
        "JP-1":node(0),"JP-2":{"type":"Socks5","alive":true,"history":[]},
        "JP-3":node(1), "東京":"bad", "JP-4":node(2), "JP-5":node(3),
        "JP-6":node(4),"UK":node(2),"Other":node(4),
        "JP-7":{"type":"Selector","now":"UK","all":["UK"],"alive":true,"history":[{"delay":4}]}
    }});
    for k in ["JP-1", "JP-2", "JP-4", "JP-5", "JP-6"] {
        inv["proxies"][k]["provider-name"] = json!("a")
    }
    inv["proxies"]["JP-3"]["provider-name"] = json!("b");
    for (n, t) in [("JP-4", "Direct"), ("JP-5", "Reject"), ("JP-6", "Pass")] {
        inv["proxies"][n]["type"] = json!(t)
    }
    let mut p = policy("UK");
    p.rules[0].action = Action::Named;
    p.rules[0].target = "JP-1".into();
    p.rules[0].backup = "Other".into();
    let mut state = State::default();
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",Other"));
    assert!(state.plan.watch.contains_key("JP-2"));
    inv["proxies"]["JP-2"]["history"] = json!([{"delay":90}]);
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",JP-2"));
    p.same_region = false;
    assert!(compile(&mut state, &p, &inv).0[0].ends_with(",Other"));
    assert!(state.plan.watch.is_empty());
    assert_eq!(serde_json::to_value(p).unwrap()["sameRegion"], false);
}
#[test]
fn cyclic_groups_and_multi_hop_or_unlabeled_routes_are_left_alone() {
    let inv = json!({"proxies":{
        "JP-A":{"type":"Selector","now":"JP-B","all":["JP-B"]},
        "JP-B":{"type":"Selector","now":"JP-A","all":["JP-A"]},
        "JP-C":{"type":"Relay","all":["JP-E","JP-D"]},
        "JP-D":{"type":"LoadBalance","all":["JP-A","JP-B"]},
        "JP-E":node(15), "Unknown":node(0)
    }});
    for key in ["JP-A", "JP-C", "JP-D", "Unknown"] {
        let mut state = State::default();
        assert!(compile(&mut state, &policy(key), &inv).0[0].ends_with(",REJECT"));
        assert!(state.plan.changes.is_empty() && state.plan.watch.is_empty());
    }
}
