//! Preserve the original subscription's process checks for PASS/unmatched
//! connections. The socket belongs to Winarter by the time it reaches the
//! core. Send an opaque login representing the first terminal process row
//! and the process predicates inside branches that can continue. Domain, IP, group
//! selection and precedence are still evaluated by Mihomo in their places.
use super::lane::nonce;
use crate::rules::basename;
use anyhow::{bail, ensure, Context, Result};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

enum Test {
    Exact(String),
    Pattern(Regex),
}
struct Predicate {
    path: bool,
    test: Test,
}
impl Predicate {
    fn parse(raw: &str) -> Result<Self> {
        let (kind, value) = raw.split_once(',').context("订阅进程条件缺少参数")?;
        let kind = kind.trim().to_ascii_uppercase();
        let value = value.trim();
        let path = kind.starts_with("PROCESS-PATH");
        let compile = |expr: &str, insensitive: bool| -> Result<Test> {
            Ok(Test::Pattern(
                RegexBuilder::new(expr)
                    .case_insensitive(insensitive)
                    .size_limit(1024 * 1024)
                    .build()
                    .context("不支持此进程匹配表达式")?,
            ))
        };
        let test = match kind.as_str() {
            "PROCESS-PATH" | "PROCESS-NAME" => Test::Exact(value.into()),
            "PROCESS-PATH-REGEX" | "PROCESS-NAME-REGEX" => compile(value, false)?,
            "PROCESS-PATH-WILDCARD" | "PROCESS-NAME-WILDCARD" => {
                let s = regex::escape(value)
                    .replace(r"\*", ".*")
                    .replace(r"\?", ".");
                compile(&format!("^{s}$"), true)?
            }
            _ => bail!("无法保留此订阅的进程条件，请关闭独立直连"),
        };
        Ok(Self { path, test })
    }
    fn matches(&self, app: &str) -> bool {
        let subject = if self.path { app } else { basename(app) };
        match &self.test {
            Test::Exact(s) => s.eq_ignore_ascii_case(subject),
            Test::Pattern(p) => p.is_match(subject),
        }
    }
}

pub(super) struct Profile {
    ordinary: Vec<Predicate>,
    exact: Vec<Predicate>,
    conditional: Vec<Predicate>,
    ids: Vec<String>,
    pub rules: Vec<Value>,
    pub children: Vec<(String, Vec<Value>)>,
}

#[derive(Clone, Copy)]
enum Segment {
    Row(usize),
    Exact(usize),
    Logic(usize),
}

// A selector can be switched to PASS after the profile was installed.
// Preserve every predicate that might fall through, even via nested groups.
// Leave the original actions intact: Mihomo decides where a PASS returns
// and where PASS-RULE resumes within a sub-rule.
fn continuing_targets(base: &Value) -> HashSet<&str> {
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    for group in base["proxy-groups"].as_array().into_iter().flatten() {
        let Some(name) = group["name"].as_str() else {
            continue;
        };
        for child in group["proxies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            parents.entry(child).or_default().push(name);
        }
    }
    let mut targets = HashSet::new();
    let mut pending = vec!["PASS", "PASS-RULE"];
    while let Some(target) = pending.pop() {
        if targets.insert(target) {
            pending.extend(parents.remove(target).unwrap_or_default());
        }
    }
    targets
}

// Copy only the reachable part of the subscription. Two parents that use
// the same child must still share one table. An in-progress (zero-height)
// entry is a cycle. Track height even on cache hits to bound every path.
fn copy_children(
    base: &Value,
    rows: &mut [Value],
    depth: usize,
    seen: &mut HashMap<String, (String, usize)>,
    children: &mut Vec<(String, Vec<Value>)>,
) -> Result<usize> {
    const MAX_DEPTH: usize = 32;
    let mut height = 0;
    for row in rows {
        let source = row.as_str().context("订阅中有非文本规则，无法保留原规则")?;
        if !source
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("SUB-RULE")
        {
            continue;
        }
        let (prefix, name) = source.rsplit_once(',').context("订阅子规则缺少名称")?;
        let name = name.trim();
        ensure!(
            depth < MAX_DEPTH,
            "订阅子规则嵌套超过 {MAX_DEPTH} 层，无法接管"
        );
        let (private, levels) = if let Some((key, levels)) = seen.get(name) {
            ensure!(*levels != 0, "订阅子规则存在循环引用：{name}");
            (key.clone(), *levels)
        } else {
            let mut nested = base["sub-rules"][name]
                .as_array()
                .with_context(|| format!("订阅子规则不存在或格式无效：{name}"))?
                .clone();
            let key = format!("winarter-forward-{}", nonce());
            seen.insert(name.to_owned(), (key.clone(), 0));
            let levels = 1 + copy_children(base, &mut nested, depth + 1, seen, children)?;
            seen.insert(name.to_owned(), (key.clone(), levels));
            children.push((key.clone(), nested));
            (key, levels)
        };
        ensure!(
            depth + levels <= MAX_DEPTH,
            "订阅子规则嵌套超过 {MAX_DEPTH} 层，无法接管"
        );
        height = height.max(levels);
        *row = json!(format!("{prefix},{private}"));
    }
    Ok(height)
}

impl Profile {
    pub fn new(base: &Value) -> Result<Self> {
        let mut ordinary = vec![];
        let mut conditional = vec![];
        let continuing = continuing_targets(base);
        let mut rules = base["rules"]
            .as_array()
            .context("订阅缺少规则")?
            .iter()
            .filter(|r| *r != crate::rules::ENTRY)
            .cloned()
            .collect::<Vec<_>>();
        let mut children = Vec::new();
        copy_children(base, &mut rules, 0, &mut HashMap::new(), &mut children)?;
        // A process may match several rows in different branches. Preserve
        // all such predicates, not just the first process row in the tree.
        // Exact paths and names form disjoint classes with a shared basename
        // match, so N names need N + 1 classes instead of 2^N accounts.
        let mut exact = vec![];
        let mut atoms = HashMap::<String, Segment>::new();
        let mut classify = |raw: &str| -> Result<Segment> {
            if let Some(kind) = atoms.get(raw) {
                return Ok(*kind);
            }
            let predicate = Predicate::parse(raw)?;
            let kind = if matches!(predicate.test, Test::Exact(_)) {
                exact.push(predicate);
                Segment::Exact(exact.len() - 1)
            } else {
                conditional.push(predicate);
                Segment::Logic(conditional.len() - 1)
            };
            atoms.insert(raw.to_owned(), kind);
            Ok(kind)
        };
        let mut changes = vec![];
        let tables = std::iter::once(&rules).chain(children.iter().map(|(_, rows)| rows));
        for (table, entries) in tables.enumerate() {
            for (i, r) in entries.iter().enumerate() {
                let row = r.as_str().context("订阅规则不是文本")?;
                let upper = row.to_ascii_uppercase();
                if upper.trim_start().starts_with("PROCESS-") {
                    let (expr, target) = row.rsplit_once(',').context("进程规则缺少策略")?;
                    let kind = if table == 0 && !continuing.contains(target.trim()) {
                        ordinary.push(Predicate::parse(expr)?);
                        Segment::Row(ordinary.len() - 1)
                    } else {
                        classify(expr)?
                    };
                    changes.push((table, i, 0..expr.len(), kind));
                    continue;
                }
                for (at, _) in upper.match_indices("(PROCESS-") {
                    let start = at + 1;
                    let end = atom_end(row, start).context("订阅进程条件括号不匹配")?;
                    changes.push((table, i, start..end, classify(&row[start..end])?));
                }
            }
        }
        // Bound generated configuration independently of the subscription.
        let classes = exact.len() + 1;
        ensure!(
            conditional.len() <= 8 && ((ordinary.len() + 1) * classes) << conditional.len() <= 2048,
            "订阅的进程条件组合过多，无法安全接管"
        );
        let width = classes << conditional.len();
        let ids: Vec<_> = (0..(ordinary.len() + 1) * width).map(|_| nonce()).collect();
        for (table, row, range, kind) in changes.into_iter().rev() {
            let matching = match kind {
                Segment::Row(n) => ids[n * width..(n + 1) * width].join("/"),
                Segment::Exact(n) => ids
                    .iter()
                    .enumerate()
                    .filter_map(|(i, id)| {
                        let class = exact.get((i % width) >> conditional.len())?;
                        let Test::Exact(app) = &class.test else {
                            return None;
                        };
                        ((!exact[n].path || class.path) && exact[n].matches(app))
                            .then_some(id.as_str())
                    })
                    .collect::<Vec<_>>()
                    .join("/"),
                Segment::Logic(bit) => ids
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| (i & (1 << bit) != 0).then_some(s.as_str()))
                    .collect::<Vec<_>>()
                    .join("/"),
            };
            let rows = if table == 0 {
                &mut rules
            } else {
                &mut children[table - 1].1
            };
            let mut edited = rows[row].as_str().unwrap().to_owned();
            edited.replace_range(range, &format!("IN-USER,{matching}"));
            rows[row] = json!(edited);
        }
        Ok(Self {
            ordinary,
            exact,
            conditional,
            ids,
            rules,
            children,
        })
    }

    pub fn accounts(&self) -> &[String] {
        &self.ids
    }

    pub fn login(&self, app: &str) -> &str {
        let n = self
            .ordinary
            .iter()
            .position(|p| p.matches(app))
            .unwrap_or(self.ordinary.len());
        let mask = self
            .conditional
            .iter()
            .enumerate()
            .fold(0, |mask, (i, p)| mask | ((p.matches(app) as usize) << i));
        let class = self
            .exact
            .iter()
            .position(|p| p.path && p.matches(app))
            .or_else(|| self.exact.iter().position(|p| !p.path && p.matches(app)))
            .unwrap_or(self.exact.len());
        let offset = n * (self.exact.len() + 1) + class;
        &self.ids[(offset << self.conditional.len()) + mask]
    }
}

// Ignore escaped parentheses and character classes in process regexes.
// Balanced parentheses in a path such as Program Files (x86) are legal.
fn atom_end(s: &str, start: usize) -> Option<usize> {
    let regex = s[start..]
        .split_once(',')?
        .0
        .to_ascii_uppercase()
        .ends_with("-REGEX");
    let (mut depth, mut escaped, mut class) = (0, false, false);
    for (index, c) in s[start..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if regex => escaped = true,
            '[' if regex => class = true,
            ']' if regex => class = false,
            '(' if !class => depth += 1,
            ')' if !class && depth == 0 => return Some(start + index),
            ')' if !class => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passing_root_process_does_not_hide_a_later_path_match() {
        for target in ["PASS", "PASS-RULE", "Outer"] {
            let profile = Profile::new(&json!({
                "proxy-groups":[
                    {"name":"Outer","type":"select","proxies":["Inner","Primary"]},
                    {"name":"Inner","type":"select","proxies":["PASS","Backup"]}
                ],
                "rules":[
                    format!("PROCESS-NAME,browser.exe,{target}"),
                    "PROCESS-PATH,C:/demo/browser.exe,Backup",
                    "MATCH,DIRECT"
                ]
            }))
            .unwrap();
            let first = profile.rules[0].as_str().unwrap();
            let second = profile.rules[1].as_str().unwrap();
            let exact = profile.login("C:/demo/browser.exe");
            let other = profile.login("D:/demo/browser.exe");
            assert!(first.ends_with(&format!(",{target}")));
            assert!(first.contains(exact) && first.contains(other));
            assert!(second.contains(exact) && !second.contains(other));
            assert!(!first.contains(profile.login("other.exe")));
        }
    }

    #[test]
    fn nested_pass_and_pass_rule_keep_their_distinct_actions() {
        let profile = Profile::new(&json!({
            "rules":["SUB-RULE,(DOMAIN,a.test),inner","PROCESS-NAME,browser.exe,Outer"],
            "sub-rules":{"inner":[
                "PROCESS-NAME,browser.exe,PASS-RULE",
                "PROCESS-PATH,C:/demo/browser.exe,PASS",
                "MATCH,Inner"
            ]}
        }))
        .unwrap();
        let inner = &profile.children[0].1;
        let id = profile.login("C:/demo/browser.exe");
        for (row, action) in [
            (&inner[0], ",PASS-RULE"),
            (&inner[1], ",PASS"),
            (&profile.rules[1], ",Outer"),
        ] {
            let row = row.as_str().unwrap();
            assert!(row.contains(id) && row.ends_with(action));
        }
        assert_eq!(inner[2], "MATCH,Inner");
    }

    #[test]
    fn reachable_children_are_private_and_preserve_overlapping_named_and_path_checks() {
        let base = json!({
            "rules": [
                "SUB-RULE,(DOMAIN,a.test),root",
                "SUB-RULE,(DOMAIN,b.test),shared",
                "PROCESS-NAME,browser.exe,Backup"
            ],
            "sub-rules":{
                "root":["SUB-RULE,(PROCESS-NAME,browser.exe),shared"],
                "shared":[
                    r"PROCESS-PATH,C:\Program Files (x86)\browser.exe,Preferred",
                    "AND,((PROCESS-NAME,browser.exe),(DOMAIN,b.test)),Other",
                    "PROCESS-NAME-REGEX,(?i)^game[.]exe$,Game",
                    "MATCH,Fallback"
                ],
                "unused":["SUB-RULE,(DOMAIN,c.test),unused"]
            }
        });
        let profile = Profile::new(&base).unwrap();
        let target = |r: &Value| r.as_str().unwrap().rsplit_once(',').unwrap().1.to_owned();
        let rules = |name: &str| {
            &profile
                .children
                .iter()
                .find(|(id, _)| id == name)
                .unwrap()
                .1
        };
        let first = target(&profile.rules[0]);
        let shared = target(&profile.rules[1]);
        assert_eq!(target(&rules(&first)[0]), shared);
        assert_eq!(profile.children.len(), 2);
        assert_ne!(first, "root");
        assert_ne!(shared, "shared");
        let inner = rules(&shared);
        let contains =
            |line: &Value, app: &str| line.as_str().unwrap().contains(profile.login(app));
        let exact = r"C:\Program Files (x86)\browser.exe";
        let other = r"D:\Games\browser.exe";
        assert!(contains(&inner[0], exact));
        assert!(!contains(&inner[0], other));
        for app in [exact, other] {
            assert!(contains(&profile.rules[2], app));
            assert!(contains(&rules(&first)[0], app));
            assert!(contains(&inner[1], app));
            assert!(!contains(&inner[2], app));
        }
        assert!(contains(&inner[2], "Game.exe"));
        assert!(!contains(&inner[1], "Game.exe"));
        assert_eq!(inner[3], "MATCH,Fallback");
        assert_eq!(
            base["sub-rules"]["root"][0],
            "SUB-RULE,(PROCESS-NAME,browser.exe),shared"
        );
    }

    #[test]
    fn cycles_missing_tables_and_deep_subscriptions_fail_before_installation() {
        let mut base = json!({
            "rules":["SUB-RULE,(DOMAIN,a.test),table0"],
            "sub-rules":{"table0":["SUB-RULE,(DOMAIN,a.test),table1"]}
        });
        assert!(Profile::new(&base)
            .err()
            .unwrap()
            .to_string()
            .contains("table1"));
        base["sub-rules"]["table1"] = json!(["SUB-RULE,(DOMAIN,a.test),table0"]);
        assert!(Profile::new(&base)
            .err()
            .unwrap()
            .to_string()
            .contains("循环"));
        for n in 1..33 {
            base["sub-rules"][format!("table{n}")] =
                json!([format!("SUB-RULE,(DOMAIN,a.test),table{}", n + 1)]);
        }
        base["sub-rules"]["table33"] = json!(["MATCH,Fallback"]);
        assert!(Profile::new(&base)
            .err()
            .unwrap()
            .to_string()
            .contains("嵌套"));
    }
}
