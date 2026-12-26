import assert from "node:assert/strict";
import { test } from "node:test";
import { execFile, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { promisify } from "node:util";
import { createHash } from "node:crypto";
import {
  mkdtempSync,
  readFileSync,
  writeFileSync,
  mkdirSync,
  rmSync,
  existsSync,
  statSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
const binary = resolve(
  "src-tauri/target/debug/winarter" +
    (process.platform === "win32" ? ".exe" : ""),
);
const version = JSON.parse(readFileSync("package.json", "utf8")).version;
const caseSensitiveApps = process.platform === "linux";
const runFile = promisify(execFile);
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
function exchange(home, messages, command = binary) {
  const proc = spawnSync(command, ["--mcp"], {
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
  "worker CLI refuses a failed restore, waits for lock release on retry, and accepts an already stopped worker",
  { skip: process.platform !== "win32" || !existsSync(binary), timeout: 24000 },
  async (t) => {
    const home = mkdtempSync(join(tmpdir(), "winarter-worker-stop-"));
    mkdirSync(join(home, "data"));
    const options = {
      windowsHide: true,
      env: { ...process.env, WINARTER_TEST_ROOT: home },
    };
    // Hold a real Windows byte-range lock in the disposable test directory.
    // No service, controller, registry value or live routing setting is used.
    const holder = spawn(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        [
          "$ErrorActionPreference = 'Stop'",
          "$path = Join-Path $env:WINARTER_TEST_ROOT 'data\\worker.lock'",
          "$file = [IO.File]::Open($path,'OpenOrCreate','ReadWrite','ReadWrite')",
          "try { $file.Lock(0, 1); [Console]::WriteLine('ready'); [void][Console]::ReadLine() } finally { $file.Dispose() }",
        ].join("\n"),
      ],
      options,
    );
    const exited = once(holder, "exit");
    let server;
    t.after(async () => {
      if (!holder.stdin.writableEnded) holder.stdin.end("\n");
      await exited;
      if (server) await new Promise((resolve) => server.close(resolve));
      rmSync(home, { recursive: true, force: true });
    });
    await Promise.race([
      once(holder.stdout, "data"),
      exited.then(() => {
        throw new Error("Worker lock fixture failed to initialize");
      }),
    ]);
    const requests = [];
    server = createServer((request, response) => {
      let body = "";
      request.on("data", (chunk) => (body += chunk));
      request.on("end", () => {
        requests.push(JSON.parse(body));
        const accept = requests.length === 3;
        const data = JSON.stringify(
          accept ? { data: true } : { error: "游戏端口恢复失败" },
        );
        response.writeHead(200, {
          "Content-Length": Buffer.byteLength(data),
          Connection: "close",
        });
        response.end(data);
        if (accept) setTimeout(() => holder.stdin.end("\n"), 300);
      });
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    writeFileSync(
      join(home, "data", "service.json"),
      JSON.stringify({ port: server.address().port, token: "x".repeat(48) }),
    );
    const run = (arg) => runFile(binary, [arg], { ...options, timeout: 5000 });
    for (const arg of ["--stop-worker", "--prepare-upgrade"]) {
      await assert.rejects(run(arg), (e) => {
        assert.match(e.stderr, /游戏端口恢复失败/);
        return e.code !== 0;
      });
    }
    await run("--stop-worker");
    assert.ok(holder.stdin.writableEnded, "CLI returned while lock was held");
    await run("--stop-worker");
    assert.deepEqual(requests, [
      { op: "shutdown", upgrade: false },
      { op: "shutdown", upgrade: true },
      { op: "shutdown", upgrade: false },
    ]);
  },
);
test(
  "MCP handshake reports a busy worker independently and recovers without restarting it",
  { skip: !existsSync(binary) },
  async (t) => {
    const home = mkdtempSync(join(tmpdir(), "winarter-connector-status-"));
    t.after(() => rmSync(home, { recursive: true, force: true }));
    const options = {
      windowsHide: true,
      timeout: 12000,
      env: { ...process.env, WINARTER_TEST_ROOT: home },
    };
    await runFile(binary, ["--install-mcp"], options);
    let value;
    const requests = [];
    const server = createServer((request, response) => {
      let body = "";
      request.on("data", (chunk) => (body += chunk));
      request.on("end", () => {
        requests.push(JSON.parse(body));
        const data = JSON.stringify({ data: value });
        response.writeHead(200, {
          "Content-Type": "application/json",
          "Content-Length": Buffer.byteLength(data),
          Connection: "close",
        });
        response.end(data);
      });
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    t.after(() => new Promise((resolve) => server.close(resolve)));
    const endpoint = join(home, "data", "service.json");
    const config = JSON.stringify({
      port: server.address().port,
      token: "x".repeat(48),
    });
    writeFileSync(endpoint, config);
    for (const [reply, worker, running, online] of [
      [{ rev: 2, online: true }, "ready", true, true],
      [{ busy: true }, "busy", true, null],
      [{ unexpected: true }, "unknown", null, null],
      [{ rev: 2, online: false }, "ready", true, false],
    ]) {
      value = reply;
      const { stdout } = await runFile(binary, ["--check-mcp"], options);
      assert.deepEqual(JSON.parse(stdout), {
        version,
        count: 4,
        running,
        worker,
        online,
      });
    }
    assert.equal(requests.length, 4);
    for (const request of requests)
      assert.deepEqual(request, { op: "proxyState", monitor: true });
    assert.equal(readFileSync(endpoint, "utf8"), config);
    assert.ok(!existsSync(join(home, "data", "worker.lock")));
  },
);
test(
  "MCP is opt-in, versioned, repairable and stays removed on subsequent updates",
  { skip: !existsSync(binary) },
  (t) => {
    const home = mkdtempSync(join(tmpdir(), "winarter mcp 独立-"));
    t.after(() => rmSync(home, { recursive: true, force: true }));
    const folder = join(home, "data", "MCP");
    const file = join(
      folder,
      process.platform === "win32" ? "winarter-mcp.exe" : "winarter-mcp",
    );
    const marker = join(folder, "installed.json");
    function manage(action, success = true) {
      const p = spawnSync(binary, [action], {
        encoding: "utf8",
        windowsHide: true,
        timeout: 20000,
        env: { ...process.env, WINARTER_TEST_ROOT: home },
      });
      assert.ifError(p.error);
      assert.equal(p.status === 0, success, action + " " + p.stderr);
      if (success && p.stdout) return JSON.parse(p.stdout);
    }
    const read = () => JSON.parse(readFileSync(marker, "utf8"));
    const sha = (path) =>
      createHash("sha256")
        .update(readFileSync(path))
        .digest("hex")
        .toUpperCase();
    assert.deepEqual(manage("--mcp-status"), {});
    manage("--sync-mcp");
    manage("--check-mcp", false);
    assert.ok(!existsSync(folder));
    const status = { command: file, version };
    assert.deepEqual(manage("--install-mcp"), status);
    assert.deepEqual(manage("--mcp-status"), status);
    assert.deepEqual(read(), { schema: 1, version, sha256: sha(binary) });
    assert.equal(sha(file), sha(binary));
    const before = statSync(file).mtimeMs;
    manage("--sync-mcp");
    assert.equal(statSync(file).mtimeMs, before);
    assert.deepEqual(manage("--check-mcp"), {
      version,
      count: 4,
      running: false,
      worker: "stopped",
      online: null,
    });
    const replies = exchange(
      home,
      [initialize, ready, req(2, "tools/list"), call(3, "winarter_status")],
      file,
    );
    assert.equal(replies[0].result.serverInfo.version, version);
    assert.equal(replies[1].result.tools.length, 4);
    assert.equal(replies[2].result.structuredContent.running, false);
    assert.ok(!existsSync(join(home, "data", "service.json")));
    // A successful handshake alone must not hide a broken rule query.
    const policy = join(home, "data", "state.json");
    writeFileSync(policy, "{bad");
    manage("--check-mcp", false);
    assert.equal(readFileSync(policy, "utf8"), "{bad");
    rmSync(policy);
    rmSync(file);
    assert.equal(manage("--mcp-status").command, null);
    manage("--check-mcp", false);
    assert.deepEqual(manage("--install-mcp"), status);
    const other = join(folder, "other.txt");
    writeFileSync(other, "keep");
    writeFileSync(file, "previous release");
    writeFileSync(
      marker,
      JSON.stringify({ schema: 1, version: "0.1.4", sha256: sha(file) }),
    );
    manage("--sync-mcp");
    assert.deepEqual(manage("--mcp-status"), status);
    assert.equal(sha(file), sha(binary));
    manage("--remove-mcp");
    manage("--sync-mcp");
    assert.ok(!existsSync(file) && !existsSync(marker));
    assert.equal(readFileSync(other, "utf8"), "keep");
    writeFileSync(file, "unmanaged");
    manage("--install-mcp", false);
    manage("--sync-mcp");
    manage("--remove-mcp");
    assert.equal(readFileSync(file, "utf8"), "unmanaged");
    assert.ok(!existsSync(marker));
  },
);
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
        manual: true,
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
        items: ["D:\\private\\App.exe", "agent.exe", "Off.exe", "Agent.exe"],
      }),
      call(8, "winarter_match", { app: "App.exe" }),
      call(9, "winarter_match", { domain: "https://private.invalid/path" }),
      call(10, "winarter_status", { op: "save" }),
      call(11, "save"),
      req(12, "shutdown"),
      req(13, "ping"),
      call(14, "winarter_match", {
        domain: "docs.example.org",
        app: "Special.exe",
      }),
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
    assert.equal(
      r[5].result.structuredContent.scope,
      caseSensitiveApps ? "website" : "website+app",
    );
    assert.equal(
      r[5].result.structuredContent.direction,
      caseSensitiveApps ? "proxy" : "direct",
    );
    assert.deepEqual(r[6].result.structuredContent.directions, [
      "proxy",
      "direct",
      "unset",
    ]);
    assert.deepEqual(r[7].result.structuredContent.directions, [
      "proxy",
      caseSensitiveApps ? "unset" : "other",
      "unset",
      "other",
    ]);
    assert.equal(r[8].result.structuredContent.direction, "unset");
    assert.equal(r[9].result.isError, true);
    assert.equal(r[10].result.isError, true);
    assert.equal(r[11].error.code, -32602);
    assert.equal(r[12].error.code, -32601);
    assert.equal(r[13].id, 13);
    assert.equal(r[14].result.structuredContent.scope, "website+app");
    assert.equal(r[14].result.structuredContent.direction, "direct");
    assert.doesNotMatch(
      JSON.stringify(r),
      /hidden-node|private|example\.org|never-print-this|agent\.exe/i,
    );
    assert.equal(readFileSync(file, "utf8"), JSON.stringify(saved));
    assert.ok(!existsSync(join(dir, "data", "service.json")));
  },
);
test(
  "offline MCP respects auto priority in saved legacy policies and keeps manual order",
  { skip: !existsSync(binary) },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "winarter-order-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = join(dir, "data", "state.json");
    mkdirSync(join(dir, "data"));
    const app = "C:\\Apps\\Browser.exe";
    const rules = [
      { id: "app", app, domain: "", action: "direct" },
      {
        id: "site",
        app: caseSensitiveApps ? "Browser.exe" : "browser.exe",
        domain: "example.org",
        action: "proxy",
      },
    ];
    for (const manual of [false, true]) {
      const data = JSON.stringify({
        rev: 17,
        policy: { rules, manual, appsFirst: true },
      });
      writeFileSync(file, data);
      const results = exchange(dir, [
        initialize,
        ready,
        call(2, "winarter_match", { app, domain: "docs.example.org" }),
        call(3, "winarter_match", { app, domain: "unrelated.test" }),
      ]);
      assert.equal(
        results[1].result.structuredContent.direction,
        manual ? "direct" : "proxy",
      );
      assert.equal(results[2].result.structuredContent.direction, "direct");
      assert.equal(readFileSync(file, "utf8"), data);
      assert.ok(!existsSync(join(dir, "data", "service.json")));
    }
  },
);
test(
  "MCP predicts Edge routes without persisting automatic decisions",
  { skip: !existsSync(binary) },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), "winarter-edge-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    mkdirSync(join(dir, "data"));
    const file = join(dir, "data", "state.json");
    const exe =
      process.platform === "darwin"
        ? "Microsoft Edge"
        : process.platform === "linux"
          ? "msedge"
          : "msedge.exe";
    const app = "/Browser/" + exe;
    const data = JSON.stringify({
      rev: 21,
      policy: {
        edgeAuto: true,
        appsFirst: true,
        defaultProxy: "Route",
        rules: [
          { id: "default", app, domain: "", action: "direct" },
          {
            id: "except",
            app,
            domain: "accounts.google.com",
            action: "direct",
          },
        ],
      },
    });
    writeFileSync(file, data);
    const results = exchange(dir, [
      initialize,
      ready,
      ...[
        "accounts.google.com",
        "mail.google.com",
        "www.douyin.com",
        "other.example",
      ].map((domain, i) => call(i + 2, "winarter_match", { app, domain })),
      call(6, "winarter_match", {
        app: "other.exe",
        domain: "mail.google.com",
      }),
      call(7, "winarter_rule_summary"),
    ])
      .slice(1)
      .map((r) => r.result.structuredContent);
    assert.deepEqual(
      results.slice(0, 5).map((r) => r.direction),
      ["direct", "proxy", "direct", "other", "unset"],
    );
    assert.equal(results[0].position, 1);
    assert.equal(results[0].automatic, undefined);
    assert.equal(results[1].automatic, true);
    assert.equal(results[1].position, null);
    assert.equal(results[3].action, "follow");
    assert.equal(results[5].total, 2);
    assert.equal(readFileSync(file, "utf8"), data);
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
