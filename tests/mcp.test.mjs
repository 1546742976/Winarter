import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import {
  mkdtempSync,
  readFileSync,
  writeFileSync,
  mkdirSync,
  rmSync,
  existsSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
const binary = resolve(
  "src-tauri/target/debug/winarter" +
    (process.platform === "win32" ? ".exe" : ""),
);
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
const req = (id, method, params = {}) => ({
  jsonrpc: "2.0",
  id,
  method,
  params,
});
const initialize = req(1, "initialize", {
  protocolVersion: "2025-06-18",
  capabilities: {},
  clientInfo: { name: "fixture", version: "0.0.1" },
});
const ready = { jsonrpc: "2.0", method: "notifications/initialized" };
const call = (id, name, args = {}) =>
  req(id, "tools/call", { name, arguments: args });
function exchange(home, messages) {
  const proc = spawnSync(binary, ["--mcp"], {
    encoding: "utf8",
    windowsHide: true,
    timeout: 11000,
    env: { ...process.env, WINARTER_TEST_ROOT: home },
    input:
      messages
        .map((m) => (typeof m === "string" ? m : JSON.stringify(m)))
        .join("\n") + "\n",
  });
  assert.equal(proc.status, 0, proc.error?.message || proc.stderr);
  assert.equal(proc.stderr, "");
  return proc.stdout
    .trim()
    .split(/\r?\n/)
    .map((s) => JSON.parse(s));
}
test(
  "MCP on stdio handles a real multi-request session without starting a worker or changing policy",
  { skip: !existsSync(binary) },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "winarter-mcp-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const rule = (id, app, domain, action, opts = {}) => ({
      id,
      app,
      domain,
      action,
      ...opts,
    });
    const saved = {
      rev: 24,
      link: { script: "never-print-this" },
      policy: {
        rules: [
          rule("scoped", "Special.exe", "docs.example.org", "direct"),
          rule("child", "", "docs.example.org", "named", {
            target: "hidden-node",
            exact: true,
          }),
          rule("main", "", "example.org", "direct"),
          rule("app", "D:\\private\\App.exe", "", "proxy"),
          rule("blocked", "Agent.exe", "", "block"),
          rule("paused", "Off.exe", "", "proxy", { disabled: true }),
        ],
      },
    };
    const file = join(dir, "data", "state.json");
    mkdirSync(join(dir, "data"));
    writeFileSync(file, JSON.stringify(saved));
    const r = exchange(dir, [
      initialize,
      ready,
      req("p", "ping"),
      req(2, "tools/list"),
      call(3, "winarter_status"),
      call(4, "winarter_rule_summary"),
      call(5, "winarter_match", {
        domain: "docs.example.org",
        app: "SPECIAL.EXE",
      }),
      call(6, "winarter_classify", {
        kind: "website",
        items: ["DOCS.EXAMPLE.ORG", "sub.docs.example.org", "elsewhere.org"],
      }),
      call(7, "winarter_classify", {
        kind: "app",
        items: ["D:\\private\\App.exe", "agent.exe", "off.exe"],
      }),
      call(8, "winarter_match", { app: "App.exe" }),
      call(9, "winarter_match", { domain: "https://private.invalid/path" }),
      call(10, "winarter_status", { op: "save" }),
      call(11, "save"),
      req(12, "shutdown"),
      req(13, "ping"),
    ]);
    assert.equal(r[0].result.protocolVersion, "2025-06-18");
    assert.equal(r[0].result.serverInfo.version, version);
    assert.equal(r[1].id, "p");
    assert.equal(r[2].result.tools.length, 4);
    assert.ok(
      r[2].result.tools.every(
        (v) =>
          v.annotations.readOnlyHint &&
          v.inputSchema.additionalProperties === false,
      ),
    );
    assert.equal(r[3].result.structuredContent.running, false);
    assert.deepEqual(r[4].result.structuredContent, {
      revision: 24,
      total: 6,
      app: { direct: 0, proxy: 1, other: 1, disabled: 1 },
      website: { direct: 2, proxy: 1, other: 0, disabled: 0 },
    });
    assert.equal(r[5].result.structuredContent.scope, "website+app");
    assert.equal(r[5].result.structuredContent.direction, "direct");
    assert.deepEqual(r[6].result.structuredContent.directions, [
      "proxy",
      "direct",
      "unset",
    ]);
    assert.deepEqual(r[7].result.structuredContent.directions, [
      "proxy",
      "other",
      "unset",
    ]);
    assert.equal(r[8].result.structuredContent.direction, "unset");
    assert.equal(r[9].result.isError, true);
    assert.equal(r[10].result.isError, true);
    assert.equal(r[11].error.code, -32602);
    assert.equal(r[12].error.code, -32601);
    assert.equal(r[13].id, 13);
    assert.doesNotMatch(
      JSON.stringify(r),
      /hidden-node|private|example\.org|never-print-this|agent\.exe/i,
    );
    assert.equal(readFileSync(file, "utf8"), JSON.stringify(saved));
    assert.ok(!existsSync(join(dir, "data", "service.json")));
  },
);
test(
  "unexpected input cannot desynchronize stdio or call tools before initialization",
  { skip: !existsSync(binary) },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "winarter-mcp-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const lines = exchange(dir, [
      "{bad",
      "x".repeat(140000),
      req(4, "tools/list"),
      initialize,
      req(5, "tools/list"),
      ready,
      call(6, "winarter_classify", { kind: "app", items: Array(65).fill("A") }),
      req(7, "ping"),
    ]);
    assert.deepEqual(
      lines.slice(0, 3).map((x) => x.error.code),
      [-32700, -32600, -32002],
    );
    assert.equal(lines[4].error.code, -32002);
    assert.equal(lines[5].result.isError, true);
    assert.equal(lines.at(-1).id, 7);
  },
);
