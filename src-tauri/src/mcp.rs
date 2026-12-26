//! A local, read-only MCP stdio adapter. There is deliberately no generic RPC,
//! HTTP listener or access to history, connection destinations and credentials.
use crate::{
    broker,
    rules::{self, Action, Policy, Rule},
    storage,
};
use anyhow::{ensure, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROTOCOL: &str = "2025-11-25";
const MAX_MESSAGE: u64 = 128 * 1024;
const NAMES: [&str; 4] = [
    "winarter_status",
    "winarter_rule_summary",
    "winarter_match",
    "winarter_classify",
];

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}})
}
fn tools() -> Value {
    json!({"tools":[
        tool(NAMES[0],"检查 Winarter 后台、Clash 接入和规则加载状态。只读，不启动后台。",json!({}),&[]),
        tool(NAMES[1],"按应用和网站分别汇总本机已保存的规则。指定节点与代理一起计数，已停用单列。",json!({}),&[]),
        tool(NAMES[2],"按已保存的规则顺序预测一次分流。提供域名、应用名或本机可执行文件路径，或同时提供两者。结果不是实际连接。",json!({
            "domain":{"type":"string","maxLength":253,"description":"纯域名，不带网址路径或参数"},
            "app":{"type":"string","maxLength":1024,"description":"进程名或完整路径"}
        }),&[]),
        tool(NAMES[3],"批量查询最多 64 个应用或网站的规则分类。结果与输入同序，未设置为 unset。网站只考虑适用于所有应用的规则。",json!({
            "kind":{"type":"string","enum":["app","website"]},
            "items":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"string","minLength":1,"maxLength":1024}}
        }),&["kind","items"])
    ]})
}

#[derive(Default, Deserialize)]
struct Saved {
    rev: u64,
    policy: Policy,
}

fn scope(rule: &Rule) -> &'static str {
    if rule.automatic {
        "website+app"
    } else if rule.domain.is_empty() {
        "app"
    } else if rule.app.is_empty() {
        "website"
    } else {
        "website+app"
    }
}
fn direction(rule: Option<&Rule>) -> &'static str {
    match rule.map(|r| &r.action) {
        Some(Action::Direct) => "direct",
        Some(Action::Proxy | Action::Named) => "proxy",
        Some(Action::Block | Action::Follow) => "other",
        None => "unset",
    }
}
fn summary(saved: &Saved) -> Value {
    let mut result = json!({"revision":saved.rev,"total":saved.policy.rules.len()});
    for kind in ["app", "website"] {
        let mut counts = json!({"direct":0,"proxy":0,"other":0,"disabled":0});
        for r in saved
            .policy
            .rules
            .iter()
            .filter(|r| r.domain.is_empty() == (kind == "app"))
        {
            let key = if r.disabled {
                "disabled"
            } else {
                direction(Some(r))
            };
            counts[key] = json!(counts[key].as_u64().unwrap_or_default() + 1);
        }
        result[kind] = counts;
    }
    result
}

fn status() -> Value {
    use broker::Monitor;
    let s = match broker::monitor_state() {
        Monitor::Ready(s) => s,
        Monitor::Stopped => {
            return json!({"version":VERSION,"running":false,"worker":"stopped","online":null})
        }
        Monitor::Busy => {
            return json!({"version":VERSION,"running":true,"worker":"busy","online":null})
        }
        Monitor::Unknown => {
            return json!({"version":VERSION,"running":null,"worker":"unknown","online":null})
        }
    };
    json!({"version":VERSION,"running":true,"worker":"ready","revision":s["rev"].as_u64(),
        "online":s["online"].as_bool(),"linked":s["linked"].as_bool(),"applied":s["applied"].as_bool(),
        "processMatching":s["processOff"].as_bool().map(|off|!off)})
}

type Checked<T> = std::result::Result<T, &'static str>;
fn value<'a>(v: &'a Value, key: &str) -> Checked<&'a str> {
    match v.get(key) {
        None => Ok(""),
        Some(field) => field.as_str().map(str::trim).ok_or("参数应为文本"),
    }
}
fn hostname(s: &str) -> Checked<String> {
    if s.chars().count() > 253
        || s.contains(['/', '\\', ':', '?', '#', '@'])
        || s.chars().any(char::is_whitespace)
    {
        return Err("请提供纯域名");
    }
    rules::domain(s).map_err(|_| "请提供有效的域名")
}
fn app_name(s: &str) -> Checked<&str> {
    if !rules::safe(s) || s.contains(['*', '?']) {
        return Err("应用名无效");
    }
    Ok(s)
}
fn predict(saved: &Saved, args: &Value) -> Checked<Value> {
    let host = hostname(value(args, "domain")?)?;
    let app = app_name(value(args, "app")?)?;
    if host.is_empty() && app.is_empty() {
        return Err("请提供域名或应用");
    }
    let rule = saved.policy.routes().find(|r| r.matches(app, &host));
    let position = rule.and_then(|hit| {
        saved
            .policy
            .rules
            .iter()
            .position(|r| r.id == hit.id)
            .map(|i| i + 1)
    });
    let mut result = json!({"revision":saved.rev,"direction":direction(rule),"action":rule.map(|r| &r.action),
        "scope":rule.map(scope),"position":position,"prediction":true});
    if rule.is_some_and(|r| r.automatic) {
        result["automatic"] = json!(true);
    }
    Ok(result)
}
fn classify(saved: &Saved, args: &Value) -> Checked<Value> {
    let kind = value(args, "kind")?;
    if !matches!(kind, "app" | "website") {
        return Err("kind 只能为 app 或 website");
    }
    let values = args["items"]
        .as_array()
        .filter(|a| (1..=64).contains(&a.len()))
        .ok_or("一次只能查询 1 到 64 项")?;
    let mut results = Vec::with_capacity(values.len());
    for v in values {
        let input = v
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("请提供非空文本")?;
        let r = if kind == "app" {
            let app = app_name(input)?;
            saved
                .policy
                .rules
                .iter()
                .find(|r| r.domain.is_empty() && r.matches(app, ""))
        } else {
            let host = hostname(input)?;
            saved
                .policy
                .rules
                .iter()
                .find(|r| !r.domain.is_empty() && r.matches("", &host))
        };
        results.push(direction(r));
    }
    Ok(json!({"revision":saved.rev,"directions":results}))
}
fn run_tool(name: &str, args: &Value) -> Checked<Value> {
    let fields: &[&str] = match name {
        "winarter_match" => &["domain", "app"],
        "winarter_classify" => &["kind", "items"],
        _ => &[],
    };
    if !args
        .as_object()
        .is_some_and(|obj| obj.keys().all(|k| fields.contains(&k.as_str())))
    {
        return Err("不支持的参数");
    }
    if name == "winarter_status" {
        return Ok(status());
    }
    // Read only the saved policy. This never marks the desktop as open, even
    // when used with a 0.1.2 worker. Never pass raw client input to the broker.
    let mut saved: Saved = storage::load("state.json").map_err(|_| "无法读取本地规则")?;
    match name {
        "winarter_rule_summary" => Ok(summary(&saved)),
        "winarter_match" => {
            // An older worker may have persisted app defaults before site
            // exceptions. Match the desktop's order without writing the file.
            saved.policy.apply_order();
            predict(&saved, args)
        }
        "winarter_classify" => classify(&saved, args),
        _ => Err("无法识别此工具"),
    }
}

fn error(id: &Value, code: i32, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
}
#[derive(Default)]
struct Session {
    negotiated: bool,
    ready: bool,
}
impl Session {
    fn handle(&mut self, req: &Value) -> Option<Value> {
        let id = &req["id"];
        let method = req["method"].as_str();
        if req["jsonrpc"] != "2.0" || method.is_none() {
            return Some(error(&Value::Null, -32600, "Invalid Request"));
        }
        if req.get("id").is_none() {
            if method == Some("notifications/initialized") && self.negotiated {
                self.ready = true;
            }
            return None;
        }
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Some(error(&Value::Null, -32600, "Invalid id"));
        }
        let params = &req["params"];
        if req.get("params").is_some() && !params.is_object() {
            return Some(error(id, -32602, "Invalid params"));
        }
        let result = match method? {
            "ping" => json!({}),
            "initialize" if !self.negotiated => {
                let Some(version) = params["protocolVersion"].as_str() else {
                    return Some(error(id, -32602, "Missing protocolVersion"));
                };
                let proto = match version {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => version,
                    _ => PROTOCOL,
                };
                self.negotiated = true;
                json!({"protocolVersion":proto,"serverInfo":{"name":"winarter","version":VERSION},
                    "capabilities":{"tools":{"listChanged":false}}})
            }
            "initialize" => return Some(error(id, -32600, "Already initialized")),
            _ if !self.ready => return Some(error(id, -32002, "Server not initialized")),
            "tools/list" => tools(),
            "tools/call" => {
                let Some(name) = params["name"].as_str().filter(|s| NAMES.contains(s)) else {
                    return Some(error(id, -32602, "Unknown tool"));
                };
                match run_tool(name, params.get("arguments").unwrap_or(&json!({}))) {
                    Ok(value) => {
                        json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":false})
                    }
                    Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
                }
            }
            _ => return Some(error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
fn serve(mut reader: impl BufRead, mut writer: impl Write) -> Result<()> {
    let mut session = Session::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        let len = reader
            .by_ref()
            .take(MAX_MESSAGE + 1)
            .read_until(b'\n', &mut line)?;
        if len == 0 {
            break;
        }
        let reply = if len as u64 > MAX_MESSAGE {
            if line.last() != Some(&b'\n') {
                reader.skip_until(b'\n')?;
            }
            Some(error(&Value::Null, -32600, "Request too large"))
        } else {
            match serde_json::from_slice(&line) {
                Ok(req) => session.handle(&req),
                Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
            }
        };
        if let Some(reply) = reply {
            serde_json::to_writer(&mut writer, &reply)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}
pub fn stdio() -> Result<()> {
    serve(std::io::stdin().lock(), std::io::stdout().lock())
}

// Called only after verifying the installed command against this build.
pub(crate) fn check(command: &std::path::Path) -> Result<Value> {
    use std::{process::Stdio, time::Duration};
    let mut child = broker::hidden(command)
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":PROTOCOL,"capabilities":{},"clientInfo":{"name":"winarter-check","version":VERSION}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":NAMES[0],"arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":NAMES[1],"arguments":{}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":NAMES[2],"arguments":{"domain":"mcp-check.invalid"}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":NAMES[3],"arguments":{"kind":"website","items":["mcp-check.invalid"]}}}),
    ];
    let sent = (|| -> Result<()> {
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("无法写入 MCP"))?;
        for request in requests {
            writeln!(input, "{request}")?;
        }
        Ok(())
    })();
    let output = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("无法读取 MCP 响应"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut data = Vec::new();
        let result = output
            .take(MAX_MESSAGE)
            .read_to_end(&mut data)
            .map(|_| data);
        let _ = tx.send(result);
    });
    let response = rx.recv_timeout(Duration::from_secs(10));
    if response.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    sent?;
    let data = response.map_err(|_| anyhow::anyhow!("MCP 检测超时"))??;
    ensure!(status.success(), "MCP 进程未正常退出");
    let messages = serde_json::Deserializer::from_slice(&data)
        .into_iter::<Value>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(
        messages.len() == NAMES.len() + 2
            && messages.iter().enumerate().all(|(i, m)| m["id"] == (i + 1))
            && messages[0]["result"]["serverInfo"]["name"] == "winarter"
            && messages[0]["result"]["serverInfo"]["version"] == VERSION
            && messages[1]["result"]["tools"]
                .as_array()
                .is_some_and(|v| v.len() == NAMES.len()
                    && NAMES
                        .iter()
                        .all(|name| v.iter().any(|tool| tool["name"] == *name
                            && tool["annotations"]["readOnlyHint"] == true))),
        "MCP 握手失败"
    );
    for (name, message) in NAMES.iter().zip(&messages[2..]) {
        ensure!(
            message["result"]["isError"] != true
                && message["result"]["structuredContent"].is_object(),
            "MCP 工具 {name} 调用失败"
        );
    }
    let status = &messages[2]["result"]["structuredContent"];
    ensure!(
        status["version"] == VERSION
            && match status["worker"].as_str() {
                Some("ready") => status["running"] == true && status["online"].is_boolean(),
                Some("busy") => status["running"] == true && status["online"].is_null(),
                Some("stopped") => status["running"] == false,
                Some("unknown") => status["running"].is_null(),
                _ => false,
            }
            && messages[3]["result"]["structuredContent"]["total"].is_u64()
            && messages[4]["result"]["structuredContent"]["direction"].is_string()
            && messages[5]["result"]["structuredContent"]["directions"][0].is_string(),
        "MCP 查询结果不完整"
    );
    Ok(
        json!({"version":VERSION,"count":NAMES.len(),"running":status["running"],
        "worker":status["worker"],"online":status["online"]}),
    )
}
