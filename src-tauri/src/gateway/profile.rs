//! Preserve the original subscription's process checks for PASS/unmatched
//! connections. The socket belongs to Winarter by the time it reaches the
//! core. Send an opaque login representing the first matching process row
//! and any process predicates inside logical expressions. Domain, IP, group
//! selection and precedence are still evaluated by Mihomo in their places.
use super::lane::nonce;
use crate::rules::basename;
use anyhow::{bail, ensure, Context, Result};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};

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
    conditional: Vec<Predicate>,
    ids: Vec<String>,
    pub rules: Vec<Value>,
}

enum Segment {
    Row(usize),
    Logic(usize),
}

impl Profile {
    pub fn new(base: &Value) -> Result<Self> {
        let mut ordinary = vec![];
        let mut conditional = vec![];
        let mut rules = base["rules"]
            .as_array()
            .context("订阅缺少规则")?
            .iter()
            .filter(|r| *r != crate::rules::ENTRY)
            .cloned()
            .collect::<Vec<_>>();
        let mut changes = vec![];
        let mut atoms = Vec::<String>::new();
        for (i, r) in rules.iter().enumerate() {
            let Some(row) = r.as_str() else { continue };
            if row.starts_with("PROCESS-") {
                let (expr, _) = row.rsplit_once(',').context("进程规则缺少策略")?;
                changes.push((i, 0..expr.len(), Segment::Row(ordinary.len())));
                ordinary.push(Predicate::parse(expr)?);
            } else {
                for (at, _) in row.match_indices("(PROCESS-") {
                    let start = at + 1;
                    let end = atom_end(row, start).context("订阅进程条件括号不匹配")?;
                    let atom = &row[start..end];
                    let index = if let Some(n) = atoms.iter().position(|s| s == atom) {
                        n
                    } else {
                        atoms.push(atom.into());
                        conditional.push(Predicate::parse(atom)?);
                        conditional.len() - 1
                    };
                    changes.push((i, start..end, Segment::Logic(index)));
                }
            }
        }
        // Bound generated configuration independently of the subscription.
        ensure!(
            conditional.len() <= 8 && (ordinary.len() + 1) << conditional.len() <= 2048,
            "订阅的进程条件组合过多，无法安全接管"
        );
        let width = 1usize << conditional.len();
        let ids: Vec<_> = (0..(ordinary.len() + 1) * width).map(|_| nonce()).collect();
        for (row, range, kind) in changes.into_iter().rev() {
            let matching = match kind {
                Segment::Row(n) => ids[n * width..(n + 1) * width].join("/"),
                Segment::Logic(bit) => ids
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| (i & (1 << bit) != 0).then_some(s.as_str()))
                    .collect::<Vec<_>>()
                    .join("/"),
            };
            let mut edited = rules[row].as_str().unwrap().to_owned();
            edited.replace_range(range, &format!("IN-USER,{matching}"));
            rules[row] = json!(edited);
        }
        Ok(Self {
            ordinary,
            conditional,
            ids,
            rules,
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
        &self.ids[(n << self.conditional.len()) + mask]
    }
}

// Ignore escaped parentheses and character classes in process regexes.
// Balanced parentheses in a path such as Program Files (x86) are legal.
fn atom_end(s: &str, start: usize) -> Option<usize> {
    let regex = s[start..].split_once(',')?.0.ends_with("-REGEX");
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
